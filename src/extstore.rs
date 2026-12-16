//! One-click Chrome Web Store (CRX3/CRX2) & Firefox Add-ons (AMO API + XPI)
//! extension downloader with Zip-Slip-safe unpacking.
//! Zero external ZIP crates — pure-Rust ZIP parser + `miniz_oxide` DEFLATE.

use std::path::{Path, PathBuf};

use crate::json::{Json, app_dir, parse_json};
use crate::net;
use crate::store;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreKind {
    Chrome,
    Firefox,
}

#[derive(Clone, Debug)]
pub struct StoreEntry {
    pub name: &'static str,
    pub desc: &'static str,
    pub kind: StoreKind,
    pub id_or_slug: &'static str,
}

#[derive(Clone, Debug)]
pub struct AmoHit {
    pub name: String,
    pub slug: String,
    pub summary: String,
    pub users: u64,
}

pub const CATALOG: [StoreEntry; 10] = [
    StoreEntry {
        name: "uBlock Origin Lite",
        desc: "Ultra-fast MV3 ad and tracker blocker (low RAM)",
        kind: StoreKind::Chrome,
        id_or_slug: "ddkjiahejlhfcafbddmgiahcphecmpfh",
    },
    StoreEntry {
        name: "SponsorBlock (YouTube)",
        desc: "Automatically skips sponsored segments on YouTube",
        kind: StoreKind::Chrome,
        id_or_slug: "mnjggcdmjocbbbhaepdhchncahnbgone",
    },
    StoreEntry {
        name: "Dark Reader",
        desc: "Dark mode theme for every website",
        kind: StoreKind::Chrome,
        id_or_slug: "eimadpbcbfnmbkopoojfekhnkhdbieeh",
    },
    StoreEntry {
        name: "Return YouTube Dislike",
        desc: "Restores the YouTube dislike counter",
        kind: StoreKind::Chrome,
        id_or_slug: "gebbhagfogifgggkldgodflihgfeippi",
    },
    StoreEntry {
        name: "Bitwarden Password Manager",
        desc: "Open-source secure password vault",
        kind: StoreKind::Chrome,
        id_or_slug: "nngceckbapebfimnlniiiahkandclblb",
    },
    StoreEntry {
        name: "Enhancer for YouTube",
        desc: "YouTube quality, speed, and volume controls",
        kind: StoreKind::Chrome,
        id_or_slug: "ponfpcnoihfmfllpaingbgckeeldkhle",
    },
    StoreEntry {
        name: "Dark Reader (Firefox XPI)",
        desc: "Firefox WebExtension build — 1-click XPI install",
        kind: StoreKind::Firefox,
        id_or_slug: "darkreader",
    },
    StoreEntry {
        name: "SponsorBlock (Firefox XPI)",
        desc: "Firefox AMO edition — YouTube sponsor skipper",
        kind: StoreKind::Firefox,
        id_or_slug: "sponsorblock",
    },
    StoreEntry {
        name: "Return YouTube Dislike (Firefox)",
        desc: "Firefox AMO edition",
        kind: StoreKind::Firefox,
        id_or_slug: "return-youtube-dislikes",
    },
    StoreEntry {
        name: "Bitwarden (Firefox XPI)",
        desc: "Firefox AMO password manager add-on",
        kind: StoreKind::Firefox,
        id_or_slug: "bitwarden-password-manager",
    },
];

fn is_chrome_ext_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

fn sanitize_slug(s: &str) -> Option<String> {
    let clean: String = s
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if clean.is_empty() || clean.len() > 96 {
        None
    } else {
        Some(clean)
    }
}

/// Recognizes Chrome Web Store / Firefox Add-ons URLs or raw extension IDs.
pub fn detect_store_target(input: &str) -> Option<(StoreKind, String)> {
    let t = input.trim();
    if t.is_empty() {
        return None;
    }
    if is_chrome_ext_id(t) {
        return Some((StoreKind::Chrome, t.to_string()));
    }
    if let Some(slug) = t.strip_prefix("amo:").and_then(sanitize_slug) {
        return Some((StoreKind::Firefox, slug));
    }
    if let Some(id) = t.strip_prefix("cws:") {
        if is_chrome_ext_id(id.trim()) {
            return Some((StoreKind::Chrome, id.trim().to_string()));
        }
    }
    let lower = t.to_ascii_lowercase();
    if lower.contains("chromewebstore.google.com/detail/")
        || lower.contains("chrome.google.com/webstore/detail/")
    {
        let base = t.split(['?', '#']).next().unwrap_or(t);
        for seg in base.split('/').rev() {
            if is_chrome_ext_id(seg) {
                return Some((StoreKind::Chrome, seg.to_string()));
            }
        }
    }
    if lower.contains("addons.mozilla.org/") {
        if let Some(idx) = lower.find("/addon/") {
            let rest = &t[idx + "/addon/".len()..];
            let seg = rest.split(['/', '?', '#']).next().unwrap_or("");
            if let Some(slug) = sanitize_slug(seg) {
                return Some((StoreKind::Firefox, slug));
            }
        }
    }
    None
}

