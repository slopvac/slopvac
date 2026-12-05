//! A genre reference: the genre a document takes, as the lint report names it.
#![allow(missing_docs, reason = "an integration test crate has no public API")]

use rstest::rstest;
use slopvac_model::{GenreRef, GenreResult};

#[rstest]
#[case::core_genre_is_bare("reference", true)]
#[case::plugin_genre_is_qualified("acme:runbook", true)]
#[case::digits_and_hyphens("acme-2:run-book-1", true)]
#[case::empty("", false)]
#[case::empty_plugin(":runbook", false)]
#[case::empty_genre("acme:", false)]
#[case::two_colons("acme:run:book", false)]
#[case::upper_case("Acme:runbook", false)]
#[case::trailing_newline("acme:runbook\n", false)]
fn a_genre_ref_is_a_slug_with_an_optional_plugin_prefix(
    #[case] text: &str,
    #[case] expected: bool,
) {
    assert_eq!(GenreRef::new(text).is_ok(), expected, "{text:?}");
}

#[test]
fn a_report_genre_result_reads_and_writes_a_qualified_plugin_genre() {
    let json = r#"{"id":"acme:runbook","source":"explicit","reasons":[]}"#;
    let result: GenreResult = serde_json::from_str(json).unwrap();
    assert_eq!(result.id.as_str(), "acme:runbook");
    assert_eq!(serde_json::to_string(&result).unwrap(), json);
}

#[test]
fn a_report_genre_result_keeps_a_core_genre_bare() {
    let json = r#"{"id":"reference","source":"default","reasons":[]}"#;
    let result: GenreResult = serde_json::from_str(json).unwrap();
    assert_eq!(serde_json::to_string(&result).unwrap(), json);
}
