//! Two active styles that declare a conflict stay active: the run reports `style-conflict`
//! as a notice and the later style wins (`docs/contract/plugins.md`, the `conflicts` key).

use std::fs;

use assert_cmd::Command;
use rstest::rstest;
use serde_json::Value;

mod support;

/// The core `ste` style conflicts with `google`; they differ on `latin-abbreviation`.
const RULE: &str = "ste-practices.latin-abbreviation";
const BODY: &str = "# Title\n\nUse a tool, e.g. a hammer.\n";

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// Write `slopvac.toml` listing `styles` and a `doc.md` in `dir`; the path of the document.
fn project(dir: &std::path::Path, styles: &[&str]) -> std::path::PathBuf {
    fs::create_dir_all(dir).expect("dir");
    let list = styles
        .iter()
        .map(|s| format!("{s:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    fs::write(
        dir.join("slopvac.toml"),
        format!("schema_version = 3\nstyles = [{list}]\n"),
    )
    .expect("config");
    let doc = dir.join("doc.md");
    fs::write(&doc, BODY).expect("doc");
    doc
}

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// Lint `docs` as JSON: the exit code and the report.
fn run(docs: &[std::path::PathBuf]) -> (Option<i32>, Value) {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .current_dir(support::neutral_dir())
        .args(["lint", "--format", "json"])
        .args(docs);
    let out = cmd.output().expect("run");
    let report = serde_json::from_slice(&out.stdout).expect("json report");
    (out.status.code(), report)
}

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// Lint `BODY` in a project that lists `styles`, as JSON: the exit code and the report.
fn lint(styles: &[&str]) -> (Option<i32>, Value) {
    let dir = tempfile::tempdir().expect("tempdir");
    run(&[project(dir.path(), styles)])
}

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
fn conflicts(report: &Value) -> Vec<&Value> {
    report["notices"]
        .as_array()
        .expect("notices")
        .iter()
        .filter(|n| n["code"] == "style-conflict")
        .collect()
}

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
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

#[rstest]
#[case::both_qualified(&["core:ste", "core:google"])]
#[case::bare_then_qualified(&["ste", "core:google"])]
#[case::qualified_then_bare(&["core:ste", "google"])]
fn a_qualified_name_conflicts_like_the_bare_one(#[case] styles: &[&str]) {
    let (_, report) = lint(styles);
    assert_eq!(conflicts(&report).len(), 1, "{report:#}");
}

/// Two configs that both list the pair give the run one notice; reversed, the winners differ.
#[rstest]
#[case::same_order(&["ste", "google"], &["ste", "google"], 1)]
#[case::mixed_spelling(&["ste", "google"], &["core:ste", "core:google"], 1)]
#[case::reversed(&["ste", "google"], &["google", "ste"], 2)]
fn the_same_conflict_under_two_configs_is_reported_once(
    #[case] first: &[&str],
    #[case] second: &[&str],
    #[case] expected: usize,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let docs = [
        project(&dir.path().join("a"), first),
        project(&dir.path().join("b"), second),
    ];
    let (_, report) = run(&docs);
    assert_eq!(conflicts(&report).len(), expected, "{report:#}");
}

/// One config that lists a style twice judges precedence by the last listing: `ste` wins, so
/// the run reports the one pair, not `google wins` as well.
#[test]
fn a_repeated_style_in_one_config_reports_the_last_listing_once() {
    let (_, report) = lint(&["ste", "core:legacy-normal", "google", "ste"]);
    let found = conflicts(&report);
    assert_eq!(found.len(), 1, "{report:#}");
    let text = found[0]["message"].as_str().expect("message");
    assert!(text.contains("`ste` wins"), "{text}");
}