fn u16_le(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off + 2)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

fn u32_le(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn is_safe_rel_zip_path(name: &str) -> bool {
    if name.is_empty()
        || name.starts_with('/')
        || name.starts_with('\\')
        || name.contains(':')
        || name.contains('\0')
        || name.len() > 240
    {
        return false;
    }
    let norm = name.replace('\\', "/");
    for part in norm.split('/') {
        if part == ".." || part == "." {
            return false;
        }
    }
    true
}

/// Unpacks a Chrome CRX2/CRX3 or Firefox XPI/ZIP archive into `dest_dir`.
/// Enforces strict Zip-Slip and size/entry-count DoS limits (`manifest.json` required).
pub fn extract_crx_or_zip(data: &[u8], dest_dir: &Path) -> Result<usize, String> {
    let zip_start = if data.starts_with(b"Cr24") {
        let ver = u32_le(data, 4).ok_or_else(|| "truncated CRX header".to_string())?;
        if ver == 3 {
            let hdr_len = u32_le(data, 8).ok_or_else(|| "truncated CRX3 header".to_string())? as usize;
            12usize.checked_add(hdr_len).ok_or_else(|| "overflowing CRX3".to_string())?
        } else if ver == 2 {
            let pub_len = u32_le(data, 8).ok_or_else(|| "truncated CRX2".to_string())? as usize;
            let sig_len = u32_le(data, 12).ok_or_else(|| "truncated CRX2".to_string())? as usize;
            16usize
                .checked_add(pub_len)
                .and_then(|v| v.checked_add(sig_len))
                .ok_or_else(|| "overflowing CRX2".to_string())?
        } else {
            return Err(format!("unknown CRX version: {ver}"));
        }
    } else if let Some(pos) = data.windows(4).take(4096).position(|w| w == b"PK\x03\x04") {
        pos
    } else {
        return Err("invalid CRX/ZIP signature".into());
    };

    let zip = data.get(zip_start..).ok_or_else(|| "truncated ZIP data".to_string())?;
    if zip.len() < 22 {
        return Err("ZIP file too short".into());
    }

    // Search backwards for End of Central Directory (PK\x05\x06)
    let min_off = zip.len().saturating_sub(65_560);
    let eocd = (min_off..=zip.len() - 22)
        .rev()
        .find(|&i| &zip[i..i + 4] == b"PK\x05\x06")
        .ok_or_else(|| "missing ZIP central directory".to_string())?;

    let cd_count = u16_le(zip, eocd + 10).ok_or_else(|| "EOCD error".to_string())? as usize;
    let cd_offset = u32_le(zip, eocd + 16).ok_or_else(|| "EOCD offset".to_string())? as usize;
    if cd_count > 2500 || cd_offset >= zip.len() {
        return Err("too many files or invalid ZIP offset".into());
    }

    let _ = std::fs::remove_dir_all(dest_dir);
    std::fs::create_dir_all(dest_dir).map_err(|e| format!("target dir error: {e}"))?;

    let mut pos = cd_offset;
    let mut files_written = 0usize;
    let mut total_uncomp = 0usize;
    const MAX_TOTAL: usize = 48 * 1024 * 1024;

    for _ in 0..cd_count {
        if zip.get(pos..pos + 4) != Some(b"PK\x01\x02") {
            return Err("invalid Central Directory record".into());
        }
        let method = u16_le(zip, pos + 10).ok_or_else(|| "CD error".to_string())?;
        let comp_size = u32_le(zip, pos + 20).ok_or_else(|| "CD error".to_string())? as usize;
        let uncomp_size = u32_le(zip, pos + 24).ok_or_else(|| "CD error".to_string())? as usize;
        let name_len = u16_le(zip, pos + 28).ok_or_else(|| "CD error".to_string())? as usize;
        let extra_len = u16_le(zip, pos + 30).ok_or_else(|| "CD error".to_string())? as usize;
        let comment_len = u16_le(zip, pos + 32).ok_or_else(|| "CD error".to_string())? as usize;
        let lh_off = u32_le(zip, pos + 42).ok_or_else(|| "CD error".to_string())? as usize;

        let name_bytes = zip
            .get(pos + 46..pos + 46 + name_len)
            .ok_or_else(|| "truncated filename".to_string())?;
        let name = String::from_utf8_lossy(name_bytes).into_owned();
        pos = pos + 46 + name_len + extra_len + comment_len;

        if name.ends_with('/') || name.ends_with('\\') {
            continue;
        }
        if !is_safe_rel_zip_path(&name) {
            let _ = std::fs::remove_dir_all(dest_dir);
            return Err(format!("unsafe path rejected (Zip-Slip): {name}"));
        }
        if uncomp_size > 20 * 1024 * 1024 || total_uncomp + uncomp_size > MAX_TOTAL {
            let _ = std::fs::remove_dir_all(dest_dir);
            return Err("unpacked extension too large (> 48 MB)".into());
        }

        if zip.get(lh_off..lh_off + 4) != Some(b"PK\x03\x04") {
            return Err(format!("invalid local header: {name}"));
        }
        let lf_name = u16_le(zip, lh_off + 26).ok_or_else(|| "LH error".to_string())? as usize;
        let lf_extra = u16_le(zip, lh_off + 28).ok_or_else(|| "LH error".to_string())? as usize;
        let data_start = lh_off + 30 + lf_name + lf_extra;
        let comp_slice = zip
            .get(data_start..data_start + comp_size)
            .ok_or_else(|| format!("truncated entry body: {name}"))?;

        let plain: Vec<u8> = match method {
            0 => comp_slice.to_vec(),
            8 => miniz_oxide::inflate::decompress_to_vec(comp_slice)
                .map_err(|e| format!("DEFLATE error ({name}): {e:?}"))?,
            other => {
                let _ = std::fs::remove_dir_all(dest_dir);
                return Err(format!("unsupported ZIP compression ({other}): {name}"));
            }
        };

        total_uncomp += plain.len();
        if total_uncomp > MAX_TOTAL {
            let _ = std::fs::remove_dir_all(dest_dir);
            return Err("unpacked archive exceeds size limit".into());
        }

        let mut target = dest_dir.to_path_buf();
        for seg in name.replace('\\', "/").split('/') {
            if !seg.is_empty() {
                target.push(seg);
            }
        }
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&target, &plain).map_err(|e| format!("write error ({name}): {e}"))?;
        files_written += 1;
    }

    if !dest_dir.join("manifest.json").is_file() {
        let _ = std::fs::remove_dir_all(dest_dir);
        return Err("missing manifest.json inside unpacked extension".into());
    }
    Ok(files_written)
}

