//! A small JSON reader that keeps the byte range of every string value.
//!
//! `serde_json` gives no offsets, and the extractors need them to report spans. The reader
//! keeps no number or `null` value, but it checks their syntax, so a bare token such as
//! `oops` or `01` anywhere in the text makes it invalid JSON.

use std::ops::Range;

const MAX_DEPTH: usize = 128;

#[derive(Debug)]
pub(crate) enum Json {
    Bool(bool),
    Other,
    Str { span: Range<usize>, value: String },
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub(crate) fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(members) => members.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str { value, .. } => Some(value),
            _ => None,
        }
    }
}

pub(crate) fn parse(src: &str) -> Option<Json> {
    let mut p = Parser { src, pos: 0 };
    let v = p.value(0)?;
    p.ws();
    (p.pos == src.len()).then_some(v)
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.pos).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        self.ws();
        let hit = self.peek() == Some(c);
        if hit {
            self.pos += 1;
        }
        hit
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.ws();
        match self.peek()? {
            b'{' => {
                self.pos += 1;
                let mut members = Vec::new();
                if self.eat(b'}') {
                    return Some(Json::Obj(members));
                }
                loop {
                    self.ws();
                    let (_, key) = self.string()?;
                    if !self.eat(b':') {
                        return None;
                    }
                    members.push((key, self.value(depth + 1)?));
                    if self.eat(b',') {
                        continue;
                    }
                    return self.eat(b'}').then_some(Json::Obj(members));
                }
            }
            b'[' => {
                self.pos += 1;
                let mut items = Vec::new();
                if self.eat(b']') {
                    return Some(Json::Arr(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    if self.eat(b',') {
                        continue;
                    }
                    return self.eat(b']').then_some(Json::Arr(items));
                }
            }
            b'"' => {
                let (span, value) = self.string()?;
                Some(Json::Str { span, value })
            }
            _ => {
                let start = self.pos;
                while self
                    .peek()
                    .is_some_and(|c| !matches!(c, b',' | b']' | b'}') && !c.is_ascii_whitespace())
                {
                    self.pos += 1;
                }
                match &self.src[start..self.pos] {
                    "true" => Some(Json::Bool(true)),
                    "false" => Some(Json::Bool(false)),
                    "null" => Some(Json::Other),
                    token => is_number(token.as_bytes()).then_some(Json::Other),
                }
            }
        }
    }

    /// Read a string. Return the range inside the quotes and the decoded value.
    fn string(&mut self) -> Option<(Range<usize>, String)> {
        if self.peek()? != b'"' {
            return None;
        }
        self.pos += 1;
        let start = self.pos;
        let mut out = String::new();
        loop {
            let rest = &self.src[self.pos..];
            let c = rest.chars().next()?;
            self.pos += c.len_utf8();
            match c {
                '"' => return Some((start..self.pos - 1, out)),
                '\\' => out.push(self.escape()?),
                c if c < '\u{20}' => return None,
                c => out.push(c),
            }
        }
    }

    fn escape(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(match c {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let hi = self.hex4()?;
                if (0xD800..0xDC00).contains(&hi) {
                    if self.src[self.pos..].starts_with("\\u") {
                        self.pos += 2;
                        let lo = self.hex4()?;
                        char::from_u32(0x10000 + ((hi - 0xD800) << 10) + lo.checked_sub(0xDC00)?)?
                    } else {
                        return None;
                    }
                } else {
                    char::from_u32(hi)?
                }
            }
            _ => return None,
        })
    }

    fn hex4(&mut self) -> Option<u32> {
        let digits = self.src.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        u32::from_str_radix(digits, 16).ok()
    }
}

/// Whether `token` is a number as RFC 8259 section 6 writes it: an optional minus, an
/// integer part without a leading zero, an optional fraction and an optional exponent.
fn is_number(token: &[u8]) -> bool {
    fn digits(rest: &[u8]) -> (usize, &[u8]) {
        let n = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        (n, rest.get(n..).unwrap_or_default())
    }
    let rest = token.strip_prefix(b"-").unwrap_or(token);
    let rest = match rest.split_first() {
        Some((b'0', tail)) => tail,
        Some((b'1'..=b'9', _)) => digits(rest).1,
        _ => return false,
    };
    let rest = match rest.strip_prefix(b".") {
        Some(tail) => match digits(tail) {
            (0, _) => return false,
            (_, tail) => tail,
        },
        None => rest,
    };
    let rest = match rest.strip_prefix(b"e").or_else(|| rest.strip_prefix(b"E")) {
        Some(tail) => {
            let tail = tail
                .strip_prefix(b"+")
                .or_else(|| tail.strip_prefix(b"-"))
                .unwrap_or(tail);
            match digits(tail) {
                (0, _) => return false,
                (_, tail) => tail,
            }
        }
        None => rest,
    };
    rest.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_cover_the_raw_bytes_inside_the_quotes() {
        let src = r#"{"a": "x\ny", "b": ["é"]}"#;
        let v = parse(src).unwrap();
        let Json::Str { span, value } = v.get("a").unwrap() else {
            panic!()
        };
        assert_eq!(&src[span.clone()], r"x\ny");
        assert_eq!(value, "x\ny");
        let Json::Arr(items) = v.get("b").unwrap() else {
            panic!()
        };
        let Json::Str { span, .. } = &items[0] else {
            panic!()
        };
        assert_eq!(&src[span.clone()], "é");
    }

    #[test]
    fn decodes_surrogate_pairs() {
        let v = parse(r#"{"k":"\ud83d\ude00"}"#).unwrap();
        assert_eq!(v.get("k").unwrap().as_str(), Some("😀"));
    }

    #[test]
    fn rejects_malformed_and_overdeep_input() {
        assert!(parse("{\"a\": ").is_none());
        assert!(parse(&"[".repeat(500)).is_none());
        assert!(parse("{} x").is_none());
    }

    #[test]
    fn rejects_a_bare_token_that_is_not_a_literal_or_a_number() {
        for token in [
            "oops", "1.2.3", "-", "01", "1.", ".5", "nul", "True", "1e", "+1",
        ] {
            let src = format!(r#"{{"a":{token}}}"#);
            assert!(parse(&src).is_none(), "{src}");
            assert!(parse(&format!("[{token}]")).is_none(), "[{token}]");
        }
    }

    #[test]
    fn reads_the_literals_and_rfc_8259_numbers() {
        for token in ["null", "0", "-0", "12", "1e5", "1.5E-3", "-2.25e+10"] {
            let src = format!(r#"{{"a":{token}}}"#);
            assert!(
                matches!(parse(&src).unwrap().get("a"), Some(Json::Other)),
                "{src}"
            );
        }
        assert!(
            matches!(parse("[true]"), Some(Json::Arr(v)) if matches!(v[..], [Json::Bool(true)]))
        );
        assert!(matches!(parse("false"), Some(Json::Bool(false))));
    }
}
