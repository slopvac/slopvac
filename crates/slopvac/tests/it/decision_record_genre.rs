//! The `decision-record` genre reaches the lint report: detection by a record path only, a
//! level map that lowers the rules a record breaks by purpose, and the explicit genre sources
//! that still beat detection or pick the genre for a record outside those paths. Each run
//! lints a whole tree, so the file starts the binary once per config.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::collections::BTreeMap;
use std::fs;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// One finding for each of four rules a record trips on purpose.
const MADR: &str = "# Use Postgres\n\n## Context and Problem Statement\n\nA choice.\n\n## Considered Options\n\n* One\n\n## Decision Outcome\n\nChosen.\n";

const TRIPS: &str = "The parser previously ran 3 subprocesses. We refactored it per the spec.\n";

const COMMIT: &str = "The retry loop landed in commit 3f9a2c1 after the outage.\n";

/// An ordinary ADR: the `adr/` path, one heading that `internal` also reads, and a spec path
/// that `internal-refs` reports outside a record.
const STATUS_ADR: &str = "# T\n\n## Status\n\nAccepted.\n\nSee specs/004 for the choice.\n";

/// A breaking-change PR write-up with MADR headings and a spec path: a change communication,
/// which keeps `internal-refs`.
const PR_604: &str = "# Drop the v1 API\n\n## Summary\n\nSee specs/004 for it.\n\n## Breaking Changes\n\nA.\n\n## Considered Options\n\nB.\n\n## Decision Drivers\n\nC.\n\n## Decision Outcome\n\nD.\n\n## Negative Consequences\n\nE.\n\n## Test Plan\n\nF.\n";

/// A numbered release note with a MADR heading and a spec path: a change communication,
/// which keeps `internal-refs`.
const RELEASE: &str =
    "# v4\n\n## Release Notes\n\nSee specs/004 for it.\n\n## Considered Options\n\nA.\n";

const ADR_PATH: &str = "docs/adr/0001.md";

const HISTORY_NARRATION: &str = "core:docs-discipline.history-narration";
const HISTORY_REF: &str = "core:docs-discipline.history-internal-reference";
const INTERNAL_REFS: &str = "core:docs-discipline.internal-refs";
const IMPLEMENTATION_LEAK: &str = "core:prose-scope.implementation-leak";

/// Lint `files` under `config` in one run; the report documents keyed by path.
fn lint_tree(config: &str, files: &[(&str, &str)]) -> BTreeMap<String, Value> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), config).unwrap();
    for (name, text) in files {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
    }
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
        .args(["lint", "--format", "json"])
        .args(files.iter().map(|(name, _)| *name))
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let documents: BTreeMap<String, Value> = report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["path"].as_str().unwrap().to_string(), d.clone()))
        .collect();
    assert_eq!(documents.len(), files.len(), "{report}");
    documents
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

/// The genre id, its source and the levels of the four rules the genre sets, in the order
/// history-narration, history-internal-reference, internal-refs, implementation-leak.
type Outcome<'a> = (&'a str, &'a str, [Vec<&'a str>; 4]);

fn outcome(document: &Value) -> Outcome<'_> {
    (
        document["genre"]["id"].as_str().unwrap(),
        document["genre"]["source"].as_str().unwrap(),
        [
            levels(document, HISTORY_NARRATION),
            levels(document, HISTORY_REF),
            levels(document, INTERNAL_REFS),
            levels(document, IMPLEMENTATION_LEAK),
        ],
    )
}

