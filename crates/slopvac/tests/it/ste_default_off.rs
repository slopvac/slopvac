//! STE stays out of the default behavior (docs/design/slopvac-3.md). A config that names only
//! a profile reports no `core:ste-*` finding. The `core:ste` style turns the STE categories on
//! at its own levels, and the `core:legacy-<profile>` styles that `migrate --preserve-behavior`
//! writes still turn them on at the 2.x levels. The spelling rule has its own `spelling`
//! category and is no STE rule, so it stays on.
use std::path::{Path, PathBuf};
use std::time::Duration;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// One sentence in the passive voice, with a complex tense, that runs past the STE length cap.
const DOC: &str = "# Guide\n\nThe file was deleted by the script after the build had been \
completed and the operator was notified that the release which had been prepared by the team \
could now be published to the registry without any further review.\n";

const PASSIVE: &str = "core:ste-verbs.passive-voice";
const SPELLING: &str = "core:spelling.locale-variant";
const TOO_LONG: &str = "core:ste-descriptive.sentence-too-long-descriptive";

/// A project with `slopvac.toml` set to `config` and `a.md` set to [`DOC`].
fn project(config: &str) -> (tempfile::TempDir, PathBuf) {
    project_with(config, DOC)
}

/// A project with `slopvac.toml` set to `config` and `a.md` set to `doc`.
#[expect(
    clippy::expect_used,
    reason = "test helper: a failed setup fails the test"
)]
fn project_with(config: &str, doc: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().canonicalize().expect("canonical temp dir");
    std::fs::write(root.join("slopvac.toml"), config).expect("config");
    std::fs::write(root.join("a.md"), doc).expect("doc");
    (dir, root)
}

/// Run `slopvac` in `dir` and return its output.
#[expect(
    clippy::expect_used,
    reason = "test helper: a failed run fails the test"
)]
fn slopvac(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(cargo_bin!("slopvac"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", dir.join("home"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(args)
        .timeout(Duration::from_secs(60))
        .output()
        .expect("slopvac runs")
}

/// The `(rule_id, severity)` of every STE finding that `lint --format json a.md` reports.
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "test helper: a malformed report fails the test"
)]
fn ste_findings(dir: &Path) -> Vec<(String, String)> {
    let out = slopvac(dir, &["lint", "--format", "json", "a.md"]);
    let stdout = String::from_utf8(out.stdout).expect("utf8 stdout");
    let report: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "{e}: not JSON: {stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    let mut found: Vec<(String, String)> = report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| {
            (
                f["rule_id"].as_str().expect("rule_id").to_owned(),
                f["severity"].as_str().expect("severity").to_owned(),
            )
        })
        .filter(|(rule, _)| rule.starts_with("core:ste-") || rule == SPELLING)
        .collect();
    found.sort();
    found.dedup();
    found
}

fn level_of<'a>(found: &'a [(String, String)], rule: &str) -> Option<&'a str> {
    found
        .iter()
        .find(|(r, _)| r == rule)
        .map(|(_, level)| level.as_str())
}

#[rstest]
#[case::strict("strict")]
#[case::normal("normal")]
#[case::relaxed("relaxed")]
fn a_config_with_only_a_profile_reports_no_ste_finding(#[case] profile: &str) {
    let (_dir, root) = project(&format!("schema_version = 3\nprofile = \"{profile}\"\n"));
    assert_eq!(ste_findings(&root), Vec::<(String, String)>::new());
}

/// The `ste` style sets each STE category's level and moves some rules to `suggestion`.
#[test]
fn the_ste_style_turns_the_ste_rules_on_at_its_levels() {
    let (_dir, root) = project("schema_version = 3\nstyles = [\"core:ste\"]\n");
    let found = ste_findings(&root);
    assert_eq!(level_of(&found, PASSIVE), Some("suggestion"), "{found:?}");
    assert_eq!(level_of(&found, TOO_LONG), Some("warning"), "{found:?}");
}

#[rstest]
#[case::strict("legacy-strict", "error", "error")]
#[case::normal("legacy-normal", "suggestion", "warning")]
fn a_legacy_style_still_turns_the_ste_rules_on(
    #[case] style: &str,
    #[case] passive: &str,
    #[case] too_long: &str,
) {
    let (_dir, root) = project(&format!(
        "schema_version = 3\nstyles = [\"core:{style}\"]\n"
    ));
    let found = ste_findings(&root);
    assert_eq!(level_of(&found, PASSIVE), Some(passive), "{found:?}");
    assert_eq!(level_of(&found, TOO_LONG), Some(too_long), "{found:?}");
}

/// `migrate --preserve-behavior` of a 2.x config writes a legacy style, so the migrated config
/// keeps the STE rules of the 2.x profile.
#[test]
fn a_preserved_2x_config_keeps_the_ste_rules() {
    let (_dir, root) = project("schema_version = 2\nprofile = \"normal\"\n");
    let out = slopvac(&root, &["migrate", "--write", "--preserve-behavior", "."]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let found = ste_findings(&root);
    assert_eq!(level_of(&found, PASSIVE), Some("suggestion"), "{found:?}");
}

/// The spelling rule is in the `spelling` category, and it ships off: a `rules` entry turns it on.
#[test]
fn the_spelling_rule_ships_off_and_a_rules_entry_turns_it_on() {
    let doc = "# Logo\n\nThe colour of the logo is blue.\n";
    let (_dir, root) = project_with("schema_version = 3\n", doc);
    let found = ste_findings(&root);
    assert_eq!(level_of(&found, SPELLING), None, "{found:?}");
    let (_dir, root) = project_with(
        &format!("schema_version = 3\n\n[rules]\n\"{SPELLING}\" = \"warning\"\n"),
        doc,
    );
    let found = ste_findings(&root);
    assert_eq!(level_of(&found, SPELLING), Some("warning"), "{found:?}");
}
