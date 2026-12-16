//! HTML entity decoder, attribute reader, CSS color/style parser, and JSON-LD extractor.

use std::collections::HashMap;

use crate::json::{Json, parse_json};
use crate::theme::rgb;

/// Decodes HTML named, decimal, and hexadecimal entities.
pub(crate) fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while !rest.is_empty() {
        if let Some(tail) = rest.strip_prefix('&') {
            if let Some(semi) = tail.find(';').filter(|&p| p > 0 && p <= 12) {
                let ent = &tail[..semi];
                if let Some(ch) = decode_entity(ent) {
                    out.push(ch);
                    rest = &tail[semi + 1..];
                    continue;
                }
            }
            out.push('&');
            rest = tail;
            continue;
        }
        let ch = rest.chars().next().unwrap();
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    out
}

fn decode_entity(ent: &str) -> Option<char> {
    if let Some(hash) = ent.strip_prefix('#') {
        let n = if let Some(hex) = hash.strip_prefix('x').or_else(|| hash.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            hash.parse::<u32>().ok()?
        };
        return char::from_u32(n);
    }
    match ent {
        "amp" | "AMP" => Some('&'),
        "lt" | "LT" => Some('<'),
        "gt" | "GT" => Some('>'),
        "quot" | "QUOT" => Some('"'),
        "apos" => Some('\''),
        "nbsp" | "ensp" | "emsp" | "thinsp" => Some(' '),
        "ndash" => Some('–'),
        "mdash" => Some('—'),
        "hellip" => Some('…'),
        "bull" => Some('•'),
        "middot" => Some('·'),
        "laquo" => Some('«'),
        "raquo" => Some('»'),
        "lsquo" => Some('‘'),
        "rsquo" => Some('’'),
        "ldquo" => Some('“'),
        "rdquo" => Some('”'),
        "bdquo" => Some('„'),
        "copy" => Some('©'),
        "reg" => Some('®'),
        "trade" => Some('™'),
        "euro" => Some('€'),
        "pound" => Some('£'),
        "yen" => Some('¥'),
        "deg" => Some('°'),
        "plusmn" => Some('±'),
        "times" => Some('×'),
        "divide" => Some('÷'),
        "larr" => Some('←'),
        "rarr" => Some('→'),
        "uarr" => Some('↑'),
        "darr" => Some('↓'),
        "harr" => Some('↔'),
        "check" => Some('✓'),
        "sect" => Some('§'),
        "para" => Some('¶'),
        "aacute" => Some('á'),
        "Aacute" => Some('Á'),
        "eacute" => Some('é'),
        "Eacute" => Some('É'),
        "iacute" => Some('í'),
        "Iacute" => Some('Í'),
        "oacute" => Some('ó'),
        "Oacute" => Some('Ó'),
        "ouml" => Some('ö'),
        "Ouml" => Some('Ö'),
        "odblac" => Some('ő'),
        "Odblac" => Some('Ő'),
        "uacute" => Some('ú'),
        "Uacute" => Some('Ú'),
        "uuml" => Some('ü'),
        "Uuml" => Some('Ü'),
        "udblac" => Some('ű'),
        "Udblac" => Some('Ű'),
        "szlig" => Some('ß'),
        "agrave" => Some('à'),
        "egrave" => Some('è'),
        "ccedil" => Some('ç'),
        "ntilde" => Some('ñ'),
        _ => None,
    }
}

/// Extracts an attribute value from an opening tag (with word-boundary check).
pub(super) fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let nbytes = name.as_bytes();
    let mut search_from = 0;
    while search_from + nbytes.len() <= bytes.len() {
        let rel = lower[search_from..].find(name)?;
        let pos = search_from + rel;
        search_from = pos + 1;
        if pos > 0 && !bytes[pos - 1].is_ascii_whitespace() {
            continue;
        }
        let mut i = pos + nbytes.len();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        let quote = bytes[i];
        if quote == b'"' || quote == b'\'' {
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            return Some(decode(&tag[start..i]));
        } else {
            let start = i;
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && bytes[i] != b'>'
                && bytes[i] != b'/'
            {
                i += 1;
            }
            return Some(decode(&tag[start..i]));
        }
    }
    None
}

pub(super) fn has_bool_attr(tag: &str, name: &str) -> bool {
    let lower = tag.to_ascii_lowercase();
    lower
        .split(|c: char| c.is_ascii_whitespace() || c == '=' || c == '/')
        .skip(1)
        .any(|tok| tok == name)
}

/// Parses a CSS color (`#rrggbb`, `#rgb`, `rgb(r,g,b)`, or named colors) into Win32 BGR COLORREF.
pub(super) fn parse_css_color(val: &str) -> Option<u32> {
    let v = val
        .trim()
        .trim_end_matches("!important")
        .trim()
        .to_ascii_lowercase();
    if let Some(hex) = v.strip_prefix('#') {
        if hex.len() == 6 {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            return Some(rgb(r, g, b));
        }
        if hex.len() == 3 {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            return Some(rgb(r, g, b));
        }
    }
    if let Some(inner) = v.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
        let nums: Vec<u8> = inner
            .split(',')
            .filter_map(|p| p.trim().parse::<u8>().ok())
            .collect();
        if nums.len() >= 3 {
            return Some(rgb(nums[0], nums[1], nums[2]));
        }
    }
    match v.as_str() {
        "red" => Some(rgb(230, 80, 80)),
        "green" => Some(rgb(90, 190, 110)),
        "blue" => Some(rgb(110, 170, 245)),
        "orange" => Some(rgb(245, 165, 70)),
        "yellow" | "gold" => Some(rgb(245, 200, 90)),
        "purple" | "violet" => Some(rgb(185, 130, 240)),
        "cyan" | "teal" => Some(rgb(90, 205, 215)),
        "gray" | "grey" => Some(rgb(150, 155, 162)),
        _ => None,
    }
}

