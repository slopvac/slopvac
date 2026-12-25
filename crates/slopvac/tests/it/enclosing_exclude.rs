//! An `exclude` of an enclosing config reaches the files under a nested config, and the nested
//! config cannot undo it (config.md, section 2, rule 8).
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::path::Path;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

fn linted(dir: &Path) -> Vec<String> {
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(["lint", ".", "--format", "json"])
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut paths: Vec<String> = report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap().to_owned())
        .collect();
    paths.sort();
    paths
}

fn project(nested: &str) -> tempfile::TempDir {
    let guard = tempfile::tempdir().unwrap();
    let root = guard.path();
    fs::create_dir(root.join("sub")).unwrap();
    fs::write(
        root.join("slopvac.toml"),
        "schema_version = 3\nexclude = [\"sub/**\"]\n",
    )
    .unwrap();
    fs::write(root.join("sub/slopvac.toml"), nested).unwrap();
    fs::write(root.join("sub/e.md"), "# E\n\nText here.\n").unwrap();
    fs::write(root.join("a.md"), "# A\n\nText here.\n").unwrap();
    guard
}

#[test]
fn a_root_exclude_reaches_a_directory_with_its_own_config() {
    let dir = project("schema_version = 3\n");
    assert_eq!(linted(dir.path()), ["a.md"]);
}

#[test]
fn a_nested_config_cannot_pull_back_what_the_root_excluded() {
    let dir = project("schema_version = 3\nexclude = [\"!e.md\"]\n");
    assert_eq!(linted(dir.path()), ["a.md"]);
}
