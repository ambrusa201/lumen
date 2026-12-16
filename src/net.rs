//! Networking via Windows WinHTTP:
//! - Shared persistent session (DNS/TLS/HTTP2 connection pooling)
//! - Automatic gzip/deflate decompression
//! - Browser-grade headers, redirect tracking, GET + POST
//! - In-memory per-domain cookie jar
//! - Charset decoding (UTF-8 + Windows-1250 / ISO-8859-2 fallback)
//! - Page cache + background hover prefetch + safe downloads

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
    WINHTTP_DECOMPRESSION_FLAG_DEFLATE, WINHTTP_DECOMPRESSION_FLAG_GZIP, WINHTTP_FLAG_SECURE,
    WINHTTP_OPTION_DECOMPRESSION,
    WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS, WINHTTP_OPTION_URL, WINHTTP_PROTOCOL_FLAG_HTTP2,
    WINHTTP_QUERY_CONTENT_DISPOSITION, WINHTTP_QUERY_CONTENT_TYPE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_SET_COOKIE, WINHTTP_QUERY_STATUS_CODE, WinHttpAddRequestHeaders,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpQueryOption, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts,
};

const MAX_HTML_BYTES: usize = 2 * 1024 * 1024;
const MAX_IMG_BYTES: usize = 1536 * 1024;
const MAX_DOWNLOAD_BYTES: usize = 25 * 1024 * 1024;

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/135.0.0.0 Safari/537.36";

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[derive(Clone, Debug)]
struct Parts {
    secure: bool,
    host: String,
    port: u16,
    path: String,
}

fn parse(url: &str) -> Option<Parts> {
    let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return None;
    };
    let end = rest
        .find(|c| c == '/' || c == '?' || c == '#')
        .unwrap_or(rest.len());
    let authority = &rest[..end];
    let raw_path = if end < rest.len() { &rest[end..] } else { "/" };
    // A #fragment nem megy ki a szerverre
    let path = match raw_path.find('#') {
        Some(h) => {
            let p = &raw_path[..h];
            if p.is_empty() { "/" } else { p }
        }
        None => raw_path,
    }
    .to_string();

    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        (h.to_string(), p.parse().ok()?)
    } else {
        (authority.to_string(), if secure { 443 } else { 80 })
    };
    if host.is_empty() {
        return None;
    }
    Some(Parts {
        secure,
        host,
        port,
        path,
    })
}

/// Resolves a relative link against a base URL.
pub fn resolve(base: &str, href: &str) -> String {
    let href = href.trim();
    if href.starts_with("http://") || href.starts_with("https://") {
        return href.to_string();
    }
    let Some(b) = parse(base) else {
        return href.to_string();
    };
    let scheme = if b.secure { "https" } else { "http" };
    let default_port = if b.secure { 443 } else { 80 };
    let host_port = if b.port == default_port {
        b.host.clone()
    } else {
        format!("{}:{}", b.host, b.port)
    };
    if let Some(rest) = href.strip_prefix("//") {
        return format!("{scheme}://{rest}");
    }
    if href.starts_with('/') {
        return format!("{scheme}://{host_port}{href}");
    }
    if href.starts_with('?') {
        let base_no_q = b.path.split('?').next().unwrap_or("/");
        return format!("{scheme}://{host_port}{base_no_q}{href}");
    }
    let base_no_q = b.path.split('?').next().unwrap_or("/");
    let dir = match base_no_q.rfind('/') {
        Some(i) => &base_no_q[..=i],
        None => "/",
    };
    format!("{scheme}://{host_port}{dir}{href}")
}

/// Percent-encodes form and query parameters.
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Shared process-lifetime WinHTTP session (DNS/TLS/keep-alive pool).
static SESSION: OnceLock<usize> = OnceLock::new();

fn session() -> Result<*mut c_void, String> {
    let raw = *SESSION.get_or_init(|| unsafe {
        let agent = wide(USER_AGENT);
        let h = WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        );
        if !h.is_null() {
            // Automatic gzip + deflate decompression
            let decomp: u32 = WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE;
            let _ = WinHttpSetOption(
                h,
                WINHTTP_OPTION_DECOMPRESSION,
                &decomp as *const _ as *const c_void,
                4,
            );
            // Enable HTTP/2 when supported by the server
            let proto: u32 = WINHTTP_PROTOCOL_FLAG_HTTP2;
            let _ = WinHttpSetOption(
                h,
                WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL,
                &proto as *const _ as *const c_void,
                4,
            );
            // Timeoutok (ms): DNS 5s, connect 8s, send 10s, recv 15s
            let _ = WinHttpSetTimeouts(h, 5000, 8000, 10000, 15000);
        }
        h as usize
    });
    if raw == 0 {
        Err("WinHttpOpen sikertelen".into())
    } else {
        Ok(raw as *mut c_void)
    }
}

