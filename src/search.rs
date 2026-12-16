//! Structured search result extraction from DuckDuckGo Lite HTML.
//! Produces rich result cards (title, real URL, display domain, snippet).

use crate::html;

#[derive(Clone, Debug)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub display: String,
    pub snippet: String,
}

fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    let h = hay.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() { return None; }
    (0..=h.len() - n.len()).find(|&i| {
        h[i..i + n.len()].iter().zip(n).all(|(a, b)| a.to_ascii_lowercase() == *b)
    })
}

/// Reads an attribute value from a tag (quoted or unquoted).
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let pos = find_ci(&lower, name)? + name.len();
    let b = lower.as_bytes();
    let mut i = pos;
    while i < b.len() && (b[i] as char).is_ascii_whitespace() { i += 1; }
    if i >= b.len() || b[i] != b'=' { return None; }
    i += 1;
    while i < b.len() && (b[i] as char).is_ascii_whitespace() { i += 1; }
    if i >= b.len() { return None; }
    let q = b[i];
    if q == b'"' || q == b'\'' {
        i += 1;
        let start = i;
        while i < b.len() && b[i] != q { i += 1; }
        Some(html::decode(&tag[start..i]))
    } else {
        let start = i;
        while i < b.len() && !(b[i] as char).is_ascii_whitespace() && b[i] != b'>' { i += 1; }
        Some(html::decode(&tag[start..i]))
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Extracts the real target URL from DuckDuckGo's redirect `uddg=` parameter.
fn real_url(href: &str) -> String {
    if let Some(i) = find_ci(href, "uddg=") {
        let rest = &href[i + 5..];
        let end = rest.find('&').unwrap_or(rest.len());
        let decoded = percent_decode(&rest[..end]);
        // Inner URL may also be percent-encoded (e.g. %3A -> :, %2F -> /).
        let decoded2 = percent_decode(&decoded);
        if decoded2.starts_with("http://") || decoded2.starts_with("https://") {
            return decoded2;
        }
    }
    href.to_string()
}

fn text_between(html: &str, mut from: usize, close: &str) -> String {
    // Plain inner text up to the matching closing tag.
    if let Some(stop) = find_ci(&html[from..], close) {
        let raw = &html[from..from + stop];
        from += stop;
        let _ = from;
        html::decode(&strip_tags(raw)).trim().to_string()
    } else {
        String::new()
    }
}

/// Extracts text up to the nearest closing tag (`<span>` on DDG, `<td>` elsewhere).
fn text_until_any(html: &str, from: usize, closers: &[&str]) -> String {
    let mut end: Option<usize> = None;
    for c in closers {
        if let Some(p) = find_ci(&html[from..], c) {
            let a = from + p;
            if end.map_or(true, |e| a < e) { end = Some(a); }
        }
    }
    match end {
        Some(e) => html::decode(&strip_tags(&html[from..e])).trim().to_string(),
        None => String::new(),
    }
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'<' {
            if let Some(end) = s[i..].find('>') { i += end + 1; continue; }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Returns structured hits if the HTML is a DDG Lite results page; otherwise `None`.
pub fn parse(html: &str) -> Option<Vec<Hit>> {
    if find_ci(html, "result-link").is_none() { return None; }
    let mut hits = Vec::new();
    let mut pos = 0;
    while hits.len() < 20 {
        let Some(rel) = find_ci(&html[pos..], "result-link") else { break };
        let abs = pos + rel;
        // Locate the opening `<a` tag that owns this class.
        let tag_start = html[..abs].rfind("<a ").unwrap_or(abs);
        let Some(tag_end) = html[tag_start..].find('>') else { break };
        let tag = &html[tag_start..tag_start + tag_end + 1];
        let content = text_between(html, tag_start + tag_end + 1, "</a>");
        let href = attr(tag, "href").unwrap_or_default();

        // Snippet follows the result link.
        let snippet = if let Some(si) = find_ci(&html[abs..], "result-snippet") {
            let sabs = abs + si;
            if let Some(gt) = html[sabs..].find('>') {
                text_between(html, sabs + gt + 1, "</td>")
            } else { String::new() }
        } else { String::new() };

        // Display domain follows the snippet.
        let display = if let Some(di) = find_ci(&html[abs..], "link-text") {
            let dabs = abs + di;
            if let Some(gt) = html[dabs..].find('>') {
                text_until_any(html, dabs + gt + 1, &["</span>", "</td>"])
            } else { String::new() }
        } else { String::new() };

        if !content.is_empty() {
            hits.push(Hit {
                title: content,
                url: real_url(&href),
                display,
                snippet,
            });
        }
        pos = abs + 11;
    }
    if hits.is_empty() { None } else { Some(hits) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_results() {
        let html = r#"
        <table>
          <tr><td>1.&nbsp;</td><td><a rel="nofollow" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fservo.org%2F&amp;rut=abc" class='result-link'>Servo aims to empower developers ...</a></td></tr>
          <tr><td>&nbsp;&nbsp;&nbsp;</td><td class='result-snippet'>Servo is a web <b>browser</b> rendering engine written in <b>Rust</b>.</td></tr>
          <tr><td><span class='link-text'>servo.org</span></td></tr>
          <tr><td>2.&nbsp;</td><td><a href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fa%3Fb%3D1" class='result-link'>Second Result</a></td></tr>
          <tr><td>&nbsp;&nbsp;&nbsp;</td><td class='result-snippet'>Second summary snippet.</td></tr>
          <tr><td><span class='link-text'>example.com</span></td></tr>
        </table>"#;
        let hits = parse(html).expect("expected search results");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].title, "Servo aims to empower developers ...");
        assert_eq!(hits[0].url, "https://servo.org/");
        assert_eq!(hits[0].snippet, "Servo is a web browser rendering engine written in Rust.");
        assert_eq!(hits[0].display, "servo.org");
        assert_eq!(hits[1].url, "https://example.com/a?b=1");
        assert_eq!(hits[1].title, "Second Result");
    }

    #[test]
    fn non_search_page() {
        assert!(parse("<html><body>hello</body></html>").is_none());
    }
}
