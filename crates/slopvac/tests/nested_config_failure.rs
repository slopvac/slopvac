//! A config that does not load stops only the documents under it, and its error names the
//! config file by a path the user can find (config.md, sections 1.4.1 and 2).
#![cfg(unix)]
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::path::Path;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

const BROKEN: &str = "schema_version = 3\nbogus = 1\n";
const CLEAN: &str = "# Title\n\nThe cat sat on the mat.\n";
/// A healthy document with one known finding, so a run that drops findings is caught.
const EXPECTED_RULES: &[&str] = &[
    "core:orwell.unsupported-evaluative",
    "core:prose-inflation.slop-lexicon",
];
const FLAWED: &str = "# Title\n\nIt is robust.\n";

struct Run {
    code: Option<i32>,
    report: Value,
    stderr: String,
}

fn lint(dir: &Path, args: &[&str]) -> Run {
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(["lint", "--format", "json"])
        .args(args)
        .output()
        .unwrap();
    Run {
        code: out.status.code(),
        report: serde_json::from_slice(&out.stdout).unwrap_or(Value::Null),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// A root config with `root_extra` lines, a clean `ok.md`, a clean `good/a.md`, and `bad/a.md`
/// under a config with an unknown key on line 2.
fn tree(root_extra: &str) -> tempfile::TempDir {
    let guard = tempfile::tempdir().unwrap();
    let root = guard.path();
    fs::create_dir_all(root.join("bad")).unwrap();
    fs::create_dir_all(root.join("good")).unwrap();
    fs::write(
        root.join("slopvac.toml"),
        format!("schema_version = 3\n{root_extra}"),
    )
    .unwrap();
    fs::write(root.join("ok.md"), CLEAN).unwrap();
    fs::write(root.join("good/a.md"), FLAWED).unwrap();
    fs::write(root.join("bad/a.md"), CLEAN).unwrap();
    fs::write(root.join("bad/b.md"), CLEAN).unwrap();
    fs::write(root.join("bad/slopvac.toml"), BROKEN).unwrap();
    guard
}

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

fn notices<'a>(report: &'a Value, code: &str) -> Vec<&'a Value> {
    let all = report["notices"].as_array().unwrap();
    all.iter().filter(|n| n["code"] == code).collect()
}

#[test]
fn a_nested_config_that_fails_leaves_the_other_documents_linted_and_reports_once() {
    let guard = tree("");
    let run = lint(guard.path(), &["."]);
    assert_eq!(run.code, Some(2), "stderr: {}", run.stderr);
    assert_eq!(documents(&run.report), ["good/a.md", "ok.md"]);
    // Two documents sit under the broken config; it is reported once.
    assert_eq!(notices(&run.report, "config-unknown-key").len(), 1);
    assert_eq!(run.report["summary"]["passed"], false);
    let good = run.report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["path"] == "good/a.md")
        .unwrap();
    let rules: Vec<&str> = good["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["rule_id"].as_str().unwrap())
        .collect();
    assert_eq!(rules, EXPECTED_RULES, "{good}");
}

#[test]
fn a_nested_config_error_names_its_file_in_the_notice_and_the_message() {
    let guard = tree("");
    let run = lint(guard.path(), &["."]);
    let notice = notices(&run.report, "config-unknown-key")[0];
    assert_eq!(notice["path"], "bad/slopvac.toml");
    assert!(
        notice["message"]
            .as_str()
            .unwrap()
            .contains("bad/slopvac.toml:2:1"),
        "{notice}"
    );
    assert!(
        run.stderr.contains("bad/slopvac.toml:2:1"),
        "{}",
        run.stderr
    );
}

/// How the config under `bad/` fails to load: the file it is in, and its text.
#[derive(Clone, Copy, Debug)]
enum Failure {
    Unknown,
    Dotfile,
    Pyproject,
}

impl Failure {
    /// The notice code of the failure.
    const fn code(self) -> &'static str {
        match self {
            Self::Unknown => "config-unknown-key",
            Self::Dotfile | Self::Pyproject => "config-legacy-version",
        }
    }

    /// Replace the config of `bad/` in `tree` with this failure.
    fn apply(self, root: &Path) {
        let bad = root.join("bad");
        match self {
            Self::Unknown => {}
            Self::Dotfile => {
                fs::remove_file(bad.join("slopvac.toml")).unwrap();
                fs::write(bad.join(".slopvac.toml"), "[rules]\n").unwrap();
            }
            Self::Pyproject => {
                fs::remove_file(bad.join("slopvac.toml")).unwrap();
                fs::write(bad.join("pyproject.toml"), "[tool.slopvac]\nx = 1\n").unwrap();
            }
        }
    }
}

