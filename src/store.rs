//! Persistent local storage: history, bookmarks, downloads, settings, profile hints, and extensions.
//! No database engine or SQLite — plain hex-encoded flat files with zero telemetry.

use crate::json::app_dir;
use std::path::PathBuf;

const MAX_HISTORY: usize = 1000;
const MAX_BOOKMARKS: usize = 500;
const MAX_DOWNLOADS: usize = 100;

fn hex(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.as_bytes() {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn unhex(s: &str) -> Option<String> {
    let b = s.as_bytes();
    if b.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(b.len() / 2);
    for pair in b.chunks(2) {
        let h = std::str::from_utf8(pair).ok()?;
        out.push(u8::from_str_radix(h, 16).ok()?);
    }
    String::from_utf8(out).ok()
}

fn history_path() -> PathBuf {
    app_dir().join("history.txt")
}
fn bookmarks_path() -> PathBuf {
    app_dir().join("bookmarks.txt")
}
fn downloads_path() -> PathBuf {
    app_dir().join("downloads.txt")
}
fn settings_path() -> PathBuf {
    app_dir().join("settings.txt")
}
fn wv2_ext_list_path() -> PathBuf {
    app_dir().join("wv2_extensions.txt")
}

pub fn add_history(url: &str) {
    if url == "about:blank" || url.starts_with("lumen://") {
        return;
    }
    let _ = std::fs::create_dir_all(app_dir());
    let mut lines: Vec<String> = std::fs::read_to_string(history_path())
        .unwrap_or_default()
        .lines()
        .map(|s| s.to_string())
        .collect();
    if lines.last().map(|s| s.as_str()) == Some(&hex(url)) {
        return;
    }
    lines.push(hex(url));
    if lines.len() > MAX_HISTORY {
        lines.drain(..lines.len() - MAX_HISTORY);
    }
    let _ = std::fs::write(history_path(), lines.join("\n"));
}

pub fn history() -> Vec<String> {
    std::fs::read_to_string(history_path())
        .unwrap_or_default()
        .lines()
        .filter_map(unhex)
        .collect()
}

pub fn clear_history() {
    let _ = std::fs::write(history_path(), "");
}

pub fn add_history_bulk(urls: &[String]) -> usize {
    let _ = std::fs::create_dir_all(app_dir());
    let mut lines: Vec<String> = std::fs::read_to_string(history_path())
        .unwrap_or_default()
        .lines()
        .map(|s| s.to_string())
        .collect();
    let mut seen: std::collections::HashSet<String> = lines.iter().cloned().collect();
    let mut added = 0usize;
    for u in urls {
        if !(u.starts_with("http://") || u.starts_with("https://")) {
            continue;
        }
        let h = hex(u);
        if seen.insert(h.clone()) {
            lines.push(h);
            added += 1;
        }
    }
    if lines.len() > MAX_HISTORY {
        lines.drain(..lines.len() - MAX_HISTORY);
    }
    let _ = std::fs::write(history_path(), lines.join("\n"));
    added
}

#[derive(Clone, Debug)]
pub struct Bookmark {
    pub label: String,
    pub url: String,
}

pub fn bookmarks() -> Vec<Bookmark> {
    let defaults = [
        ("DuckDuckGo", "https://lite.duckduckgo.com/lite/"),
        ("YouTube", "https://www.youtube.com/"),
        ("Spotify", "https://open.spotify.com/"),
        ("Twitch", "https://www.twitch.tv/"),
        ("Example", "https://example.com/"),
        ("Wikipedia", "https://en.wikipedia.org/wiki/Main_Page"),
    ];
    let raw = std::fs::read_to_string(bookmarks_path()).unwrap_or_default();
    let mut out: Vec<Bookmark> = Vec::new();
    for line in raw.lines() {
        let mut p = line.splitn(2, '\t');
        if let (Some(l), Some(u)) = (p.next(), p.next()) {
            if let (Some(label), Some(url)) = (unhex(l), unhex(u)) {
                out.push(Bookmark { label, url });
            }
        }
    }
    if out.is_empty() {
        out = defaults
            .iter()
            .map(|(l, u)| Bookmark {
                label: l.to_string(),
                url: u.to_string(),
            })
            .collect();
    }
    out
}

fn save_bookmarks(all: &[Bookmark]) {
    let body = all
        .iter()
        .map(|b| format!("{}\t{}", hex(&b.label), hex(&b.url)))
        .collect::<Vec<_>>()
        .join("\n");
    let _ = std::fs::create_dir_all(app_dir());
    let _ = std::fs::write(bookmarks_path(), body);
}

pub fn add_bookmark(label: &str, url: &str) {
    let mut all = bookmarks();
    if all.len() >= MAX_BOOKMARKS {
        return;
    }
    if !all.iter().any(|b| b.url == url) {
        all.push(Bookmark {
            label: label.chars().take(36).collect(),
            url: url.to_string(),
        });
    }
    save_bookmarks(&all);
}

pub fn remove_bookmark(url: &str) {
    let mut all = bookmarks();
    all.retain(|b| b.url != url);
    save_bookmarks(&all);
}

pub fn add_bookmarks_bulk(items: &[(String, String)]) -> usize {
    let mut all = bookmarks();
    let mut added = 0usize;
    for (label, url) in items {
        if all.len() >= MAX_BOOKMARKS {
            break;
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            continue;
        }
        if !all.iter().any(|b| b.url == *url) {
            let clean_lbl: String = if label.trim().is_empty() {
                url.chars().take(32).collect()
            } else {
                label.trim().chars().take(36).collect()
            };
            all.push(Bookmark {
                label: clean_lbl,
                url: url.clone(),
            });
            added += 1;
        }
    }
    if added > 0 {
        save_bookmarks(&all);
    }
    added
}

#[derive(Clone, Debug)]
pub struct DownloadItem {
    pub filename: String,
    pub path: String,
    pub url: String,
    pub size_kb: usize,
}

pub fn downloads() -> Vec<DownloadItem> {
    let raw = std::fs::read_to_string(downloads_path()).unwrap_or_default();
    let mut out = Vec::new();
    for line in raw.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() == 4 {
            if let (Some(f), Some(p), Some(u), Ok(kb)) = (
                unhex(parts[0]),
                unhex(parts[1]),
                unhex(parts[2]),
                parts[3].parse::<usize>(),
            ) {
                out.push(DownloadItem {
                    filename: f,
                    path: p,
                    url: u,
                    size_kb: kb,
                });
            }
        }
    }
    out
}

pub fn add_download(filename: &str, path: &str, url: &str, size_kb: usize) {
    let mut all = downloads();
    all.push(DownloadItem {
        filename: filename.to_string(),
        path: path.to_string(),
        url: url.to_string(),
        size_kb,
    });
    if all.len() > MAX_DOWNLOADS {
        all.drain(..all.len() - MAX_DOWNLOADS);
    }
    let body = all
        .iter()
        .map(|d| {
            format!(
                "{}\t{}\t{}\t{}",
                hex(&d.filename),
                hex(&d.path),
                hex(&d.url),
                d.size_kb
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let _ = std::fs::create_dir_all(app_dir());
    let _ = std::fs::write(downloads_path(), body);
}

pub(crate) fn filter_manifest_dirs_from_raw(raw: &str) -> Vec<String> {
    raw.lines()
        .filter_map(unhex)
        .filter(|p| std::path::Path::new(p).join("manifest.json").exists())
        .collect()
}

/// Persistent list of unpacked Chrome/Edge MV2/MV3 extension directories for the Pro engine.
pub fn wv2_extension_dirs() -> Vec<String> {
    let list_path = wv2_ext_list_path();
    if list_path.exists() {
        let raw = std::fs::read_to_string(&list_path).unwrap_or_default();
        return filter_manifest_dirs_from_raw(&raw);
    }
    // On first launch (when wv2_extensions.txt does not exist yet), discover the bundled folder.
    let mut out = Vec::new();
    let base = app_dir().join("wv2_extensions");
    if let Ok(rd) = std::fs::read_dir(&base) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() && p.join("manifest.json").exists() {
                let s = p.to_string_lossy().into_owned();
                if !out.contains(&s) {
                    out.push(s);
                }
            }
        }
    }
    out
}

pub fn add_wv2_extension_dir(dir: &str) {
    let mut all = wv2_extension_dirs();
    if !all.iter().any(|d| d.eq_ignore_ascii_case(dir)) {
        all.push(dir.to_string());
    }
    let body = all.iter().map(|s| hex(s)).collect::<Vec<_>>().join("\n");
    let _ = std::fs::create_dir_all(app_dir());
    let _ = std::fs::write(wv2_ext_list_path(), body);
}

pub fn remove_wv2_extension_dir(dir: &str) {
    let mut all = wv2_extension_dirs();
    all.retain(|d| !d.eq_ignore_ascii_case(dir));
    save_wv2_extension_dirs(&all);
}

fn save_wv2_extension_dirs(all: &[String]) {
    let body = all.iter().map(|s| hex(s)).collect::<Vec<_>>().join("\n");
    let _ = std::fs::create_dir_all(app_dir());
    let _ = std::fs::write(wv2_ext_list_path(), body);
}

pub(crate) fn clean_extension_dir_list(dirs: Vec<String>) -> (Vec<String>, usize) {
    let before = dirs.len();
    let mut kept = Vec::new();
    let mut seen_dirs = std::collections::HashSet::new();
    let mut seen_names = std::collections::HashSet::new();
    for d in dirs {
        let p = std::path::Path::new(&d);
        if !p.join("manifest.json").exists() {
            continue;
        }
        if crate::import::is_internal_or_system_extension_dir(p) {
            continue;
        }
        let d_low = d.trim().to_ascii_lowercase();
        if !seen_dirs.insert(d_low) {
            continue;
        }
        let norm_name = crate::extstore::read_manifest_name(p, &d)
            .trim()
            .to_ascii_lowercase();
        if !norm_name.is_empty() && !seen_names.insert(norm_name) {
            continue;
        }
        kept.push(d);
    }
    let removed = before.saturating_sub(kept.len());
    (kept, removed)
}

/// Removes missing, internal system, and duplicate-named extensions.
pub fn cleanup_wv2_extensions() -> usize {
    let orig = wv2_extension_dirs();
    let (kept, removed) = clean_extension_dir_list(orig);
    if removed > 0 {
        save_wv2_extension_dirs(&kept);
    }
    removed
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub dark_mode: bool,
    pub search_engine: usize, // 0=DuckDuckGo Lite, 1=Google, 2=Bing, 3=DuckDuckGo, 4=Brave, 5=Startpage, 6=Yahoo, 7=Wikipedia
    pub images_enabled: bool,
    pub engine_policy: usize, // 0=Smart Hybrid (MoE), 1=Always Full (Pro), 2=Always Lightweight (Lite)
    pub adblock_enabled: bool,
    pub sleep_tabs_enabled: bool,
    pub realtime_compress: bool,
    pub google_account: String, // Empty = signed out; e.g. account label or email
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            dark_mode: true,
            search_engine: 0,
            images_enabled: true,
            engine_policy: 0,
            adblock_enabled: true,
            sleep_tabs_enabled: true,
            realtime_compress: true,
            google_account: String::new(),
        }
    }
}

