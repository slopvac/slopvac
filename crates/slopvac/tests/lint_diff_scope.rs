//! `slopvac lint --diff-base` and `--diff-working-tree` through the installed binary: the run
//! checks only the targets with changed lines, and reports, scores and fixes only the
//! findings on them (compat rows `opt:lint:--diff-base`, `opt:lint:--diff-working-tree`,
//! `behavior:diff-base-changed-lines` and `behavior:diff-working-tree-*`; policies.md 1.9
//! and 3.5).
//!
//! Each test skips when git is not installed.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: the shared support module panics on a broken fixture"
)]

use std::fs;

use predicates::prelude::*;
use serde_json::Value;

mod support;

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
        fn the_base_scope_reports_scores_and_gates_only_the_added_lines() -> TestResult {
            let Some((repo, base)) = repo_with(BASE) else {
                return Ok(());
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
            Ok(())
        }

        /// Compat: opt:lint:--diff-base
        #[test]
        fn the_base_scope_leaves_out_a_file_the_branch_did_not_change() -> TestResult {
            let Some((repo, _)) = repo_with(BASE) else {
                return Ok(());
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
            Ok(())
        }

        /// Compat: opt:lint:--diff-working-tree
        #[test]
        fn the_working_tree_scope_leaves_out_a_file_with_no_change() -> TestResult {
            let Some((repo, _)) = repo_with(BASE) else {
                return Ok(());
            };
            // Nothing changed since the commit, so nothing is checked and the run passes.
            let (scoped, code) = report(&repo, &["a.md", "--diff-working-tree"]);
            assert_eq!(code, Some(0), "{scoped}");
            assert_empty(&scoped);
            Ok(())
        }

        /// Compat: behavior:diff-working-tree-staged
        #[test]
        fn a_staged_edit_is_in_the_working_tree_scope() -> TestResult {
            let Some((repo, _)) = repo_with(BASE) else {
                return Ok(());
            };
            repo.write("a.md", format!("{BASE}{WARNING_LINE}"));
            repo.git(&["add", "a.md"]);
            let (scoped, code) = report(&repo, &["a.md", "--diff-working-tree"]);
            assert_eq!(code, Some(0), "{scoped}");
            assert_eq!(lines(&scoped), [4], "{scoped}");
            Ok(())
        }

        /// Compat: behavior:diff-working-tree-unstaged
        #[test]
        fn an_unstaged_edit_is_in_the_working_tree_scope() -> TestResult {
            let Some((repo, _)) = repo_with(BASE) else {
                return Ok(());
            };
            repo.write("a.md", format!("{BASE}{WARNING_LINE}"));
            let (scoped, code) = report(&repo, &["a.md", "--diff-working-tree"]);
            assert_eq!(code, Some(0), "{scoped}");
            assert_eq!(lines(&scoped), [4], "{scoped}");
            Ok(())
        }

        /// Compat: behavior:diff-working-tree-untracked
        #[test]
        fn an_untracked_file_is_in_scope_in_every_line() -> TestResult {
            let Some((repo, _)) = repo_with(BASE) else {
                return Ok(());
            };
            repo.write("new.md", format!("{BASE}{WARNING_LINE}"));
            let (whole, _) = report(&repo, &["new.md"]);
            let (scoped, code) = report(&repo, &["new.md", "--diff-working-tree"]);
            assert_eq!(code, Some(1), "{scoped}");
            assert_eq!(findings(&scoped), findings(&whole), "{scoped}");
            assert_eq!(lines(&scoped), [3, 4], "{scoped}");
            Ok(())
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
fn a_run_with_no_changed_target_prints_an_empty_text_report_and_passes() -> TestResult {
    let Some((repo, _)) = repo_with(BASE) else {
        return Ok(());
    };
    repo.slopvac()
        .args(["lint", "a.md", "--diff-working-tree"])
        .assert()
        .code(0)
        .stdout(
            "0 documents, 0 findings (0 errors, 0 warnings, 0 suggestions), score 100.0: PASS\n",
        )
        .stderr("");
    Ok(())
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

#[test]
fn a_metric_finding_has_no_source_range_and_is_left_out() -> TestResult {
    let Some(repo) = Repo::new() else {
        return Ok(());
    };
    repo.write("slopvac.toml", CONFIG);
    repo.commit("config");
    let sentence = ["The parser reads the file and the writer stores the result"; 8].join(" ");
    repo.write("long.md", format!("# Title\n\n{sentence}.\n"));
    let rule = "core:prose-craft.sentence-length";
    let (whole, _) = report(&repo, &["long.md"]);
    assert!(findings(&whole).iter().any(|(_, id)| id == rule), "{whole}");
    // The untracked file is changed in every line, and the metric still does not count.
    let (scoped, _) = report(&repo, &["long.md", "--diff-working-tree"]);
    assert!(
        !findings(&scoped).iter().any(|(_, id)| id == rule),
        "{scoped}"
    );
    Ok(())
}

#[test]
fn both_scope_flags_are_a_usage_error() -> TestResult {
    let Some((repo, _)) = repo_with(BASE) else {
        return Ok(());
    };
    repo.slopvac()
        .args(["lint", "a.md", "--diff-base", "HEAD", "--diff-working-tree"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::starts_with("error[usage]: "))
        .stderr(predicate::str::contains("cannot be used with"));
    Ok(())
}

#[test]
fn an_invalid_revision_refuses_the_run_with_no_report() -> TestResult {
    let Some((repo, _)) = repo_with(BASE) else {
        return Ok(());
    };
    repo.slopvac()
        .args(["lint", "a.md", "--diff-base", "no-such-rev", "--format", "json"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(
            "error[diff-scope-failed]: cannot determine the changed lines: invalid Git revision: no-such-rev\n",
        );
    Ok(())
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
            "error[diff-scope-failed]: cannot determine the changed lines: Git repository required"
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
