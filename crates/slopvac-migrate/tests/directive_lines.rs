//! The line a directive finding reports counts every kind of line terminator.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use slopvac_migrate::{RenameTable, rewrite_directives};

#[test]
fn an_unknown_id_is_reported_on_its_line_for_every_terminator() {
    for nl in ["\n", "\r\n", "\r"] {
        let text =
            format!("Intro{nl}{nl}<!-- slopvac-allow: rule=orwell.gone reason=x -->{nl}text{nl}");
        let (out, found) = rewrite_directives(&text, &RenameTable::bundled());
        assert_eq!(out, text, "{nl:?}");
        let lines: Vec<(&str, usize)> = found
            .unknown
            .iter()
            .map(|u| (u.id.as_str(), u.line))
            .collect();
        assert_eq!(lines, vec![("orwell.gone", 3)], "{nl:?}");
    }
}
