//! A config that does not load stops only the documents under it, and its error names the
//! config file by a path the user can find (config.md, sections 1.4.1 and 2).
#![cfg(unix)]
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::path::Path;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

const BROKEN: &str = "schema_version = 3\nbogus = 1\n";
const CLEAN: &str = "# Title\n\nThe cat sat on the mat.\n";
/// A healthy document with one known finding, so a run that drops findings is caught.
const EXPECTED_RULES: &[&str] = &[
    "core:orwell.unsupported-evaluative",
    "core:prose-inflation.slop-lexicon",
];
const FLAWED: &str = "# Title\n\nIt is robust.\n";

struct Run {
    code: Option<i32>,
    report: Value,
    stderr: String,
}

fn lint(dir: &Path, args: &[&str]) -> Run {
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(["lint", "--format", "json"])
        .args(args)
        .output()
        .unwrap();
    Run {
        code: out.status.code(),
        report: serde_json::from_slice(&out.stdout).unwrap_or(Value::Null),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// A root config with `root_extra` lines, a clean `ok.md`, a clean `good/a.md`, and `bad/a.md`
/// under a config with an unknown key on line 2.
fn tree(root_extra: &str) -> tempfile::TempDir {
    let guard = tempfile::tempdir().unwrap();
    let root = guard.path();
    fs::create_dir_all(root.join("bad")).unwrap();
    fs::create_dir_all(root.join("good")).unwrap();
    fs::write(
        root.join("slopvac.toml"),
        format!("schema_version = 3\n{root_extra}"),
    )
    .unwrap();
    fs::write(root.join("ok.md"), CLEAN).unwrap();
    fs::write(root.join("good/a.md"), FLAWED).unwrap();
    fs::write(root.join("bad/a.md"), CLEAN).unwrap();
    fs::write(root.join("bad/b.md"), CLEAN).unwrap();
    fs::write(root.join("bad/slopvac.toml"), BROKEN).unwrap();
    guard
}

fn documents(report: &Value) -> Vec<String> {
    let mut paths: Vec<String> = report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap().to_owned())
        .collect();
    paths.sort();
    paths
}

fn notices<'a>(report: &'a Value, code: &str) -> Vec<&'a Value> {
    let all = report["notices"].as_array().unwrap();
    all.iter().filter(|n| n["code"] == code).collect()
}

#[test]
fn a_nested_config_that_fails_leaves_the_other_documents_linted_and_reports_once() {
    let guard = tree("");
    let run = lint(guard.path(), &["."]);
    assert_eq!(run.code, Some(2), "stderr: {}", run.stderr);
    assert_eq!(documents(&run.report), ["good/a.md", "ok.md"]);
    // Two documents sit under the broken config; it is reported once.
    assert_eq!(notices(&run.report, "config-unknown-key").len(), 1);
    assert_eq!(run.report["summary"]["passed"], false);
    let good = run.report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["path"] == "good/a.md")
        .unwrap();
    let rules: Vec<&str> = good["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["rule_id"].as_str().unwrap())
        .collect();
    assert_eq!(rules, EXPECTED_RULES, "{good}");
}

#[test]
fn a_nested_config_error_names_its_file_in_the_notice_and_the_message() {
    let guard = tree("");
    let run = lint(guard.path(), &["."]);
    let notice = notices(&run.report, "config-unknown-key")[0];
    assert_eq!(notice["path"], "bad/slopvac.toml");
    assert!(
        notice["message"]
            .as_str()
            .unwrap()
            .contains("bad/slopvac.toml:2:1"),
        "{notice}"
    );
    assert!(
        run.stderr.contains("bad/slopvac.toml:2:1"),
        "{}",
        run.stderr
    );
}

#[test]
fn a_nested_config_under_an_excluded_subtree_is_not_reported() {
    let guard = tree("exclude = [\"bad/**\"]\n");
    // A clean sibling, so exit 0 shows no failure rather than a gate on its finding.
    fs::write(guard.path().join("good/a.md"), CLEAN).unwrap();
    for target in [".", "bad/", "bad/a.md"] {
        let run = lint(guard.path(), &[target]);
        assert_eq!(run.code, Some(0), "{target}: stderr: {}", run.stderr);
        assert_eq!(
            notices(&run.report, "config-unknown-key").len(),
            0,
            "{target}"
        );
    }
    let run = lint(guard.path(), &["."]);
    assert_eq!(documents(&run.report), ["good/a.md", "ok.md"]);
}

#[test]
fn a_nested_config_without_the_exclusion_is_reported_for_every_target() {
    let guard = tree("");
    for target in [".", "bad/", "bad/a.md"] {
        let run = lint(guard.path(), &[target]);
        assert_eq!(run.code, Some(2), "{target}: stderr: {}", run.stderr);
        assert_eq!(
            notices(&run.report, "config-unknown-key").len(),
            1,
            "{target}"
        );
    }
}

#[test]
fn a_broken_config_of_the_run_root_names_its_file_in_the_notice() {
    let guard = tree("bogus = 1\n");
    let run = lint(guard.path(), &["ok.md"]);
    assert_eq!(run.code, Some(2));
    assert_eq!(
        notices(&run.report, "config-unknown-key")[0]["path"],
        "slopvac.toml"
    );
}

#[test]
fn an_extended_config_outside_the_root_is_named_by_its_redacted_label() {
    let guard = tempfile::tempdir().unwrap();
    let root = guard.path().join("work");
    fs::create_dir(&root).unwrap();
    fs::write(guard.path().join("parent.toml"), BROKEN).unwrap();
    fs::write(
        root.join("slopvac.toml"),
        "schema_version = 3\nextends = [\"../parent.toml\"]\n",
    )
    .unwrap();
    fs::write(root.join("a.md"), CLEAN).unwrap();
    let run = lint(&root, &["a.md"]);
    assert_eq!(run.code, Some(2));
    assert_eq!(
        notices(&run.report, "config-unknown-key")[0]["path"],
        "<external>/parent.toml"
    );
}

#[test]
fn a_missing_config_option_names_its_label_in_the_notice_path_and_the_message() {
    let guard = tree("");
    let run = lint(guard.path(), &["--config", "sub/x.toml", "ok.md"]);
    assert_eq!(run.code, Some(2), "stderr: {}", run.stderr);
    let all = run.report["notices"].as_array().unwrap();
    let notice = all.iter().find(|n| n["path"] == "sub/x.toml").unwrap();
    assert!(
        notice["message"].as_str().unwrap().contains("sub/x.toml"),
        "{notice}"
    );
}
