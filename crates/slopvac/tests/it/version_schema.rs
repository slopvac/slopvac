//! The real output of `slopvac --version --json` validates against the published
//! `schemas/v3/version.schema.json`, with and without an update notice, and a document that
//! breaks the contract does not. A failure here means the binary prints a document that the
//! schema, and so the reader in `slopvac self update`, does not describe.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use crate::support;
use slopvac_fs::fork_fence::FencedCommand as _;

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

fn validator() -> jsonschema::Validator {
    support::published_validator("version.schema.json")
}

fn errors(document: &Value) -> Vec<String> {
    validator()
        .iter_errors(document)
        .map(|e| format!("{}: {e}", e.instance_path()))
        .collect()
}

/// `slopvac` with the variables that switch the update notice off removed.
fn slopvac(cache: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_slopvac"));
    for var in [
        "CI",
        "NO_UPDATE_NOTIFIER",
        "SLOPVAC_NO_UPDATE_CHECK",
        "DO_NOT_TRACK",
        "SLOPVAC_OFFLINE",
    ] {
        cmd.env_remove(var);
    }
    cmd.env("SLOPVAC_CACHE_DIR", cache);
    cmd
}

fn run(cmd: &mut Command) -> Value {
    let out = cmd.output_fenced().expect("run slopvac");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    serde_json::from_slice(&out.stdout).expect("stdout is one JSON document")
}

#[test]
fn the_document_the_binary_prints_offline_validates() {
    let cache = tempfile::tempdir().expect("tempdir");
    let document = run(slopvac(cache.path()).args(["--offline", "--version", "--json"]));
    let errors = errors(&document);
    assert!(errors.is_empty(), "{errors:#?}\n{document}");
}

#[test]
fn the_document_the_binary_prints_with_an_update_notice_validates() {
    let cache = tempfile::tempdir().expect("tempdir");
    fs::write(
        cache.path().join("update-check.json"),
        r#"{"checked_at":4102444800,"latest":"99.0.0"}"#,
    )
    .expect("write cache");
    let document = run(slopvac(cache.path()).args(["--version", "--json"]));
    assert_eq!(
        document["notices"][0]["x-latest"], "99.0.0",
        "the cached release shows as a notice: {document}"
    );
    let errors = errors(&document);
    assert!(errors.is_empty(), "{errors:#?}\n{document}");
}

#[test]
fn a_document_without_schema_version_does_not_validate() {
    let cache = tempfile::tempdir().expect("tempdir");
    let mut document = run(slopvac(cache.path()).args(["--offline", "--version", "--json"]));
    document
        .as_object_mut()
        .expect("the document is an object")
        .remove("schema_version");
    assert_eq!(
        errors(&document),
        [r#": "schema_version" is a required property"#]
    );
}
