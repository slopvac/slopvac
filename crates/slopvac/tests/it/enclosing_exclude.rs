//! An `exclude` of an enclosing config reaches the files under a nested config, and the nested
//! config cannot undo it (config.md, section 2, rule 8).

use std::fs;
use std::path::Path;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// The JSON report of `slopvac lint <target>` run in `dir`. The fixtures are clean, so the run
/// must exit 0 with no warning or error notice: a failed config would otherwise leave a partial
/// `documents` list that could still match.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn report(dir: &Path, target: &str) -> Value {
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(["lint", target, "--format", "json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let failures: Vec<&Value> = report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["level"] == "warning" || n["level"] == "error")
        .collect();
    assert!(failures.is_empty(), "{failures:?}");
    report
}

/// The sorted paths of the documents that `report` linted.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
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

/// The messages of the `input-excluded` notices of `report`.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn excluded_notices(report: &Value) -> Vec<String> {
    report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["code"] == "input-excluded")
        .map(|n| n["message"].as_str().unwrap().to_owned())
        .collect()
}

fn linted(dir: &Path) -> Vec<String> {
    documents(&report(dir, "."))
}

/// A repository whose root config excludes `sub/**`, with `nested` as `sub/slopvac.toml`.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn project(nested: &str) -> tempfile::TempDir {
    let guard = tempfile::tempdir().unwrap();
    let root = guard.path();
    fs::create_dir(root.join(".git")).unwrap();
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

/// Assert that `report`, of the named `shown`, linted nothing and names `sub/**` in its one
/// `input-excluded` notice.
fn assert_named_excluded(report: &Value, shown: &str) {
    assert_eq!(documents(report), Vec::<String>::new());
    let notices = excluded_notices(report);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains(shown), "{notices:?}");
    assert!(notices[0].contains("`sub/**`"), "{notices:?}");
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

/// A config between the root and a valid nested config that fails to load hides only its own
/// `exclude`: the root's still reaches the nested config's files.
#[test]
fn a_root_exclude_reaches_past_a_malformed_config_between() {
    let dir = project("schema_version = = 3\n");
    let deep = dir.path().join("sub/deep");
    fs::create_dir(&deep).unwrap();
    fs::write(deep.join("slopvac.toml"), "schema_version = 3\n").unwrap();
    fs::write(deep.join("e.md"), "# E\n\nText here.\n").unwrap();
    let named = report(dir.path(), "sub/deep/e.md");
    assert_named_excluded(&named, "sub/deep/e.md");
}

/// A nested config linked from outside the repository has its root outside it, but its
/// documents sit under the root config, whose `exclude` still drops them.
#[cfg(unix)]
#[test]
fn a_root_exclude_reaches_a_nested_config_linked_from_outside() {
    let dir = project("schema_version = 3\n");
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    let link = dir.path().join("sub/slopvac.toml");
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(outside.path().join("slopvac.toml"), &link).unwrap();
    assert_eq!(linted(dir.path()), ["a.md"]);
    let named = report(dir.path(), "sub/e.md");
    assert_named_excluded(&named, "sub/e.md");
}

/// `validate` skips the documents that lint excludes, through a nested config linked from
/// outside the repository too: a front-matter error in an excluded document is not reported.
#[cfg(unix)]
#[test]
fn validate_skips_a_root_excluded_document_under_a_linked_nested_config() {
    let dir = project("schema_version = 3\n");
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    let link = dir.path().join("sub/slopvac.toml");
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(outside.path().join("slopvac.toml"), &link).unwrap();
    fs::write(
        dir.path().join("sub/a.md"),
        "---\nslopvac:\n  v: 3\n  genre: no-such-genre\n---\n# A\n",
    )
    .unwrap();
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args(["validate", "sub/a.md"])
        .output()
        .unwrap();
    let errors: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .chain(String::from_utf8_lossy(&out.stderr).lines())
        .filter(|l| l.starts_with("error["))
        .map(str::to_owned)
        .collect();
    assert_eq!(errors, Vec::<String>::new());
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}

/// A named file whose nearest config fails to load, dropped by an exclusion above a valid
/// config between, gets the same `input-excluded` notice as when its config loads.
#[test]
fn a_named_file_under_a_failed_config_gets_the_notice_of_the_root_exclude() {
    let dir = project("schema_version = 3\n");
    let deep = dir.path().join("sub/deep");
    fs::create_dir(&deep).unwrap();
    fs::write(deep.join("slopvac.toml"), "schema_version = = 3\n").unwrap();
    fs::write(deep.join("e.md"), "# E\n\nText here.\n").unwrap();
    let named = report(dir.path(), "sub/deep/e.md");
    assert_named_excluded(&named, "sub/deep/e.md");
}

/// The JSON report of `slopvac lint` with `args` in `dir`, fed `stdin` when given. The run must
/// exit 0 with no warning or error notice.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn report_of(dir: &Path, args: &[&str], stdin: Option<&str>) -> Value {
    let mut command = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .arg("lint")
        .args(args)
        .args(["--format", "json"]);
    if let Some(text) = stdin {
        command = command.stdin(text);
    }
    let out = command.output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let failures: Vec<&Value> = report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["level"] == "warning" || n["level"] == "error")
        .collect();
    assert!(failures.is_empty(), "{failures:?}");
    report
}

