//! The built-in `exclude` list is the one place that names the directories a run leaves out,
//! and a named input that `exclude` covers gets an info notice instead of a silent skip.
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

/// Prose with several slop-lexicon words, so every linted file reports findings.
const SLOPPY: &str = "# Title\n\nWe leverage a robust, seamless solution to delve into the data. It is important to note that this is a game-changer.\n";

fn write(root: &Path, rel: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    fs::write(path, SLOPPY).expect("write");
}

/// The JSON report of `slopvac lint --format json <args>` in `dir`.
fn report(dir: &Path, args: &[&str]) -> Value {
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(["lint", "--format", "json"])
        .args(args)
        .output()
        .expect("run");
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("a JSON report ({e}): {out:?}"))
}

/// The paths of the documents the run linted, sorted.
fn linted(report: &Value) -> Vec<String> {
    let mut paths: Vec<String> = report["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .map(|d| d["path"].as_str().expect("path").to_owned())
        .collect();
    paths.sort();
    paths
}

fn notices_with(report: &Value, code: &str) -> Vec<Value> {
    report["notices"]
        .as_array()
        .map_or_default(|all| all.iter().filter(|n| n["code"] == code).cloned().collect())
}

#[rstest]
#[case("node_modules")]
#[case("vendor")]
#[case("target")]
#[case("venv")]
#[case(".venv")]
#[case("__pycache__")]
#[case("dist")]
#[case("build")]
fn a_run_with_no_config_skips_the_former_hard_coded_directories(#[case] name: &str) {
    let dir = tempfile::tempdir().expect("tempdir");
    write(dir.path(), "keep.md");
    write(dir.path(), &format!("{name}/inner/skip.md"));
    let found = linted(&report(dir.path(), &["."]));
    assert_eq!(found, ["keep.md"], "{name}");
}

#[test]
fn a_config_that_leaves_vendor_out_of_exclude_lints_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\nexclude = [\"**/node_modules/**\"]\n",
    )
    .expect("config");
    write(dir.path(), "keep.md");
    write(dir.path(), "vendor/lib.md");
    write(dir.path(), "node_modules/dep.md");
    let found = linted(&report(dir.path(), &["."]));
    assert_eq!(found, ["keep.md", "vendor/lib.md"]);
}

#[test]
fn version_control_directories_are_skipped_whatever_the_config_says() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\nexclude = []\n",
    )
    .expect("config");
    write(dir.path(), "keep.md");
    for name in [".git", ".hg", ".svn", ".jj"] {
        write(dir.path(), &format!("{name}/skip.md"));
    }
    assert_eq!(linted(&report(dir.path(), &["."])), ["keep.md"]);
}

#[test]
fn a_named_input_that_exclude_covers_gets_an_info_notice_with_the_pattern() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\nexclude = [\"drafts/**\"]\n",
    )
    .expect("config");
    write(dir.path(), "drafts/a.md");
    let report = report(dir.path(), &["drafts/a.md"]);
    assert!(linted(&report).is_empty(), "{report}");
    let found = notices_with(&report, "input-excluded");
    assert_eq!(found.len(), 1, "{report}");
    assert_eq!(found[0]["level"], "info", "{report}");
    assert_eq!(found[0]["path"], "drafts/a.md", "{report}");
    let message = found[0]["message"].as_str().expect("message");
    assert!(message.contains("drafts/**"), "{message}");
}

#[test]
fn a_walked_file_that_exclude_covers_gets_no_notice() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\nexclude = [\"drafts/**\"]\n",
    )
    .expect("config");
    write(dir.path(), "drafts/a.md");
    write(dir.path(), "keep.md");
    let report = report(dir.path(), &["."]);
    assert_eq!(linted(&report), ["keep.md"]);
    assert!(
        notices_with(&report, "input-excluded").is_empty(),
        "{report}"
    );
}

#[test]
fn a_glob_names_its_matches_so_an_excluded_match_gets_the_notice() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\nexclude = [\"drafts/**\"]\n",
    )
    .expect("config");
    write(dir.path(), "drafts/a.md");
    write(dir.path(), "keep.md");
    let report = report(dir.path(), &["**/*.md"]);
    assert_eq!(linted(&report), ["keep.md"], "{report}");
    let found = notices_with(&report, "input-excluded");
    assert_eq!(found.len(), 1, "{report}");
    assert_eq!(found[0]["path"], "drafts/a.md", "{report}");
}
