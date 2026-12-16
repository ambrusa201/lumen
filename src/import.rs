//! Browser data importer (Google Chrome, Microsoft Edge, Brave, Opera, Opera GX):
//! - Bookmarks (recursive traversal of Chromium `Bookmarks` JSON)
//! - History (read-only snapshot via Windows built-in `winsqlite3.dll`)
//! - Unpacked MV2/MV3 extensions (`Extensions\<id>\<version>\manifest.json`)
//! - Local profile hint (`Preferences` JSON, strictly local)
//! Zero external Rust dependencies.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

use crate::extstore;
use crate::json::{Json, parse_json};
use crate::store;

const INTERNAL_EXTENSION_IDS: [&str; 6] = [
    "kobpadkdbgcmcfbdeendnncekihhkjii",
    "nobcjgjkhlhnebjgamjfmegahginkmbj",
    "jmjflgjpcpepeafmmgdpfkogkghcpiha",
    "nmmhkkegccagdldgiimedpiccmgmieda",
    "inomeogfingihgjfjlpeplalcfajhgai",
    "ghbmnnjooekpmoecnnnilnnbdlolhkhi",
];

pub fn is_internal_or_system_extension(ext_id: &str, name: &str, manifest: Option<&Json>) -> bool {
    let id_low = ext_id.trim().to_ascii_lowercase();
    if !id_low.is_empty() && INTERNAL_EXTENSION_IDS.iter().any(|&x| x == id_low) {
        return true;
    }
    let n_low = name.trim().to_ascii_lowercase();
    if n_low.starts_with("microsoft edge ") || n_low.starts_with("edge relevant") {
        return true;
    }
    if let Some(j) = manifest {
        if let Some(raw_name) = j.get("name").and_then(Json::as_str) {
            let rn = raw_name.trim().to_ascii_lowercase();
            if rn.starts_with("microsoft edge ") || rn.starts_with("edge relevant") {
                return true;
            }
        }
    }
    false
}

pub fn is_internal_or_system_extension_dir(dir: &Path) -> bool {
    let name = extstore::read_manifest_name(dir, "");
    let ext_id = dir
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let raw = std::fs::read_to_string(dir.join("manifest.json")).ok();
    let j = raw.as_deref().and_then(|r| parse_json(r).ok());
    is_internal_or_system_extension(ext_id, &name, j.as_ref())
}

#[derive(Clone, Debug)]
pub struct BrowserSource {
    pub name: &'static str,
    pub profile_dir: PathBuf,
    pub bookmarks_count: usize,
    pub has_history: bool,
    pub extensions_count: usize,
    pub account_hint: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ImportReport {
    pub browser_name: String,
    pub bookmarks_added: usize,
    pub history_added: usize,
    pub extensions_added: usize,
    pub extension_dirs: Vec<String>,
    pub account_set: Option<String>,
}

fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from)
}