pub fn read_manifest_name(ext_dir: &Path, fallback: &str) -> String {
    let Ok(raw) = std::fs::read_to_string(ext_dir.join("manifest.json")) else {
        return fallback.to_string();
    };
    let Ok(j) = parse_json(&raw) else {
        return fallback.to_string();
    };
    let raw_name = j.get("name").and_then(Json::as_str).unwrap_or(fallback);
    if let Some(inner) = raw_name.strip_prefix("__MSG_").and_then(|s| s.strip_suffix("__")) {
        for lang in ["en", "en_US", "en_GB"] {
            let p = ext_dir.join("_locales").join(lang).join("messages.json");
            if let Ok(mraw) = std::fs::read_to_string(&p) {
                if let Ok(mj) = parse_json(&mraw) {
                    if let Some(msg) = mj
                        .get(inner)
                        .and_then(|v| v.get("message"))
                        .and_then(Json::as_str)
                    {
                        return msg.to_string();
                    }
                }
            }
        }
    }
    raw_name.to_string()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtUiInfo {
    pub popup: Option<String>,
    pub options: Option<String>,
}

fn clean_rel_ui_path(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim().trim_start_matches("./").trim_start_matches('/');
    if s.is_empty() || s.contains("..") || s.contains('\\') {
        None
    } else {
        Some(s.to_string())
    }
}

/// Reads `default_popup` and `options_ui.page` / `options_page` relative paths from `manifest.json`.
pub fn read_manifest_ui(ext_dir: &Path) -> ExtUiInfo {
    let Ok(raw) = std::fs::read_to_string(ext_dir.join("manifest.json")) else {
        return ExtUiInfo::default();
    };
    let Ok(j) = parse_json(&raw) else {
        return ExtUiInfo::default();
    };
    let popup = clean_rel_ui_path(
        j.get("action")
            .and_then(|v| v.get("default_popup"))
            .and_then(Json::as_str)
            .or_else(|| {
                j.get("browser_action")
                    .and_then(|v| v.get("default_popup"))
                    .and_then(Json::as_str)
            })
            .or_else(|| {
                j.get("page_action")
                    .and_then(|v| v.get("default_popup"))
                    .and_then(Json::as_str)
            }),
    );
    let options = clean_rel_ui_path(
        j.get("options_ui")
            .and_then(|v| v.get("page"))
            .and_then(Json::as_str)
            .or_else(|| j.get("options_page").and_then(Json::as_str)),
    );
    ExtUiInfo { popup, options }
}

/// One-click install from Chrome Web Store (downloads CRX3/CRX2, unpacks, and registers).
pub fn install_from_chrome(id_or_url: &str) -> Result<(String, PathBuf), String> {
    let (kind, id) = detect_store_target(id_or_url)
        .ok_or_else(|| "invalid Chrome Web Store ID or URL".to_string())?;
    if kind != StoreKind::Chrome {
        return install_from_firefox(id_or_url);
    }

    let urls = [
        format!(
            "https://clients2.google.com/service/update2/crx?response=redirect&os=win&arch=x64&os_arch=x64&nacl_arch=x86-64&prod=chromecrx&prodchannel=unknown&prodversion=135.0.7049.0&acceptformat=crx2,crx3&x=id%3D{id}%26uc"
        ),
        format!(
            "https://clients2.google.com/service/update2/crx?response=redirect&prodversion=135.0.7049.0&acceptformat=crx2,crx3&x=id%3D{id}%26uc"
        ),
        format!(
            "https://edge.microsoft.com/extensionwebstorebase/v1/crx?response=redirect&x=id%3D{id}%26installsource%3Dondemand%26uc"
        ),
    ];

    let mut crx_bytes: Option<Vec<u8>> = None;
    let mut last_err = String::from("Chrome Web Store download failed");
    for dl_url in &urls {
        match net::fetch_binary(dl_url, 25 * 1024 * 1024) {
            Ok((200, _final, bytes)) if bytes.len() >= 128 => {
                crx_bytes = Some(bytes);
                break;
            }
            Ok((st, _, b)) => {
                last_err = format!("Chrome Web Store HTTP {st} ({} bytes)", b.len());
            }
            Err(e) => {
                last_err = e;
            }
        }
    }
    let bytes = crx_bytes.ok_or(last_err)?;

    let dest = app_dir().join("wv2_extensions").join(format!("cws_{id}"));
    let _cnt = extract_crx_or_zip(&bytes, &dest)?;
    let name = read_manifest_name(&dest, &id);
    store::add_wv2_extension_dir(&dest.to_string_lossy());
    Ok((name, dest))
}

fn fnv64_hex(s: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in s.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:08x}")
}

