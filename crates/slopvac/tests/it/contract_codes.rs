//! The code tables of policies.md section 3.5 against the message registry. Each table between
//! its `codes:` markers lists exactly the codes of the enums it names, less an exclusion list
//! with a reason for each code.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

#[path = "../../../slopvac-plugins/tests/doc_blocks/mod.rs"]
mod doc_blocks;

use std::collections::BTreeSet;

use doc_blocks::{Section, codes_in, scan};
use slopvac_cli::messages::catalogs;
use slopvac_messages::Kind;

const POLICIES: &str = include_str!("../../../../docs/contract/policies.md");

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
const PLUGIN_MESSAGE: Source = ("slopvac-plugin-loader", "PackMessage");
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
const PLUGIN_MESSAGE_SUBSET: &[&str] = &[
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
    expected.extend(subset(PLUGIN_MESSAGE, PLUGIN_MESSAGE_SUBSET));
    expected.extend(subset(RUN_ERROR, RUN_ERROR_SUBSET));
    expected.extend(subset(HOST_MESSAGE, HOST_MESSAGE_SUBSET));
    expected.extend(whole(SEARCH_NOTICE, &[]));
    assert_eq!(differences("sync-trust", &expected), Vec::<String>::new());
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
