//! The built-in `exclude` list: a config extends it, and a `!` pattern re-includes from it.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use std::fs;
use std::path::Path;

use common::NoPresets;
use serde_json::json;
use slopvac_config::load::load;
use slopvac_config::{Inputs, LoadedConfig};

fn config_with(exclude: &str) -> (tempfile::TempDir, LoadedConfig) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("slopvac.toml");
    fs::write(&path, format!("schema_version = 3\n{exclude}\n")).expect("write");
    let config = load(&path, &NoPresets).expect("load");
    (dir, config)
}

#[test]
fn a_config_that_sets_exclude_extends_the_built_in_list() {
    let (_dir, config) = config_with("exclude = [\"drafts/**\"]");
    for path in [
        "drafts/a.md",
        "node_modules/a.md",
        "pkg/target/a.md",
        "venv/a.md",
        "vendor/a.md",
        "__pycache__/a.md",
        "CHANGELOG.md",
        "docs/CHANGELOG.md",
    ] {
        assert!(config.is_excluded(Path::new(path)), "{path}");
    }
    assert!(!config.is_excluded(Path::new("docs/a.md")));
}

#[test]
fn an_empty_exclude_leaves_the_built_in_list_alone() {
    let (_dir, config) = config_with("exclude = []");
    assert!(config.is_excluded(Path::new("node_modules/a.md")));
    assert!(!config.is_excluded(Path::new("docs/a.md")));
}

#[test]
fn a_negated_pattern_re_includes_a_built_in_directory() {
    let (_dir, config) = config_with("exclude = [\"!vendor/\"]");
    assert!(!config.is_excluded(Path::new("vendor/a.md")));
    assert!(!config.is_excluded(Path::new("pkg/vendor/a.md")));
    assert!(config.is_excluded(Path::new("node_modules/a.md")));
}

#[test]
fn a_negated_directory_glob_re_includes_the_files_under_the_root_directory_only() {
    let (_dir, config) = config_with("exclude = [\"!node_modules/**\"]");
    assert!(!config.is_excluded(Path::new("node_modules/a.md")));
    assert!(config.is_excluded(Path::new("pkg/node_modules/a.md")));
}

#[test]
fn a_built_in_entry_the_config_restates_matches_every_file_below_it() {
    let (_dir, config) = config_with("exclude = [\"**/vendor/**\", \"!vendor/\"]");
    assert!(config.is_excluded(Path::new("vendor/a.md")));
}

#[test]
fn the_pattern_that_excluded_a_file_is_named_as_the_built_in_list_writes_it() {
    let (_dir, config) = config_with("exclude = []");
    assert_eq!(
        config
            .excluded_by(Path::new("node_modules/a.md"))
            .as_deref(),
        Some("**/node_modules/**")
    );
}

#[test]
fn the_resolved_exclude_is_the_built_in_list_then_the_config_list() {
    let (dir, config) = config_with("exclude = [\"drafts/**\"]");
    let inputs = Inputs {
        presets: &NoPresets,
        front_matter: &[],
        directives: &[],
        cli: &[],
        env: &[],
    };
    let resolved = config.resolve(Path::new("a.md"), &inputs);
    let list = resolved.get(&["exclude"]).expect("exclude").clone();
    let list = list.as_array().expect("array").clone();
    assert_eq!(list.first(), Some(&json!("**/node_modules/**")));
    assert_eq!(list.last(), Some(&json!("drafts/**")));
    drop(dir);
}