#[test]
fn a_decision_record_lowers_the_rules_it_breaks_by_purpose_and_a_guide_keeps_them() {
    let madr = format!("{MADR}\n{TRIPS}");
    let docs = lint_tree(
        "schema_version = 3\n",
        &[
            ("docs/adr/0001-choice.md", TRIPS),
            ("docs/guide.md", TRIPS),
            ("docs/adr/0002-retry.md", COMMIT),
            ("docs/retry.md", COMMIT),
            ("0007-use-postgres.md", &madr),
            ("pr/604.md", PR_604),
            ("releases/20261226-v4.md", RELEASE),
            (ADR_PATH, STATUS_ADR),
            ("docs/status.md", STATUS_ADR),
        ],
    );
    let lowered = || -> [Vec<&'static str>; 4] {
        [
            vec!["suggestion"],
            vec!["suggestion"],
            vec![],
            vec!["suggestion"],
        ]
    };
    let none = || -> [Vec<&'static str>; 4] { [vec![], vec![], vec![], vec![]] };
    let cases: [(&str, Outcome<'_>); 9] = [
        (
            "docs/adr/0001-choice.md",
            ("decision-record", "detected", lowered()),
        ),
        (
            "docs/guide.md",
            (
                "consumer",
                "default",
                [vec!["error"], vec!["warning"], vec!["error"], vec!["error"]],
            ),
        ),
        (
            "docs/adr/0002-retry.md",
            (
                "decision-record",
                "detected",
                [vec![], vec!["suggestion"], vec![], vec![]],
            ),
        ),
        (
            "docs/retry.md",
            (
                "consumer",
                "default",
                [vec![], vec!["warning"], vec![], vec![]],
            ),
        ),
        // Known miss: a numbered MADR record outside the record paths is not detected.
        (
            "0007-use-postgres.md",
            (
                "consumer",
                "default",
                [vec!["error"], vec!["warning"], vec!["error"], vec!["error"]],
            ),
        ),
        (
            "pr/604.md",
            (
                "change-comms",
                "detected",
                [vec![], vec![], vec!["error"], vec![]],
            ),
        ),
        (
            "releases/20261226-v4.md",
            (
                "change-comms",
                "detected",
                [vec![], vec![], vec!["error"], vec![]],
            ),
        ),
        (ADR_PATH, ("decision-record", "detected", none())),
        (
            "docs/status.md",
            (
                "consumer",
                "default",
                [vec![], vec![], vec!["error"], vec![]],
            ),
        ),
    ];
    for (path, want) in cases {
        assert_eq!(outcome(&docs[path]), want, "{path}: {}", docs[path]);
    }
}

/// Front matter and a `[[genres]]` block still pick the genre of a file on the `adr/` path
/// that detection would make a decision record, and the picked genre keeps `internal-refs`.
#[test]
fn front_matter_and_a_genres_block_beat_the_adr_path() {
    let front = format!("---\nslopvac:\n  v: 3\n  genre: consumer\n---\n{STATUS_ADR}");
    let by_front_matter = lint_tree("schema_version = 3\n", &[(ADR_PATH, &front)]);
    let by_block = lint_tree(
        &format!(
            "schema_version = 3\n\n[[genres]]\nfiles = [\"{ADR_PATH}\"]\ngenre = \"consumer\"\n"
        ),
        &[(ADR_PATH, STATUS_ADR)],
    );
    for (docs, source) in [(by_front_matter, "explicit"), (by_block, "explicit")] {
        let document = &docs[ADR_PATH];
        assert_eq!(
            outcome(document),
            ("consumer", source, [vec![], vec![], vec!["error"], vec![]]),
            "{document}"
        );
    }
}

/// A record outside the record paths, which detection misses, takes the genre from the
/// `slopvac:` front matter mapping, and the genre then turns `internal-refs` off.
#[test]
fn front_matter_picks_the_genre_for_a_record_outside_the_record_paths() {
    const PATH: &str = "docs/ADR-0003.MD";
    let front = format!("---\nslopvac:\n  v: 3\n  genre: decision-record\n---\n{STATUS_ADR}");
    let docs = lint_tree(
        "schema_version = 3\n",
        &[(PATH, &front), ("docs/ADR-0004.MD", STATUS_ADR)],
    );
    assert_eq!(
        outcome(&docs[PATH]),
        (
            "decision-record",
            "explicit",
            [vec![], vec![], vec![], vec![]]
        ),
        "{}",
        docs[PATH]
    );
    let missed = &docs["docs/ADR-0004.MD"];
    assert_eq!(
        outcome(missed),
        (
            "internal",
            "detected",
            [vec![], vec![], vec!["error"], vec![]]
        ),
        "{missed}"
    );
}
