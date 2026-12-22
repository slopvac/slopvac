//! The one JSON writer for report-like documents.
//!
//! `serde_json` escapes the C0 controls, the quote and the backslash, and writes
//! every other character as it is. A path, an origin or a locator can still hold
//! characters that change what a terminal or an editor shows: C1 controls, the
//! line and paragraph separators and the bidirectional marks, overrides and
//! isolates. This writer spells each of them as a lowercase `\uXXXX` escape. A
//! JSON parser reads back the exact string, and a terminal shows the escape
//! instead of its effect.

use std::fmt::Write as _;

use serde::Serialize;

/// Whether the writer spells `c` as a `\uXXXX` escape.
const fn is_escaped(c: char) -> bool {
    matches!(
        c,
        '\u{80}'..='\u{9f}'
            | '\u{61c}'
            | '\u{200e}' | '\u{200f}'
            | '\u{2028}' | '\u{2029}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
    )
}

/// Spell the escaped characters of an already serialized JSON document.
///
/// Outside a string, JSON holds only ASCII, so every such character is inside a
/// string and the replacement leaves the document valid.
#[must_use]
pub fn escape(text: String) -> String {
    if !text.chars().any(is_escaped) {
        return text;
    }
    let mut out = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        if is_escaped(c) {
            // Writing to a `String` cannot fail.
            let _ = write!(out, "\\u{:04x}", u32::from(c));
        } else {
            out.push(c);
        }
    }
    out
}

/// Serialize `value` as compact JSON with the escapes of this module.
///
/// # Errors
/// When serialization fails.
pub fn to_string<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
    serde_json::to_string(value).map(escape)
}

/// Serialize `value` as pretty-printed JSON with the escapes of this module.
///
/// # Errors
/// When serialization fails.
pub fn to_string_pretty<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
    serde_json::to_string_pretty(value).map(escape)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOSTILE: &str =
        "a\u{80}\u{9f}\u{61c}\u{200e}\u{200f}\u{2028}\u{2029}\u{202a}\u{202e}\u{2066}\u{2069}b";

    #[test]
    fn every_listed_character_is_escaped_and_reads_back() {
        let text = to_string_pretty(&[HOSTILE]).unwrap();
        assert!(text.is_ascii());
        assert!(text.contains("\\u202e") && text.contains("\\u0080") && text.contains("\\u2069"));
        let back: Vec<String> = serde_json::from_str(&text).unwrap();
        assert_eq!(back, [HOSTILE]);
    }

    #[test]
    fn neighbours_of_the_ranges_stay_as_they_are() {
        let plain = "\u{7f}\u{a0}\u{61b}\u{200d}\u{2027}\u{202f}\u{2065}\u{206a}é";
        let text = to_string(&plain).unwrap();
        assert!(text.contains(&plain[1..]));
        assert_eq!(serde_json::from_str::<String>(&text).unwrap(), plain);
    }
}
