//! The experimental diagram rules ship in the catalogue as the core category `diagram`, off
//! by default. With no config entry a diagram fence stays `diagram-unchecked`. A `categories`
//! entry turns the signal rules on, and then the fence's labels are checked and the fence adds
//! no `diagram-unchecked`. A judgement rule needs a `rules` entry (docs/contract/policies.md,
//! section 3.5).
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// Turns off the four core vocabulary rules, which add `vocabulary-no-blocklist` to every
/// document when no word blocklist is set.
const BASE: &str = "schema_version = 3\n\n[rules]\n\
\"ste-verbs.verb-form-not-listed\" = \"off\"\n\
\"ste-words.word-outside-controlled-vocabulary\" = \"off\"\n\
\"ste-words.word-used-in-wrong-part-of-speech\" = \"off\"\n\
\"ste-words.verb-or-adjective-form-not-permitted\" = \"off\"\n";

const RUN_ON: &str = "core:diagram.label-run-on";
const OVER_EXPLAINED: &str = "core:diagram.over-explained";

/// A Markdown file whose mermaid fence holds a node label of nine words.
const RUN_ON_DOC: &str = "# Title\n\nThe cat sat on the mat.\n\n```mermaid\nflowchart TD\n  \
A[Start the build and then wait for it to finish] --> B[End]\n```\n";

/// A Markdown file whose mermaid fence holds short labels only.
const CLEAN_DOC: &str =
    "# Title\n\nThe cat sat on the mat.\n\n```mermaid\nflowchart TD\n  A[Start] --> B[End]\n```\n";

/// A project with `slopvac.toml` set to `config` and `a.md` set to `doc`.
fn project(config: &str, doc: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().canonicalize().expect("canonical temp dir");
    std::fs::write(root.join("slopvac.toml"), config).expect("config");
    std::fs::write(root.join("a.md"), doc).expect("doc");
    (dir, root)
}

/// Run `slopvac` in `dir`, and return the exit code and standard output as JSON.
fn slopvac(dir: &Path, args: &[&str]) -> (i32, Value) {
    let out = Command::new(cargo_bin!("slopvac"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", dir.join("home"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(args)
        .timeout(Duration::from_secs(60))
        .output()
        .expect("slopvac runs");
    let stdout = String::from_utf8(out.stdout).expect("utf8 stdout");
    let json = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "{e}: not JSON: {stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (out.status.code().expect("exit code"), json)
}

/// The `rule_id` of every finding of the report's one document.
fn finding_rules(report: &Value) -> Vec<String> {
    report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| f["rule_id"].as_str().expect("rule_id").to_owned())
        .collect()
}

/// The code of every `unchecked` entry of the report's one document.
fn unchecked_codes(report: &Value) -> Vec<String> {
    report["documents"][0]["unchecked"]
        .as_array()
        .expect("unchecked")
        .iter()
        .map(|n| n["code"].as_str().expect("code").to_owned())
        .collect()
}

/// With no config entry the diagram rules do not run: the fence stays `diagram-unchecked`,
/// the run exits 2 and no label is reported.
#[test]
fn the_diagram_rules_are_off_by_default() {
    let (_dir, root) = project(BASE, RUN_ON_DOC);
    let (code, report) = slopvac(&root, &["lint", "--format", "json", "a.md"]);
    assert!(
        !finding_rules(&report)
            .iter()
            .any(|r| r.starts_with("core:diagram.")),
        "{report}"
    );
    assert_eq!(unchecked_codes(&report), ["diagram-unchecked"], "{report}");
    assert_eq!(code, 2, "{report}");
}

/// A `categories` entry, bare or qualified, turns the signal rules on: a long label is
/// reported, and the fence adds no `diagram-unchecked`.
#[rstest]
#[case::bare("diagram")]
#[case::qualified("\"core:diagram\"")]
fn a_categories_entry_turns_the_signal_rules_on(#[case] key: &str) {
    let config = format!("{BASE}\n[categories]\n{key} = \"warning\"\n");
    let (_dir, root) = project(&config, RUN_ON_DOC);
    let (_, report) = slopvac(&root, &["lint", "--format", "json", "a.md"]);
    assert!(
        finding_rules(&report).iter().any(|r| r == RUN_ON),
        "{report}"
    );
    assert_eq!(unchecked_codes(&report), Vec::<String>::new(), "{report}");
}

/// With the diagram rules on, a Markdown file whose diagram labels are clean passes.
#[test]
fn a_clean_diagram_fence_passes_once_the_rules_are_on() {
    let config = format!("{BASE}\n[categories]\ndiagram = \"warning\"\n");
    let (_dir, root) = project(&config, CLEAN_DOC);
    let (code, report) = slopvac(&root, &["lint", "--format", "json", "a.md"]);
    assert_eq!(finding_rules(&report), Vec::<String>::new(), "{report}");
    assert_eq!(unchecked_codes(&report), Vec::<String>::new(), "{report}");
    assert_eq!(code, 0, "{report}");
}

/// `explain` shows a diagram rule as `off` with the level it ships with, and a config
/// entry's level once one names it.
#[rstest]
#[case::off_by_default(BASE.to_owned(), RUN_ON, "off", "warning")]
#[case::category_entry(
    format!("{BASE}\n[categories]\ndiagram = \"error\"\n"),
    RUN_ON,
    "error",
    "warning"
)]
#[case::judgement_off_by_default(BASE.to_owned(), OVER_EXPLAINED, "off", "suggestion")]
#[case::judgement_ignores_the_category(
    format!("{BASE}\n[categories]\ndiagram = \"warning\"\n"),
    OVER_EXPLAINED,
    "off",
    "suggestion"
)]
#[case::judgement_rules_entry(
    format!("{BASE}\"diagram.over-explained\" = \"warning\"\n"),
    OVER_EXPLAINED,
    "warning",
    "suggestion"
)]
fn explain_shows_the_level_of_a_diagram_rule(
    #[case] config: String,
    #[case] rule: &str,
    #[case] effective: &str,
    #[case] shipped: &str,
) {
    let (_dir, root) = project(&config, CLEAN_DOC);
    let (code, v) = slopvac(&root, &["explain", rule, "--format", "json"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["effective_severity"], effective, "{v}");
    assert_eq!(v["severity"], shipped, "{v}");
}
