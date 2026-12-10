//! The generated code list: one row per error and notice code of the registry and per retired
//! one, read through `code_list`.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(missing_docs, reason = "an integration test crate has no public API")]

use slopvac_cli::messages::{CodeKind, CodeRow, RETIRED, catalogs, code_list};
use slopvac_messages::Kind;

fn row(code: &str) -> Option<CodeRow> {
    code_list().codes.into_iter().find(|r| r.code == code)
}

#[test]
fn every_error_and_notice_code_and_every_retired_one_has_exactly_one_row() {
    let mut expected: Vec<&str> = catalogs()
        .into_iter()
        .flat_map(|(_, entries)| entries.iter())
        .filter(|e| e.kind != Kind::Text)
        .map(|e| e.code)
        .chain(
            RETIRED
                .iter()
                .filter(|r| r.kind != Kind::Text)
                .map(|r| r.code),
        )
        .collect();
    expected.sort_unstable();
    let mut listed: Vec<String> = code_list().codes.into_iter().map(|r| r.code).collect();
    listed.sort_unstable();
    assert_eq!(listed, expected);
}

#[test]
fn the_rows_are_sorted_by_code() {
    let codes: Vec<String> = code_list().codes.into_iter().map(|r| r.code).collect();
    assert!(!codes.is_empty(), "the code list is empty");
    assert!(codes.windows(2).all(|w| w[0] < w[1]), "{codes:?}");
}

#[rstest::rstest]
#[case::sync_error(
    "sync-fetch",
    CodeKind::Error,
    "slopvac-plugins",
    "SyncMessage",
    "A network or registry fetch failed and the source error has no code of its own."
)]
#[case::revocation_notice(
    "revocation-list-stale",
    CodeKind::Notice,
    "slopvac-plugins",
    "TrustMessage",
    "The cached revocation list is past its signed expiry."
)]
#[case::engine_notice(
    "rst-unchecked",
    CodeKind::Notice,
    "slopvac-engine-notices",
    "EngineNotice",
    "The RST converter failed."
)]
fn a_row_takes_its_kind_catalog_source_and_summary_from_its_entry(
    #[case] code: &str,
    #[case] kind: CodeKind,
    #[case] catalog: &str,
    #[case] source: &str,
    #[case] summary: &str,
) {
    let found = row(code);
    assert!(found.is_some(), "`{code}` has no row");
    let found = found.unwrap();
    assert_eq!(found.kind, kind);
    assert_eq!(found.catalog.as_deref(), Some(catalog));
    assert_eq!(found.source.as_deref(), Some(source));
    assert_eq!(found.summary.as_deref(), Some(summary));
    assert!(!found.retired);
}

#[rstest::rstest]
#[case::merged_error("config-invalid-toml")]
#[case::allowed_collision("plugin-category-id-collision")]
fn a_retired_code_has_a_retired_error_row_with_no_entry_fields(#[case] code: &str) {
    let found = row(code);
    assert!(found.is_some(), "`{code}` has no row");
    let found = found.unwrap();
    assert_eq!(found.kind, CodeKind::Error);
    assert!(found.retired);
    assert_eq!(
        (found.catalog, found.source, found.summary),
        (None, None, None)
    );
}

#[rstest::rstest]
#[case::live_text("agents-help-claims-about")]
#[case::retired_text("update-policy-at-path")]
fn a_text_id_has_no_row(#[case] code: &str) {
    assert!(!code_list().codes.is_empty(), "the code list is empty");
    assert_eq!(row(code), None);
}
