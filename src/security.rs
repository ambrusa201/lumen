//! Security boundary — core principle: **deny by default**.
//! Zero external crates, no regex: every check uses explicit Rust std validation.
//! Opens only user-requested HTTP/HTTPS targets or allowlisted `lumen://` pages,
//! rejecting unsafe schemes and private/loopback SSRF addresses.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Blank,
    Internal(String),
    Web(String),
}

const ALLOWED_INTERNAL: [&str; 6] = ["history", "bookmarks", "downloads", "settings", "extensions", "import"];

fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    let h = hay.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| {
        h[i..i + n.len()]
            .iter()
            .zip(n)
            .all(|(a, b)| a.to_ascii_lowercase() == *b)
    })
}

fn is_private_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    if h == "localhost" || h == "localhost.localdomain" {
        return true;
    }
    if h.ends_with(".local") || h.ends_with(".internal") {
        return true;
    }
    if let Some(ip) = h.strip_prefix("127.") {
        if ip.split('.').next().is_some_and(|p| p.parse::<u8>().is_ok()) {
            return true;
        }
    }
    if h.starts_with("10.")
        || h.starts_with("169.254.")
        || h.starts_with("[::1]")
        || h == "::1"
    {
        return true;
    }
    if let Some(rest) = h.strip_prefix("192.168.") {
        if rest
            .split('.')
            .next()
            .is_some_and(|p| p.parse::<u8>().is_ok())
        {
            return true;
        }
    }
    if let Some(rest) = h.strip_prefix("172.") {
        if let Some(second) = rest.split('.').next() {
            if let Ok(n) = second.parse::<u8>() {
                if (16..=31).contains(&n) {
                    return true;
                }
            }
        }
    }
    false
}

/// Validates and canonicalizes a user-supplied URL.
/// Rejects: `javascript:`, `data:`, `vbscript:`, `file:`, `chrome:`, `about:`
/// (except `about:blank` / `about:newtab`), private/loopback IPs (SSRF),
/// embedded userinfo credentials, non-443/80 ports, CRLF, `..`, and backslashes.
pub fn classify(input: &str) -> Result<Target, String> {
    let s = input.trim();
    if s.is_empty()
        || s.eq_ignore_ascii_case("about:blank")
        || s.eq_ignore_ascii_case("about:newtab")
    {
        return Ok(Target::Blank);
    }

    // Reject control characters and whitespace (prevents CRLF injection).
    if s.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("disallowed character in URL".into());
    }
    // Reject path traversal (`..` / encoded `%2e%2e`) and backslashes.
    if find_ci(s, "..").is_some() || find_ci(s, "%2e%2e").is_some() || s.contains('\\') {
        return Err("disallowed path segment in URL".into());
    }

    // Internal pages: strictly allowlisted `lumen://` views.
    if let Some(rest) = s
        .strip_prefix("lumen://")
        .or_else(|| s.strip_prefix("LUMEN://"))
    {
        let page = rest.trim_matches('/').to_ascii_lowercase();
        if ALLOWED_INTERNAL.contains(&page.as_str()) {
            return Ok(Target::Internal(page));
        }
        return Err(format!("unknown internal page: lumen://{page}"));
    }

    // Explicit `scheme:` prefix — only http/https are permitted (`about:blank` and
    // `lumen://` returned above). All others are rejected with a clear reason.
    if let Some(i) = s.find(':') {
        if i > 0 && s[..i].bytes().all(|b| b.is_ascii_alphabetic()) {
            let scheme = s[..i].to_ascii_lowercase();
            if scheme != "http" && scheme != "https" {
                return Err(format!("disallowed scheme: {scheme}"));
            }
        }
    }

    let (secure, rest) = if let Some(r) = s.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = s.strip_prefix("http://") {
        (false, r)
    } else if !s.contains("://") && s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) {
        // Bare domain (e.g. "example.com"): default to HTTPS.
        (true, s)
    } else {
        return Err("only http/https URLs are allowed".into());
    };
    if rest.is_empty() {
        return Err("missing hostname".into());
    }

    let end = rest
        .find(|c| c == '/' || c == '?' || c == '#')
        .unwrap_or(rest.len());
    let authority = &rest[..end];
    let path = if end < rest.len() { &rest[end..] } else { "/" };

    // Embedded credentials in URLs are blocked.
    if authority.contains('@') {
        return Err("embedded credentials are disallowed in URLs".into());
    }

    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        if p.parse::<u16>().is_err() {
            return Err("invalid port".into());
        }
        (h, Some(p.parse::<u16>().unwrap()))
    } else {
        (authority, None)
    };
    if host.is_empty() {
        return Err("missing hostname".into());
    }
    if host.starts_with('[') || host.contains(']') || host.parse::<std::net::IpAddr>().is_ok() {
        return Err("direct IP addresses are disallowed".into());
    }
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return Err("invalid hostname".into());
    }
    if is_private_host(host) {
        return Err("private network addresses are blocked (SSRF)".into());
    }

    if let Some(p) = port {
        if p != if secure { 443 } else { 80 } {
            return Err("only standard ports 80/443 are allowed".into());
        }
    }
    let scheme = if secure { "https" } else { "http" };
    let canonical = format!("{scheme}://{host}{path}");
    Ok(Target::Web(canonical))
}