#[derive(Clone, Default)]
pub(super) struct CssProps {
    pub hidden: bool,
    pub color: Option<u32>,
    pub bg: Option<u32>,
    pub bold: bool,
    pub centered: bool,
}

pub(super) fn parse_inline_style(style: &str) -> CssProps {
    let mut p = CssProps::default();
    for decl in style.split(';') {
        let Some((k, v)) = decl.split_once(':') else {
            continue;
        };
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim().to_ascii_lowercase();
        match k.as_str() {
            "display" if v.starts_with("none") => p.hidden = true,
            "visibility" if v.starts_with("hidden") => p.hidden = true,
            "color" => p.color = parse_css_color(&v),
            "background-color" | "background" => {
                if let Some(c) = parse_css_color(&v) {
                    p.bg = Some(c);
                }
            }
            "font-weight"
                if v.contains("bold")
                    || v.starts_with('6')
                    || v.starts_with('7')
                    || v.starts_with('8') =>
            {
                p.bold = true;
            }
            "text-align" if v.contains("center") => p.centered = true,
            _ => {}
        }
    }
    p
}

fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(pos) = rest.find("/*") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 2..];
        if let Some(end) = after.find("*/") {
            rest = &after[end + 2..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

pub(super) fn parse_stylesheet(css: &str, class_rules: &mut HashMap<String, CssProps>) {
    let clean = strip_css_comments(css);
    let b = clean.as_bytes();
    let mut pos = 0usize;
    while pos < b.len() {
        let Some(rel_open) = clean[pos..].find('{') else {
            break;
        };
        let open = pos + rel_open;
        let sel = clean[pos..open].trim();
        let mut depth = 1usize;
        let mut j = open + 1;
        while j < b.len() && depth > 0 {
            if b[j] == b'{' {
                depth += 1;
            } else if b[j] == b'}' {
                depth -= 1;
            }
            j += 1;
        }
        if depth != 0 {
            break;
        }
        let body = &clean[open + 1..j - 1];
        pos = j;

        if sel.is_empty() || sel.starts_with('@') || sel.len() > 160 {
            continue;
        }
        let props = parse_inline_style(body);
        if !props.hidden && props.color.is_none() && !props.bold {
            continue;
        }
        for part in sel.split(',') {
            let p = part.trim();
            if let Some(cls) = p.strip_prefix('.') {
                if cls
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-' || ch == b'_')
                {
                    if class_rules.len() < 256 {
                        class_rules.insert(cls.to_ascii_lowercase(), props.clone());
                    }
                }
            }
        }
    }
}

pub(super) fn first_srcset_url(srcset: &str) -> Option<String> {
    let first = srcset.split(',').next()?.trim();
    let url = first.split_whitespace().next()?.trim();
    if url.is_empty() {
        None
    } else {
        Some(url.to_string())
    }
}

pub(super) fn is_usable_img_url(u: &str) -> bool {
    if u.is_empty() || u.starts_with("data:") {
        return false;
    }
    let no_q = u.split('?').next().unwrap_or(u).to_ascii_lowercase();
    !no_q.ends_with(".svg")
}

pub(super) fn pick_img_src(tag_raw: &str, picture_src: Option<&str>) -> String {
    let direct = [
        attr(tag_raw, "data-src"),
        attr(tag_raw, "data-lazy-src"),
        attr(tag_raw, "data-original"),
        attr(tag_raw, "data-url"),
        attr(tag_raw, "data-srcset").and_then(|s| first_srcset_url(&s)),
        attr(tag_raw, "srcset").and_then(|s| first_srcset_url(&s)),
        attr(tag_raw, "src"),
        picture_src.map(|s| s.to_string()),
    ];
    for cand in direct.into_iter().flatten() {
        let t = cand.trim().to_string();
        if is_usable_img_url(&t) {
            return t;
        }
    }
    String::new()
}

fn collect_ld_texts(val: &Json, out: &mut Vec<String>) {
    if out.len() >= 8 {
        return;
    }
    match val {
        Json::Obj(_) => {
            for key in ["headline", "description", "articleBody"] {
                if let Some(s) = val.get(key).and_then(Json::as_str) {
                    let clean = collapse_ws(&decode(s), false);
                    let t = clean.trim();
                    if t.chars().count() >= 12 && !out.iter().any(|x| x == t) {
                        out.push(t.chars().take(1200).collect());
                    }
                }
            }
            if let Some(g) = val.get("@graph") {
                collect_ld_texts(g, out);
            }
        }
        Json::Arr(items) => {
            for item in items.iter().take(6) {
                collect_ld_texts(item, out);
            }
        }
        _ => {}
    }
}

pub(super) fn extract_ld_json_texts(bufs: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in bufs {
        if let Ok(j) = parse_json(raw) {
            collect_ld_texts(&j, &mut out);
        }
    }
    out
}

pub(super) fn collapse_ws(s: &str, preserve_pre: bool) -> String {
    if preserve_pre {
        return s.replace('\r', "");
    }
    let mut out = String::with_capacity(s.len());
    let mut last_ws = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !last_ws {
                out.push(' ');
                last_ws = true;
            }
        } else {
            out.push(ch);
            last_ws = false;
        }
    }
    out
}
