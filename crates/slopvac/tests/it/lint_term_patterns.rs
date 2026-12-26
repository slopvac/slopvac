//! The `patterns` of a project terms file through `slopvac lint`: a match exempts a lexical
//! finding inside it, and a pattern the engine cannot bound stops the run with exit 2.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::Path;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

const RULE: &str = "core:docs-discipline.history-internal-reference";

/// The tracker-key shape that `history-internal-reference` reports, at line 3.
const DOC: &str = "# Notes\n\nThe cache key follows ACME-1042 for each tenant.\n";

/// A project with a terms file of `patterns` entries and [`DOC`].
fn project(patterns: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("config");
    let terms: String = std::iter::once("schema_version = 3\nterms = []\n".to_owned())
        .chain(
            patterns
                .iter()
                .map(|p| format!("\n[[patterns]]\npattern = '{p}'\n")),
        )
        .collect();
    fs::create_dir_all(dir.path().join(".slopvac")).expect("mkdir");
    fs::write(dir.path().join(".slopvac/terms.toml"), terms).expect("terms");
    fs::write(dir.path().join("doc.md"), DOC).expect("doc");
    dir
}

fn lint(dir: &Path) -> (Option<i32>, Value) {
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env_remove("SLOPVAC_LOG")
        .current_dir(dir)
        .args(["lint", "--format", "json", "doc.md"])
        .output()
        .expect("run");
    let report = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (out.status.code(), report)
}

/// The rule ids of the findings in `report`.
fn rules(report: &Value) -> Vec<String> {
    report["documents"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|d| d["findings"].as_array().into_iter().flatten())
        .filter_map(|f| f["rule_id"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn a_pattern_exempts_the_identifier_it_matches() {
    let (_, plain) = lint(project(&[]).path());
    assert!(rules(&plain).iter().any(|r| r == RULE), "{plain}");
    let (_, exempt) = lint(project(&[r"\bACME-\d+\b"]).path());
    assert!(!rules(&exempt).iter().any(|r| r == RULE), "{exempt}");
}

#[rstest]
#[case::invalid("ACME-(")]
#[case::empty_match(r"(?:ACME-\d+)?")]
#[case::unbounded(r"^(?=[A-Z]*-)ACME")]
fn a_pattern_the_engine_refuses_stops_the_run(#[case] pattern: &str) {
    let (code, report) = lint(project(&[pattern]).path());
    let codes: Vec<&str> = report["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n["code"].as_str())
        .collect();
    assert_eq!((code, codes), (Some(2), vec!["terms-invalid"]), "{report}");
    assert!(rules(&report).is_empty(), "{report}");
}
