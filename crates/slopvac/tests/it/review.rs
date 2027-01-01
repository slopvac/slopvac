//! `slopvac review` through the installed binary: help, the dry-run plan, the errors that
//! stop a run, and paths kept out of messages.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::Value;
use std::fs;

use crate::support;

fn slopvac(dir: &std::path::Path) -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    // Tests stay off the network: the update notice may refresh its cache after lint, doctor and prime.
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1");
    cmd.current_dir(dir);
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1");
    cmd
}

/// A project directory with an original and a revised document that share one sentence and
/// differ in two: three of the four sentences changed, so the change is a rewrite.
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir_in(support::neutral_dir()).expect("tempdir");
    fs::write(
        dir.path().join("old.md"),
        "# Cache\n\nThe cache holds 10 entries. It evicts the oldest entry first.\n",
    )
    .expect("old");
    fs::write(
        dir.path().join("new.md"),
        "# Cache\n\nThe cache holds 20 entries. It evicts the least recently used entry first. Reads refresh an entry.\n",
    )
    .expect("new");
    dir
}

mod conformance {
    use super::*;
    #[test]
    fn help_lists_the_inputs_and_the_dry_run_option() {
        let dir = project();
        slopvac(dir.path())
            .args(["review", "--help"])
            .assert()
            .code(0)
            .stdout(predicate::str::contains("--original <FILE>"))
            .stdout(predicate::str::contains("--dry-run"))
            .stdout(predicate::str::contains("--reviewer-model"));
    }

    /// Conformance: N11
    #[test]
    fn a_dry_run_prints_the_plan_and_the_exact_payload_and_calls_no_provider() {
        let dir = project();
        let out = slopvac(dir.path())
            .args(["review", "new.md", "--original", "old.md", "--dry-run"])
            .output()
            .expect("run");
        assert_eq!(out.status.code(), Some(0));
        let plan: Value = serde_json::from_slice(&out.stdout).expect("a JSON plan");
        assert_eq!(plan["review_type"], "rewrite");
        assert_eq!(plan["uses_provider"], true);
        assert!(plan.get("report").is_none(), "{plan}");
        let items = plan["payload"]["items"].as_array().expect("items");
        let texts: Vec<&str> = items.iter().filter_map(|i| i["text"].as_str()).collect();
        assert!(texts.iter().any(|t| t.contains("holds 10 entries")));
        assert!(texts.iter().any(|t| t.contains("holds 20 entries")));
    }

    #[test]
    fn a_run_that_needs_a_provider_stops_with_exit_2_and_names_the_way_out() {
        let dir = project();
        slopvac(dir.path())
            .args(["review", "new.md", "--original", "old.md"])
            .assert()
            .code(2)
            .stderr(predicate::str::contains("error[review-provider-missing]"))
            .stderr(predicate::str::contains("--dry-run"));
    }

    /// Conformance: N2
    #[test]
    fn offline_mode_blocks_the_provider_call() {
        let dir = project();
        slopvac(dir.path())
            .args(["--offline", "review", "new.md", "--original", "old.md"])
            .assert()
            .code(2)
            .stderr(predicate::str::contains("error[offline-network-needed]"));
    }

