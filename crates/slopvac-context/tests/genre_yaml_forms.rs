//! Forms that the genre reader refuses: a name of a unit variant written as a one-entry map
//! with a null value, or as a numeric index. `slopvac-config` and `genre.schema.json` take the
//! plain name only, so the reader does too. Each refusal is read through `from_yaml`, and
//! carries its code, the plain form to write, and the position of the map.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(missing_docs, reason = "an integration test crate has no public API")]

use rstest::rstest;
use slopvac_context::{Error, GenreSpec};

fn refusal(body: &str) -> Error {
    let text = format!("schema_version: 3\nid: t\n{body}");
    GenreSpec::from_yaml(&text).unwrap_err()
}

fn position(error: &Error) -> Option<(u64, u64)> {
    error.yaml_position()
}

#[rstest]
#[case::signal_kind("detect:\n  signals:\n    - kind: {heading: ~}\n      pattern: x\n", "write a plain name such as `path`, not a map", (5, 13))]
#[case::rule_level("rules:\n  r.a: {error: ~}\n", "write a plain name such as `error`, not a map", (4, 8))]
#[case::category_level("categories:\n  c:\n    severity: {warning: ~}\n", "write a plain name such as `error`, not a map", (5, 15))]
#[case::minimum_severity("categories:\n  c:\n    minimum_severity: {off: ~}\n", "write a plain name such as `error`, not a map", (5, 23))]
#[case::budget_sentinel("categories:\n  c:\n    max_per_100_words: {none: ~}\n", "did not match any variant of untagged enum Budget", (5, 24))]
fn a_map_form_is_refused_and_names_the_plain_form(
    #[case] body: &str,
    #[case] text: &str,
    #[case] at: (u64, u64),
) {
    let error = refusal(body);
    assert_eq!(error.code(), "context-yaml-invalid");
    assert!(error.to_string().contains(text), "{error}");
    assert_eq!(position(&error), Some(at), "{error}");
}

// A derived enum also took a variant's numeric index as the key of the one-entry map. That form
// is in no document and in no schema, so the reader refuses it, as the schema does.

#[rstest]
#[case::signal_kind("detect:\n  signals:\n    - kind: {2: ~}\n      pattern: x\n", (5, 13))]
#[case::rule_level("rules:\n  r.a: {0: ~}\n", (4, 8))]
#[case::category_level("categories:\n  c:\n    severity: {1: ~}\n", (5, 15))]
#[case::budget_sentinel("categories:\n  c:\n    max_per_100_words: {0: ~}\n", (5, 24))]
fn a_numeric_index_map_is_refused(#[case] body: &str, #[case] at: (u64, u64)) {
    let error = refusal(body);
    assert_eq!(error.code(), "context-yaml-invalid");
    assert_eq!(position(&error), Some(at), "{error}");
}
