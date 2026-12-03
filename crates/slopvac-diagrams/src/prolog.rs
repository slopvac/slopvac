//! The XML prolog scan that lets a DOCTYPE without an internal subset through.
//!
//! roxmltree runs with `allow_dtd: false`, so it refuses every DOCTYPE. A DOCTYPE that
//! has only an external identifier, or no identifier, declares nothing in the document,
//! and slopvac never reads an external DTD. [`blank_doctype`] replaces such a DOCTYPE
//! with spaces, so the parse sees no DTD and every byte offset stays the same. An
//! entity that only the external DTD would declare stays undefined, and the parse
//! refuses its reference.
//!
//! The scan fails closed. It blanks a DOCTYPE only when every token in it matches the
//! XML 1.0 (Fifth Edition) grammar: the root name matches `Name` (production 5), a
//! public identifier holds only `PubidChar` (production 13), every character is a
//! `Char` (production 2) and the keywords are in upper case. A DOCTYPE with an
//! internal subset, a second DOCTYPE, a DOCTYPE after the root element and anything the
//! scan cannot read stay in the text, and the parse refuses them.

use std::borrow::Cow;
use std::ops::Range;

const BOM: char = '\u{feff}';

/// `src` with its DOCTYPE replaced by spaces, when the prolog holds one without an
/// internal subset. Otherwise `src` unchanged.
pub(crate) fn blank_doctype(src: &str) -> Cow<'_, str> {
    let Some(span) = skippable_doctype(src) else {
        return Cow::Borrowed(src);
    };
    // The span starts at `<` and ends after `>`, so both ends are character boundaries.
    match (src.get(..span.start), src.get(span.end..)) {
        (Some(before), Some(after)) => {
            let mut out = String::with_capacity(src.len());
            out.push_str(before);
            out.extend(std::iter::repeat_n(' ', span.len()));
            out.push_str(after);
            Cow::Owned(out)
        }
        _ => Cow::Borrowed(src),
    }
}

/// The byte range of the first DOCTYPE in the prolog, when it has no internal subset
/// and every token in it is valid XML.
fn skippable_doctype(src: &str) -> Option<Range<usize>> {
    let mut rest = src.strip_prefix(BOM).unwrap_or(src);
    loop {
        rest = skip_space(rest);
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after_marker(after, "-->")?;
        } else if let Some(after) = rest.strip_prefix("<?") {
            rest = after_marker(after, "?>")?;
        } else {
            // The keyword is case-sensitive: `<!doctype` is not a DOCTYPE.
            let after = rest.strip_prefix("<!DOCTYPE")?;
            let start = src.len() - rest.len();
            let end = src.len() - doctype_end(after)?.len();
            let doctype = src.get(start..end)?;
            // Each token check above admits only `Char`s. This check states the rule for
            // the whole span, so a later change to a token check cannot widen it.
            return doctype.chars().all(is_char).then_some(start..end);
        }
    }
}

/// The text after a DOCTYPE of the form `S Name (S ExternalID)? S? '>'`, read from just
/// after the `<!DOCTYPE` keyword. `None` for an internal subset or any other form.
///
/// `ExternalID` (production 75) is `'SYSTEM' S SystemLiteral | 'PUBLIC' S PubidLiteral S SystemLiteral`.
/// Both keywords are case-sensitive.
fn doctype_end(rest: &str) -> Option<&str> {
    let after_name = name(required_space(rest)?)?;
    let mut rest = skip_space(after_name);
    if rest.len() < after_name.len() {
        if let Some(after) = rest.strip_prefix("SYSTEM") {
            rest = skip_space(literal(required_space(after)?, is_char)?);
        } else if let Some(after) = rest.strip_prefix("PUBLIC") {
            let after_public = literal(required_space(after)?, is_pubid_char)?;
            rest = skip_space(literal(required_space(after_public)?, is_char)?);
        }
    }
    rest.strip_prefix('>')
}

/// `S` (production 3): `(#x20 | #x9 | #xD | #xA)+`.
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

fn skip_space(rest: &str) -> &str {
    rest.trim_start_matches(is_space)
}

/// The text after at least one whitespace character, or `None` when `rest` does not
/// start with one.
fn required_space(rest: &str) -> Option<&str> {
    let after = skip_space(rest);
    (after.len() < rest.len()).then_some(after)
}

