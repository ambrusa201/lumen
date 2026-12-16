//! Zero-dependency JSON parser, helpers, and application data directory (`%APPDATA%\lumen`).

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub(crate) fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(v) => v.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        if let Json::Str(s) = self {
            Some(s)
        } else {
            None
        }
    }

    pub(crate) fn as_u32(&self) -> Option<u32> {
        if let Json::Num(n) = self {
            Some(*n as u32)
        } else {
            None
        }
    }

    pub(crate) fn as_arr(&self) -> Option<&[Json]> {
        if let Json::Arr(v) = self {
            Some(v)
        } else {
            None
        }
    }

    pub(crate) fn as_obj(&self) -> Option<&[(String, Json)]> {
        if let Json::Obj(v) = self {
            Some(v)
        } else {
            None
        }
    }
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn skip(&mut self) {
        while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn value(&mut self) -> Result<Json, String> {
        self.skip();
        if self.i >= self.b.len() {
            return Err("unexpected end of JSON".into());
        }
        match self.b[self.i] {
            b'"' => Ok(Json::Str(self.string()?)),
            b'{' => self.object(),
            b'[' => self.array(),
            b't' if self.b[self.i..].starts_with(b"true") => {
                self.i += 4;
                Ok(Json::Bool(true))
            }
            b'f' if self.b[self.i..].starts_with(b"false") => {
                self.i += 5;
                Ok(Json::Bool(false))
            }
            b'n' if self.b[self.i..].starts_with(b"null") => {
                self.i += 4;
                Ok(Json::Null)
            }
            b'-' | b'0'..=b'9' => self.number(),
            _ => Err(format!("invalid JSON byte {}", self.b[self.i])),
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.i += 1; // "
        let mut raw: Vec<u8> = Vec::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            self.i += 1;
            match c {
                b'"' => return Ok(String::from_utf8_lossy(&raw).into_owned()),
                b'\\' => {
                    if self.i >= self.b.len() {
                        return Err("truncated escape sequence".into());
                    }
                    let e = self.b[self.i];
                    self.i += 1;
                    match e {
                        b'"' => raw.push(b'"'),
                        b'\\' => raw.push(b'\\'),
                        b'/' => raw.push(b'/'),
                        b'n' => raw.push(b'\n'),
                        b'r' => raw.push(b'\r'),
                        b't' => raw.push(b'\t'),
                        b'b' => raw.push(8),
                        b'f' => raw.push(12),
                        b'u' => {
                            if self.i + 4 > self.b.len() {
                                return Err("truncated unicode escape".into());
                            }
                            let hex = std::str::from_utf8(&self.b[self.i..self.i + 4])
                                .map_err(|_| "unicode".to_string())?;
                            let ch =
                                char::from_u32(u32::from_str_radix(hex, 16).unwrap_or(0xfffd))
                                    .unwrap_or('\u{fffd}');
                            let mut buf = [0u8; 4];
                            raw.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                            self.i += 4;
                        }
                        _ => raw.push(e),
                    }
                }
                _ => raw.push(c),
            }
        }
        Err("unterminated string".into())
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.i;
        while self.i < self.b.len()
            && (self.b[self.i].is_ascii_digit()
                || matches!(self.b[self.i], b'-' | b'+' | b'.' | b'e' | b'E'))
        {
            self.i += 1;
        }
        let s = std::str::from_utf8(&self.b[start..self.i]).map_err(|_| "invalid number".to_string())?;
        Ok(Json::Num(s.parse().map_err(|_| "invalid number".to_string())?))
    }

    fn object(&mut self) -> Result<Json, String> {
        self.i += 1;
        let mut v = Vec::new();
        loop {
            self.skip();
            if self.i < self.b.len() && self.b[self.i] == b'}' {
                self.i += 1;
                return Ok(Json::Obj(v));
            }
            if self.i >= self.b.len() || self.b[self.i] != b'"' {
                return Err("missing object key".into());
            }
            let k = self.string()?;
            self.skip();
            if self.i >= self.b.len() || self.b[self.i] != b':' {
                return Err("missing colon".into());
            }
            self.i += 1;
            let val = self.value()?;
            v.push((k, val));
            self.skip();
            if self.i < self.b.len() && self.b[self.i] == b',' {
                self.i += 1;
                continue;
            }
            if self.i < self.b.len() && self.b[self.i] == b'}' {
                self.i += 1;
                return Ok(Json::Obj(v));
            }
            return Err("unclosed object".into());
        }
    }

    fn array(&mut self) -> Result<Json, String> {
        self.i += 1;
        let mut v = Vec::new();
        loop {
            self.skip();
            if self.i < self.b.len() && self.b[self.i] == b']' {
                self.i += 1;
                return Ok(Json::Arr(v));
            }
            v.push(self.value()?);
            self.skip();
            if self.i < self.b.len() && self.b[self.i] == b',' {
                self.i += 1;
                continue;
            }
            if self.i < self.b.len() && self.b[self.i] == b']' {
                self.i += 1;
                return Ok(Json::Arr(v));
            }
            return Err("unclosed array".into());
        }
    }
}

pub(crate) fn parse_json(s: &str) -> Result<Json, String> {
    let mut b = s.as_bytes();
    if b.starts_with(&[0xEF, 0xBB, 0xBF]) {
        b = &b[3..];
    }
    let mut p = Parser { b, i: 0 };
    p.value()
}

pub(crate) fn json_escape_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn app_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("lumen")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_parser() {
        let j = parse_json("{\"a\":[1,2,{\"b\":\"x\"}],\"c\":true}").unwrap();
        assert_eq!(j.get("a").and_then(Json::as_arr).unwrap().len(), 3);
        assert_eq!(j.get("c"), Some(&Json::Bool(true)));
        assert_eq!(json_escape_str("a\"b\nc"), "\"a\\\"b\\nc\"");
    }
}
