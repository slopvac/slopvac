//! The repository's own terms file, `.slopvac/terms.toml`, read through `slopvac lint`: the
//! entries the dogfood fixes added (slopvac-8l4.24.84 and .92) keep their spellings legal
//! and leave the neighbouring misspellings and headings flagged.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::Path;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// The `(rule_id, matched text)` pairs of the findings of `rules` that `slopvac lint` reports
/// for `document` in a project whose only terms file is a copy of the checked-in one. The
/// run must complete: one document in the report and exit 0 or 1, never the incomplete 2.
fn findings(document: &str, rules: &[&str]) -> Vec<(String, String)> {
    let terms = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.slopvac/terms.toml");
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n[terms]\nfiles = [\"terms.toml\"]\n",
    )
    .expect("config");
    fs::copy(&terms, dir.path().join("terms.toml")).expect("the checked-in terms file");
    fs::write(dir.path().join("doc.md"), document).expect("doc");
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args(["lint", "--format", "json", "doc.md"])
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("a JSON report ({e}): {out:?}"));
    let documents = report["documents"].as_array().expect("documents");
    assert_eq!(documents.len(), 1, "{report}");
    assert!(matches!(out.status.code(), Some(0 | 1)), "{report}");
    documents
        .iter()
        .flat_map(|d| d["findings"].as_array().expect("findings"))
        .filter(|f| rules.iter().any(|r| f["rule_id"] == *r))
        .map(|f| {
            (
                f["rule_id"].as_str().expect("rule_id").to_owned(),
                f["matched_text"].as_str().expect("matched_text").to_owned(),
            )
        })
        .collect()
}

/// The matched texts of `found`, in report order.
fn texts(found: &[(String, String)]) -> Vec<&str> {
    found.iter().map(|(_, text)| text.as_str()).collect()
}

#[test]
fn base64_is_the_encoding_name_and_other_casings_stay_flagged() {
    let document = "# Notes\n\nThe encoder writes Base64 and the decoder reads base64.\n\n\
                    The parser reads BASE64 input.\n";
    let found = findings(document, &["core:terms.casing"]);
    assert_eq!(texts(&found), ["BASE64"], "{found:?}");
}

#[test]
fn the_declared_product_headings_pass_and_a_title_case_heading_stays_flagged() {
    let document = "# Notes\n\n## Code Climate\n\nThe report runs nightly.\n\n\
                    ## PyPI Trusted Publishing\n\nThe release job publishes the wheels.\n\n\
                    ## Release Notes For Every Build\n\nThe page lists each change.\n";
    let found = findings(document, &["core:ai-tells-formatting.title-case-heading"]);
    assert_eq!(
        texts(&found),
        ["Release Notes For Every Build"],
        "{found:?}"
    );
}