/// Simple in-memory cookie jar (host -> (name, value)).
static COOKIES: OnceLock<Mutex<HashMap<String, Vec<(String, String)>>>> = OnceLock::new();

fn cookie_jar() -> &'static Mutex<HashMap<String, Vec<(String, String)>>> {
    COOKIES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cookie_domain_key(host: &str) -> String {
    let h = host.to_ascii_lowercase();
    let parts: Vec<&str> = h.split('.').collect();
    if parts.len() >= 2 {
        format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1])
    } else {
        h
    }
}

fn store_set_cookie(host: &str, header_val: &str) {
    let first = header_val.split(';').next().unwrap_or("").trim();
    let Some((k, v)) = first.split_once('=') else {
        return;
    };
    let k = k.trim().to_string();
    let v = v.trim().to_string();
    if k.is_empty() || k.len() > 128 || v.len() > 2048 {
        return;
    }
    let key = cookie_domain_key(host);
    if let Ok(mut jar) = cookie_jar().lock() {
        if jar.len() > 128 && !jar.contains_key(&key) {
            // Bound in-memory cookie jar size
            if let Some(first_k) = jar.keys().next().cloned() {
                jar.remove(&first_k);
            }
        }
        let list = jar.entry(key).or_default();
        if let Some(existing) = list.iter_mut().find(|(ek, _)| ek == &k) {
            existing.1 = v;
        } else if list.len() < 32 {
            list.push((k, v));
        }
    }
}

fn cookie_header_for(host: &str) -> Option<String> {
    let key = cookie_domain_key(host);
    let jar = cookie_jar().lock().ok()?;
    let list = jar.get(&key)?;
    if list.is_empty() {
        return None;
    }
    let joined = list
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ");
    Some(joined)
}

pub fn clear_cookies() {
    if let Ok(mut jar) = cookie_jar().lock() {
        jar.clear();
    }
}

unsafe fn close(h: *mut c_void) {
    if !h.is_null() {
        unsafe { WinHttpCloseHandle(h) };
    }
}

unsafe fn query_header_string(req: *mut c_void, level: u32, index: &mut u32) -> Option<String> {
    let mut len: u32 = 0;
    unsafe {
        WinHttpQueryHeaders(req, level, std::ptr::null(), std::ptr::null_mut(), &mut len, index);
    }
    if len == 0 || len > 16384 {
        return None;
    }
    let mut buf = vec![0u16; (len as usize / 2) + 2];
    let ok = unsafe {
        WinHttpQueryHeaders(
            req,
            level,
            std::ptr::null(),
            buf.as_mut_ptr() as *mut c_void,
            &mut len,
            index,
        )
    };
    if ok == 0 {
        return None;
    }
    let n = (len as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..n]);
    Some(s.trim_end_matches('\0').to_string())
}

unsafe fn query_final_url(req: *mut c_void, fallback: &str) -> String {
    let mut len: u32 = 0;
    unsafe {
        WinHttpQueryOption(req, WINHTTP_OPTION_URL, std::ptr::null_mut(), &mut len);
    }
    if len == 0 || len > 8192 {
        return fallback.to_string();
    }
    let mut buf = vec![0u16; (len as usize / 2) + 2];
    let ok = unsafe {
        WinHttpQueryOption(
            req,
            WINHTTP_OPTION_URL,
            buf.as_mut_ptr() as *mut c_void,
            &mut len,
        )
    };
    if ok == 0 {
        return fallback.to_string();
    }
    let n = (len as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..n])
        .trim_end_matches('\0')
        .to_string();
    if s.is_empty() {
        fallback.to_string()
    } else {
        s
    }
}

