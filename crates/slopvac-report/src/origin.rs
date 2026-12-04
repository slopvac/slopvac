//! The rendered forms of a finding in a binary host, one that has an `origin`
//! (docs/contract/positions.md, Binary hosts).
//!
//! Its line and column count in the segment text, never in the container, so a format that
//! places a finding by its position in the file gets the text form instead.

use slopvac_model::Finding;

use crate::messages::Line;

/// `text` with `%` as `%25` and `!` as `%21`, so the first `!` of a text form joins the path
/// and the locator.
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '%' => out.push_str("%25"),
            '!' => out.push_str("%21"),
            c => out.push(c),
        }
    }
    out
}

/// The text form `path!locator:line:col` of `finding` in the document at `path`, or `None`
/// when the finding has no origin.
pub(crate) fn text_form(path: &str, finding: &Finding) -> Option<String> {
    let origin = finding.origin.as_ref()?;
    Some(
        Line::BinaryLocation {
            path: encode(path),
            locator: encode(origin.locator().as_str()),
            line: finding.start.line(),
            column: finding.start.column(),
        }
        .to_string(),
    )
}

/// `message` followed by the text form `form`, after one space. Line breaks at the end of
/// `message` go, so the form does not start a line or follow two spaces.
pub(crate) fn with_form(message: &str, form: &str) -> String {
    Line::BinaryMessage {
        message: message.trim_end_matches(['\r', '\n']).to_owned(),
        location: form.to_owned(),
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::encode;

    #[test]
    fn encode_escapes_only_percent_and_bang() {
        assert_eq!(encode("a!b%c:d#e[f]"), "a%21b%25c:d#e[f]");
        assert_eq!(encode("%21"), "%2521");
    }
}
