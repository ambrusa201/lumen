//! Website favicon fetcher and disk cache (zero external dependencies).

use std::path::PathBuf;

use crate::json::app_dir;
use crate::net;

fn fnv64(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    format!("{h:016x}")
}

fn is_valid_public_host(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    if h.is_empty() || h.len() > 200 || !h.contains('.') {
        return false;
    }
    if h == "localhost"
        || h.ends_with(".local")
        || h.ends_with(".internal")
        || h.starts_with("127.")
        || h.starts_with("10.")
        || h.starts_with("192.168.")
        || h.starts_with("169.254.")
    {
        return false;
    }
    if !h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
        return false;
    }
    // Reject bare IPv4 literals
    if h.split('.').all(|seg| !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit())) {
        return false;
    }
    true
}

pub fn cache_path(host: &str) -> PathBuf {
    let clean = host.trim().to_ascii_lowercase();
    app_dir().join("favicons").join(format!("{}.img", fnv64(&clean)))
}

fn looks_like_image(b: &[u8]) -> bool {
    if b.len() < 16 {
        return false;
    }
    b.starts_with(b"\x89PNG")
        || b.starts_with(b"\x00\x00\x01\x00")
        || b.starts_with(b"\x00\x00\x02\x00")
        || b.starts_with(b"GIF8")
        || b.starts_with(b"\xFF\xD8\xFF")
        || b.starts_with(b"BM")
}

/// Fetches a site favicon (disk cache -> Google s2 -> `/favicon.ico` fallback).
pub fn fetch_favicon_bytes(host: &str) -> Option<Vec<u8>> {
    if !is_valid_public_host(host) {
        return None;
    }
    let clean = host.trim().to_ascii_lowercase();
    let path = cache_path(&clean);
    if let Ok(cached) = std::fs::read(&path) {
        if (16..=131_072).contains(&cached.len()) && looks_like_image(&cached) {
            return Some(cached);
        }
    }

    let s2_url = format!("https://www.google.com/s2/favicons?domain={clean}&sz=32");
    let mut picked: Option<Vec<u8>> = None;
    if let Ok((st, _final, bytes)) = net::fetch_binary(&s2_url, 128 * 1024) {
        if st == 200 && bytes.len() >= 64 && looks_like_image(&bytes) {
            picked = Some(bytes);
        }
    }
    if picked.is_none() {
        let direct_url = format!("https://{clean}/favicon.ico");
        if let Ok((st, _final, bytes)) = net::fetch_binary(&direct_url, 128 * 1024) {
            if st == 200 && bytes.len() >= 64 && looks_like_image(&bytes) {
                picked = Some(bytes);
            }
        }
    }

    if let Some(ref data) = picked {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, data);
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_hosts_rejected() {
        assert!(fetch_favicon_bytes("").is_none());
        assert!(fetch_favicon_bytes("localhost").is_none());
        assert!(fetch_favicon_bytes("127.0.0.1").is_none());
        assert!(fetch_favicon_bytes("192.168.1.10").is_none());
        let p1 = cache_path("youtube.com");
        let p2 = cache_path("YOUTUBE.COM");
        assert_eq!(p1, p2);
        assert!(p1.to_string_lossy().ends_with(".img"));
    }
}
