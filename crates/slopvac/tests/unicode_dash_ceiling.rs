//! `max_unicode_dashes` counts the Unicode em and en dashes in the source, so the ceiling
//! holds with `no-unicode-dash` off (config.md, section 1.2; schema `thresholds`).
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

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
