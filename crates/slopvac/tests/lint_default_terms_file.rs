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

const RULE: &str = "terms.casing";

/// The rule ids of the findings that `slopvac lint` reports for `doc.md` in a project with the
/// config `config` and the terms file `.slopvac/terms.toml`.
fn findings(config: &str) -> Vec<String> {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("config");
    fs::create_dir(dir.path().join(".slopvac")).expect("dir");
    fs::write(
        dir.path().join(".slopvac/terms.toml"),
        "schema_version = 3\n[[terms]]\nterm = \"HPE Synergy\"\n",
    )
    .expect("terms");
    fs::write(dir.path().join("other.toml"), "schema_version = 3\n").expect("other");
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
    report
        .to_string()
        .matches(RULE)
        .map(|_| RULE.to_owned())
        .collect()
}

#[test]
fn the_default_terms_file_is_read_without_terms_files() {
    assert!(!findings("schema_version = 3\n").is_empty());
}

#[test]
fn a_terms_files_list_replaces_the_default_file() {
    let config = "schema_version = 3\n[terms]\nfiles = [\"other.toml\"]\n";
    assert!(findings(config).is_empty());
}