pub const SEARCH_ENGINES: [(&str, &str); 8] = [
    ("DuckDuckGo Lite (Lightweight)", "https://lite.duckduckgo.com/lite/?q="),
    ("Google", "https://www.google.com/search?q="),
    ("Bing", "https://www.bing.com/search?q="),
    ("DuckDuckGo", "https://duckduckgo.com/?q="),
    ("Brave Search", "https://search.brave.com/search?q="),
    ("Startpage", "https://www.startpage.com/sp/search?query="),
    ("Yahoo", "https://search.yahoo.com/search?p="),
    ("Wikipedia", "https://en.wikipedia.org/w/index.php?search="),
];

pub fn load_settings() -> Settings {
    let mut s = Settings::default();
    let raw = std::fs::read_to_string(settings_path()).unwrap_or_default();
    for line in raw.lines() {
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "dark_mode" => s.dark_mode = v.trim() != "0",
                "search_engine" => {
                    if let Ok(n) = v.trim().parse::<usize>() {
                        s.search_engine = n.min(SEARCH_ENGINES.len() - 1);
                    }
                }
                "images_enabled" => s.images_enabled = v.trim() != "0",
                "engine_policy" => {
                    if let Ok(n) = v.trim().parse::<usize>() {
                        s.engine_policy = n.min(2);
                    }
                }
                "adblock_enabled" => s.adblock_enabled = v.trim() != "0",
                "sleep_tabs_enabled" => s.sleep_tabs_enabled = v.trim() != "0",
                "realtime_compress" => s.realtime_compress = v.trim() != "0",
                "google_account" => {
                    if let Some(dec) = unhex(v.trim()) {
                        s.google_account = dec;
                    }
                }
                _ => {}
            }
        }
    }
    s
}

