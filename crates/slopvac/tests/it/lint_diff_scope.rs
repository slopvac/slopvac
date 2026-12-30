//! `slopvac lint --diff-base` and `--diff-working-tree` through the installed binary: the run
//! checks only the targets with changed lines, and reports, scores and fixes only the
//! findings on them (compat rows `opt:lint:--diff-base`, `opt:lint:--diff-working-tree`,
//! `behavior:diff-base-changed-lines` and `behavior:diff-working-tree-*`; policies.md 1.9
//! and 3.5).
//!
//! Each test skips when git is not installed.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: the shared support module panics on a broken fixture"
)]

use std::fs;

use predicates::prelude::*;
use rstest::rstest;
use serde_json::Value;

use crate::support;

use support::git::Repo;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const CAP: u64 = 64 * 1024 * 1024;

/// Turns on the STE rule that substitutes "use" for "leverage". STE ships off.
const CONFIG: &str =
    "schema_version = 3\n\n[rules]\n\"ste-words.approved-word-substitution\" = \"warning\"\n";

/// Line 3 holds "robust", two error findings.
const BASE: &str = "# Title\n\nIt is robust.\n";
/// A line with one warning finding (first-person plural) and no error.
const WARNING_LINE: &str = "We read the file.\n";

/// A repository with `slopvac.toml` and `a.md` holding `text`, committed.
fn repo_with(text: &str) -> Option<(Repo, String)> {
    let repo = Repo::new()?;
    repo.write("slopvac.toml", CONFIG);
    repo.write("a.md", text);
    let base = repo.commit("base");
    Some((repo, base))
}

