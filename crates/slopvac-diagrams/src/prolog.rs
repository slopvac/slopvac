//! The XML prolog scan that lets a DOCTYPE without an internal subset through.
//!
//! roxmltree runs with `allow_dtd: false`, so it refuses every DOCTYPE. A DOCTYPE that
//! has only an external identifier, or no identifier, declares nothing in the document,
//! and slopvac never reads an external DTD. [`blank_doctype`] replaces such a DOCTYPE
//! with spaces, so the parse sees no DTD and every byte offset stays the same. An
//! entity that only the external DTD would declare stays undefined, and the parse
//! refuses its reference.
//!
//! The scan fails closed. A DOCTYPE with an internal subset, a second DOCTYPE, a DOCTYPE
//! after the root element and anything the scan cannot read stay in the text, and the
//! parse refuses them.

use std::borrow::Cow;
use std::ops::Range;

const BOM: &[u8] = "\u{feff}".as_bytes();

/// `src` with its DOCTYPE replaced by spaces, when the prolog holds one without an
/// internal subset. Otherwise `src` unchanged.
pub(crate) fn blank_doctype(src: &str) -> Cow<'_, str> {
    let Some(span) = skippable_doctype(src.as_bytes()) else {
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

/// The byte range of the first DOCTYPE in the prolog, when it has no internal subset.
fn skippable_doctype(src: &[u8]) -> Option<Range<usize>> {
    let mut rest = src.strip_prefix(BOM).unwrap_or(src);
    loop {
        rest = skip_space(rest);
        if let Some(after) = rest.strip_prefix(b"<!--") {
            rest = after_marker(after, b"-->")?;
        } else if let Some(after) = rest.strip_prefix(b"<?") {
            rest = after_marker(after, b"?>")?;
        } else {
            let after = rest.strip_prefix(b"<!DOCTYPE")?;
            let start = src.len() - rest.len();
            let end = src.len() - doctype_end(after)?.len();
            return Some(start..end);
        }
    }
}

/// The text after a DOCTYPE of the form `S Name (S ExternalID)? S? '>'`, read from just
/// after the `<!DOCTYPE` keyword. `None` for an internal subset or any other form.
fn doctype_end(rest: &[u8]) -> Option<&[u8]> {
    let after_name = name(required_space(rest)?)?;
    let mut rest = skip_space(after_name);
    if rest.len() < after_name.len() {
        if let Some(after) = rest.strip_prefix(b"SYSTEM") {
            rest = skip_space(literal(required_space(after)?)?);
        } else if let Some(after) = rest.strip_prefix(b"PUBLIC") {
            let after_public = literal(required_space(after)?)?;
            rest = skip_space(literal(required_space(after_public)?)?);
        }
    }
    rest.strip_prefix(b">")
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

fn skip_space(rest: &[u8]) -> &[u8] {
    let n = rest.iter().take_while(|&&b| is_space(b)).count();
    rest.get(n..).unwrap_or_default()
}

/// The text after at least one whitespace byte, or `None` when `rest` does not start with one.
fn required_space(rest: &[u8]) -> Option<&[u8]> {
    let after = skip_space(rest);
    (after.len() < rest.len()).then_some(after)
}

/// The text after a non-empty name, which ends at whitespace or a delimiter.
fn name(rest: &[u8]) -> Option<&[u8]> {
    let n = rest
        .iter()
        .take_while(|&&b| !is_space(b) && !matches!(b, b'>' | b'[' | b'"' | b'\'' | b'<'))
        .count();
    if n == 0 { None } else { rest.get(n..) }
}

/// The text after a literal quoted with `"` or `'`. Its content may hold any other byte.
fn literal(rest: &[u8]) -> Option<&[u8]> {
    let (&quote, body) = rest.split_first()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let close = body.iter().position(|&b| b == quote)?;
    body.get(close + 1..)
}

/// The text after the first `marker` in `rest`.
fn after_marker<'a>(rest: &'a [u8], marker: &[u8]) -> Option<&'a [u8]> {
    let at = rest.windows(marker.len()).position(|w| w == marker)?;
    rest.get(at + marker.len()..)
}
