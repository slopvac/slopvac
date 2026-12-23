//! Percent-escaping of a segment locator into the report's `origin.locator` form
//! (lint-report.md, section Locator).

use std::fmt::Write as _;

/// Whether the report escapes `c`: `%`, the controls U+0000 to U+001F and U+007F to U+009F,
/// U+2028, U+2029, the bidirectional marks U+061C, U+200E and U+200F and the bidirectional
/// controls U+202A to U+202E and U+2066 to U+2069.
const fn needs_escape(c: char) -> bool {
    matches!(
        c,
        '%' | '\u{0}'..='\u{1F}'
            | '\u{7F}'..='\u{9F}'
            | '\u{61C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
    )
}

/// The number of code points that [`escape_locator`] writes for `locator`, worked out
/// without building the string.
///
/// ```
/// assert_eq!(slopvac_plugin::binary::escaped_len("a%b"), 5);
/// assert_eq!(slopvac_plugin::binary::escaped_len("\u{2028}"), 9);
/// ```
#[must_use]
pub fn escaped_len(locator: &str) -> usize {
    locator
        .chars()
        .map(|c| if needs_escape(c) { 3 * c.len_utf8() } else { 1 })
        .sum()
}

/// Escape a locator as the report writes it: each escaped character becomes `%XX` for each
/// of its UTF-8 bytes, in uppercase hex, and every other character stays as it is.
///
/// ```
/// assert_eq!(slopvac_plugin::binary::escape_locator("Sheet1!B4"), "Sheet1!B4");
/// assert_eq!(slopvac_plugin::binary::escape_locator("50%"), "50%25");
/// assert_eq!(slopvac_plugin::binary::escape_locator("a\u{2028}b"), "a%E2%80%A8b");
/// ```
#[must_use]
pub fn escape_locator(locator: &str) -> String {
    let mut out = String::with_capacity(locator.len());
    let mut buf = [0_u8; 4];
    for c in locator.chars() {
        if needs_escape(c) {
            for byte in c.encode_utf8(&mut buf).bytes() {
                push_hex(&mut out, byte);
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[expect(
    clippy::let_underscore_must_use,
    reason = "writing into a String cannot fail"
)]
fn push_hex(out: &mut String, byte: u8) {
    let _ = write!(out, "%{byte:02X}");
}
