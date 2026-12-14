//! The code tables of policies.md section 3.5 against the message registry. Each table between
//! its `codes:` markers lists exactly the codes of the enums it names, less an exclusion list
//! with a reason for each code.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(missing_docs, reason = "an integration test crate has no public API")]

#[path = "../../slopvac-plugins/tests/doc_blocks/mod.rs"]
mod doc_blocks;

use std::collections::BTreeSet;

use doc_blocks::{Section, codes_in, scan};
use rstest::rstest;
use slopvac_cli::messages::catalogs;
use slopvac_messages::Kind;

const POLICIES: &str = include_str!("../../../docs/contract/policies.md");

const SECTION_3_5: Section = Section {
    level: 3,
    title: "3.5 Error codes",
    prefix: "codes",
    label: "section 3.5",
    indents: &["", "  "],
};

/// An enum of the registry: the catalog that lists it and its name in each entry key.
type Source = (&'static str, &'static str);

const ENGINE_NOTICE: Source = ("slopvac-engine-notices", "EngineNotice");
const SYNC_MESSAGE: Source = ("slopvac-plugins", "SyncMessage");
const TRUST_MESSAGE: Source = ("slopvac-plugins", "TrustMessage");
const RUN_ERROR: Source = ("slopvac-plugins", "RunError");
const HOST_MESSAGE: Source = ("slopvac-plugins", "HostMessage");
const SEARCH_NOTICE: Source = ("slopvac-plugins", "SearchNotice");
const PACK_MESSAGE: Source = ("slopvac-plugin-loader", "PackMessage");
const RULE_CATALOG_NOTICE: Source = ("rule catalog notices", "RuleCatalogNotice");
const AUTHOR_TEXT: Source = ("plugin authoring", "AuthorText");

const CONFIG_TEXT: Source = ("slopvac-config-text", "ConfigText");

/// The `ConfigText` notice codes that the lint-notice table lists.
const CONFIG_TEXT_SUBSET: &[&str] = &["config-renamed-rule"];

/// The `AuthorText` notice codes that the lint-notice table lists.
const AUTHOR_TEXT_SUBSET: &[&str] = &["plugin-test-no-rules"];

/// Engine notices that the lint-notice table leaves out, with the reason.
const LINT_NOTICE_EXCLUDED: &[(&str, &str)] = &[
    (
        "extract-unsupported",
        "described in the extraction bullet of 3.5",
    ),
    (
        "extract-malformed",
        "described in the extraction bullet of 3.5",
    ),
    (
        "extract-budget",
        "described in the extraction bullet of 3.5",
    ),
    (
        "extract-output-invalid",
        "described in the extraction bullet of 3.5",
    ),
    (
        "binary-no-source",
        "defined in plugin-protocol.md section 10",
    ),
    (
        "binary-format-mismatch",
        "defined in plugin-protocol.md section 10",
    ),
    (
        "binary-format-ambiguous",
        "defined in plugin-protocol.md section 10",
    ),
    (
        "binary-encrypted",
        "defined in plugin-protocol.md section 10",
    ),
    (
        "binary-input-declined",
        "defined in plugin-protocol.md section 10",
    ),
    (
        "comment-rules-not-run",
        "an info notice that the exit 2 bullet of 3.5 describes",
    ),
];

/// Sync and trust codes that the sync-trust table leaves out, with the reason.
const SYNC_TRUST_EXCLUDED: &[(&str, &str)] = &[
    (
        "unsupported-on-windows",
        "emitted only on native Windows, which 3.0 does not support",
    ),
    (
        "revocation-list-missing",
        "a notice that the paragraph after the table describes",
    ),
    (
        "revocation-list-stale",
        "a notice that the paragraph after the table describes",
    ),
];

/// The `PackMessage` codes that the sync-trust table lists.
const PACK_MESSAGE_SUBSET: &[&str] = &[
    "plugin-manifest-mismatch",
    "plugin-api-unsupported",
    "plugin-tampered",
    "plugin-store-unreadable",
    "plugin-too-large",
    "plugin-file-not-text",
];

/// The `RunError` codes that the sync-trust table lists.
const RUN_ERROR_SUBSET: &[&str] = &[
    "plugins-trust-inputs-failed",
    "plugins-store-failed",
    "plugins-setup-failed",
    "index-unknown",
    "lock-provenance-downgrade",
    "plugins-add-no-config",
    "plugins-add-inherited",
    "plugins-config-write-failed",
    "plugins-add-source-unsupported",
    "plugins-add-no-version",
    "plugins-add-not-listed",
    "plugins-add-namespace-ambiguous",
    "plugins-add-listing-conflict",
    "plugins-add-index-incomplete",
];