/// The text after a `Name` (production 5), which is `NameStartChar (NameChar)*`. `None` when `rest`
/// does not start with a `NameStartChar`.
fn name(rest: &str) -> Option<&str> {
    let after_first = rest.strip_prefix(is_name_start_char)?;
    Some(after_first.trim_start_matches(is_name_char))
}

/// The text after a literal quoted with `"` or `'` whose content passes `allowed`.
/// `SystemLiteral` (production 11) admits any `Char` but the quote, so it may hold `[` and `>`.
/// `PubidLiteral` (production 12) admits only `PubidChar`.
fn literal(rest: &str, allowed: fn(char) -> bool) -> Option<&str> {
    let quote = rest.chars().next().filter(|&c| c == '"' || c == '\'')?;
    let body = rest.get(quote.len_utf8()..)?;
    let (content, after) = body.split_once(quote)?;
    content.chars().all(allowed).then_some(after)
}

/// `Char` (production 2): `#x9 | #xA | #xD | [#x20-#xD7FF] | [#xE000-#xFFFD] | [#x10000-#x10FFFF]`.
/// A Rust `char` is never a surrogate, so the gap at `#xD800-#xDFFF` needs no check.
fn is_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{fffd}' | '\u{10000}'..)
}

/// `NameStartChar` (production 4).
fn is_name_start_char(c: char) -> bool {
    matches!(c,
        ':' | 'A'..='Z' | '_' | 'a'..='z'
        | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}' | '\u{f8}'..='\u{2ff}'
        | '\u{370}'..='\u{37d}' | '\u{37f}'..='\u{1fff}' | '\u{200c}'..='\u{200d}'
        | '\u{2070}'..='\u{218f}' | '\u{2c00}'..='\u{2fef}' | '\u{3001}'..='\u{d7ff}'
        | '\u{f900}'..='\u{fdcf}' | '\u{fdf0}'..='\u{fffd}' | '\u{10000}'..='\u{effff}')
}

/// `NameChar` (production 4a): `NameStartChar | "-" | "." | [0-9] | #xB7 | [#x0300-#x036F] |
/// [#x203F-#x2040]`.
fn is_name_char(c: char) -> bool {
    is_name_start_char(c)
        || matches!(c,
            '-' | '.' | '0'..='9' | '\u{b7}' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}')
}

/// `PubidChar` (production 13): `#x20 | #xD | #xA | [a-zA-Z0-9] | [-'()+,./:=?;!*#@$_%]`.
fn is_pubid_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, ' ' | '\r' | '\n') || "-'()+,./:=?;!*#@$_%".contains(c)
}

/// The text after the first `marker` in `rest`.
fn after_marker<'a>(rest: &'a str, marker: &str) -> Option<&'a str> {
    rest.split_once(marker).map(|(_, after)| after)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Boundary values on either side of each range in the `Char` production (2).
    #[test]
    fn char_matches_production_2_at_its_bounds() {
        for c in [
            '\t',
            '\n',
            '\r',
            ' ',
            '\u{d7ff}',
            '\u{e000}',
            '\u{fffd}',
            '\u{10000}',
            '\u{10ffff}',
        ] {
            assert!(is_char(c), "{:#x}", u32::from(c));
        }
        for c in ['\0', '\u{8}', '\u{b}', '\u{1f}', '\u{fffe}', '\u{ffff}'] {
            assert!(!is_char(c), "{:#x}", u32::from(c));
        }
    }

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

    #[test]
    fn a_rejected_doctype_is_left_in_the_text() {
        for src in [
            "<!DOCTYPE 1m><m/>",
            "<!DOCTYPE m PUBLIC \"[\" \"s\"><m/>",
            "<!doctype m><m/>",
        ] {
            assert!(
                matches!(blank_doctype(src), Cow::Borrowed(s) if s == src),
                "{src}"
            );
        }
    }

    #[test]
    fn a_valid_doctype_is_blanked_to_the_same_length() {
        let src = "\u{feff}<!DOCTYPE m SYSTEM \"d\u{e9}[>].dtd\"><m/>";
        let out = blank_doctype(src);
        assert_eq!(out.len(), src.len());
        assert!(out.ends_with("<m/>") && !out.contains("DOCTYPE"));
    }
}
