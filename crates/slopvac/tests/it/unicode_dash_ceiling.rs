//! `max_unicode_dashes` counts the Unicode em and en dashes in the source, so the ceiling
//! holds with `no-unicode-dash` off (config.md, section 1.2; schema `thresholds`).
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test; the shared support module panics on a broken fixture"
)]

use std::fs;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

use crate::support;

use support::git::Repo;

const RULES_OFF: &str = "schema_version = 3\n[rules]\n\"core:prose-format.no-unicode-dash\" = \"off\"\n\"core:ai-tells-formatting.em-dash-density\" = \"off\"\n";

/// The `gate.passed` of the one document, and the ids of its findings.
fn gate(config: &str, text: &str) -> (bool, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), config).unwrap();
    fs::write(dir.path().join("a.md"), text).unwrap();
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args(["lint", "--format", "json", "a.md"])
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let doc = &report["documents"][0];
    let ids = doc["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["rule_id"].as_str().unwrap().to_owned())
        .collect();
    (doc["gate"]["passed"].as_bool().unwrap(), ids)
}

const TWO_DASHES: &str = "# Title\n\nThe loader retries \u{2014} twice \u{2013} and stops.\n";

#[test]
fn the_ceiling_fails_a_document_with_the_dash_rule_off() {
    let (passed, ids) = gate(RULES_OFF, TWO_DASHES);
    assert_eq!(ids.len(), 0, "no rule reports: {ids:?}");
    assert!(!passed, "the profile ceiling is 0");
}

#[test]
fn a_ceiling_at_the_count_passes_the_document() {
    let config = format!("{RULES_OFF}[thresholds]\nmax_unicode_dashes = 2\n");
    let (passed, _) = gate(&config, TWO_DASHES);
    assert!(passed);
}

#[test]
fn a_ceiling_below_the_count_fails_the_document() {
    let config = format!("{RULES_OFF}[thresholds]\nmax_unicode_dashes = 1\n");
    let (passed, _) = gate(&config, TWO_DASHES);
    assert!(!passed);
}

#[test]
fn a_dash_in_a_code_span_counts_as_the_rule_counts_it() {
    let on =
        "schema_version = 3\n[rules]\n\"core:ai-tells-formatting.em-dash-density\" = \"off\"\n";
    let text = "# Title\n\nUse `a \u{2014} b` as written.\n";
    let (_, ids) = gate(on, text);
    assert_eq!(ids, ["core:prose-format.no-unicode-dash"]);
    let (passed, ids) = gate(RULES_OFF, text);
    assert_eq!(ids.len(), 0, "no rule reports: {ids:?}");
    assert!(!passed);
}

#[test]
fn a_dash_in_a_fence_counts_as_the_rule_counts_it() {
    let text = "# Title\n\n```\na \u{2014} b\n```\n";
    let (passed, ids) = gate(RULES_OFF, text);
    assert_eq!(ids.len(), 0, "no rule reports: {ids:?}");
    assert!(!passed);
}

#[test]
fn the_text_format_exits_1_for_a_dash_over_the_ceiling() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), RULES_OFF).unwrap();
    fs::write(dir.path().join("a.md"), TWO_DASHES).unwrap();
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args(["lint", "--format", "text", "a.md"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
}

/// The exit code and the gate of the one document of `lint --diff-working-tree --format json
/// a.md` in `repo`.
fn diff_gate(repo: &Repo) -> (Option<i32>, Value) {
    let out = repo
        .slopvac()
        .args(["lint", "--diff-working-tree", "--format", "json", "a.md"])
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    (out.status.code(), report["documents"][0]["gate"].clone())
}

#[test]
fn heavy_a_diff_scope_counts_only_the_dashes_on_changed_lines() {
    // A missing git is a failure, not a skip: this is the only test of the scope boundary.
    let repo = Repo::new().expect("the diff-scope fixture needs git on PATH");
    repo.write("slopvac.toml", RULES_OFF);
    repo.write("a.md", "# Title\n\nOld \u{2014} dash.\n\nPlain line.\n");
    repo.commit("base");
    // Edit a different line: the committed dash is outside the scope.
    repo.write(
        "a.md",
        "# Title\n\nOld \u{2014} dash.\n\nPlain line edited.\n",
    );
    let (code, gate) = diff_gate(&repo);
    assert_eq!(code, Some(0), "an unchanged dash must not fail the gate");
    assert_eq!(gate["passed"], true, "{gate}");
    // A dash on the edited line fails for the ceiling.
    repo.write(
        "a.md",
        "# Title\n\nOld \u{2014} dash.\n\nPlain \u{2013} line.\n",
    );
    let (code, gate) = diff_gate(&repo);
    assert_eq!(code, Some(1), "a changed dash must fail the gate");
    assert_eq!(gate["passed"], false, "{gate}");
    let reasons = gate["reasons"].as_array().unwrap();
    assert_eq!(reasons.len(), 1, "{gate}");
    assert!(
        reasons[0].as_str().unwrap().contains("1 Unicode dash"),
        "only the changed line counts: {gate}"
    );
}