/// Detects installed Chromium-based browser profiles on the local machine.
pub fn detect_browsers() -> Vec<BrowserSource> {
    let mut candidates: Vec<(&'static str, PathBuf)> = Vec::new();
    if let Some(local) = env_path("LOCALAPPDATA") {
        candidates.push((
            "Google Chrome",
            local.join("Google\\Chrome\\User Data\\Default"),
        ));
        candidates.push((
            "Microsoft Edge",
            local.join("Microsoft\\Edge\\User Data\\Default"),
        ));
        candidates.push((
            "Brave",
            local.join("BraveSoftware\\Brave-Browser\\User Data\\Default"),
        ));
    }
    if let Some(roam) = env_path("APPDATA") {
        candidates.push(("Opera", roam.join("Opera Software\\Opera Stable")));
        candidates.push(("Opera GX", roam.join("Opera Software\\Opera GX Stable")));
    }

    let mut out = Vec::new();
    for (name, dir) in candidates {
        if !dir.is_dir() {
            continue;
        }
        let bm_path = dir.join("Bookmarks");
        let hist_path = dir.join("History");
        let bm_cnt = if bm_path.is_file() {
            read_chromium_bookmarks(&bm_path).len()
        } else {
            0
        };
        let has_hist = hist_path.is_file();
        let exts = read_chromium_extensions(&dir);
        let acc = read_chromium_account(&dir);
        if bm_cnt > 0 || has_hist || !exts.is_empty() {
            out.push(BrowserSource {
                name,
                profile_dir: dir,
                bookmarks_count: bm_cnt,
                has_history: has_hist,
                extensions_count: exts.len(),
                account_hint: acc,
            });
        }
    }
    out
}

/// Recursively extracts `(name, url)` pairs from a Chromium `Bookmarks` JSON file.
pub fn read_chromium_bookmarks(path: &Path) -> Vec<(String, String)> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(root_json) = parse_json(&raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(roots) = root_json.get("roots").and_then(Json::as_obj) {
        for (_, node) in roots {
            collect_bm_node(node, &mut out);
        }
    }
    out
}

fn collect_bm_node(node: &Json, out: &mut Vec<(String, String)>) {
    if out.len() >= 500 {
        return;
    }
    if let Some(t) = node.get("type").and_then(Json::as_str) {
        if t == "url" {
            if let Some(url) = node.get("url").and_then(Json::as_str) {
                if url.starts_with("http://") || url.starts_with("https://") {
                    let name = node
                        .get("name")
                        .and_then(Json::as_str)
                        .unwrap_or(url)
                        .to_string();
                    out.push((name, url.to_string()));
                }
            }
            return;
        }
    }
    if let Some(children) = node.get("children").and_then(Json::as_arr) {
        for ch in children {
            collect_bm_node(ch, out);
        }
    }
}

type FnOpenV2 = unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
type FnPrepareV2 =
    unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int;
type FnStep = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnColumnText = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char;
type FnFinalize = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnClose = unsafe extern "C" fn(*mut c_void) -> c_int;

/// Reads Chromium's `History` SQLite database from a temporary copy via `winsqlite3.dll`
/// so importing works even while Chrome/Edge is open and locking the file.
pub fn read_chromium_history(path: &Path, limit: usize) -> Vec<String> {
    if !path.is_file() {
        return Vec::new();
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = std::env::temp_dir().join(format!("lumen_imp_hist_{}_{stamp}.db", std::process::id()));
    if std::fs::copy(path, &tmp).is_err() {
        return Vec::new();
    }
    // Copy -wal/-shm sidecar files if present
    for suf in ["-wal", "-shm"] {
        let src_extra = PathBuf::from(format!("{}{suf}", path.to_string_lossy()));
        if src_extra.is_file() {
            let dst_extra = PathBuf::from(format!("{}{suf}", tmp.to_string_lossy()));
            let _ = std::fs::copy(&src_extra, &dst_extra);
        }
    }

    let mut urls = Vec::new();
    unsafe {
        let dll_w: Vec<u16> = "winsqlite3.dll\0".encode_utf16().collect();
        let hmod = LoadLibraryW(dll_w.as_ptr());
        if !hmod.is_null() {
            macro_rules! sym {
                ($name:literal, $ty:ty) => {{
                    GetProcAddress(hmod, concat!($name, "\0").as_ptr())
                        .map(|p| std::mem::transmute::<_, $ty>(p))
                }};
            }
            if let (
                Some(open_v2),
                Some(prepare_v2),
                Some(step),
                Some(col_text),
                Some(finalize),
                Some(close),
            ) = (
                sym!("sqlite3_open_v2", FnOpenV2),
                sym!("sqlite3_prepare_v2", FnPrepareV2),
                sym!("sqlite3_step", FnStep),
                sym!("sqlite3_column_text", FnColumnText),
                sym!("sqlite3_finalize", FnFinalize),
                sym!("sqlite3_close", FnClose),
            ) {
                if let Ok(c_path) = CString::new(tmp.to_string_lossy().as_bytes()) {
                    let mut db: *mut c_void = std::ptr::null_mut();
                    // SQLITE_OPEN_READONLY = 1
                    if open_v2(c_path.as_ptr(), &mut db, 1, std::ptr::null()) == 0 && !db.is_null() {
                        let sql = format!(
                            "SELECT url FROM urls WHERE url LIKE 'http%' ORDER BY last_visit_time DESC LIMIT {}",
                            limit.min(1000)
                        );
                        if let Ok(c_sql) = CString::new(sql) {
                            let mut stmt: *mut c_void = std::ptr::null_mut();
                            if prepare_v2(db, c_sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut()) == 0
                                && !stmt.is_null()
                            {
                                // SQLITE_ROW = 100
                                while step(stmt) == 100 {
                                    let p = col_text(stmt, 0);
                                    if !p.is_null() {
                                        if let Ok(s) = CStr::from_ptr(p).to_str() {
                                            urls.push(s.to_string());
                                        }
                                    }
                                }
                                finalize(stmt);
                            }
                        }
                        close(db);
                    }
                }
            }
            FreeLibrary(hmod);
        }
    }

    let _ = std::fs::remove_file(&tmp);
    for suf in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suf}", tmp.to_string_lossy()));
    }
    urls
}

