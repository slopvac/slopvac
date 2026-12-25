//! The `decision-record` genre reaches the lint report: detection by path and by MADR and
//! log4brains headings, and a level map that lowers the rules a record breaks by purpose.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// One finding for each of four rules a record trips on purpose.
const MADR: &str = "# Use Postgres\n\n## Context and Problem Statement\n\nA choice.\n\n## Considered Options\n\n* One\n\n## Decision Outcome\n\nChosen.\n";

const TRIPS: &str = "The parser previously ran 3 subprocesses. We refactored it per the spec.\n";

const HISTORY_NARRATION: &str = "core:docs-discipline.history-narration";
const HISTORY_REF: &str = "core:docs-discipline.history-internal-reference";
const INTERNAL_REFS: &str = "core:docs-discipline.internal-refs";
const IMPLEMENTATION_LEAK: &str = "core:prose-scope.implementation-leak";

fn linted(name: &str, text: &str) -> Value {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    let path = dir.path().join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    let mut cmd = Command::new(cargo_bin!("slopvac"))
        .current_dir(dir.path())
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1");
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    let output = cmd
        .args(["lint", "--format", "json", name])
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    report["documents"][0].clone()
}

fn levels<'a>(document: &'a Value, rule: &str) -> Vec<&'a str> {
    document["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["rule_id"] == rule)
        .map(|f| f["severity"].as_str().unwrap())
        .collect()
}

#[test]
fn a_decision_record_lowers_the_rules_it_breaks_by_purpose() {
    let document = linted("docs/adr/0001-choice.md", TRIPS);
    assert_eq!(document["genre"]["id"], "decision-record", "{document}");
    assert_eq!(
        levels(&document, HISTORY_NARRATION),
        ["suggestion"],
        "{document}"
    );
    assert_eq!(
        levels(&document, IMPLEMENTATION_LEAK),
        ["suggestion"],
        "{document}"
    );
    assert!(levels(&document, INTERNAL_REFS).is_empty(), "{document}");
}

#[test]
fn the_same_text_keeps_its_levels_in_a_guide() {
    let document = linted("docs/guide.md", TRIPS);
    assert_eq!(document["genre"]["id"], "consumer", "{document}");
    assert_eq!(
        levels(&document, HISTORY_NARRATION),
        ["error"],
        "{document}"
    );
    assert_eq!(
        levels(&document, IMPLEMENTATION_LEAK),
        ["error"],
        "{document}"
    );
    assert_eq!(levels(&document, INTERNAL_REFS), ["error"], "{document}");
}

#[test]
fn a_decision_record_reports_a_commit_reference_as_a_suggestion() {
    let text = "The retry loop landed in commit 3f9a2c1 after the outage.\n";
    let record = linted("docs/adr/0002-retry.md", text);
    assert_eq!(levels(&record, HISTORY_REF), ["suggestion"], "{record}");
    let guide = linted("docs/guide.md", text);
    assert_eq!(levels(&guide, HISTORY_REF), ["warning"], "{guide}");
}

#[test]
fn a_madr_document_outside_adr_directories_takes_the_genre_and_its_levels() {
    let text = format!("{MADR}\n{TRIPS}");
    let document = linted("notes.md", &text);
    assert_eq!(document["genre"]["id"], "decision-record", "{document}");
    assert_eq!(
        levels(&document, HISTORY_NARRATION),
        ["suggestion"],
        "{document}"
    );
}
