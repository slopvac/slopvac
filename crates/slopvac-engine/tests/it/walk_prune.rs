//! A directory walk leaves out the built-in directories of the default `exclude` list without
//! opening them, unless the config that governs the parent re-includes one
//! (`docs/contract/config.md`, section 4).
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::path::Path;

use slopvac_engine::discover::{Options, discover};
use tempfile::TempDir;

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A project root: a `.git` directory stops the search for a config above it.
fn project() -> TempDir {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    dir
}

fn walked(root: &Path) -> Vec<String> {
    let found = discover(&[root.to_str().unwrap()], Options::default()).unwrap();
    let canonical = fs::canonicalize(root).unwrap();
    found
        .files
        .iter()
        .map(|f| {
            let path = fs::canonicalize(&f.path).unwrap();
            path.strip_prefix(&canonical)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

fn seed(root: &Path) {
    for dir in [
        "node_modules",
        "apm_modules",
        ".venv",
        "venv",
        "dist",
        "build",
        "vendor",
        "target",
        "__pycache__",
        "docs",
    ] {
        write(root, &format!("{dir}/a.md"), "");
    }
}

#[test]
fn a_walk_without_a_config_leaves_out_every_built_in_directory() {
    let dir = project();
    seed(dir.path());
    assert_eq!(walked(dir.path()), ["docs/a.md"]);
}

#[test]
fn a_negated_pattern_opens_the_built_in_directory_and_the_matcher_keeps_the_rest() {
    let dir = project();
    seed(dir.path());
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"!vendor/\"]\n",
    );
    // `!vendor/` is unanchored, so the walk may match at any depth and opens every built-in
    // directory; `exclude` then drops the files that the list still covers.
    let got = walked(dir.path());
    assert!(got.contains(&"vendor/a.md".to_owned()), "{got:?}");
    assert!(got.contains(&"docs/a.md".to_owned()), "{got:?}");
}

#[test]
fn an_anchored_pattern_opens_only_the_directory_it_names() {
    let dir = project();
    seed(dir.path());
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"!/vendor/**\"]\n",
    );
    assert_eq!(walked(dir.path()), ["docs/a.md", "vendor/a.md"]);
}

#[test]
fn a_pattern_the_user_adds_never_prunes() {
    let dir = project();
    write(dir.path(), "drafts/a.md", "");
    write(dir.path(), "docs/a.md", "");
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"drafts/\"]\n",
    );
    assert_eq!(walked(dir.path()), ["docs/a.md", "drafts/a.md"]);
}

#[test]
fn the_nearest_config_of_the_parent_governs() {
    let dir = project();
    write(dir.path(), "slopvac.toml", "schema_version = 3\n");
    write(dir.path(), "vendor/a.md", "");
    write(dir.path(), "pkg/vendor/a.md", "");
    write(
        dir.path(),
        "pkg/slopvac.toml",
        "schema_version = 3\nexclude = [\"!vendor/\"]\n",
    );
    assert_eq!(walked(dir.path()), ["pkg/vendor/a.md"]);
}

#[test]
fn a_config_that_fails_to_load_opens_every_directory_below_it() {
    let dir = project();
    write(dir.path(), "slopvac.toml", "schema_version = [\n");
    write(dir.path(), "vendor/a.md", "");
    assert_eq!(walked(dir.path()), ["vendor/a.md"]);
}

#[test]
fn a_version_control_directory_is_never_opened_whatever_the_config_says() {
    let dir = project();
    write(
        dir.path(),
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"!**\"]\n",
    );
    write(dir.path(), ".hg/a.md", "");
    write(dir.path(), ".jj/a.md", "");
    write(dir.path(), "docs/a.md", "");
    assert_eq!(walked(dir.path()), ["docs/a.md"]);
}
