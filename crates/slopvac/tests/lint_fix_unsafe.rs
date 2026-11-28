//! `slopvac lint --fix` leaves a file as it is when a fix would write a character that
//! `slopvac-sanitize` treats as unsafe (policies.md 1.8). The term-casing rule takes its
//! replacement from the project's terms file, so a project config reaches that path today.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::fs;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

mod support;

fn slopvac(dir: &std::path::Path) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
}

/// A document that spells the term `Zorb`, which the terms file accepts only as `zorb`.
const DOC: &str = "# Title\n\nWe ship Zorb daily.\n";

/// The term-casing findings of a JSON report, as `(matched text, has a fix)`.
fn casing(json: &str) -> Vec<(String, bool)> {
    let report: Value = serde_json::from_str(json).expect("json report");
    report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["rule_id"] == "core:terms.casing")
        .map(|f| {
            (
                f["matched_text"].as_str().unwrap_or_default().to_owned(),
                f.get("fix").is_some(),
            )
        })
        .collect()
}

/// The term is written as a TOML escape, so the terms file itself stays plain ASCII.
#[rstest]
#[case::a_bidi_override(r"Zor\u202Eb")]
#[case::an_escape(r"Zor\u001Bb")]
fn a_fix_run_leaves_the_file_byte_identical_when_the_term_is_unsafe(#[case] term: &str) {
    let dir = tempfile::tempdir_in(support::neutral_dir()).expect("temp dir");
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\n",
    )
    .expect("config");
    fs::write(
        dir.path().join("terms.toml"),
        format!("schema_version = 3\n\n[[terms]]\nterm = \"{term}\"\nvariants = [\"zorb\"]\n"),
    )
    .expect("terms");
    let doc = dir.path().join("a.md");
    fs::write(&doc, DOC).expect("doc");
    let assert = slopvac(dir.path())
        .args(["lint", "--fix", "--format", "json", "a.md"])
        .assert();
    let output = assert.get_output();
    assert_ne!(output.status.code(), Some(2), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(casing(&stdout), [("Zorb".to_owned(), false)], "{stdout}");
    assert_eq!(fs::read(&doc).expect("read"), DOC.as_bytes());
}