/// The `HostMessage` codes that section 3.5 lists. Their rows are in plugin-protocol.md
/// section 10.
const HOST_MESSAGE_SUBSET: &[&str] = &[];

/// The error and notice codes of `source`, in registry order.
fn codes_of((catalog, name): Source) -> Vec<&'static str> {
    let prefix = format!("{name}::");
    catalogs()
        .into_iter()
        .filter(|(c, _)| *c == catalog)
        .flat_map(|(_, entries)| entries.iter())
        .filter(|e| e.kind != Kind::Text && e.key.starts_with(&prefix))
        .map(|e| e.code)
        .collect()
}

/// The codes of the rows of the real block `block`.
fn rows_of(block: &str) -> Vec<String> {
    let rows = codes_in(POLICIES, &SECTION_3_5, block);
    assert!(rows.is_ok(), "{rows:?}");
    rows.unwrap()
}

/// What differs between the rows of `block` and the codes it must list: each `(code, source
/// name)` pair the table needs.
fn differences(block: &str, expected: &[(&'static str, &'static str)]) -> Vec<String> {
    let rows = rows_of(block);
    let mut problems = Vec::new();
    let mut seen = BTreeSet::new();
    for code in &rows {
        if !seen.insert(code.as_str()) {
            problems.push(format!("`{code}` has two rows in the `{block}` table"));
        }
    }
    for (code, source) in expected {
        if !rows.iter().any(|r| r == code) {
            problems.push(format!(
                "`{code}` is registered in {source} but has no row in policies.md section 3.5"
            ));
        }
    }
    for code in &rows {
        if !expected.iter().any(|(c, _)| c == code) {
            problems.push(format!(
                "`{code}` has a row in the `{block}` table but is not in its code set"
            ));
        }
    }
    problems
}

/// The codes of `source`, less `excluded`, each with the source name.
fn whole(source: Source, excluded: &[(&str, &str)]) -> Vec<(&'static str, &'static str)> {
    codes_of(source)
        .into_iter()
        .filter(|code| !excluded.iter().any(|(c, _)| c == code))
        .map(|code| (code, source.1))
        .collect()
}

