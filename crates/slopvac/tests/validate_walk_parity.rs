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

/// A project whose config has no excludes, so only the walk's own pruning drops a file.
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn project(files: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\nexclude = []\n",
    )
    .unwrap();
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

/// The pruned files carry a bad directive, so a walk that enters their directories makes
/// `validate` name them. The kept files are clean, so lint can read them.
#[cfg(unix)]
#[test]
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn a_mixed_tree_reports_the_same_set() {
    let dir = project(&[".md", "a.mar\u{212A}down", ".hidden/a.md", "real/b.md"]);
    for pruned in ["node_modules/x.md", "target/x.md", "docs/vendor/y.md"] {
        let path = dir.path().join(pruned);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "<!-- slopvac: contexts=code -->\nText.\n").unwrap();
    }
    std::os::unix::fs::symlink("real/b.md", dir.path().join("link.md")).unwrap();
    let expected = set(&[".md", "a.mar\u{212A}down", ".hidden/a.md", "real/b.md"]);
    assert_eq!(linted(dir.path()), expected, "lint");
    let (count, output) = validated(dir.path());
    assert_eq!(count, expected.len(), "validate: {output}");
    for pruned in ["node_modules", "target", "vendor"] {
        assert!(
            !output.contains(pruned),
            "validate walked {pruned}: {output}"
        );
    }
}