    #[test]
    fn an_unreadable_original_is_reported_without_its_directory() {
        let dir = project();
        let out = slopvac(dir.path())
            .args([
                "review",
                "new.md",
                "--original",
                "/no-such-directory-for-review/x.md",
                "--dry-run",
            ])
            .output()
            .expect("run");
        assert_eq!(out.status.code(), Some(2));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("<external>/x.md"), "{stderr}");
        assert!(!stderr.contains("no-such-directory-for-review"), "{stderr}");
    }

    #[cfg(unix)]
    #[test]
    fn a_named_path_through_a_link_is_classified_where_the_read_resolves_it() {
        let dir = project();
        let outside = tempfile::tempdir().expect("outside");
        fs::create_dir(outside.path().join("sub")).expect("sub");
        std::os::unix::fs::symlink(outside.path().join("sub"), dir.path().join("link"))
            .expect("link");
        // The lexical parent of `link/..` is the project, where an unrelated `x.md` sits.
        // The read goes through the link, so the file it fails on is outside the project.
        fs::write(dir.path().join("x.md"), "An unrelated file.\n").expect("decoy");
        let out = slopvac(dir.path())
            .args([
                "review",
                "new.md",
                "--original",
                "link/../x.md",
                "--dry-run",
            ])
            .output()
            .expect("run");
        assert_eq!(out.status.code(), Some(2));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("<external>/x.md"), "{stderr}");
        assert!(
            !stderr.replace("<external>/x.md", "").contains("x.md"),
            "names the in-project decoy: {stderr}"
        );
    }

    /// A dangling link inside the working directory is named by its own path (policies.md,
    /// 1.7), by `review` and by `lint`. One whose target lies outside keeps `<external>/`.
    #[cfg(unix)]
    #[rstest::rstest]
    #[case::inside("nowhere.md", "dangling.md")]
    #[case::outside("../nowhere-for-review.md", "<external>/dangling.md")]
    fn a_dangling_link_is_named_by_where_it_sits(#[case] target: &str, #[case] shown: &str) {
        let dir = project();
        std::os::unix::fs::symlink(target, dir.path().join("dangling.md")).expect("link");
        let out = slopvac(dir.path())
            .args(["review", "--original", "old.md", "dangling.md", "--dry-run"])
            .output()
            .expect("run");
        assert_eq!(out.status.code(), Some(2));
        let stderr = String::from_utf8_lossy(&out.stderr);
        // `review --dry-run` has no structured error form.
        assert!(
            stderr.starts_with(&format!("error[setup-io]: {shown}: ")),
            "{stderr}"
        );

        let out = slopvac(dir.path())
            .args(["lint", "dangling.md", "--format", "json"])
            .output()
            .expect("run");
        assert_eq!(out.status.code(), Some(2));
        let report: Value = serde_json::from_slice(&out.stdout).expect("a JSON report");
        assert_eq!(report["notices"][0]["path"], shown, "{report}");
    }

    #[test]
    fn a_missing_original_option_is_a_usage_error() {
        let dir = project();
        slopvac(dir.path())
            .args(["review", "new.md"])
            .assert()
            .code(2)
            .stderr(predicate::str::contains("error[usage]"));
    }

    /// A project whose config names the model that wrote the revision.
    fn project_with_author_model(model: &str) -> tempfile::TempDir {
        let dir = project();
        fs::write(
            dir.path().join("slopvac.toml"),
            format!("schema_version = 3\n\n[review]\nauthor_model = \"{model}\"\n"),
        )
        .expect("config");
        dir
    }

    #[test]
    fn a_reviewer_that_is_the_configured_author_model_gets_a_notice_and_the_run_passes() {
        let dir = project_with_author_model("claude-sonnet-5-5");
        let out = slopvac(dir.path())
            .args([
                "review",
                "new.md",
                "--original",
                "old.md",
                "--dry-run",
                "--reviewer-model",
                "claude-sonnet-5-5#high",
            ])
            .output()
            .expect("run");
        assert_eq!(out.status.code(), Some(0));
        let plan: Value = serde_json::from_slice(&out.stdout).expect("a JSON plan");
        let codes: Vec<&str> = plan["notices"]
            .as_array()
            .expect("notices")
            .iter()
            .filter_map(|n| n["code"].as_str())
            .collect();
        assert!(codes.contains(&"review-model-same"), "{plan}");
    }

    #[test]
    fn a_different_reviewer_passes_the_author_model_check_in_a_dry_run() {
        let dir = project_with_author_model("claude-sonnet-5-5");
        let out = slopvac(dir.path())
            .args([
                "review",
                "new.md",
                "--original",
                "old.md",
                "--dry-run",
                "--reviewer-model",
                "gpt-5",
            ])
            .output()
            .expect("run");
        assert_eq!(out.status.code(), Some(0));
        let plan: Value = serde_json::from_slice(&out.stdout).expect("a JSON plan");
        assert_eq!(plan["reviewer_model_checked"], true, "{plan}");
    }

    /// The built binary through snapbox, set up like [`slopvac`].
    fn snap(dir: &std::path::Path) -> snapbox::cmd::Command {
        let mut cmd = snapbox::cmd::Command::new(snapbox::cmd::cargo_bin!("slopvac"))
            .current_dir(dir)
            .env("SLOPVAC_NO_UPDATE_CHECK", "1");
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
        ] {
            cmd = cmd.env_remove(var);
        }
        cmd.env("NO_COLOR", "1")
    }

    /// A scope over the budget is approved with the flag only. The refusal names no config key,
    /// because none exists.
    #[test]
    fn a_scope_over_the_budget_names_only_the_approval_flag() {
        let dir = project();
        let out = snap(dir.path())
            .args([
                "review",
                "new.md",
                "--original",
                "old.md",
                "--dry-run",
                "--extra",
                "99",
            ])
            .output()
            .expect("run");
        assert_eq!(out.status.code(), Some(2));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.starts_with("error[review-scope-approval]: "),
            "{stderr}"
        );
        assert!(stderr.contains("--scope-approved"), "{stderr}");
        assert!(!stderr.contains("review_approval"), "{stderr}");
    }
}

#[test]
fn a_review_of_a_comparison_past_the_work_budget_names_the_revised_file() {
    let dir = project();
    // Every sentence of the original shares a word with every sentence of the revision, and
    // none is identical, as in the `claims` test of the same refusal.
    fs::write(dir.path().join("old.md"), "Word. ".repeat(3_000)).expect("old");
    fs::write(dir.path().join("new.md"), "Word two. ".repeat(3_000)).expect("new");
    let out = slopvac(dir.path())
        .args(["review", "new.md", "--original", "old.md", "--dry-run"])
        .output()
        .expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert_eq!(
        stderr.lines().collect::<Vec<_>>(),
        [
            "error[context-budget-exceeded]: new.md: the comparison would take more than 16192000 steps to align"
        ],
        "{stderr}"
    );
}

/// A `--config` file that does not exist stops a review with `config-not-found`, the code that
/// `lint` gives it (bead slopvac-8l4.23.177.131).
#[test]
fn a_missing_config_file_is_config_not_found() {
    let dir = project();
    let out = slopvac(dir.path())
        .args(["review", "new.md", "--original", "old.md"])
        .args(["--config", "missing.toml", "--dry-run"])
        .output()
        .expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.starts_with("error[config-not-found]:"), "{stderr}");
}