fn resolve_locale_msg(ext_dir: &Path, key: &str) -> Option<String> {
    let inner = key.strip_prefix("__MSG_")?.strip_suffix("__")?;
    for lang in ["en", "en_US", "en_GB"] {
        let p = ext_dir.join("_locales").join(lang).join("messages.json");
        if let Ok(raw) = std::fs::read_to_string(&p) {
            if let Ok(j) = parse_json(&raw) {
                if let Some(msg) = j.get(inner).and_then(|v| v.get("message")).and_then(Json::as_str) {
                    return Some(msg.to_string());
                }
            }
        }
    }
    None
}

/// Discovers unpacked MV2/MV3 extensions in `Extensions\<id>\<version>\manifest.json`.
pub fn read_chromium_extensions(profile_dir: &Path) -> Vec<(String, String)> {
    let ext_root = profile_dir.join("Extensions");
    let Ok(rd) = std::fs::read_dir(&ext_root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let id_dir = entry.path();
        if !id_dir.is_dir() {
            continue;
        }
        let ext_id = entry.file_name().to_string_lossy().into_owned();
        if ext_id.eq_ignore_ascii_case("Temp") {
            continue;
        }
        // Select the latest version directory
        let Ok(ver_rd) = std::fs::read_dir(&id_dir) else {
            continue;
        };
        let mut versions: Vec<PathBuf> = ver_rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && p.join("manifest.json").is_file())
            .collect();
        versions.sort();
        let Some(latest) = versions.pop() else {
            continue;
        };
        let Ok(raw) = std::fs::read_to_string(latest.join("manifest.json")) else {
            continue;
        };
        let Ok(j) = parse_json(&raw) else {
            continue;
        };
        let mv = j.get("manifest_version").and_then(Json::as_u32).unwrap_or(0);
        if mv != 2 && mv != 3 {
            continue;
        }
        let raw_name = j.get("name").and_then(Json::as_str).unwrap_or(&ext_id);
        let name = if raw_name.starts_with("__MSG_") {
            resolve_locale_msg(&latest, raw_name).unwrap_or_else(|| ext_id.clone())
        } else {
            raw_name.to_string()
        };
        if is_internal_or_system_extension(&ext_id, &name, Some(&j)) {
            continue;
        }
        out.push((name, latest.to_string_lossy().into_owned()));
    }
    out
}

/// Reads the signed-in account name or email hint from Chromium `Preferences` JSON (local only).
pub fn read_chromium_account(profile_dir: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(profile_dir.join("Preferences")).ok()?;
    let j = parse_json(&raw).ok()?;
    if let Some(arr) = j.get("account_info").and_then(Json::as_arr) {
        if let Some(first) = arr.first() {
            if let Some(email) = first.get("email").and_then(Json::as_str) {
                if !email.is_empty() {
                    return Some(email.to_string());
                }
            }
        }
    }
    if let Some(name) = j
        .get("profile")
        .and_then(|p| p.get("name"))
        .and_then(Json::as_str)
    {
        if !name.is_empty() && name != "Person 1" {
            return Some(name.to_string());
        }
    }
    None
}

pub fn import_bookmarks(src: &BrowserSource) -> ImportReport {
    let items = read_chromium_bookmarks(&src.profile_dir.join("Bookmarks"));
    let added = store::add_bookmarks_bulk(&items);
    ImportReport {
        browser_name: src.name.to_string(),
        bookmarks_added: added,
        ..Default::default()
    }
}

pub fn import_history(src: &BrowserSource) -> ImportReport {
    let mut urls = read_chromium_history(&src.profile_dir.join("History"), 400);
    urls.reverse(); // oldest -> newest order
    let added = store::add_history_bulk(&urls);
    ImportReport {
        browser_name: src.name.to_string(),
        history_added: added,
        ..Default::default()
    }
}

pub fn import_extensions(src: &BrowserSource) -> ImportReport {
    let exts = read_chromium_extensions(&src.profile_dir);
    let mut added = 0usize;
    let mut dirs = Vec::new();
    let existing = store::wv2_extension_dirs();
    let mut seen_names: std::collections::HashSet<String> = existing
        .iter()
        .map(|d| extstore::read_manifest_name(Path::new(d), d).trim().to_ascii_lowercase())
        .collect();
    for (name, dir) in exts {
        let norm_name = name.trim().to_ascii_lowercase();
        let dup_dir = existing.iter().any(|e| e.eq_ignore_ascii_case(&dir));
        if dup_dir || (!norm_name.is_empty() && seen_names.contains(&norm_name)) {
            continue;
        }
        if !norm_name.is_empty() {
            seen_names.insert(norm_name);
        }
        added += 1;
        store::add_wv2_extension_dir(&dir);
        dirs.push(dir);
    }
    ImportReport {
        browser_name: src.name.to_string(),
        extensions_added: added,
        extension_dirs: dirs,
        ..Default::default()
    }
}