/// Installs a store listing URL or direct `.crx`/`.xpi` download URL (including DownloadStarting interception).
pub fn install_from_direct_url(url: &str) -> Result<(String, PathBuf), String> {
    let u = url.trim();
    if let Some((kind, id)) = detect_store_target(u) {
        return match kind {
            StoreKind::Chrome => install_from_chrome(&id),
            StoreKind::Firefox => install_from_firefox(&id),
        };
    }
    if !(u.starts_with("https://") || u.starts_with("http://")) {
        return Err("invalid extension download URL".into());
    }
    let (st, _final_u, bytes) = net::fetch_binary(u, 25 * 1024 * 1024)?;
    if st != 200 || bytes.len() < 64 {
        return Err(format!("Extension download failed (HTTP {st})"));
    }
    let stem: String = u
        .split('?')
        .next()
        .unwrap_or(u)
        .rsplit('/')
        .next()
        .unwrap_or("addon")
        .trim_end_matches(".xpi")
        .trim_end_matches(".crx")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(24)
        .collect();
    let folder = if stem.is_empty() {
        format!("dl_{}", fnv64_hex(u))
    } else {
        format!("dl_{stem}_{}", fnv64_hex(u))
    };
    let dest = app_dir().join("wv2_extensions").join(folder);
    let _cnt = extract_crx_or_zip(&bytes, &dest)?;
    let name = read_manifest_name(&dest, &stem);
    store::add_wv2_extension_dir(&dest.to_string_lossy());
    Ok((name, dest))
}

