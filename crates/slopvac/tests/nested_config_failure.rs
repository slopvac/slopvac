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
    fs::write(root.join("good/a.md"), CLEAN).unwrap();
    fs::write(root.join("bad/a.md"), CLEAN).unwrap();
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
fn a_nested_config_that_fails_leaves_the_other_documents_linted() {
    let guard = tree("");
    let run = lint(guard.path(), &["."]);
    assert_eq!(run.code, Some(2), "stderr: {}", run.stderr);
    assert_eq!(documents(&run.report), ["good/a.md", "ok.md"]);
    assert_eq!(notices(&run.report, "config-unknown-key").len(), 1);
    assert_eq!(run.report["summary"]["passed"], false);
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
    let run = lint(guard.path(), &["."]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(documents(&run.report), ["good/a.md", "ok.md"]);
    assert_eq!(notices(&run.report, "config-unknown-key").len(), 0);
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