/// Sanitizes href/src/action attributes in HTML so only valid HTTP/HTTPS URLs survive.
pub fn safe_href(href: &str, base: &str) -> Option<String> {
    let trimmed = href.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let resolved = crate::net::resolve(base, trimmed);
    match classify(&resolved) {
        Ok(Target::Web(u)) => Some(u),
        _ => None,
    }
}

/// Strips `on*=` event handler attributes from an opening tag without dropping safe elements.
fn strip_event_attrs(tag_inner: &str) -> String {
    let mut out = String::with_capacity(tag_inner.len());
    let b = tag_inner.as_bytes();
    let mut i = 0;
    // Preserve tag name
    while i < b.len() && !b[i].is_ascii_whitespace() {
        let ch = tag_inner[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    while i < b.len() {
        let ws_start = i;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() {
            out.push_str(&tag_inner[ws_start..]);
            break;
        }
        let attr_start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'/' {
            i += 1;
        }
        let attr_name = &tag_inner[attr_start..i];
        let mut val_end = i;
        // Optional `=value`
        let mut j = i;
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < b.len() && b[j] == b'=' {
            j += 1;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < b.len() && (b[j] == b'"' || b[j] == b'\'') {
                let q = b[j];
                j += 1;
                while j < b.len() && b[j] != q {
                    j += 1;
                }
                if j < b.len() {
                    j += 1;
                }
                val_end = j;
            } else {
                while j < b.len() && !b[j].is_ascii_whitespace() {
                    j += 1;
                }
                val_end = j;
            }
        }
        let lower_attr = attr_name.to_ascii_lowercase();
        let is_event = lower_attr.starts_with("on") && lower_attr.len() > 2;
        if !is_event {
            out.push_str(&tag_inner[ws_start..val_end]);
        }
        i = val_end;
        if i == attr_start {
            let ch = tag_inner[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Strips unsafe HTML blocks prior to parsing so Lite mode renders clean content.
/// Safe `<form>`, `<input>`, `<button>`, and `<meta charset>` elements are preserved.
pub fn sanitize_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            // Skip HTML comments <!-- ... -->
            if raw[i..].starts_with("<!--") {
                if let Some(stop) = raw[i + 4..].find("-->") {
                    i += 4 + stop + 3;
                    continue;
                }
            }
            if let Some(end) = raw[i..].find('>') {
                let full = &raw[i + 1..i + end];
                let t = full.trim_start();
                let name: String = t
                    .trim_start_matches('/')
                    .split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();

                // Dangerous blocks: skip full inner content up to the closing tag.
                let dangerous_block = matches!(
                    name.as_str(),
                    "script" | "iframe" | "object" | "embed" | "svg" | "noscript" | "template"
                );
                if dangerous_block && !t.starts_with('/') {
                    let close = format!("</{name}");
                    if let Some(stop) = find_ci(&raw[i + end + 1..], &close) {
                        i += end + 1 + stop + close.len();
                        while i < bytes.len() && bytes[i] != b'>' {
                            i += 1;
                        }
                        if i < bytes.len() {
                            i += 1;
                        }
                        continue;
                    }
                    i += end + 1;
                    continue;
                }
                if dangerous_block && t.starts_with('/') {
                    i += end + 1;
                    continue;
                }

                // Block meta refresh redirects while keeping charset/description tags
                if name == "meta" && find_ci(full, "refresh").is_some() {
                    i += end + 1;
                    continue;
                }

                // Neutralize unsafe href/src/action schemes.
                if (find_ci(full, "href").is_some()
                    || find_ci(full, "src").is_some()
                    || find_ci(full, "action").is_some())
                    && (find_ci(full, "javascript:").is_some()
                        || find_ci(full, "data:").is_some()
                        || find_ci(full, "vbscript:").is_some())
                {
                    if name == "a" {
                        out.push_str("<a href=\"#\">");
                    }
                    i += end + 1;
                    continue;
                }

                // Strip inline event handler attributes (onload=, onclick=, onerror=, ...)
                // while preserving the rest of the element.
                if !t.starts_with('/')
                    && (find_ci(full, "onload").is_some()
                        || find_ci(full, "onerror").is_some()
                        || find_ci(full, "onclick").is_some()
                        || find_ci(full, "onmouseover").is_some()
                        || find_ci(full, "onfocus").is_some()
                        || find_ci(full, "onsubmit").is_some())
                {
                    out.push('<');
                    out.push_str(&strip_event_attrs(full));
                    out.push('>');
                    i += end + 1;
                    continue;
                }
            }
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forbidden_schemes() {
        for u in [
            "javascript:alert(1)",
            "data:text/html,x",
            "vbscript:msgbox",
            "file:///C:/Windows/win.ini",
            "chrome://settings",
            "about:config",
            "lumen://evil",
        ] {
            assert!(classify(u).is_err(), "unexpectedly allowed: {u}");
        }
    }

    #[test]
    fn ssrf_blocking() {
        for u in [
            "http://127.0.0.1/admin",
            "http://localhost/x",
            "http://192.168.1.1/",
            "http://10.0.0.5/",
            "http://[::1]/",
        ] {
            assert!(classify(u).is_err(), "unexpectedly allowed: {u}");
        }
    }

    #[test]
    fn auth_and_crlf() {
        assert!(classify("http://user:pass@example.com/").is_err());
        assert!(classify("http://example.com/%0d%0aX").is_ok()); // percent-encoded, not raw CRLF
        assert!(classify("http://example.com/\r\nX: y").is_err());
    }

    #[test]
    fn valid_targets() {
        assert_eq!(
            classify("example.com"),
            Ok(Target::Web("https://example.com/".into()))
        );
        assert_eq!(
            classify("https://example.com/a?b=1"),
            Ok(Target::Web("https://example.com/a?b=1".into()))
        );
        assert_eq!(classify("about:blank"), Ok(Target::Blank));
        assert_eq!(
            classify("lumen://history"),
            Ok(Target::Internal("history".into()))
        );
        assert_eq!(
            classify("lumen://settings"),
            Ok(Target::Internal("settings".into()))
        );
        assert_eq!(
            classify("lumen://import"),
            Ok(Target::Internal("import".into()))
        );
    }

    #[test]
    fn html_sanitization() {
        let h = "<body onload=\"evil()\"><p>ok</p><script>alert(1)</script><a href=\"javascript:evil()\">click</a><a href=\"https://example.com\" onclick=\"x()\">good</a></body>";
        let c = sanitize_html(h);
        assert!(!c.contains("script"));
        assert!(!c.contains("javascript:"));
        assert!(!c.contains("onload"));
        assert!(!c.contains("onclick"));
        assert!(c.contains("ok"));
        assert!(c.contains("https://example.com"));
    }
}
