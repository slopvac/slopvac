//! The check that lets a DOCTYPE without an internal subset through.
//!
//! A DOCTYPE that has only an external identifier, or no identifier, declares nothing in
//! the part, and the reader never reads an external DTD, so such a DOCTYPE is skipped. An
//! entity that only the external DTD would declare stays undefined, and the reader refuses
//! its reference.
//!
//! The check fails closed. It admits the markup `quick-xml` read as one DOCTYPE only when
//! all of it matches `'<!DOCTYPE' S Name (S ExternalID)? S? '>'` of XML 1.0 (Fifth
//! Edition): the keywords are in upper case, the root name matches `Name` (production 5),
//! a public identifier holds only `PubidChar` (production 13) and every character is a
//! `Char` (production 2). Outside a quoted literal this grammar admits no `[`, so an
//! internal subset is never admitted, even one that `quick-xml` finds after a literal
//! holding `[` or `]>`. The token checks are copied from `slopvac-diagrams`
//! (`src/prolog.rs`), which applies the same rule to draw.io. The check reads each byte
//! once.

use super::is_xml_char;

/// Whether `markup`, the whole of one DOCTYPE from `<!` to `>`, has no internal subset and
/// every token in it is valid XML.
pub(super) fn skippable(markup: &str) -> bool {
    markup
        .strip_prefix("<!DOCTYPE")
        .and_then(doctype_end)
        .is_some_and(str::is_empty)
        && markup.chars().all(is_xml_char)
}

/// The text after a DOCTYPE of the form `S Name (S ExternalID)? S? '>'`, read from just
/// after the `<!DOCTYPE` keyword. `None` for an internal subset or any other form.
///
/// `ExternalID` (production 75) is `'SYSTEM' S SystemLiteral | 'PUBLIC' S PubidLiteral S
/// SystemLiteral`. Both keywords are case-sensitive.
fn doctype_end(rest: &str) -> Option<&str> {
    let after_name = name(required_space(rest)?)?;
    let mut rest = skip_space(after_name);
    if rest.len() < after_name.len() {
        if let Some(after) = rest.strip_prefix("SYSTEM") {
            rest = skip_space(literal(required_space(after)?, is_xml_char)?);
        } else if let Some(after) = rest.strip_prefix("PUBLIC") {
            let after_public = literal(required_space(after)?, is_pubid_char)?;
            rest = skip_space(literal(required_space(after_public)?, is_xml_char)?);
        }
    }
    rest.strip_prefix('>')
}

/// `S` (production 3): `(#x20 | #x9 | #xD | #xA)+`.
const fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

fn skip_space(rest: &str) -> &str {
    rest.trim_start_matches(is_space)
}

/// The text after at least one whitespace character, or `None` when `rest` does not start
/// with one.
fn required_space(rest: &str) -> Option<&str> {
    let after = skip_space(rest);
    (after.len() < rest.len()).then_some(after)
}

/// The text after a `Name` (production 5), which is `NameStartChar (NameChar)*`. `None`
/// when `rest` does not start with a `NameStartChar`.
fn name(rest: &str) -> Option<&str> {
    let after_first = rest.strip_prefix(is_name_start_char)?;
    Some(after_first.trim_start_matches(is_name_char))
}

/// The text after a literal quoted with `"` or `'` whose content passes `allowed`.
/// `SystemLiteral` (production 11) admits any `Char` but the quote, so it may hold `[` and
/// `>`. `PubidLiteral` (production 12) admits only `PubidChar`.
fn literal(rest: &str, allowed: fn(char) -> bool) -> Option<&str> {
    let quote = rest.chars().next().filter(|&c| c == '"' || c == '\'')?;
    let body = rest.get(quote.len_utf8()..)?;
    let (content, after) = body.split_once(quote)?;
    content.chars().all(allowed).then_some(after)
}

/// `NameStartChar` (production 4).
const fn is_name_start_char(c: char) -> bool {
    matches!(c,
        ':' | 'A'..='Z' | '_' | 'a'..='z'
        | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}' | '\u{f8}'..='\u{2ff}'
        | '\u{370}'..='\u{37d}' | '\u{37f}'..='\u{1fff}' | '\u{200c}'..='\u{200d}'
        | '\u{2070}'..='\u{218f}' | '\u{2c00}'..='\u{2fef}' | '\u{3001}'..='\u{d7ff}'
        | '\u{f900}'..='\u{fdcf}' | '\u{fdf0}'..='\u{fffd}' | '\u{10000}'..='\u{effff}')
}

/// `NameChar` (production 4a): `NameStartChar | "-" | "." | [0-9] | #xB7 |
/// [#x0300-#x036F] | [#x203F-#x2040]`.
const fn is_name_char(c: char) -> bool {
    is_name_start_char(c)
        || matches!(c,
            '-' | '.' | '0'..='9' | '\u{b7}' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}')
}

/// `PubidChar` (production 13): `#x20 | #xD | #xA | [a-zA-Z0-9] | [-'()+,./:=?;!*#@$_%]`.
fn is_pubid_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, ' ' | '\r' | '\n') || "-'()+,./:=?;!*#@$_%".contains(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_start_and_name_chars_match_production_4_and_4a() {
        for c in [':', '_', 'A', 'z', '\u{c0}', '\u{37f}', '\u{effff}'] {
            assert!(is_name_start_char(c), "{:#x}", u32::from(c));
        }
        for c in [
            '0',
            '-',
            '.',
            '\u{b7}',
            '\u{300}',
            '\u{d7}',
            '\u{f7}',
            '\u{37e}',
            '\u{f0000}',
        ] {
            assert!(!is_name_start_char(c), "{:#x}", u32::from(c));
        }
        for c in [
            '0', '9', '-', '.', '\u{b7}', '\u{300}', '\u{36f}', '\u{203f}', '\u{2040}',
        ] {
            assert!(is_name_char(c), "{:#x}", u32::from(c));
        }
        for c in ['%', '[', '>', ' ', '\u{d7}', '\u{2041}'] {
            assert!(!is_name_char(c), "{:#x}", u32::from(c));
        }
    }

    #[test]
    fn pubid_char_matches_production_13() {
        for c in "aZ09 \r\n-'()+,./:=?;!*#@$_%".chars() {
            assert!(is_pubid_char(c), "{c:?}");
        }
        for c in [
            '\t', '"', '[', ']', '<', '>', '&', '{', '\\', '^', '`', '|', '~', '\u{e9}',
        ] {
            assert!(!is_pubid_char(c), "{c:?}");
        }
    }

    /// Text after the closing `>` is not part of the DOCTYPE, so the markup is refused.
    #[test]
    fn markup_past_the_doctype_is_refused() {
        assert!(skippable("<!DOCTYPE a>"));
        assert!(!skippable("<!DOCTYPE a>>"));
        assert!(!skippable("<!DOCTYPE a"));
    }
}
