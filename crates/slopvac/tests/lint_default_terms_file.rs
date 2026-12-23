//! `.slopvac/terms.toml` is read without a `terms.files` setting (plugins.md, README); a
//! `terms.files` list replaces that default (config.md, section 1.2).
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

const RULE: &str = "core:terms.casing";

/// How many `terms.casing` findings `slopvac lint` reports for `doc.md` in a project with the
/// config `config` and the terms file `.slopvac/terms.toml`. The run must complete: one
/// document in the report and exit 0 or 1, never the incomplete exit 2.
fn casing_findings(config: &str) -> usize {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("config");
    fs::create_dir(dir.path().join(".slopvac")).expect("dir");
    fs::write(
        dir.path().join(".slopvac/terms.toml"),
        "schema_version = 3\n[[terms]]\nterm = \"HPE Synergy\"\n",
    )
    .expect("terms");
    fs::write(
        dir.path().join("other.toml"),
        "schema_version = 3\n[[terms]]\nterm = \"Acme\"\n",
    )
    .expect("other");
    fs::write(
        dir.path().join("doc.md"),
        "# Notes\n\nWe run hpe synergy here.\n",
    )
    .expect("doc");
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
        .filter(|f| f["rule_id"] == RULE)
        .count()
}

#[test]
fn the_default_terms_file_is_read_without_terms_files() {
    assert_eq!(casing_findings("schema_version = 3\n"), 1);
}

#[test]
fn a_terms_files_list_replaces_the_default_file() {
    let config = "schema_version = 3\n[terms]\nfiles = [\"other.toml\"]\n";
    assert_eq!(casing_findings(config), 0);
}

#[test]
fn an_empty_terms_files_list_reads_no_terms_file() {
    assert_eq!(
        casing_findings("schema_version = 3\n[terms]\nfiles = []\n"),
        0
    );
}
