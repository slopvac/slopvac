//! A named directory whose files `exclude` all covers gets the `input-excluded` notice, so a
//! run of no documents says why (config.md, section 4). A directory with a file that no
//! pattern covers gets none.

use std::ffi::OsStr;
use std::fs;
use std::path::Path;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// A repository whose config excludes `patterns`, holding each file of `files`.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn project(patterns: &[&str], files: &[&str]) -> tempfile::TempDir {
    let guard = tempfile::tempdir().unwrap();
    let root = guard.path();
    fs::create_dir(root.join(".git")).unwrap();
    let list: Vec<String> = patterns.iter().map(|p| format!("{p:?}")).collect();
    fs::write(
        root.join("slopvac.toml"),
        format!("schema_version = 3\nexclude = [{}]\n", list.join(", ")),
    )
    .unwrap();
    for file in files {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "# A\n\nText here.\n").unwrap();
    }
    guard
}

/// What `slopvac lint <targets>` in `dir` reports: the paths of its documents, and its
/// top-level `input-excluded` notices as (path, message).
#[derive(Debug)]
struct Run {
    documents: Vec<String>,
    notices: Vec<(String, String)>,
}

#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn lint<S: AsRef<OsStr>>(dir: &Path, targets: &[S]) -> Run {
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .arg("lint")
        .args(targets)
        .args(["--format", "json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let documents = report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap().to_owned())
        .collect();
    let notices = report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["code"] == "input-excluded")
        .map(|n| {
            (
                n["path"].as_str().unwrap_or_default().to_owned(),
                n["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    Run { documents, notices }
}

/// The paths that the notices of `run` name.
fn paths(run: &Run) -> Vec<&str> {
    run.notices.iter().map(|(path, _)| path.as_str()).collect()
}

/// One pattern that covers every file of the named directory is the one the notice names.
#[test]
fn a_named_directory_whose_files_one_pattern_covers_gets_the_notice() {
    let dir = project(&["drafts/a.md"], &["drafts/a.md"]);
    let run = lint(dir.path(), &["drafts"]);
    assert_eq!(paths(&run), ["drafts"], "{run:?}");
    assert!(run.notices[0].1.contains("`drafts/a.md`"), "{run:?}");
    assert!(run.documents.is_empty(), "{run:?}");
}

/// The notice names the directory that discovery walked, so an operand that climbs out of a
/// missing directory names `drafts`, and a directory named twice gets one notice.
#[rstest]
#[case(&["absent/../drafts"])]
#[case(&["drafts", "./drafts"])]
fn a_directory_operand_gets_the_notice_of_the_directory_it_walks(#[case] targets: &[&str]) {
    let dir = project(&["drafts/a.md"], &["drafts/a.md"]);
    let run = lint(dir.path(), targets);
    assert_eq!(paths(&run), ["drafts"], "{run:?}");
    assert!(run.documents.is_empty(), "{run:?}");
}

/// A pattern that matches no file on disk excludes nothing, so the directory gets no notice.
#[test]
fn a_named_directory_with_a_kept_file_gets_no_notice() {
    let dir = project(&["drafts/probe.md"], &["drafts/keep.md"]);
    let run = lint(dir.path(), &["drafts"]);
    assert_eq!(run.notices, [], "{run:?}");
    assert_eq!(run.documents, ["drafts/keep.md"], "{run:?}");
}

/// A file that an earlier operand already linted still counts as kept for the directory, in
/// either operand order.
#[rstest]
#[case(&["drafts/kept", "drafts"])]
#[case(&["drafts", "drafts/kept"])]
fn a_directory_with_a_file_another_operand_lints_gets_no_notice(#[case] targets: &[&str]) {
    let dir = project(&["drafts/a.md"], &["drafts/a.md", "drafts/kept/b.md"]);
    let run = lint(dir.path(), targets);
    assert_eq!(run.notices, [], "{run:?}");
    assert_eq!(run.documents, ["drafts/kept/b.md"], "{run:?}");
}

/// A file named before its directory keeps its own notice, and the directory gets one too.
#[test]
fn an_excluded_file_named_before_its_directory_leaves_the_directory_notice() {
    let dir = project(&["drafts/a.md"], &["drafts/a.md"]);
    let run = lint(dir.path(), &["drafts/a.md", "drafts"]);
    assert_eq!(paths(&run), ["drafts/a.md", "drafts"], "{run:?}");
    assert!(run.documents.is_empty(), "{run:?}");
}

/// With no one pattern deciding every file, the notice names the pattern that decides each
/// file, the last that matches it. `drafts/*` also matches `drafts/b.md`, but `drafts/b.md`
/// decides it, so both are named.
#[rstest]
#[case(&["drafts/a.md", "drafts/b.md"])]
#[case(&["drafts/*", "drafts/b.md"])]
fn a_directory_whose_files_two_patterns_decide_names_both(#[case] patterns: &[&str]) {
    let dir = project(patterns, &["drafts/a.md", "drafts/b.md"]);
    let run = lint(dir.path(), &["drafts"]);
    assert_eq!(paths(&run), ["drafts"], "{run:?}");
    let message = &run.notices[0].1;
    for pattern in patterns {
        assert!(message.contains(&format!("`{pattern}`")), "{run:?}");
    }
    assert!(run.documents.is_empty(), "{run:?}");
}

/// Discovery reads an operand as UTF-8 text, so `drafts` with an invalid byte walks the
/// directory named with the replacement character, and the two operands get its one notice.
/// Linux only: APFS refuses to create a name that is not UTF-8.
#[cfg(target_os = "linux")]
#[test]
fn two_operands_that_walk_one_directory_as_text_get_one_notice() {
    use std::os::unix::ffi::OsStrExt;

    let walked = "drafts\u{FFFD}";
    let file = format!("{walked}/a.md");
    let dir = project(&[&file], &[&file]);
    let raw = OsStr::from_bytes(b"drafts\x80");
    fs::create_dir(dir.path().join(raw)).expect("mkdir");
    let run = lint(dir.path(), &[raw, OsStr::new(walked)]);
    assert_eq!(paths(&run), [walked], "{run:?}");
    assert!(run.documents.is_empty(), "{run:?}");
}