fn pick_localized_str(val: Option<&Json>) -> Option<String> {
    let v = val?;
    if let Some(s) = v.as_str() {
        return Some(s.to_string());
    }
    if let Some(obj) = v.as_obj() {
        for key in ["en-US", "en-GB", "en"] {
            if let Some((_, jv)) = obj.iter().find(|(k, _)| k == key) {
                if let Some(s) = jv.as_str() {
                    return Some(s.to_string());
                }
            }
        }
        if let Some((_, jv)) = obj.first() {
            if let Some(s) = jv.as_str() {
                return Some(s.to_string());
            }
        }
    }
    None
}

/// Live search via the Firefox Add-ons (AMO v5 API).
pub fn search_firefox_addons(query: &str) -> Result<Vec<AmoHit>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Err("empty search query".into());
    }
    let url = format!(
        "https://addons.mozilla.org/api/v5/addons/search/?q={}&type=extension&page_size=10&sort=users",
        net::url_encode(q)
    );
    let (status, body) = net::fetch_text(&url, 1024 * 1024)?;
    if status != 200 {
        return Err(format!("Firefox AMO API error (HTTP {status})"));
    }
    let root = parse_json(&body)?;
    let results = root
        .get("results")
        .and_then(Json::as_arr)
        .ok_or_else(|| "missing AMO results array".to_string())?;

    let mut out = Vec::new();
    for item in results {
        let slug = item.get("slug").and_then(Json::as_str).unwrap_or("").to_string();
        if slug.is_empty() {
            continue;
        }
        let name = pick_localized_str(item.get("name")).unwrap_or_else(|| slug.clone());
        let summary = pick_localized_str(item.get("summary")).unwrap_or_default();
        let users = match item.get("average_daily_users") {
            Some(Json::Num(n)) => *n as u64,
            _ => 0,
        };
        let xpi_url = item
            .get("current_version")
            .and_then(|v| v.get("file"))
            .and_then(|f| f.get("url"))
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_string();
        if !xpi_url.is_empty() {
            out.push(AmoHit {
                name,
                slug,
                summary,
                users,
            });
        }
    }
    Ok(out)
}

