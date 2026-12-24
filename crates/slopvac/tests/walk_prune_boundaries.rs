//! A walk may leave out a directory only where the config that governs it is known, and only
//! when no nested config or repository boundary could change that config below it. `lint` and
//! `validate` must check the documents that the unpruned walk plus the per-file `exclude`
//! filter would check, and a config that fails to load must still be reported.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// A document with an invalid directive: `validate` names it, and `lint` lists it as read.
fn write_bad(root: &Path, rel: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    fs::write(path, "<!-- slopvac: kept_doc=code -->\nText.\n").expect("write");
}

fn config(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    fs::write(path, text).expect("config");
}

fn command(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(cargo_bin!("slopvac"))
        .current_dir(dir)
        .env("SLOPVAC_OFFLINE", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .args(args)
        .output()
        .expect("run")
}

/// The document paths `lint <target>` read, from its JSON report.
fn linted(dir: &Path, target: &str) -> BTreeSet<String> {
    let out = command(dir, &["lint", target, "--format", "json"]);
    let json: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("a JSON report ({e}): {out:?}"));
    json["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .map(|d| d["path"].as_str().expect("path").to_owned())
        .map(|p| p.strip_prefix("./").map_or(p.clone(), str::to_owned))
        .collect()
}

/// The documents `validate <target>` named: each carries a bad directive, so each is reported.
fn validated(dir: &Path, target: &str) -> BTreeSet<String> {
    let out = command(dir, &["validate", target]);
    let text = String::from_utf8(out.stdout).expect("utf-8");
    text.lines()
        .filter_map(|l| l.trim_start().strip_prefix("--> "))
        .filter_map(|l| l.split(':').next())
        .map(|p| p.strip_prefix("./").unwrap_or(p).to_owned())
        .collect()
}

/// Both commands read `expected` for `target`, which is a path from `dir`.
fn both_read(dir: &Path, target: &str, expected: &[&str]) {
    let want: BTreeSet<String> = expected.iter().map(|p| (*p).to_owned()).collect();
    let (lint, validate) = (linted(dir, target), validated(dir, target));
    assert!(
        lint == want && validate == want,
        "target {target}: lint read {lint:?}, validate read {validate:?}, want {want:?}"
    );
}

/// The outer `exclude` covers `sandbox/**`, but a child config governs `sandbox`.
#[rstest]
#[case::project_root(".", "sandbox/a.md")]
#[case::the_directory("sandbox", "sandbox/a.md")]
fn a_child_config_governs_a_directory_the_outer_exclude_names(
    #[case] target: &str,
    #[case] doc: &str,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    config(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"sandbox/**\"]\n",
    );
    config(
        dir.path(),
        "sandbox/slopvac.toml",
        "schema_version = 3\nexclude = []\n",
    );
    write_bad(dir.path(), "sandbox/a.md");
    both_read(dir.path(), target, &[doc]);
}

/// The outer `exclude` covers `sandbox/**`, but `sandbox` is a nested repository with no config.
#[rstest]
#[case::project_root(".")]
#[case::the_directory("sandbox")]
fn a_nested_repository_is_a_boundary_for_the_outer_exclude(#[case] target: &str) {
    let dir = tempfile::tempdir().expect("tempdir");
    config(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"sandbox/**\"]\n",
    );
    fs::create_dir_all(dir.path().join("sandbox/.git")).expect("git");
    write_bad(dir.path(), "sandbox/a.md");
    both_read(dir.path(), target, &["sandbox/a.md"]);
}

/// A boundary or config deeper than the covered directory also stops the pruning of it.
#[test]
fn a_boundary_deep_below_a_covered_directory_stops_the_pruning() {
    let dir = tempfile::tempdir().expect("tempdir");
    config(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"sandbox/**\"]\n",
    );
    fs::create_dir_all(dir.path().join("sandbox/one/two/.git")).expect("git");
    write_bad(dir.path(), "sandbox/one/two/a.md");
    config(
        dir.path(),
        "sandbox/three/slopvac.toml",
        "schema_version = 3\nexclude = []\n",
    );
    write_bad(dir.path(), "sandbox/three/b.md");
    both_read(
        dir.path(),
        ".",
        &["sandbox/one/two/a.md", "sandbox/three/b.md"],
    );
}

/// The gitignore matcher trims trailing whitespace: `!drafts/keep ` re-includes `drafts/keep`.
#[test]
fn a_reinclude_with_trailing_whitespace_keeps_its_directory_open() {
    let dir = tempfile::tempdir().expect("tempdir");
    config(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"drafts\", \"!drafts/keep \"]\n",
    );
    write_bad(dir.path(), "drafts/keep/a.md");
    write_bad(dir.path(), "drafts/gone/b.md");
    both_read(dir.path(), ".", &["drafts/keep/a.md"]);
}

/// A target whose config fails to load is reported, even when the default `exclude` would
/// cover every document under it.
#[test]
fn a_failed_target_config_is_reported_and_never_prunes() {
    let dir = tempfile::tempdir().expect("tempdir");
    config(
        dir.path(),
        "work/slopvac.toml",
        "schema_version = 3\nexclude = [\n",
    );
    write_bad(dir.path(), "work/apm_modules/a.md");

    let out = command(dir.path(), &["validate", "work"]);
    let text = String::from_utf8(out.stdout).expect("utf-8");
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(text.contains("config-parse"), "{text}");
    assert!(text.contains("slopvac.toml"), "{text}");

    let out = command(dir.path(), &["lint", "work", "--format", "json"]);
    let json: Value = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!(out.status.code(), Some(2), "{json}");
    let notices = json["notices"].to_string();
    assert!(notices.contains("work/slopvac.toml"), "{notices}");
}