#[rstest]
#[case::root(".", &["good/a.md", "ok.md"])]
#[case::directory("bad/", &[])]
#[case::file("bad/a.md", &[])]
fn a_nested_config_under_an_excluded_subtree_is_not_reported(
    #[case] target: &str,
    #[case] expected: &[&str],
    #[values(Failure::Unknown, Failure::Dotfile, Failure::Pyproject)] failure: Failure,
) {
    let guard = tree("exclude = [\"bad/**\"]\n");
    failure.apply(guard.path());
    // A clean sibling, so exit 0 shows no failure rather than a gate on its finding.
    fs::write(guard.path().join("good/a.md"), CLEAN).unwrap();
    let run = lint(guard.path(), &[target]);
    assert_eq!(
        run.code,
        Some(0),
        "{failure:?} {target}: stderr: {}",
        run.stderr
    );
    assert_eq!(notices(&run.report, failure.code()).len(), 0, "{failure:?}");
    assert!(run.stderr.is_empty(), "{failure:?}: {}", run.stderr);
    assert_eq!(documents(&run.report), expected, "{failure:?} {target}");
}

#[rstest]
#[case::root(&["."])]
#[case::directory(&["bad/"])]
#[case::file(&["bad/a.md"])]
#[case::two_files(&["bad/a.md", "bad/b.md"])]
fn a_nested_config_without_the_exclusion_is_reported_once_for_every_target(
    #[case] targets: &[&str],
    #[values(Failure::Unknown, Failure::Dotfile, Failure::Pyproject)] failure: Failure,
) {
    let guard = tree("");
    failure.apply(guard.path());
    let run = lint(guard.path(), targets);
    assert_eq!(
        run.code,
        Some(2),
        "{failure:?} {targets:?}: stderr: {}",
        run.stderr
    );
    assert_eq!(
        notices(&run.report, failure.code()).len(),
        1,
        "{failure:?} {targets:?}"
    );
}

/// Two nested configs extend two different files that share a base name; both are refused with
/// one code. The same file extended twice is one failure, a second file is another.
#[test]
fn distinct_external_files_with_one_name_are_reported_apart() {
    let guard = tempfile::tempdir().unwrap();
    let root = guard.path().join("work");
    for (dir, base) in [("one", "ext1"), ("two", "ext2"), ("three", "ext1")] {
        fs::create_dir_all(root.join(dir)).unwrap();
        fs::create_dir_all(guard.path().join(base)).unwrap();
        fs::write(guard.path().join(base).join("base.toml"), BROKEN).unwrap();
        fs::write(
            root.join(dir).join("slopvac.toml"),
            format!("schema_version = 3\nextends = [\"../../{base}/base.toml\"]\n"),
        )
        .unwrap();
        fs::write(root.join(dir).join("a.md"), CLEAN).unwrap();
    }
    fs::write(root.join("slopvac.toml"), "schema_version = 3\n").unwrap();
    let run = lint(&root, &["."]);
    assert_eq!(run.code, Some(2), "stderr: {}", run.stderr);
    assert_eq!(documents(&run.report), Vec::<String>::new());
    // `three` repeats the file of `one`: two failures, not three, and not one.
    assert_eq!(
        notices(&run.report, "config-unknown-key").len(),
        2,
        "{}",
        run.report["notices"]
    );
    assert_eq!(run.stderr.matches("error[config-unknown-key]").count(), 2);
}

#[test]
fn a_broken_config_of_the_run_root_names_its_file_in_the_notice() {
    let guard = tree("bogus = 1\n");
    let run = lint(guard.path(), &["ok.md"]);
    assert_eq!(run.code, Some(2));
    assert_eq!(
        notices(&run.report, "config-unknown-key")[0]["path"],
        "slopvac.toml"
    );
}

#[test]
fn an_extended_config_outside_the_root_is_named_by_its_redacted_label() {
    let guard = tempfile::tempdir().unwrap();
    let root = guard.path().join("work");
    fs::create_dir(&root).unwrap();
    fs::write(guard.path().join("parent.toml"), BROKEN).unwrap();
    fs::write(
        root.join("slopvac.toml"),
        "schema_version = 3\nextends = [\"../parent.toml\"]\n",
    )
    .unwrap();
    fs::write(root.join("a.md"), CLEAN).unwrap();
    let run = lint(&root, &["a.md"]);
    assert_eq!(run.code, Some(2));
    assert_eq!(
        notices(&run.report, "config-unknown-key")[0]["path"],
        "<external>/parent.toml"
    );
}

#[test]
fn a_missing_config_option_names_its_label_in_the_notice_path_and_the_message() {
    let guard = tree("");
    let run = lint(guard.path(), &["--config", "sub/x.toml", "ok.md"]);
    assert_eq!(run.code, Some(2), "stderr: {}", run.stderr);
    let all = run.report["notices"].as_array().unwrap();
    let notice = all.iter().find(|n| n["path"] == "sub/x.toml").unwrap();
    assert!(
        notice["message"].as_str().unwrap().contains("sub/x.toml"),
        "{notice}"
    );
}