/// The codes of `subset`, each with the source name. A code that `source` does not define is
/// kept, so the table check reports it.
fn subset(source: Source, subset: &[&'static str]) -> Vec<(&'static str, &'static str)> {
    subset.iter().map(|&code| (code, source.1)).collect()
}

#[test]
fn the_section_has_no_table_row_outside_the_blocks() {
    let found = scan(POLICIES, &SECTION_3_5);
    assert!(found.is_ok(), "{found:?}");
    assert_eq!(found.unwrap().stray, Vec::<String>::new());
}

#[test]
fn the_lint_notice_table_lists_every_engine_notice() {
    let mut expected = whole(ENGINE_NOTICE, LINT_NOTICE_EXCLUDED);
    expected.extend(whole(RULE_CATALOG_NOTICE, LINT_NOTICE_EXCLUDED));
    expected.extend(subset(AUTHOR_TEXT, AUTHOR_TEXT_SUBSET));
    expected.extend(subset(CONFIG_TEXT, CONFIG_TEXT_SUBSET));
    assert_eq!(differences("lint-notices", &expected), Vec::<String>::new());
}

#[test]
fn the_sync_table_lists_every_sync_and_trust_code() {
    let mut expected = whole(SYNC_MESSAGE, SYNC_TRUST_EXCLUDED);
    expected.extend(whole(TRUST_MESSAGE, SYNC_TRUST_EXCLUDED));
    expected.extend(subset(PACK_MESSAGE, PACK_MESSAGE_SUBSET));
    expected.extend(subset(RUN_ERROR, RUN_ERROR_SUBSET));
    expected.extend(subset(HOST_MESSAGE, HOST_MESSAGE_SUBSET));
    expected.extend(whole(SEARCH_NOTICE, &[]));
    assert_eq!(differences("sync-trust", &expected), Vec::<String>::new());
}

#[rstest]
#[case::pack_message(PACK_MESSAGE, PACK_MESSAGE_SUBSET)]
#[case::run_error(RUN_ERROR, RUN_ERROR_SUBSET)]
#[case::author_text(AUTHOR_TEXT, AUTHOR_TEXT_SUBSET)]
#[case::config_text(CONFIG_TEXT, CONFIG_TEXT_SUBSET)]
fn every_code_of_a_subset_list_is_defined_by_its_enum(
    #[case] source: Source,
    #[case] listed: &[&str],
) {
    let defined = codes_of(source);
    let unknown: Vec<&str> = listed
        .iter()
        .copied()
        .filter(|code| !defined.contains(code))
        .collect();
    assert_eq!(unknown, Vec::<&str>::new(), "{}", source.1);
}

#[test]
fn no_host_message_code_has_a_row_in_section_3_5() {
    assert_eq!(HOST_MESSAGE_SUBSET, &[] as &[&str]);
    let host = codes_of(HOST_MESSAGE);
    assert!(!host.is_empty(), "HostMessage defines no code");
    let mut rows = rows_of("lint-notices");
    rows.extend(rows_of("sync-trust"));
    let listed: Vec<&String> = rows.iter().filter(|r| host.contains(&r.as_str())).collect();
    assert_eq!(listed, Vec::<&String>::new());
}

#[rstest]
#[case::lint_notices("lint-notices", &[ENGINE_NOTICE, RULE_CATALOG_NOTICE], LINT_NOTICE_EXCLUDED)]
#[case::sync_trust("sync-trust", &[SYNC_MESSAGE, TRUST_MESSAGE], SYNC_TRUST_EXCLUDED)]
fn an_excluded_code_is_defined_by_its_enums_and_has_no_row(
    #[case] block: &str,
    #[case] sources: &[Source],
    #[case] excluded: &[(&str, &str)],
) {
    let defined: Vec<&str> = sources.iter().flat_map(|&s| codes_of(s)).collect();
    let rows = rows_of(block);
    assert!(!rows.is_empty(), "the `{block}` table has no rows");
    let mut problems = Vec::new();
    for (code, reason) in excluded {
        if reason.is_empty() {
            problems.push(format!("excluded `{code}` has no reason"));
        }
        if !defined.contains(code) {
            problems.push(format!("excluded `{code}` is not defined"));
        }
        if rows.iter().any(|r| r == code) {
            problems.push(format!("excluded `{code}` has a row"));
        }
    }
    assert_eq!(problems, Vec::<String>::new());
}

mod reader {
    use super::*;

    /// A document whose section 3.5 holds `body`.
    fn doc(body: &str) -> String {
        format!("# P\n\n### 3.5 Error codes\n\nText.\n{body}### 3.6 Next\n| x | y |\n")
    }

    /// A marked table at `indent` with a header, a separator and one row per code.
    fn table(indent: &str, codes: &[&str]) -> String {
        let rows = codes
            .iter()
            .map(|code| [indent, "| `", code, "` | m |\n"].concat())
            .collect::<String>();
        format!(
            "{indent}<!-- codes:t begin -->\n{indent}| Code | Meaning |\n{indent}| --- | --- |\n\
             {rows}{indent}<!-- codes:t end -->\n"
        )
    }

    fn codes(doc: &str) -> Result<Vec<String>, String> {
        codes_in(doc, &SECTION_3_5, "t")
    }

    #[rstest]
    #[case::unindented("")]
    #[case::in_a_list_item("  ")]
    fn a_block_gives_the_code_of_each_row(#[case] indent: &str) {
        let doc = doc(&format!(
            "- Item:\n\n{}",
            table(indent, &["a-code", "b-code"])
        ));
        assert_eq!(
            codes(&doc),
            Ok(vec!["a-code".to_owned(), "b-code".to_owned()])
        );
    }

    #[rstest]
    #[case::none_in_a_list_item("  ", "")]
    #[case::one_space("  ", " ")]
    #[case::three_spaces("  ", "   ")]
    #[case::four_spaces("  ", "    ")]
    #[case::tab("  ", "\t")]
    #[case::two_spaces_in_an_unindented_block("", "  ")]
    fn a_row_with_another_indent_than_its_markers_is_refused(
        #[case] indent: &str,
        #[case] row: &str,
    ) {
        let table = table(indent, &["a-code"]).replacen(
            &format!("{indent}| `a-code` |"),
            &format!("{row}| `a-code` |"),
            1,
        );
        let found = codes(&doc(&table));
        assert!(found.is_err(), "{found:?}");
    }

    #[rstest]
    #[case::one_space(" ")]
    #[case::three_spaces("   ")]
    #[case::four_spaces("    ")]
    #[case::tab("\t")]
    fn a_marker_with_another_indent_is_refused(#[case] indent: &str) {
        let found = codes(&doc(&table(indent, &["a-code"])));
        assert!(found.is_err(), "{found:?}");
    }

    #[rstest]
    #[case::before("| `stray` | m |\n", "", "| `stray` | m |")]
    #[case::after("", "| `stray` | m |\n", "| `stray` | m |")]
    #[case::indented_after("", "  | `stray` | m |\n", "  | `stray` | m |")]
    fn a_row_outside_the_blocks_is_reported(
        #[case] before: &str,
        #[case] after: &str,
        #[case] stray: &str,
    ) {
        let doc = doc(&format!("{before}{}{after}", table("", &["a-code"])));
        let found = scan(&doc, &SECTION_3_5);
        assert!(found.is_ok(), "{found:?}");
        assert_eq!(found.unwrap().stray, vec![stray.to_owned()]);
    }

    #[test]
    fn a_row_in_a_fence_outside_the_blocks_is_not_a_row() {
        let doc = doc(&format!(
            "```md\n| `fenced` | m |\n<!-- codes:t begin -->\n```\n{}",
            table("", &["a-code"])
        ));
        let found = scan(&doc, &SECTION_3_5);
        assert!(found.is_ok(), "{found:?}");
        assert_eq!(found.unwrap().stray, Vec::<String>::new());
        assert_eq!(codes(&doc), Ok(vec!["a-code".to_owned()]));
    }

    #[test]
    fn a_fenced_row_inside_a_block_is_refused() {
        let table = table("", &["a-code"]).replacen(
            "<!-- codes:t end -->",
            "```text\n| `fenced` | m |\n```\n<!-- codes:t end -->",
            1,
        );
        let found = codes(&doc(&table));
        assert!(found.is_err(), "{found:?}");
    }

    #[rstest]
    #[case::missing("", "`t` needs exactly one block, found 0")]
    #[case::twice(
        "<!-- codes:t begin -->\n| Code | M |\n| --- | --- |\n| `a` | m |\n<!-- codes:t end -->\n\
         <!-- codes:t begin -->\n| Code | M |\n| --- | --- |\n| `b` | m |\n<!-- codes:t end -->\n",
        "`t` needs exactly one block, found 2"
    )]
    fn a_missing_or_repeated_block_is_refused(#[case] body: &str, #[case] error: &str) {
        assert_eq!(codes(&doc(body)), Err(error.to_owned()));
    }

    #[rstest]
    #[case::begin_only("<!-- codes:t begin -->\n| Code | M |\n| --- | --- |\n| `a` | m |\n")]
    #[case::end_only("| Code | M |\n| --- | --- |\n| `a` | m |\n<!-- codes:t end -->\n")]
    #[case::other_end(
        "<!-- codes:t begin -->\n| Code | M |\n| --- | --- |\n| `a` | m |\n<!-- codes:u end -->\n"
    )]
    #[case::trailing_space("<!-- codes:t begin --> \n| `a` | m |\n<!-- codes:t end -->\n")]
    #[case::two_on_a_line(
        "<!-- codes:u begin --><!-- codes:t begin -->\n| `a` | m |\n<!-- codes:t end -->\n"
    )]
    fn a_loose_or_unbalanced_marker_is_refused(#[case] body: &str) {
        let found = codes(&doc(body));
        assert!(found.is_err(), "{found:?}");
    }

    #[rstest]
    #[case::nothing("<!-- codes:t begin -->\n<!-- codes:t end -->\n")]
    #[case::header_only(
        "<!-- codes:t begin -->\n| Code | M |\n| --- | --- |\n<!-- codes:t end -->\n"
    )]
    fn an_empty_block_is_refused(#[case] body: &str) {
        let found = codes(&doc(body));
        assert!(found.is_err(), "{found:?}");
    }

    #[test]
    fn a_block_outside_the_section_is_refused() {
        let doc = format!(
            "# P\n\n### 3.4 Before\n{}### 3.5 Error codes\nText.\n",
            table("", &["a-code"])
        );
        let found = codes(&doc);
        assert!(found.is_err(), "{found:?}");
    }
}
