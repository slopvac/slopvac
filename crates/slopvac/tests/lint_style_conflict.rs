//! Two active styles that declare a conflict stay active: the run reports `style-conflict`
//! as a notice and the later style wins (`docs/contract/plugins.md`, the `conflicts` key).
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::fs;

use assert_cmd::Command;
use serde_json::Value;

mod support;

/// The core `ste` style conflicts with `google`; they differ on `latin-abbreviation`.
const RULE: &str = "ste-practices.latin-abbreviation";
const BODY: &str = "# Title\n\nUse a tool, e.g. a hammer.\n";

/// Lint `BODY` in a project that lists `styles`, as JSON: the exit code and the report.
fn lint(styles: &[&str]) -> (Option<i32>, Value) {
    let dir = tempfile::tempdir().expect("tempdir");
    let list = styles
        .iter()
        .map(|s| format!("{s:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    fs::write(
        dir.path().join("slopvac.toml"),
        format!("schema_version = 3\nstyles = [{list}]\n"),
    )
    .expect("config");
    let doc = dir.path().join("doc.md");
    fs::write(&doc, BODY).expect("doc");
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .current_dir(support::neutral_dir())
        .args(["lint", "--format", "json"])
        .arg(&doc);
    let out = cmd.output().expect("run");
    let report = serde_json::from_slice(&out.stdout).expect("json report");
    (out.status.code(), report)
}

fn conflicts(report: &Value) -> Vec<&Value> {
    report["notices"]
        .as_array()
        .expect("notices")
        .iter()
        .filter(|n| n["code"] == "style-conflict")
        .collect()
}

fn reports_rule(report: &Value) -> bool {
    report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .any(|f| f["rule_id"].as_str().is_some_and(|id| id.ends_with(RULE)))
}

#[test]
fn two_conflicting_styles_give_one_notice_naming_both_and_the_run_goes_on() {
    let (code, report) = lint(&["ste", "google"]);
    let found = conflicts(&report);
    assert_eq!(found.len(), 1, "{report:#}");
    assert_eq!(found[0]["level"], "warning");
    let text = found[0]["message"].as_str().expect("message");
    assert!(
        text.contains("`ste`") && text.contains("`google`"),
        "{text}"
    );
    assert_eq!(
        code,
        lint(&["google"]).0,
        "the notice alone does not change the exit code"
    );
}

#[test]
fn both_styles_stay_active_and_the_later_one_wins() {
    // `google` turns the rule on and `ste` turns it off; the style listed last wins.
    assert!(reports_rule(&lint(&["ste", "google"]).1));
    assert!(!reports_rule(&lint(&["google", "ste"]).1));
}

#[test]
fn one_style_alone_gives_no_notice() {
    assert_eq!(conflicts(&lint(&["google"]).1).len(), 0);
}
