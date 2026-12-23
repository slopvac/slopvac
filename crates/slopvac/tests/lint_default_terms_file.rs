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

/// The messages of the `terms.casing` findings `slopvac lint` reports for `doc.md` in a project
/// with the config `config`, the default terms file `.slopvac/terms.toml` (term `HPE Synergy`)
/// and the file `other.toml` (term `Acme`). The document miscases both terms. The run must
/// complete: one document in the report and exit 0 or 1, never the incomplete exit 2.
fn casing_findings(config: &str) -> Vec<String> {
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
        "# Notes\n\nWe run hpe synergy from ACME here.\n",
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
        .map(|f| f["message"].as_str().expect("message").to_owned())
        .collect()
}

/// Whether `messages` is one finding that names `term`.
fn only_names(messages: &[String], term: &str) -> bool {
    matches!(messages, [one] if one.contains(term))
}

#[test]
fn the_default_terms_file_is_read_without_terms_files() {
    let found = casing_findings("schema_version = 3\n");
    assert!(only_names(&found, "HPE Synergy"), "{found:?}");
}

#[test]
fn a_terms_files_list_replaces_the_default_file() {
    let config = "schema_version = 3\n[terms]\nfiles = [\"other.toml\"]\n";
    let found = casing_findings(config);
    assert!(only_names(&found, "Acme"), "{found:?}");
}

#[test]
fn an_empty_terms_files_list_reads_no_terms_file() {
    let found = casing_findings("schema_version = 3\n[terms]\nfiles = []\n");
    assert!(found.is_empty(), "{found:?}");
}

/// A default terms file that exists but cannot be reached is a read failure, not a missing
/// file: lint stops with the coded `terms-io` diagnostic instead of linting without the terms.
#[cfg(unix)]
#[test]
fn an_unreadable_default_terms_file_is_reported_not_skipped() {
    use std::os::unix::fs::PermissionsExt;

    if rustix::process::geteuid().is_root() {
        eprintln!("skipped: root traverses a mode 000 directory");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("config");
    let slopvac = dir.path().join(".slopvac");
    fs::create_dir(&slopvac).expect("dir");
    fs::write(
        slopvac.join("terms.toml"),
        "schema_version = 3\n[[terms]]\nterm = \"HPE Synergy\"\n",
    )
    .expect("terms");
    fs::write(
        dir.path().join("doc.md"),
        "# Notes\n\nWe run hpe synergy here.\n",
    )
    .expect("doc");
    fs::set_permissions(&slopvac, fs::Permissions::from_mode(0o000)).expect("chmod");
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args(["lint", "--format", "json", "doc.md"])
        .output()
        .expect("run");
    fs::set_permissions(&slopvac, fs::Permissions::from_mode(0o755)).expect("restore");
    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(2), "{shown}");
    assert!(shown.contains("terms-io"), "{shown}");
}
