//! `slopvac lint --fix` leaves a file as it is when a fix would write a character that
//! `slopvac-sanitize` treats as unsafe (policies.md 1.8). The term-casing rule takes its
//! replacement from the project's terms file, so a project config reaches that path.
#![allow(
    clippy::expect_used,
    reason = "test code: the shared support module panics on a broken fixture"
)]

use std::error::Error;
use std::fs;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

use crate::support;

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
fn casing(json: &str) -> Result<Vec<(String, bool)>, Box<dyn Error>> {
    let report: Value = serde_json::from_str(json)?;
    Ok(report["documents"][0]["findings"]
        .as_array()
        .ok_or("the report has no findings list")?
        .iter()
        .filter(|f| f["rule_id"] == "core:terms.casing")
        .map(|f| {
            (
                f["matched_text"].as_str().unwrap_or_default().to_owned(),
                f.get("fix").is_some(),
            )
        })
        .collect())
}

/// The test writes the term as a TOML escape, so the terms file itself stays plain ASCII.
#[rstest]
#[case::a_bidi_override(r"Zor\u202Eb")]
#[case::an_escape(r"Zor\u001Bb")]
fn a_fix_run_leaves_the_file_byte_identical_when_the_term_is_unsafe(
    #[case] term: &str,
) -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir_in(support::neutral_dir())?;
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[thresholds]\nmax_warnings = 0\n\n[terms]\nfiles = [\"terms.toml\"]\n",
    )?;
    fs::write(
        dir.path().join("terms.toml"),
        format!("schema_version = 3\n\n[[terms]]\nterm = \"{term}\"\nvariants = [\"zorb\"]\n"),
    )?;
    let doc = dir.path().join("a.md");
    fs::write(&doc, DOC)?;
    let assert = slopvac(dir.path())
        .args(["lint", "--fix", "--format", "json", "a.md"])
        .assert();
    let output = assert.get_output();
    // The run is complete, and the casing finding is a warning that stays, so it is over
    // `max_warnings = 0` and the gate fails: exit 1.
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(casing(&stdout)?, [("Zorb".to_owned(), false)], "{stdout}");
    assert_eq!(fs::read(&doc)?, DOC.as_bytes());
    Ok(())
}
