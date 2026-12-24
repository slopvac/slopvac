//! `validate <dir>` walks the same documents as `lint <dir>`: hidden files and directories
//! count, `node_modules` and `target` do not, and a symlink met during the walk is skipped.
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use rstest::rstest;
use snapbox::cmd::{Command, cargo_bin};

#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn write(root: &Path, rel: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "Text.\n").unwrap();
}

/// A project whose config keeps the default `exclude`, which leaves out the dependency and build
/// directories: `lint` drops those files by the config and `validate` prunes them in its walk.
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn project(files: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    for f in files {
        write(dir.path(), f);
    }
    dir
}

#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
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

/// The document paths `lint` read, relative to the project.
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn linted(dir: &Path) -> BTreeSet<String> {
    let json: serde_json::Value =
        serde_json::from_str(&run(dir, &["lint", ".", "--format", "json"])).unwrap();
    json["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            let path = d["path"].as_str().unwrap();
            path.strip_prefix("./").unwrap_or(path).to_owned()
        })
        .collect()
}

/// What `validate` read: the count of documents (its own count includes the one config file)
/// and its full output, which names every file that has a problem.
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a failed test"
)]
fn validated(dir: &Path) -> (usize, String) {
    let out = Command::new(cargo_bin!("slopvac"))
        .current_dir(dir)
        .env("SLOPVAC_OFFLINE", "1")
        .args(["validate", "."])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let n: usize = text
        .lines()
        .find_map(|l| l.strip_prefix("checked "))
        .and_then(|s| s.split(' ').next())
        .expect("validate output has a `checked N` line")
        .parse()
        .unwrap();
    (n - 1, text)
}

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|p| (*p).to_owned()).collect()
}

#[rstest]
#[case::bare_md(".md", true)]
// U+212A KELVIN SIGN lower-cases to `k` under Unicode rules only.
#[case::unicode_case("a.mar\u{212A}down", true)]
#[case::upper_suffix("docs/A.MD", true)]
#[case::hidden_dir(".hidden/a.md", true)]
#[case::node_modules("node_modules/x.md", false)]
#[case::target("target/x.md", false)]
#[case::nested_skip_dir("docs/node_modules/x.md", false)]
#[case::plain("docs/a.md", true)]
fn one_file_is_counted_alike(#[case] rel: &str, #[case] selected: bool) {
    let dir = project(&[rel]);
    let expected = if selected { set(&[rel]) } else { set(&[]) };
    assert_eq!(linted(dir.path()), expected, "lint");
    assert_eq!(validated(dir.path()).0, expected.len(), "validate");
}

#[cfg(unix)]
#[test]
fn a_symlinked_document_is_skipped_by_both() {
    let dir = project(&["real/b.md"]);
    std::os::unix::fs::symlink("real/b.md", dir.path().join("link.md")).unwrap();
    let expected = set(&["real/b.md"]);
    assert_eq!(linted(dir.path()), expected, "lint");
    assert_eq!(validated(dir.path()).0, expected.len(), "validate");
}

/// A document with its own invalid directive, so `validate` reports it under its own path.
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn write_bad(root: &Path, rel: &str, key: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("<!-- slopvac: {key}=code -->\nText.\n")).unwrap();
}

/// The `--> path:line:col` locations of a `validate` report, as paths.
fn reported(output: &str) -> BTreeSet<String> {
    output
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix("--> "))
        .filter_map(|l| l.split(':').next())
        .map(|p| p.strip_prefix("./").unwrap_or(p).to_owned())
        .collect()
}

/// Run `validate .`, returning its exit status and output.
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn validate_report(dir: &Path) -> (Option<i32>, String) {
    let out = Command::new(cargo_bin!("slopvac"))
        .current_dir(dir)
        .env("SLOPVAC_OFFLINE", "1")
        .args(["validate", "."])
        .output()
        .unwrap();
    (out.status.code(), String::from_utf8(out.stdout).unwrap())
}

/// Kept documents with a bad directive each carry a distinct one; pruned ones carry others.
/// The bare `.md` and the Kelvin-sign name are kept but clean: the directive reader does not
/// read them by name, so `validate` counts them without reporting them. Returns the project, the
/// kept paths and the paths `validate` must report.
fn bad_tree() -> (tempfile::TempDir, BTreeSet<String>, BTreeSet<String>) {
    let dir = project(&[".md", "a.mar\u{212A}down"]);
    let bad = [
        (".hidden/a.md", "kept_c"),
        ("real/b.md", "kept_d"),
        ("docs/A.MD", "kept_e"),
    ];
    for (rel, key) in bad {
        write_bad(dir.path(), rel, key);
    }
    for (i, pruned) in ["node_modules/x.md", "target/x.md", "docs/vendor/y.md"]
        .into_iter()
        .enumerate()
    {
        write_bad(dir.path(), pruned, &format!("pruned_{i}"));
    }
    let reported: BTreeSet<String> = bad.iter().map(|(r, _)| (*r).to_owned()).collect();
    let mut kept = reported.clone();
    kept.extend([".md".to_owned(), "a.mar\u{212A}down".to_owned()]);
    (dir, kept, reported)
}

#[test]
fn a_mixed_tree_reports_the_same_set() {
    let (dir, kept, bad) = bad_tree();
    let (status, output) = validate_report(dir.path());
    assert_eq!(status, Some(1), "{output}");
    assert_eq!(reported(&output), bad, "{output}");
    assert_eq!(validated_count(&output), kept.len(), "{output}");
    assert_eq!(lint_paths_of_bad_tree(dir.path()), kept, "lint");
}

#[cfg(unix)]
#[test]
fn a_symlinked_document_is_not_reported_in_a_mixed_tree() {
    let (dir, kept, bad) = bad_tree();
    std::os::unix::fs::symlink("real/b.md", dir.path().join("link.md")).unwrap();
    let (status, output) = validate_report(dir.path());
    assert_eq!(status, Some(1), "{output}");
    assert_eq!(reported(&output), bad, "{output}");
    assert_eq!(validated_count(&output), kept.len(), "{output}");
    assert_eq!(lint_paths_of_bad_tree(dir.path()), kept, "lint");
}

fn validated_count(output: &str) -> usize {
    output
        .lines()
        .find_map(|l| l.strip_prefix("checked "))
        .and_then(|s| s.split(' ').next())
        .and_then(|n| n.parse::<usize>().ok())
        .map_or(0, |n| n - 1)
}

/// The documents `lint` read. The bad directives make it exit 2, incomplete.
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn lint_paths_of_bad_tree(dir: &Path) -> BTreeSet<String> {
    let out = Command::new(cargo_bin!("slopvac"))
        .current_dir(dir)
        .env("SLOPVAC_OFFLINE", "1")
        .args(["lint", ".", "--format", "json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "lint exit status");
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    json["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            let path = d["path"].as_str().unwrap();
            path.strip_prefix("./").unwrap_or(path).to_owned()
        })
        .collect()
}