/// The JSON report of `slopvac lint <args> --format json`, with its exit code.
fn report(repo: &Repo, args: &[&str]) -> (Value, Option<i32>) {
    let out = repo
        .slopvac()
        .arg("lint")
        .args(args)
        .args(["--format", "json"])
        .output()
        .expect("run");
    let json = serde_json::from_slice(&out.stdout).unwrap_or_else(|err| {
        panic!(
            "not JSON ({err}): {}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (json, out.status.code())
}

/// The `(line, rule)` of each finding of the report's one document.
fn findings(report: &Value) -> Vec<(u64, String)> {
    let documents = report["documents"].as_array().expect("documents");
    assert_eq!(documents.len(), 1, "{report}");
    documents[0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| {
            (
                f["line"].as_u64().expect("line"),
                f["rule_id"].as_str().expect("rule").to_owned(),
            )
        })
        .collect()
}

/// The lines that the findings of the report's one document are on.
fn lines(report: &Value) -> Vec<u64> {
    let mut lines: Vec<u64> = findings(report).into_iter().map(|(line, _)| line).collect();
    lines.dedup();
    lines
}

/// Asserts that the report has no documents and passed.
fn assert_empty(report: &Value) {
    assert_eq!(report["documents"], serde_json::json!([]), "{report}");
    assert_eq!(report["summary"]["documents"], 0, "{report}");
    assert_eq!(report["summary"]["passed"], true, "{report}");
}

mod compat {
    mod preserve {
        use super::super::*;

        /// Compat: behavior:diff-base-changed-lines
        #[test]
        fn the_base_scope_reports_scores_and_gates_only_the_added_lines() {
            let Some((repo, base)) = repo_with(BASE) else {
                return;
            };
            repo.write("a.md", format!("{BASE}{WARNING_LINE}"));
            repo.commit("add a line");

            let (whole, whole_code) = report(&repo, &["a.md"]);
            let (scoped, scoped_code) = report(&repo, &["a.md", "--diff-base", &base]);

            // The whole file fails its gate on the errors of line 3.
            assert_eq!(whole_code, Some(1), "{whole}");
            assert!(lines(&whole).contains(&3), "{whole}");
            // The scope keeps the findings of line 4 alone, and the gate and score count
            // only those.
            assert_eq!(scoped_code, Some(0), "{scoped}");
            let in_scope: Vec<_> = findings(&whole)
                .into_iter()
                .filter(|(line, _)| *line == 4)
                .collect();
            assert!(!in_scope.is_empty(), "{whole}");
            assert_eq!(findings(&scoped), in_scope, "{scoped}");
            let document = &scoped["documents"][0];
            assert_eq!(document["total_findings"], in_scope.len(), "{scoped}");
            assert_eq!(document["errors"], 0, "{scoped}");
            assert_eq!(scoped["summary"]["findings"], in_scope.len(), "{scoped}");
            assert!(
                scoped["summary"]["score"].as_f64() > whole["summary"]["score"].as_f64(),
                "{scoped}\n{whole}"
            );
        }

        /// Compat: opt:lint:--diff-base
        #[test]
        fn the_base_scope_leaves_out_a_file_the_branch_did_not_change() {
            let Some((repo, _)) = repo_with(BASE) else {
                return;
            };
            repo.write("b.md", BASE);
            repo.commit("add b");
            let trunk = repo.git(&["rev-parse", "--abbrev-ref", "HEAD"]);
            repo.git(&["checkout", "-qb", "topic"]);
            repo.write("b.md", format!("{BASE}{WARNING_LINE}"));
            repo.commit("edit b on the branch");

            // The base is a branch name: the scope is what `topic` added since it left it.
            let (scoped, code) = report(&repo, &["a.md", "b.md", "--diff-base", &trunk]);
            let documents = scoped["documents"].as_array().expect("documents");
            assert_eq!(code, Some(0), "{scoped}");
            assert_eq!(documents.len(), 1, "{scoped}");
            assert_eq!(documents[0]["path"], "b.md", "{scoped}");
        }

        /// Compat: opt:lint:--diff-working-tree
        #[test]
        fn the_working_tree_scope_leaves_out_a_file_with_no_change() {
            let Some((repo, _)) = repo_with(BASE) else {
                return;
            };
            // Nothing changed since the commit, so nothing is checked and the run passes.
            let (scoped, code) = report(&repo, &["a.md", "--diff-working-tree"]);
            assert_eq!(code, Some(0), "{scoped}");
            assert_empty(&scoped);
        }

        /// Compat: behavior:diff-working-tree-staged
        #[test]
        fn a_staged_edit_is_in_the_working_tree_scope() {
            let Some((repo, _)) = repo_with(BASE) else {
                return;
            };
            repo.write("a.md", format!("{BASE}{WARNING_LINE}"));
            repo.git(&["add", "a.md"]);
            let (scoped, code) = report(&repo, &["a.md", "--diff-working-tree"]);
            assert_eq!(code, Some(0), "{scoped}");
            assert_eq!(lines(&scoped), [4], "{scoped}");
        }

        /// Compat: behavior:diff-working-tree-unstaged
        #[test]
        fn an_unstaged_edit_is_in_the_working_tree_scope() {
            let Some((repo, _)) = repo_with(BASE) else {
                return;
            };
            repo.write("a.md", format!("{BASE}{WARNING_LINE}"));
            let (scoped, code) = report(&repo, &["a.md", "--diff-working-tree"]);
            assert_eq!(code, Some(0), "{scoped}");
            assert_eq!(lines(&scoped), [4], "{scoped}");
        }

        /// Compat: behavior:diff-working-tree-untracked
        #[test]
        fn an_untracked_file_is_in_scope_in_every_line() {
            let Some((repo, _)) = repo_with(BASE) else {
                return;
            };
            repo.write("new.md", format!("{BASE}{WARNING_LINE}"));
            let (whole, _) = report(&repo, &["new.md"]);
            let (scoped, code) = report(&repo, &["new.md", "--diff-working-tree"]);
            assert_eq!(code, Some(1), "{scoped}");
            assert_eq!(findings(&scoped), findings(&whole), "{scoped}");
            assert_eq!(lines(&scoped), [3, 4], "{scoped}");
        }
    }
}

#[test]
fn fix_with_a_scope_leaves_an_unchanged_line_alone() -> TestResult {
    let Some((repo, _)) = repo_with("# Title\n\nWe leverage the parser.\n") else {
        return Ok(());
    };
    repo.write(
        "a.md",
        "# Title\n\nWe leverage the parser.\nThey leverage the tool.\n",
    );
    repo.slopvac()
        .args(["lint", "--fix", "--diff-working-tree", "a.md"])
        .assert()
        .code(0);
    assert_eq!(
        fs::read_to_string(repo.path("a.md"))?,
        "# Title\n\nWe leverage the parser.\nThey use the tool.\n"
    );
    Ok(())
}

#[test]
fn a_run_with_no_changed_target_prints_an_empty_text_report_and_passes() {
    let Some((repo, _)) = repo_with(BASE) else {
        return;
    };
    repo.slopvac()
        .args(["lint", "a.md", "--diff-working-tree"])
        .assert()
        .code(0)
        .stdout(
            "PASS: 0 documents, 0 errors, 0 warnings, 0 suggestions, 0 notices, 0 words\nscore 100.0, -\n",
        )
        .stderr("");
}

#[test]
fn a_target_outside_the_work_tree_is_left_out() -> TestResult {
    let Some((repo, _)) = repo_with(BASE) else {
        return Ok(());
    };
    let outside = tempfile::tempdir_in(support::neutral_dir())?;
    let path = outside.path().join("o.md");
    fs::write(&path, BASE)?;
    let (scoped, code) = report(
        &repo,
        &[path.to_str().expect("UTF-8"), "--diff-working-tree"],
    );
    assert_eq!(code, Some(0), "{scoped}");
    assert_empty(&scoped);
    Ok(())
}

/// Turns on the noun-stack and paragraph-length metrics. STE ships off.
const METRIC_CONFIG: &str = "schema_version = 3\n\n[rules]\n\
\"ste-descriptive.paragraph-too-many-sentences\" = \"warning\"\n\
\"ste-nouns.multiword-noun-too-long\" = \"warning\"\n";

/// Line 3 starts a long sentence that runs to line 5 and holds a noun stack on line 3.
/// Line 7 is an unrelated long sentence, and line 9 a paragraph of seven sentences.
const METRICS: &str = "# Title\n\n\
The team checks the server configuration file backup policy document every week and\n\
the parser reads the file and the writer stores the result in the old archive and the\n\
reader opens the store and the clerk reads the record and the owner reads the log.\n\n\
The parser reads the file and the writer stores the result and the reader opens the \
store and the clerk reads the record and the owner reads the log and the lead signs it today.\n\n\
We read it. We store it. We open it. We close it. We send it. We keep it. We test it.\n";

/// The `(line, end line, rule)` of each metric finding of the report's one document.
fn metric_spans(report: &Value) -> Vec<(u64, u64, String)> {
    report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| {
            let rule = f["rule_id"].as_str().expect("rule");
            [
                "core:prose-craft.sentence-length",
                "core:ste-nouns.multiword-noun-too-long",
                "core:ste-descriptive.paragraph-too-many-sentences",
            ]
            .contains(&rule)
        })
        .map(|f| {
            (
                f["line"].as_u64().expect("line"),
                f["end_line"].as_u64().expect("end line"),
                f["rule_id"].as_str().expect("rule").to_owned(),
            )
        })
        .collect()
}

/// An edit on line 4 alone, the continuation of the sentence that starts on line 3.
#[rstest]
#[case::working_tree(false)]
#[case::base(true)]
fn heavy_a_metric_finding_is_kept_when_a_changed_line_meets_its_span(#[case] base: bool) {
    let Some(repo) = Repo::new() else {
        return;
    };
    repo.write("slopvac.toml", METRIC_CONFIG);
    repo.write("long.md", METRICS);
    let first = repo.commit("base");
    let rule = |r: &str| r.to_owned();
    let (whole, _) = report(&repo, &["long.md"]);
    assert_eq!(
        metric_spans(&whole),
        [
            (3, 5, rule("core:prose-craft.sentence-length")),
            (3, 3, rule("core:ste-nouns.multiword-noun-too-long")),
            (7, 7, rule("core:prose-craft.sentence-length")),
            (
                9,
                9,
                rule("core:ste-descriptive.paragraph-too-many-sentences")
            ),
        ],
        "{whole}"
    );
    repo.write("long.md", METRICS.replace("old archive", "new archive"));
    let scope: &[&str] = if base {
        repo.commit("edit the continuation");
        &["long.md", "--diff-base", &first]
    } else {
        &["long.md", "--diff-working-tree"]
    };
    let (scoped, _) = report(&repo, scope);
    // The sentence's span meets line 4. The noun stack's own span is line 3 alone, and the
    // other sentence and the paragraph are on unchanged lines.
    assert_eq!(
        metric_spans(&scoped),
        [(3, 5, rule("core:prose-craft.sentence-length"))],
        "{scoped}"
    );
}

#[test]
fn both_scope_flags_are_a_usage_error() {
    let Some((repo, _)) = repo_with(BASE) else {
        return;
    };
    repo.slopvac()
        .args(["lint", "a.md", "--diff-base", "HEAD", "--diff-working-tree"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::starts_with("error[usage]: "))
        .stderr(predicate::str::contains("cannot be used with"));
}

#[test]
fn an_invalid_revision_refuses_the_run_with_no_report() {
    let Some((repo, _)) = repo_with(BASE) else {
        return;
    };
    repo.slopvac()
        .args(["lint", "a.md", "--diff-base", "no-such-rev", "--format", "json"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(
            "error[diff-scope-failed]: cannot determine the changed lines: the base revision does not name a commit\n",
        );
}

#[test]
fn a_directory_outside_a_work_tree_refuses_the_run_without_its_path() -> TestResult {
    let Some(repo) = Repo::new() else {
        return Ok(());
    };
    let outside = tempfile::tempdir_in(support::neutral_dir())?;
    let dir = fs::canonicalize(outside.path())?;
    fs::write(dir.join("a.md"), BASE)?;
    let out = repo
        .slopvac()
        .current_dir(&dir)
        .args(["lint", "a.md", "--diff-working-tree"])
        .output()?;
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.starts_with(
            "error[diff-scope-failed]: cannot determine the changed lines: the working directory is not inside a Git repository\n"
        ),
        "{stderr}"
    );
    assert!(!stderr.contains(&*dir.to_string_lossy()), "{stderr}");
    Ok(())
}

#[test]
fn an_oversized_changed_file_is_document_too_large_and_the_rest_is_reported() -> TestResult {
    let Some((repo, _)) = repo_with(BASE) else {
        return Ok(());
    };
    repo.write("a.md", format!("{BASE}{WARNING_LINE}"));
    // A sparse file one byte over the cap, untracked and so changed in every line.
    fs::File::create(repo.path("big.md"))?.set_len(CAP + 1)?;
    let out = repo
        .slopvac()
        .args([
            "lint",
            "a.md",
            "big.md",
            "--diff-working-tree",
            "--format",
            "json",
        ])
        .output()?;
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("error[document-too-large]: "), "{stderr}");
    assert!(stderr.contains("big.md"), "{stderr}");
    let scoped: Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(lines(&scoped), [4], "{scoped}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_named_symlink_is_scoped_by_the_changed_lines_of_its_target() -> TestResult {
    let Some((repo, _)) = repo_with(BASE) else {
        return Ok(());
    };
    std::os::unix::fs::symlink("a.md", repo.path("link.md"))?;
    // The untracked link changes nothing: its target has no change, so nothing is checked.
    let (unchanged, code) = report(&repo, &["link.md", "--diff-working-tree"]);
    assert_eq!(code, Some(0), "{unchanged}");
    assert_empty(&unchanged);
    // An edit of the target puts its changed lines, not the whole link, in scope.
    repo.write("a.md", format!("{BASE}{WARNING_LINE}"));
    let (changed, code) = report(&repo, &["link.md", "--diff-working-tree"]);
    assert_eq!(code, Some(0), "{changed}");
    assert_eq!(lines(&changed), [4], "{changed}");
    Ok(())
}

/// `a.md` committed as a base with one fixable "leverage", and again with a second line
/// that has one. Returns the repository and the base commit.
fn repo_with_a_committed_change() -> Option<(Repo, String)> {
    let (repo, base) = repo_with("# Title\n\nWe leverage the parser.\n")?;
    repo.write(
        "a.md",
        "# Title\n\nWe leverage the parser.\nThey leverage the tool.\n",
    );
    repo.commit("add a line");
    Some((repo, base))
}

/// Run `args` and return the exit code, stdout and stderr.
fn run_text(repo: &Repo, args: &[&str]) -> (Option<i32>, String, String) {
    let out = repo.slopvac().args(args).output().expect("run");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn nightly_an_unchanged_oversized_file_is_left_out_before_it_is_read() -> TestResult {
    let Some((repo, _)) = repo_with(BASE) else {
        return Ok(());
    };
    // Committed and unchanged, over the cap: no changed line, so it is never read.
    fs::File::create(repo.path("big.md"))?.set_len(CAP + 1)?;
    repo.commit("add a big file");
    repo.write("a.md", format!("{BASE}{WARNING_LINE}"));
    let (code, out, err) = run_text(
        &repo,
        &[
            "lint",
            "a.md",
            "big.md",
            "--diff-working-tree",
            "--format",
            "json",
        ],
    );
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(!err.contains("document-too-large"), "{err}");
    let scoped: Value = serde_json::from_str(&out)?;
    assert_eq!(lines(&scoped), [4], "{scoped}");
    assert_eq!(scoped["summary"]["documents"], 1, "{scoped}");
    Ok(())
}

#[test]
fn an_oversized_file_outside_the_work_tree_is_left_out_before_it_is_read() -> TestResult {
    let Some((repo, _)) = repo_with(BASE) else {
        return Ok(());
    };
    repo.write("a.md", format!("{BASE}{WARNING_LINE}"));
    let outside = tempfile::tempdir_in(support::neutral_dir())?;
    let path = outside.path().join("big.md");
    fs::File::create(&path)?.set_len(CAP + 1)?;
    let (code, out, err) = run_text(
        &repo,
        &[
            "lint",
            "a.md",
            path.to_str().expect("UTF-8"),
            "--diff-working-tree",
            "--format",
            "json",
        ],
    );
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(!err.contains("document-too-large"), "{err}");
    let scoped: Value = serde_json::from_str(&out)?;
    assert_eq!(lines(&scoped), [4], "{scoped}");
    Ok(())
}

const UNCOMMITTED: &str = "error[diff-scope-failed]: cannot determine the changed lines: a.md has uncommitted changes; commit them or use --diff-working-tree\n";

#[test]
fn fix_with_a_base_refuses_a_target_with_uncommitted_changes() {
    let Some((repo, base)) = repo_with_a_committed_change() else {
        return;
    };
    let dirty = "Intro line.\n# Title\n\nWe leverage the parser.\nThey leverage the tool.\n";
    repo.write("a.md", dirty);
    let (code, out, err) = run_text(&repo, &["lint", "--fix", "--diff-base", &base, "a.md"]);
    assert_eq!(code, Some(2), "{out}\n{err}");
    assert_eq!(out, "");
    assert_eq!(err, UNCOMMITTED);
    assert_eq!(
        fs::read_to_string(repo.path("a.md")).expect("read"),
        dirty,
        "the refusal comes before any write"
    );
}

#[test]
fn fix_with_a_base_refuses_a_glob_target_that_matches_an_uncommitted_file() {
    let Some((repo, base)) = repo_with_a_committed_change() else {
        return;
    };
    let dirty = "Intro line.\n# Title\n\nWe leverage the parser.\nThey leverage the tool.\n";
    repo.write("a.md", dirty);
    let (code, out, err) = run_text(&repo, &["lint", "--fix", "--diff-base", &base, "*.md"]);
    assert_eq!(code, Some(2), "{out}\n{err}");
    assert_eq!(out, "");
    assert_eq!(err, UNCOMMITTED);
    assert_eq!(fs::read_to_string(repo.path("a.md")).expect("read"), dirty);
}

#[test]
fn fix_with_a_base_refuses_a_file_that_replaces_a_staged_rename_source() {
    let Some((repo, base)) = repo_with_a_committed_change() else {
        return;
    };
    repo.git(&["mv", "a.md", "b.md"]);
    let replacement = "# Title\n\nWe leverage the parser.\nThey leverage the tool.\n";
    repo.write("a.md", replacement);
    let (code, out, err) = run_text(&repo, &["lint", "--fix", "--diff-base", &base, "a.md"]);
    assert_eq!(code, Some(2), "{out}\n{err}");
    assert_eq!(err, UNCOMMITTED);
    assert_eq!(
        fs::read_to_string(repo.path("a.md")).expect("read"),
        replacement
    );
}

#[test]
fn an_invalid_base_refuses_before_an_out_file_that_is_also_an_operand() {
    let Some((repo, _)) = repo_with(BASE) else {
        return;
    };
    let before = fs::read_to_string(repo.path("a.md")).expect("read");
    let (code, out, err) = run_text(
        &repo,
        &[
            "lint",
            "a.md",
            "--diff-base",
            "no-such-rev",
            "--format",
            "json",
            "--out",
            "a.md",
        ],
    );
    assert_eq!(code, Some(2), "{out}\n{err}");
    assert!(err.starts_with("error[diff-scope-failed]: "), "{err}");
    assert_eq!(fs::read_to_string(repo.path("a.md")).expect("read"), before);
}

#[test]
fn an_invalid_base_refuses_before_an_unreadable_explicit_config() {
    let Some((repo, _)) = repo_with(BASE) else {
        return;
    };
    let (code, out, err) = run_text(
        &repo,
        &[
            "lint",
            "a.md",
            "--diff-base",
            "no-such-rev",
            "--config",
            "missing.toml",
        ],
    );
    assert_eq!(code, Some(2), "{out}\n{err}");
    assert!(err.starts_with("error[diff-scope-failed]: "), "{err}");
}

/// The guard does not predict which files the operands reach, so a dirty file that is
/// changed in the base range refuses the run even when no operand names it. This replaces a
/// test that expected such a file to be ignored.
#[test]
fn fix_with_a_base_refuses_an_uncommitted_changed_file_outside_its_operands() {
    let Some((repo, base)) = repo_with_a_committed_change() else {
        return;
    };
    repo.write("b.md", "# Title\n\nSecond file.\n");
    repo.commit("add b");
    let dirty = "# Title\n\nSecond file, edited.\n";
    repo.write("b.md", dirty);
    let committed = fs::read_to_string(repo.path("a.md")).expect("read");
    let (code, out, err) = run_text(&repo, &["lint", "--fix", "--diff-base", &base, "a.md"]);
    assert_eq!(code, Some(2), "{out}\n{err}");
    assert_eq!(out, "");
    assert_eq!(
        err,
        "error[diff-scope-failed]: cannot determine the changed lines: b.md has uncommitted changes; commit them or use --diff-working-tree\n"
    );
    assert_eq!(
        fs::read_to_string(repo.path("a.md")).expect("read"),
        committed
    );
    assert_eq!(fs::read_to_string(repo.path("b.md")).expect("read"), dirty);
}

#[test]
fn fix_with_a_base_refuses_a_brace_alternative_that_leaves_its_prefix() {
    let Some((repo, base)) = repo_with_a_committed_change() else {
        return;
    };
    repo.write("docs/local.md", "# Local\n");
    let dirty = "Intro line.\n# Title\n\nWe leverage the parser.\nThey leverage the tool.\n";
    repo.write("a.md", dirty);
    let (code, out, err) = run_text(
        &repo,
        &[
            "lint",
            "--fix",
            "--diff-base",
            &base,
            "docs/{../a.md,local.md}",
        ],
    );
    assert_eq!(code, Some(2), "{out}\n{err}");
    assert_eq!(out, "");
    assert_eq!(err, UNCOMMITTED);
    assert_eq!(fs::read_to_string(repo.path("a.md")).expect("read"), dirty);
}

#[cfg(unix)]
#[test]
fn fix_with_a_base_refuses_a_glob_that_matches_a_symlink_to_an_uncommitted_file() {
    let Some((repo, base)) = repo_with_a_committed_change() else {
        return;
    };
    let dirty = "Intro line.\n# Title\n\nWe leverage the parser.\nThey leverage the tool.\n";
    repo.write("a.md", dirty);
    fs::create_dir(repo.path("links")).expect("mkdir");
    std::os::unix::fs::symlink("../a.md", repo.path("links/x.md")).expect("symlink");
    let (code, out, err) = run_text(
        &repo,
        &["lint", "--fix", "--diff-base", &base, "links/*.md"],
    );
    assert_eq!(code, Some(2), "{out}\n{err}");
    assert_eq!(out, "");
    assert_eq!(err, UNCOMMITTED);
    assert_eq!(fs::read_to_string(repo.path("a.md")).expect("read"), dirty);
}

#[test]
fn fix_with_a_base_still_fixes_the_changed_lines_of_a_committed_target() -> TestResult {
    let Some((repo, base)) = repo_with_a_committed_change() else {
        return Ok(());
    };
    let (code, out, err) = run_text(&repo, &["lint", "--fix", "--diff-base", &base, "a.md"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert_eq!(
        fs::read_to_string(repo.path("a.md"))?,
        "# Title\n\nWe leverage the parser.\nThey use the tool.\n"
    );
    Ok(())
}

#[test]
fn fix_with_the_working_tree_scope_still_works_on_a_dirty_target() -> TestResult {
    let Some((repo, _)) = repo_with_a_committed_change() else {
        return Ok(());
    };
    repo.write(
        "a.md",
        "Intro line.\n# Title\n\nWe leverage the parser.\nThey leverage the tool now.\n",
    );
    let (code, out, err) = run_text(&repo, &["lint", "--fix", "--diff-working-tree", "a.md"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert_eq!(
        fs::read_to_string(repo.path("a.md"))?,
        "Intro line.\n# Title\n\nWe leverage the parser.\nThey use the tool now.\n"
    );
    Ok(())
}

#[test]
fn fix_html_unavailable_counts_only_the_findings_on_changed_lines() -> TestResult {
    let Some(repo) = Repo::new() else {
        return Ok(());
    };
    repo.write("slopvac.toml", CONFIG);
    repo.write(
        "page.html",
        "<html><body>\n<p>We leverage the data.</p>\n</body></html>\n",
    );
    repo.commit("base");
    // The only fixable finding is on line 2, which the edit leaves alone.
    repo.write(
        "page.html",
        "<html><body>\n<p>We leverage the data.</p>\n<p>Plain words here.</p>\n</body></html>\n",
    );
    let (_, out, err) = run_text(
        &repo,
        &[
            "lint",
            "--fix",
            "--diff-working-tree",
            "page.html",
            "--format",
            "json",
        ],
    );
    let report: Value = serde_json::from_str(&out)?;
    let notices = report["notices"].as_array().cloned().unwrap_or_default();
    assert!(
        !notices.iter().any(|n| n["code"] == "fix-html-unavailable"),
        "{out}\n{err}"
    );
    Ok(())
}

#[test]
fn an_invalid_base_refuses_before_a_malformed_config_can_write_the_out_file() -> TestResult {
    let Some((repo, _)) = repo_with(BASE) else {
        return Ok(());
    };
    repo.write("slopvac.toml", "schema_version = [\n");
    repo.write("report.json", "keep me\n");
    let (code, out, err) = run_text(
        &repo,
        &[
            "lint",
            "a.md",
            "--diff-base",
            "no-such-rev",
            "--format",
            "json",
            "--out",
            "report.json",
        ],
    );
    assert_eq!(code, Some(2), "{out}\n{err}");
    assert!(err.starts_with("error[diff-scope-failed]: "), "{err}");
    assert_eq!(fs::read_to_string(repo.path("report.json"))?, "keep me\n");
    Ok(())
}

#[test]
fn a_refused_revision_is_not_echoed() {
    let Some((repo, _)) = repo_with(BASE) else {
        return;
    };
    let absolute = format!("{}/secret", repo.root().display());
    for (revision, needle) in [("C:\\x\\y", "C:"), (absolute.as_str(), "secret")] {
        let (code, out, err) = run_text(&repo, &["lint", "a.md", "--diff-base", revision]);
        assert_eq!(code, Some(2), "{revision}: {out}\n{err}");
        assert!(err.starts_with("error[diff-scope-failed]: "), "{err}");
        assert!(!err.contains(needle), "{revision}: {err}");
        assert!(!err.contains(&*repo.root().to_string_lossy()), "{err}");
    }
}

#[test]
fn the_fixture_clears_inherited_git_selectors() {
    let mut command = std::process::Command::new("git");
    support::git::remove_git_variables(
        &mut command,
        ["GIT_DIR", "GIT_INDEX_FILE", "HOME"].map(std::ffi::OsString::from),
    );
    let cleared: Vec<_> = command
        .get_envs()
        .map(|(name, value)| (name.to_string_lossy().into_owned(), value.is_none()))
        .collect();
    assert_eq!(
        cleared,
        [
            ("GIT_DIR".to_owned(), true),
            ("GIT_INDEX_FILE".to_owned(), true)
        ]
    );
}

const DIRTY: &str = "Intro line.\n# Title\n\nWe leverage the parser.\nThey leverage the tool.\n";

/// Flag `a.md` with `flag`, then edit it without staging, so `git diff HEAD` cannot see the edit.
fn refused_with_a_flagged_dirty_file(flag: &[&str], before: &[&[&str]]) {
    let Some((repo, base)) = repo_with_a_committed_change() else {
        return;
    };
    for args in before {
        repo.git(args);
    }
    repo.git(flag);
    repo.write("a.md", DIRTY);
    let (code, out, err) = run_text(&repo, &["lint", "--fix", "--diff-base", &base, "a.md"]);
    assert_eq!(code, Some(2), "{out}\n{err}");
    assert_eq!(out, "");
    assert_eq!(
        err,
        "error[diff-scope-failed]: cannot determine the changed lines: a.md is marked assume-unchanged or skip-worktree in the index, and these index flags can hide unstaged edits from git; clearing the flag with `git update-index --no-assume-unchanged <path>` or `git update-index --no-skip-worktree <path>` is required before you retry base-scoped fixing\n"
    );
    assert_eq!(fs::read_to_string(repo.path("a.md")).expect("read"), DIRTY);
}

#[rstest]
#[case::assume_unchanged(&["update-index", "--assume-unchanged", "a.md"])]
#[case::skip_worktree(&["update-index", "--skip-worktree", "a.md"])]
fn fix_with_a_base_refuses_a_dirty_flagged_file(#[case] flag: &[&str]) {
    refused_with_a_flagged_dirty_file(flag, &[]);
}

#[test]
fn fix_with_a_base_refuses_a_present_skip_worktree_file_in_a_sparse_checkout() {
    // Sparse checkout on, and `a.md` present on disk: git clears skip-worktree in memory
    // for it, so only a query that ignores the sparse patterns still sees the flag.
    refused_with_a_flagged_dirty_file(
        &["update-index", "--skip-worktree", "a.md"],
        &[
            &["sparse-checkout", "init", "--no-cone"],
            &["sparse-checkout", "set", "/slopvac.toml"],
        ],
    );
}

#[test]
fn fix_with_a_base_ignores_a_clean_flagged_file_outside_the_base_scope() {
    let Some((repo, _)) = repo_with_a_committed_change() else {
        return;
    };
    repo.git(&["update-index", "--skip-worktree", "a.md"]);
    // The base is `HEAD`, so no file is in the base scope and the flagged `a.md` is outside it.
    let (code, out, err) = run_text(&repo, &["lint", "--fix", "--diff-base", "HEAD", "a.md"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(!err.contains("diff-scope-failed"), "{err}");
}

/// Under a prose-root `lint . --diff-working-tree`, a committed child config that does not load
/// reports nothing while none of its documents changed: the diff scope applies before the
/// config failure (policies.md 1.9). CI has git, so a skip there is a failure.
#[test]
fn an_unchanged_malformed_child_config_reports_no_failure_in_the_working_tree_scope() {
    let Some((repo, _)) = repo_with(BASE) else {
        assert!(std::env::var_os("CI").is_none(), "git is required in CI");
        return;
    };
    repo.write("child/slopvac.toml", "not [ toml");
    repo.write("child/b.md", BASE);
    repo.commit("child");
    repo.write("a.md", format!("{BASE}{WARNING_LINE}"));

    let (scoped, code) = report(&repo, &[".", "--diff-working-tree"]);

    assert_eq!(
        scoped["documents"].as_array().map(Vec::len),
        Some(1),
        "{scoped}"
    );
    assert_eq!(scoped["documents"][0]["path"], "a.md", "{scoped}");
    assert_ne!(code, Some(2), "{scoped}");
}