pub fn save_settings(s: &Settings) {
    let _ = std::fs::create_dir_all(app_dir());
    let body = format!(
        "dark_mode={}\nsearch_engine={}\nimages_enabled={}\nengine_policy={}\nadblock_enabled={}\nsleep_tabs_enabled={}\nrealtime_compress={}\ngoogle_account={}\n",
        if s.dark_mode { 1 } else { 0 },
        s.search_engine,
        if s.images_enabled { 1 } else { 0 },
        s.engine_policy,
        if s.adblock_enabled { 1 } else { 0 },
        if s.sleep_tabs_enabled { 1 } else { 0 },
        if s.realtime_compress { 1 } else { 0 },
        hex(&s.google_account),
    );
    let _ = std::fs::write(settings_path(), body);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_roundtrip() {
        assert_eq!(
            unhex(&hex("https://example.com/a?b=1")).as_deref(),
            Some("https://example.com/a?b=1")
        );
        assert_eq!(unhex("0g"), None);
    }

    #[test]
    fn ext_list_filtering_works() {
        let tmp = std::env::temp_dir().join(format!("lumen_store_test_{}", std::process::id()));
        let valid_dir = tmp.join("ext_ok");
        let missing_dir = tmp.join("ext_missing");
        let _ = std::fs::create_dir_all(&valid_dir);
        let _ = std::fs::write(valid_dir.join("manifest.json"), "{}");
        let raw = format!(
            "{}\n{}\n",
            hex(&valid_dir.to_string_lossy()),
            hex(&missing_dir.to_string_lossy())
        );
        let got = filter_manifest_dirs_from_raw(&raw);
        let _ = std::fs::remove_dir_all(&tmp);
        assert_eq!(got.len(), 1);
        assert!(got[0].ends_with("ext_ok"));
        assert!(filter_manifest_dirs_from_raw("").is_empty());
    }

    #[test]
    fn ext_cleanup_filters_duplicates_and_system() {
        let tmp = std::env::temp_dir().join(format!("lumen_cleanup_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let d1 = tmp.join("ext1");
        let d2 = tmp.join("ext2");
        let d_sys = tmp.join("sys");
        std::fs::create_dir_all(&d1).unwrap();
        std::fs::create_dir_all(&d2).unwrap();
        std::fs::create_dir_all(&d_sys).unwrap();
        std::fs::write(d1.join("manifest.json"), r#"{"name":"Cookie-Editor","version":"1.0"}"#).unwrap();
        std::fs::write(d2.join("manifest.json"), r#"{"name":"Cookie-Editor","version":"1.1"}"#).unwrap();
        std::fs::write(d_sys.join("manifest.json"), r#"{"name":"Microsoft Edge Helper","version":"1.0"}"#).unwrap();

        let (kept, removed) = clean_extension_dir_list(vec![
            d1.to_string_lossy().into_owned(),
            d2.to_string_lossy().into_owned(),
            d_sys.to_string_lossy().into_owned(),
            tmp.join("missing").to_string_lossy().into_owned(),
        ]);
        let _ = std::fs::remove_dir_all(&tmp);
        assert_eq!(removed, 3);
        assert_eq!(kept.len(), 1);
    }
}