pub fn import_all(src: &BrowserSource) -> ImportReport {
    let b = import_bookmarks(src);
    let h = import_history(src);
    let e = import_extensions(src);
    ImportReport {
        browser_name: src.name.to_string(),
        bookmarks_added: b.bookmarks_added,
        history_added: h.history_added,
        extensions_added: e.extensions_added,
        extension_dirs: e.extension_dirs,
        account_set: src.account_hint.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type FnExec = unsafe extern "C" fn(
        *mut c_void,
        *const c_char,
        *const c_void,
        *mut c_void,
        *mut *mut c_char,
    ) -> c_int;

    #[test]
    fn synthetic_chromium_profile_import() {
        let root = std::env::temp_dir().join(format!("lumen_imp_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Extensions\\demoext\\1.0.0")).unwrap();

        // 1) Synthetic Bookmarks JSON
        let bm_json = r#"{
          "roots": {
            "bookmark_bar": {
              "type": "folder",
              "children": [
                { "type": "url", "name": "YouTube", "url": "https://www.youtube.com/" },
                { "type": "folder", "name": "Dev", "children": [
                  { "type": "url", "name": "Rust", "url": "https://www.rust-lang.org/" }
                ]}
              ]
            }
          }
        }"#;
        std::fs::write(root.join("Bookmarks"), bm_json).unwrap();
        let bms = read_chromium_bookmarks(&root.join("Bookmarks"));
        assert_eq!(bms.len(), 2);
        assert_eq!(bms[0].0, "YouTube");
        assert_eq!(bms[1].1, "https://www.rust-lang.org/");

        // 2) Synthetic MV3 extension
        let mf = r#"{"manifest_version":3,"name":"Demo AdBlocker","version":"1.0"}"#;
        std::fs::write(root.join("Extensions\\demoext\\1.0.0\\manifest.json"), mf).unwrap();
        let exts = read_chromium_extensions(&root);
        assert_eq!(exts.len(), 1);
        assert_eq!(exts[0].0, "Demo AdBlocker");

        // 3) Real SQLite History DB written & read back via winsqlite3.dll
        let hist_db = root.join("History");
        unsafe {
            let dll_w: Vec<u16> = "winsqlite3.dll\0".encode_utf16().collect();
            let hmod = LoadLibraryW(dll_w.as_ptr());
            assert!(!hmod.is_null(), "winsqlite3.dll missing");
            let open_v2: FnOpenV2 = std::mem::transmute(
                GetProcAddress(hmod, b"sqlite3_open_v2\0".as_ptr()).unwrap(),
            );
            let exec: FnExec =
                std::mem::transmute(GetProcAddress(hmod, b"sqlite3_exec\0".as_ptr()).unwrap());
            let close: FnClose =
                std::mem::transmute(GetProcAddress(hmod, b"sqlite3_close\0".as_ptr()).unwrap());

            let c_path = CString::new(hist_db.to_string_lossy().as_bytes()).unwrap();
            let mut db: *mut c_void = std::ptr::null_mut();
            // SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE = 2 | 4 = 6
            assert_eq!(open_v2(c_path.as_ptr(), &mut db, 6, std::ptr::null()), 0);
            let sql = CString::new(
                "CREATE TABLE urls(id INTEGER PRIMARY KEY, url TEXT, last_visit_time INTEGER);\
                 INSERT INTO urls(url, last_visit_time) VALUES('https://open.spotify.com/', 100);\
                 INSERT INTO urls(url, last_visit_time) VALUES('https://www.twitch.tv/', 200);",
            )
            .unwrap();
            assert_eq!(
                exec(db, sql.as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut()),
                0
            );
            close(db);
            FreeLibrary(hmod);
        }
        let hist = read_chromium_history(&hist_db, 50);
        assert_eq!(hist.len(), 2);
        assert_eq!(hist[0], "https://www.twitch.tv/");
        assert_eq!(hist[1], "https://open.spotify.com/");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn filters_internal_system_extensions() {
        assert!(is_internal_or_system_extension(
            "kobpadkdbgcmcfbdeendnncekihhkjii",
            "Microsoft Edge Unminification Extension",
            None
        ));
        assert!(is_internal_or_system_extension(
            "aaaa",
            "Edge relevant text changes",
            None
        ));
        assert!(!is_internal_or_system_extension(
            "ddkjiahejlhfcafbddmgiahcphecmpfh",
            "uBlock Origin Lite",
            None
        ));
    }
}
