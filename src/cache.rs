//! Memory-bounded, DEFLATE-compressed LRU cache for HTML pages and images.
//! Uses `miniz_oxide` DEFLATE compression to keep cached pages ~3-5x smaller in RAM.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::decompress_to_vec;

const MAX_PAGES: usize = 48;
const MAX_PAGE_BYTES: usize = 6 * 1024 * 1024;
const PAGE_TTL: Duration = Duration::from_secs(300);

const MAX_IMAGES: usize = 48;
const MAX_IMAGE_BYTES: usize = 6 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct CachedPage {
    pub final_url: String,
    pub status: u32,
    pub body: String,
}

struct CompressedPage {
    url: String,
    final_url: String,
    status: u32,
    body_z: Vec<u8>,
    raw_len: usize,
    stored: Instant,
}

struct PageCache {
    entries: VecDeque<CompressedPage>,
    total_bytes: usize,
}

impl PageCache {
    fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            total_bytes: 0,
        }
    }

    fn get(&mut self, url: &str) -> Option<CachedPage> {
        let now = Instant::now();
        let pos = self.entries.iter().position(|e| e.url == url)?;
        if now.duration_since(self.entries[pos].stored) > PAGE_TTL {
            if let Some(old) = self.entries.remove(pos) {
                self.total_bytes = self.total_bytes.saturating_sub(old.body_z.len());
            }
            return None;
        }
        let item = self.entries.remove(pos)?;
        let raw = decompress_to_vec(&item.body_z).ok()?;
        let body = String::from_utf8(raw).ok()?;
        let res = CachedPage {
            final_url: item.final_url.clone(),
            status: item.status,
            body,
        };
        self.entries.push_back(item);
        Some(res)
    }

    fn put(&mut self, url: String, final_url: String, status: u32, body: &str) {
        if body.len() > 3 * 1024 * 1024 {
            return;
        }
        let body_z = compress_to_vec(body.as_bytes(), 3);
        let z_len = body_z.len();
        if z_len > 2 * 1024 * 1024 {
            return;
        }
        if let Some(pos) = self.entries.iter().position(|e| e.url == url) {
            if let Some(old) = self.entries.remove(pos) {
                self.total_bytes = self.total_bytes.saturating_sub(old.body_z.len());
            }
        }
        self.total_bytes += z_len;
        self.entries.push_back(CompressedPage {
            url,
            final_url,
            status,
            body_z,
            raw_len: body.len(),
            stored: Instant::now(),
        });
        while self.entries.len() > MAX_PAGES || self.total_bytes > MAX_PAGE_BYTES {
            if let Some(old) = self.entries.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(old.body_z.len());
            } else {
                break;
            }
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }
}

struct ImgEntry {
    url: String,
    bytes: Vec<u8>,
}

struct ImgCache {
    entries: VecDeque<ImgEntry>,
    total_bytes: usize,
}

impl ImgCache {
    fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            total_bytes: 0,
        }
    }

    fn get(&mut self, url: &str) -> Option<Vec<u8>> {
        let pos = self.entries.iter().position(|e| e.url == url)?;
        let item = self.entries.remove(pos)?;
        let bytes = item.bytes.clone();
        self.entries.push_back(item);
        Some(bytes)
    }

    fn put(&mut self, url: String, bytes: Vec<u8>) {
        if bytes.len() > 1536 * 1024 {
            return;
        }
        if let Some(pos) = self.entries.iter().position(|e| e.url == url) {
            if let Some(old) = self.entries.remove(pos) {
                self.total_bytes = self.total_bytes.saturating_sub(old.bytes.len());
            }
        }
        self.total_bytes += bytes.len();
        self.entries.push_back(ImgEntry { url, bytes });
        while self.entries.len() > MAX_IMAGES || self.total_bytes > MAX_IMAGE_BYTES {
            if let Some(old) = self.entries.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(old.bytes.len());
            } else {
                break;
            }
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }
}

static PAGES: OnceLock<Mutex<PageCache>> = OnceLock::new();
static IMAGES: OnceLock<Mutex<ImgCache>> = OnceLock::new();

fn pages() -> &'static Mutex<PageCache> {
    PAGES.get_or_init(|| Mutex::new(PageCache::new()))
}

fn images() -> &'static Mutex<ImgCache> {
    IMAGES.get_or_init(|| Mutex::new(ImgCache::new()))
}

pub fn get_page(url: &str) -> Option<CachedPage> {
    pages().lock().ok()?.get(url)
}

pub fn put_page(url: String, final_url: String, status: u32, body: String) {
    if let Ok(mut c) = pages().lock() {
        c.put(url, final_url, status, &body);
    }
}

pub fn has_page(url: &str) -> bool {
    pages()
        .lock()
        .ok()
        .is_some_and(|c| c.entries.iter().any(|e| e.url == url))
}

pub fn get_image(url: &str) -> Option<Vec<u8>> {
    images().lock().ok()?.get(url)
}

pub fn put_image(url: String, bytes: Vec<u8>) {
    if let Ok(mut c) = images().lock() {
        c.put(url, bytes);
    }
}

pub fn stats() -> (usize, usize, usize, usize) {
    let (pc, pb) = pages()
        .lock()
        .ok()
        .map(|c| {
            let _raw_sum: usize = c.entries.iter().map(|e| e.raw_len).sum();
            (c.entries.len(), c.total_bytes)
        })
        .unwrap_or((0, 0));
    let (ic, ib) = images()
        .lock()
        .ok()
        .map(|c| (c.entries.len(), c.total_bytes))
        .unwrap_or((0, 0));
    (pc, pb, ic, ib)
}

pub fn clear_all() {
    if let Ok(mut c) = pages().lock() {
        c.clear();
    }
    if let Ok(mut c) = images().lock() {
        c.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_cache_roundtrip() {
        let u = "https://cache-test.example/a".to_string();
        put_page(u.clone(), u.clone(), 200, "<h1>Hello</h1>".into());
        let hit = get_page(&u).expect("missing cache hit");
        assert_eq!(hit.body, "<h1>Hello</h1>");
        assert_eq!(hit.status, 200);
    }

    #[test]
    fn deflate_compression_smaller() {
        let mut c = PageCache::new();
        let big = "<div class='card'>Lumen HTML sample block</div>".repeat(120);
        let u = "https://deflate-test.example/".to_string();
        c.put(u.clone(), u.clone(), 200, &big);
        assert!(
            c.total_bytes < big.len() * 40 / 100,
            "compressed size ({}) should be < 40% of original ({})",
            c.total_bytes,
            big.len()
        );
        let hit = c.get(&u).unwrap();
        assert_eq!(hit.body, big);
    }
}