/// One-click install from a Firefox Add-ons (AMO) slug or URL (downloads & unpacks XPI).
pub fn install_from_firefox(slug_or_url: &str) -> Result<(String, PathBuf), String> {
    let slug = match detect_store_target(slug_or_url) {
        Some((StoreKind::Firefox, s)) => s,
        _ => sanitize_slug(slug_or_url)
            .ok_or_else(|| "invalid Firefox Add-ons slug or URL".to_string())?,
    };
    let meta_url = format!("https://addons.mozilla.org/api/v5/addons/addon/{slug}/");
    let (st, body) = net::fetch_text(&meta_url, 512 * 1024)?;
    if st != 200 {
        return Err(format!("Firefox Add-on not found (HTTP {st})"));
    }
    let root = parse_json(&body)?;
    let xpi_url = root
        .get("current_version")
        .and_then(|v| v.get("file"))
        .and_then(|f| f.get("url"))
        .and_then(Json::as_str)
        .ok_or_else(|| "no downloadable XPI file for this add-on".to_string())?
        .to_string();
    let api_name = pick_localized_str(root.get("name")).unwrap_or_else(|| slug.clone());

    let (dl_st, _final, bytes) = net::fetch_binary(&xpi_url, 25 * 1024 * 1024)?;
    if dl_st != 200 || bytes.len() < 64 {
        return Err(format!("XPI download error (HTTP {dl_st})"));
    }
    let dest = app_dir().join("wv2_extensions").join(format!("amo_{slug}"));
    let _cnt = extract_crx_or_zip(&bytes, &dest)?;
    let name = read_manifest_name(&dest, &api_name);
    store::add_wv2_extension_dir(&dest.to_string_lossy());
    Ok((name, dest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use miniz_oxide::deflate::compress_to_vec;

    fn build_synthetic_zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for (name, plain, use_deflate) in entries {
            let lh_off = out.len() as u32;
            let (method, comp) = if *use_deflate {
                (8u16, compress_to_vec(plain, 3))
            } else {
                (0u16, plain.to_vec())
            };
            let nb = name.as_bytes();
            // Local file header
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes()); // version
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes()); // time/date
            out.extend_from_slice(&0u32.to_le_bytes()); // crc
            out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            out.extend_from_slice(&(plain.len() as u32).to_le_bytes());
            out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(nb);
            out.extend_from_slice(&comp);

            // Central directory entry
            cd.extend_from_slice(b"PK\x01\x02");
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&method.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(plain.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&lh_off.to_le_bytes());
            cd.extend_from_slice(nb);
        }
        let cd_off = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);
        // EOCD
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn store_url_detection() {
        assert_eq!(
            detect_store_target("https://chromewebstore.google.com/detail/ublock-origin-lite/ddkjiahejlhfcafbddmgiahcphecmpfh"),
            Some((StoreKind::Chrome, "ddkjiahejlhfcafbddmgiahcphecmpfh".into()))
        );
        assert_eq!(
            detect_store_target("mnjggcdmjocbbbhaepdhchncahnbgone"),
            Some((StoreKind::Chrome, "mnjggcdmjocbbbhaepdhchncahnbgone".into()))
        );
        assert_eq!(
            detect_store_target("https://addons.mozilla.org/en-US/firefox/addon/darkreader/?src=search"),
            Some((StoreKind::Firefox, "darkreader".into()))
        );
        assert_eq!(detect_store_target("adblock"), None);
    }

    #[test]
    fn crx3_zip_unpack_and_zipslip() {
        let zip = build_synthetic_zip(&[
            ("manifest.json", br#"{"manifest_version":3,"name":"TestCRX","version":"1.0"}"#, true),
            ("sub/content.js", b"console.log('ok');", false),
        ]);
        let mut crx3 = Vec::new();
        crx3.extend_from_slice(b"Cr24");
        crx3.extend_from_slice(&3u32.to_le_bytes());
        let fake_hdr = b"\x00\x01\x02\x03\x04\x05";
        crx3.extend_from_slice(&(fake_hdr.len() as u32).to_le_bytes());
        crx3.extend_from_slice(fake_hdr);
        crx3.extend_from_slice(&zip);

        let dir = std::env::temp_dir().join(format!("lumen_crx3_test_{}", std::process::id()));
        let cnt = extract_crx_or_zip(&crx3, &dir).unwrap();
        assert_eq!(cnt, 2);
        assert!(dir.join("manifest.json").is_file());
        assert!(dir.join("sub").join("content.js").is_file());
        let _ = std::fs::remove_dir_all(&dir);

        // Zip-Slip check: parent traversal must be rejected
        let evil = build_synthetic_zip(&[("../evil.txt", b"hack", false)]);
        let dir2 = std::env::temp_dir().join(format!("lumen_zipslip_test_{}", std::process::id()));
        let err = extract_crx_or_zip(&evil, &dir2).unwrap_err();
        assert!(err.contains("Zip-Slip"));
        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[test]
    fn manifest_ui_parsing() {
        let base = std::env::temp_dir().join(format!("lumen_ui_test_{}", std::process::id()));
        let mv3 = base.join("mv3");
        let mv2 = base.join("mv2");
        let _ = std::fs::create_dir_all(&mv3);
        let _ = std::fs::create_dir_all(&mv2);
        let _ = std::fs::write(
            mv3.join("manifest.json"),
            r#"{"manifest_version":3,"name":"uBOL","action":{"default_popup":"./popup.html"},"options_ui":{"page":"/dashboard.html"}}"#,
        );
        let _ = std::fs::write(
            mv2.join("manifest.json"),
            r#"{"manifest_version":2,"name":"OldExt","browser_action":{"default_popup":"panel.html"},"options_page":"opts.html"}"#,
        );
        assert_eq!(
            read_manifest_ui(&mv3),
            ExtUiInfo {
                popup: Some("popup.html".into()),
                options: Some("dashboard.html".into()),
            }
        );
        assert_eq!(
            read_manifest_ui(&mv2),
            ExtUiInfo {
                popup: Some("panel.html".into()),
                options: Some("opts.html".into()),
            }
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