/// Decodes Windows-1250 / ISO-8859-2 bytes for legacy Central European pages when not valid UTF-8.
fn decode_body(raw: &[u8], content_type: &str) -> String {
    let ct_lower = content_type.to_ascii_lowercase();
    let wants_latin2 = ct_lower.contains("1250") || ct_lower.contains("8859-2");
    if !wants_latin2 {
        if let Ok(s) = std::str::from_utf8(raw) {
            return s.to_string();
        }
    }
    // Windows-1250 upper codepage table (0x80..=0xFF)
    let mut out = String::with_capacity(raw.len());
    for &b in raw {
        if b < 0x80 {
            out.push(b as char);
        } else {
            let ch = match b {
                0x80 => '€',
                0x82 => '‚',
                0x84 => '„',
                0x85 => '…',
                0x8A => 'Š',
                0x8B => '‹',
                0x8D => 'Ť',
                0x8E => 'Ž',
                0x91 => '‘',
                0x92 => '’',
                0x93 => '“',
                0x94 => '”',
                0x95 => '•',
                0x96 => '–',
                0x97 => '—',
                0x9A => 'š',
                0x9B => '›',
                0x9E => 'ž',
                0xA0 => ' ',
                0xA9 => '©',
                0xAB => '«',
                0xAE => '®',
                0xB0 => '°',
                0xBB => '»',
                0xC1 => 'Á',
                0xC9 => 'É',
                0xCD => 'Í',
                0xD3 => 'Ó',
                0xD5 => 'Ő',
                0xD6 => 'Ö',
                0xDA => 'Ú',
                0xDB => 'Ű',
                0xDC => 'Ü',
                0xE1 => 'á',
                0xE9 => 'é',
                0xED => 'í',
                0xF3 => 'ó',
                0xF5 => 'ő',
                0xF6 => 'ö',
                0xFA => 'ú',
                0xFB => 'ű',
                0xFC => 'ü',
                other => other as char,
            };
            out.push(ch);
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct PageResponse {
    pub status: u32,
    pub final_url: String,
    pub body: String,
    pub raw_bytes: Vec<u8>,
    pub is_download: bool,
    pub elapsed_ms: u64,
    pub from_cache: bool,
}

fn is_download_content(content_type: &str, disposition: &str) -> bool {
    let disp = disposition.to_ascii_lowercase();
    if disp.contains("attachment") {
        return true;
    }
    let ct = content_type.to_ascii_lowercase();
    if ct.is_empty()
        || ct.contains("text/")
        || ct.contains("html")
        || ct.contains("xml")
        || ct.contains("json")
        || ct.contains("javascript")
    {
        return false;
    }
    if ct.starts_with("image/") {
        return false;
    }
    true
}

fn fetch_raw(
    url: &str,
    method: &str,
    post_body: Option<&str>,
    accept: &str,
    max_bytes: usize,
) -> Result<(u32, String, String, String, Vec<u8>), String> {
    let parts = parse(url).ok_or_else(|| "invalid URL".to_string())?;
    let sess = session()?;
    unsafe {
        let server = wide(&parts.host);
        let connect = WinHttpConnect(sess, server.as_ptr(), parts.port, 0);
        if connect.is_null() {
            return Err("connection failed".into());
        }
        let verb = wide(method);
        let obj = wide(&parts.path);
        let version = wide("HTTP/1.1");
        let flags = if parts.secure { WINHTTP_FLAG_SECURE } else { 0 };
        let request = WinHttpOpenRequest(
            connect,
            verb.as_ptr(),
            obj.as_ptr(),
            version.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            flags,
        );
        if request.is_null() {
            close(connect);
            return Err("failed to create HTTP request".into());
        }

        // Follow redirects automatically
        let always: u32 = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
        let _ = WinHttpSetOption(
            request,
            WINHTTP_OPTION_REDIRECT_POLICY,
            &always as *const _ as *const c_void,
            4,
        );

        // Standard browser request headers
        let mut hdrs = format!(
            "Accept: {accept}\r\nAccept-Language: en-US,en;q=0.9\r\n"
        );
        if post_body.is_some() {
            hdrs.push_str("Content-Type: application/x-www-form-urlencoded\r\n");
        }
        if let Some(ck) = cookie_header_for(&parts.host) {
            hdrs.push_str(&format!("Cookie: {ck}\r\n"));
        }
        let hdrs_w = wide(&hdrs);
        let _ = WinHttpAddRequestHeaders(
            request,
            hdrs_w.as_ptr(),
            (hdrs_w.len() - 1) as u32,
            WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
        );

        let (body_ptr, body_len) = match post_body {
            Some(b) => (b.as_ptr() as *mut c_void, b.len() as u32),
            None => (std::ptr::null_mut(), 0),
        };
        let ok = WinHttpSendRequest(
            request,
            std::ptr::null(),
            0,
            body_ptr,
            body_len,
            body_len,
            0,
        );
        if ok == 0 {
            close(request);
            close(connect);
            return Err("send failed (network error)".into());
        }
        if WinHttpReceiveResponse(request, std::ptr::null_mut()) == 0 {
            close(request);
            close(connect);
            return Err("no response from server".into());
        }

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        let _ = WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut status as *mut _ as *mut c_void,
            &mut status_len,
            std::ptr::null_mut(),
        );

        let mut idx0 = 0u32;
        let content_type =
            query_header_string(request, WINHTTP_QUERY_CONTENT_TYPE, &mut idx0).unwrap_or_default();
        let mut idx_cd = 0u32;
        let disposition = query_header_string(request, WINHTTP_QUERY_CONTENT_DISPOSITION, &mut idx_cd)
            .unwrap_or_default();

        // Save Set-Cookie headers
        let final_url = query_final_url(request, url);
        let cookie_host = parse(&final_url)
            .map(|p| p.host)
            .unwrap_or_else(|| parts.host.clone());
        let mut ck_idx = 0u32;
        for _ in 0..16 {
            let prev = ck_idx;
            if let Some(c) = query_header_string(request, WINHTTP_QUERY_SET_COOKIE, &mut ck_idx) {
                store_set_cookie(&cookie_host, &c);
                if ck_idx == prev {
                    break;
                }
            } else {
                break;
            }
        }

        let mut data = Vec::new();
        let mut buf = [0u8; 16384];
        loop {
            let mut read: u32 = 0;
            if WinHttpReadData(
                request,
                buf.as_mut_ptr() as *mut c_void,
                buf.len() as u32,
                &mut read,
            ) == 0
                || read == 0
            {
                break;
            }
            data.extend_from_slice(&buf[..read as usize]);
            if data.len() >= max_bytes {
                break;
            }
        }
        close(request);
        close(connect);
        Ok((status, final_url, content_type, disposition, data))
    }
}

/// Fetches a page with optional caching (GET) or fresh fetch (reload / POST).
pub fn fetch_page(
    url: &str,
    allow_cache: bool,
    post_body: Option<&str>,
) -> Result<PageResponse, String> {
    let t0 = Instant::now();
    if allow_cache && post_body.is_none() {
        if let Some(hit) = crate::cache::get_page(url) {
            return Ok(PageResponse {
                status: hit.status,
                final_url: hit.final_url,
                body: hit.body,
                raw_bytes: Vec::new(),
                is_download: false,
                elapsed_ms: t0.elapsed().as_millis() as u64,
                from_cache: true,
            });
        }
    }

    let method = if post_body.is_some() { "POST" } else { "GET" };
    let accept = "text/html,application/xhtml+xml,application/xml;q=0.9,image/png,image/jpeg,*/*;q=0.8";
    let (status, final_url, content_type, disposition, data) =
        fetch_raw(url, method, post_body, accept, MAX_DOWNLOAD_BYTES)?;

    let is_dl = is_download_content(&content_type, &disposition);
    let elapsed_ms = t0.elapsed().as_millis() as u64;

    if is_dl {
        return Ok(PageResponse {
            status,
            final_url,
            body: String::new(),
            raw_bytes: data,
            is_download: true,
            elapsed_ms,
            from_cache: false,
        });
    }

    let slice = if data.len() > MAX_HTML_BYTES {
        &data[..MAX_HTML_BYTES]
    } else {
        &data[..]
    };
    let is_image = content_type.to_ascii_lowercase().starts_with("image/");
    let body = if is_image {
        // Wrap direct image URLs in a minimal HTML document
        format!(
            "<html><head><title>Image</title></head><body><img src=\"{}\" alt=\"Image\"></body></html>",
            final_url
        )
    } else {
        decode_body(slice, &content_type)
    };

    if post_body.is_none() && (200..400).contains(&status) {
        crate::cache::put_page(url.to_string(), final_url.clone(), status, body.clone());
        if final_url != url {
            crate::cache::put_page(final_url.clone(), final_url.clone(), status, body.clone());
        }
    }

    Ok(PageResponse {
        status,
        final_url,
        body,
        raw_bytes: if is_image { data } else { Vec::new() },
        is_download: false,
        elapsed_ms,
        from_cache: false,
    })
}

/// Downloads raw bytes via GET (used for CRX3, XPI, favicons, and binaries).
pub fn fetch_binary(url: &str, max_bytes: usize) -> Result<(u32, String, Vec<u8>), String> {
    let (status, final_url, _ct, _disp, data) =
        fetch_raw(url, "GET", None, "*/*", max_bytes)?;
    Ok((status, final_url, data))
}

/// Fetches text/JSON via GET (e.g. Firefox Add-ons API search).
pub fn fetch_text(url: &str, max_bytes: usize) -> Result<(u32, String), String> {
    let (status, final_url, ct, _disp, data) =
        fetch_raw(url, "GET", None, "application/json,text/plain,*/*;q=0.8", max_bytes)?;
    let _ = final_url;
    Ok((status, decode_body(&data, &ct)))
}

/// Downloads image bytes (checking the image cache first, then WinHTTP).
pub fn fetch_image_bytes(url: &str) -> Result<Vec<u8>, String> {
    if let Some(bytes) = crate::cache::get_image(url) {
        return Ok(bytes);
    }
    let (status, _final, ct, _disp, data) = fetch_raw(
        url,
        "GET",
        None,
        "image/png,image/jpeg,image/gif,image/bmp,image/webp,*/*;q=0.5",
        MAX_IMG_BYTES,
    )?;
    if status >= 400 || data.is_empty() {
        return Err(format!("image status {status}"));
    }
    if ct.to_ascii_lowercase().contains("text/html") {
        return Err("not an image".into());
    }
    crate::cache::put_image(url.to_string(), data.clone());
    Ok(data)
}

/// Prefetches a link in the background on hover (at most 1 active prefetch at a time).
static PREFETCH_BUSY: AtomicBool = AtomicBool::new(false);

pub fn prefetch(url: String) {
    if crate::cache::has_page(&url) {
        return;
    }
    if PREFETCH_BUSY
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    std::thread::spawn(move || {
        let _ = fetch_page(&url, true, None);
        PREFETCH_BUSY.store(false, Ordering::SeqCst);
    });
}

/// Safely saves a downloaded file into the user's Downloads directory.
pub fn save_download(url: &str, bytes: &[u8]) -> Result<(String, PathBuf), String> {
    let dir = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::json::app_dir())
        .join("Downloads");
    let _ = std::fs::create_dir_all(&dir);
    let raw_name = url
        .split('?')
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .next()
        .unwrap_or("download.bin");
    let clean: String = raw_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .take(80)
        .collect();
    let filename = if clean.is_empty() || clean.starts_with('.') || clean.contains("..") {
        "download.bin".to_string()
    } else {
        clean
    };
    let mut path = dir.join(&filename);
    if path.exists() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        path = dir.join(format!("{ts}_{filename}"));
    }
    std::fs::write(&path, bytes).map_err(|e| format!("save error: {e}"))?;
    let shown = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or(filename);
    Ok((shown, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_resolve_and_encode() {
        assert_eq!(
            resolve("https://example.com/a/b", "/c"),
            "https://example.com/c"
        );
        assert_eq!(
            resolve("https://example.com/a/b", "d.html"),
            "https://example.com/a/d.html"
        );
        assert_eq!(
            resolve("https://example.com/a/b", "//cdn.example.org/x.png"),
            "https://cdn.example.org/x.png"
        );
        assert_eq!(url_encode("rust browser"), "rust+browser");
    }

    #[test]
    fn windows1250_decoding() {
        // UTF-8 & Windows-1250 check ("árvíztűrő" = E1 72 76 ED 7A 74 FB 72 F5)
        let bytes = [0xE1, b'r', b'v', 0xED, b'z', b't', 0xFB, b'r', 0xF5];
        assert_eq!(decode_body(&bytes, "text/html; charset=windows-1250"), "árvíztűrő");
    }

    #[test]
    fn cookie_jar_works() {
        clear_cookies();
        store_set_cookie("www.example.com", "sid=abc123; Path=/; HttpOnly");
        store_set_cookie("example.com", "lang=en");
        let hdr = cookie_header_for("sub.example.com").unwrap();
        assert!(hdr.contains("sid=abc123"));
        assert!(hdr.contains("lang=en"));
    }
}
