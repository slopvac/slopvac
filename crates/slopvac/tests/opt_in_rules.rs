//! A rule that ships off reports nothing until a config turns it on (`core_defaults`, the
//! `rules` entries at `off`). `prose-inclusive.exclusive` and `prose-craft.latinisms` do: they
//! have little to do with AI slop, so a project opts in.
use std::path::{Path, PathBuf};
use std::time::Duration;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

const EXCLUSIVE: &str = "core:prose-inclusive.exclusive";
const LATINISMS: &str = "core:prose-craft.latinisms";

/// A project with `slopvac.toml` set to `config` and `a.md` set to `doc`.
#[expect(
    clippy::expect_used,
    reason = "test helper: a failed setup fails the test"
)]
fn project(config: &str, doc: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().canonicalize().expect("canonical temp dir");
    std::fs::write(root.join("slopvac.toml"), config).expect("config");
    std::fs::write(root.join("a.md"), doc).expect("doc");
    (dir, root)
}

/// The rule ids that `lint --format json a.md` reports.
#[expect(
    clippy::expect_used,
    reason = "test helper: a malformed report fails the test"
)]
fn reported(dir: &Path) -> Vec<String> {
    let out = Command::new(cargo_bin!("slopvac"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", dir.join("home"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(["lint", "--format", "json", "a.md"])
        .timeout(Duration::from_secs(60))
        .output()
        .expect("slopvac runs");
    let report: Value = serde_json::from_slice(&out.stdout).expect("a JSON report");
    report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| f["rule_id"].as_str().expect("rule_id").to_owned())
        .collect()
}

#[rstest]
#[case::exclusive(EXCLUSIVE, "Add the host to the whitelist.\n")]
#[case::latinisms(LATINISMS, "Pass a glob, e.g. `*.md`.\n")]
fn a_rule_that_ships_off_reports_nothing_by_default(#[case] rule: &str, #[case] doc: &str) {
    let (dir, root) = project("schema_version = 3\n", &format!("# Guide\n\n{doc}"));
    assert!(!reported(&root).iter().any(|r| r == rule), "{rule}");
    drop(dir);
}

#[rstest]
#[case::exclusive(EXCLUSIVE, "Add the host to the whitelist.\n")]
#[case::latinisms(LATINISMS, "Pass a glob, e.g. `*.md`.\n")]
fn a_config_that_names_the_rule_turns_it_on(#[case] rule: &str, #[case] doc: &str) {
    let config = format!("schema_version = 3\n\n[rules]\n\"{rule}\" = \"warning\"\n");
    let (dir, root) = project(&config, &format!("# Guide\n\n{doc}"));
    assert!(reported(&root).iter().any(|r| r == rule), "{rule}");
    drop(dir);
}

#[test]
fn the_office_master_terms_stay_silent_when_exclusive_is_on() {
    let config = format!("schema_version = 3\n\n[rules]\n\"{EXCLUSIVE}\" = \"warning\"\n");
    let doc = "# Guide\n\nEdit the slide master, the master page, the notes master and the \
handout master. Set the Master title style.\n\nPromote the slave to master.\n";
    let (dir, root) = project(&config, doc);
    let hits = reported(&root).iter().filter(|r| *r == EXCLUSIVE).count();
    // `slave` and the bare `master` of the last sentence.
    assert_eq!(hits, 2);
    drop(dir);
}
