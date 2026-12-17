//! `validate <dir>` walks the same documents as `lint <dir>`: hidden files and directories
//! count, `node_modules` and `target` do not, and a symlink met during the walk is skipped.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

use std::fs;
use std::path::Path;

use rstest::rstest;
use snapbox::cmd::{Command, cargo_bin};

fn write(root: &Path, rel: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "Text.\n").unwrap();
}

fn project(files: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    for f in files {
        write(dir.path(), f);
    }
    dir
}

fn run(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(cargo_bin!("slopvac"))
        .current_dir(dir)
        .env("SLOPVAC_OFFLINE", "1")
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn linted(dir: &Path) -> usize {
    let json: serde_json::Value =
        serde_json::from_str(&run(dir, &["lint", ".", "--format", "json"])).unwrap();
    usize::try_from(json["summary"]["documents"].as_u64().unwrap()).unwrap()
}

/// The number of documents `validate` read: its count includes the one config file.
fn validated(dir: &Path) -> usize {
    let out = run(dir, &["validate", "."]);
    let n: usize = out
        .strip_prefix("checked ")
        .and_then(|s| s.split(' ').next())
        .expect("validate output starts with `checked N`")
        .parse()
        .unwrap();
    n - 1
}

#[rstest]
#[case::bare_md(".md", 1)]
#[case::hidden_dir(".hidden/a.md", 1)]
#[case::node_modules("node_modules/x.md", 0)]
#[case::target("target/x.md", 0)]
#[case::nested_skip_dir("docs/node_modules/x.md", 0)]
#[case::plain("docs/a.md", 1)]
fn one_file_is_counted_alike(#[case] rel: &str, #[case] expected: usize) {
    let dir = project(&[rel]);
    assert_eq!(linted(dir.path()), expected, "lint");
    assert_eq!(validated(dir.path()), expected, "validate");
}

#[test]
fn a_symlinked_document_is_skipped_by_both() {
    let dir = project(&["real/b.md"]);
    std::os::unix::fs::symlink("real/b.md", dir.path().join("link.md")).unwrap();
    assert_eq!(linted(dir.path()), 1, "lint");
    assert_eq!(validated(dir.path()), 1, "validate");
}

#[test]
fn a_mixed_tree_reports_the_same_set() {
    let dir = project(&[
        ".md",
        ".hidden/a.md",
        "node_modules/x.md",
        "target/x.md",
        "real/b.md",
    ]);
    std::os::unix::fs::symlink("real/b.md", dir.path().join("link.md")).unwrap();
    assert_eq!(linted(dir.path()), 3);
    snapbox::assert_data_eq!(
        run(dir.path(), &["validate", "."]).trim_end(),
        snapbox::str!["checked 4 file(s): 0 problem(s)"]
    );
}