/// A repository with `excluded/a.md` and `kept/a.md`, whose root config is `config` or absent.
/// With no config the built-in list excludes `vendor`, so `excluded` is `vendor` then.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn named_project(config: Option<&str>, excluded: &str) -> tempfile::TempDir {
    let guard = tempfile::tempdir().unwrap();
    let root = guard.path();
    fs::create_dir(root.join(".git")).unwrap();
    if let Some(config) = config {
        fs::write(root.join("slopvac.toml"), config).unwrap();
    }
    for dir in [excluded, "kept"] {
        fs::create_dir(root.join(dir)).unwrap();
        fs::write(root.join(dir).join("a.md"), "# A\n\nText here.\n").unwrap();
    }
    guard
}

const OWN_EXCLUDE: &str = "schema_version = 3\nexclude = [\"third_party/**\"]\n";

/// `--stdin-filename` under an `exclude` is not linted and gets the `input-excluded` notice,
/// as a named file does; a name outside it is linted.
#[rstest::rstest]
#[case::built_in_list(None, "vendor")]
#[case::config_exclude(Some(OWN_EXCLUDE), "third_party")]
fn a_stdin_filename_under_an_exclude_is_not_linted(
    #[case] config: Option<&str>,
    #[case] excluded: &str,
) {
    let project = named_project(config, excluded);
    let name = format!("{excluded}/a.md");
    let skipped = report_of(
        project.path(),
        &["--stdin", "--stdin-filename", &name],
        Some("# A\n\nText here.\n"),
    );
    assert_eq!(documents(&skipped), Vec::<String>::new());
    assert_eq!(excluded_notices(&skipped).len(), 1);

    let linted = report_of(
        project.path(),
        &["--stdin", "--stdin-filename", "kept/a.md"],
        Some("# A\n\nText here.\n"),
    );
    assert_eq!(documents(&linted).len(), 1);
    assert_eq!(excluded_notices(&linted), Vec::<String>::new());
}

/// A named directory that an `exclude` covers gets the `input-excluded` notice, not a silent
/// run of no documents; a directory outside it is linted.
#[rstest::rstest]
#[case::built_in_list(None, "vendor")]
#[case::config_exclude(Some(OWN_EXCLUDE), "third_party")]
fn a_named_excluded_directory_gets_the_notice(
    #[case] config: Option<&str>,
    #[case] excluded: &str,
) {
    let project = named_project(config, excluded);
    let skipped = report_of(project.path(), &[excluded], None);
    assert_eq!(documents(&skipped), Vec::<String>::new());
    let notices = excluded_notices(&skipped);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains(excluded), "{notices:?}");

    let linted = report_of(project.path(), &["kept"], None);
    assert_eq!(documents(&linted).len(), 1);
    assert_eq!(excluded_notices(&linted), Vec::<String>::new());
}

/// A repository whose root config is `config`, with `drafts/<file>` for each of `files`.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn drafts_project(config: &str, files: &[&str]) -> tempfile::TempDir {
    let guard = tempfile::tempdir().unwrap();
    let root = guard.path();
    fs::create_dir(root.join(".git")).unwrap();
    fs::write(root.join("slopvac.toml"), config).unwrap();
    for file in files {
        let path = root.join("drafts").join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "# A\n\nText here.\n").unwrap();
    }
    guard
}

/// The notice of a named directory follows what its walk found: it is given when `exclude`
/// covered every walked file, and not when the walk kept one, whichever path directly under
/// the directory a pattern would match.
#[rstest::rstest]
#[case::a_kept_file_beside_an_excluded_name(
    "drafts/probe.md",
    &["keep.md"],
    &["drafts/keep.md"],
    false
)]
#[case::a_partial_glob_that_keeps_a_nested_file(
    "drafts/*.md",
    &["a.md", "sub/b.md"],
    &["drafts/sub/b.md"],
    false
)]
#[case::every_walked_file_nested_and_excluded("drafts/sub/**", &["sub/b.md"], &[], true)]
fn a_named_directory_notice_follows_its_walk(
    #[case] pattern: &str,
    #[case] files: &[&str],
    #[case] linted: &[&str],
    #[case] noticed: bool,
) {
    let config = format!("schema_version = 3\nexclude = [\"{pattern}\"]\n");
    let project = drafts_project(&config, files);
    let report = report_of(project.path(), &["drafts"], None);
    assert_eq!(documents(&report), linted);
    let named_drafts: Vec<String> = excluded_notices(&report)
        .into_iter()
        .filter(|n| n.starts_with("drafts:"))
        .collect();
    assert_eq!(!named_drafts.is_empty(), noticed, "{report}");
}

/// Standard input is read and checked before `exclude` applies (config.md, section 2,
/// rule 7): a stream that is not UTF-8 fails with `input-not-utf8` and exit 2 whether or not
/// `exclude` covers its `--stdin-filename`.
#[rstest::rstest]
#[case::excluded_filename("vendor/a.md")]
#[case::included_filename("kept/a.md")]
fn a_stdin_stream_that_is_not_utf8_fails_before_exclude_applies(#[case] name: &str) {
    let project = named_project(None, "vendor");
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(project.path())
        .args([
            "lint",
            "--stdin",
            "--stdin-filename",
            name,
            "--format",
            "json",
        ])
        .stdin(vec![b'#', b' ', 0xff, b'\n'])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("input-not-utf8"), "{stderr}");
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains("input-excluded"),
        "{out:?}"
    );
}
