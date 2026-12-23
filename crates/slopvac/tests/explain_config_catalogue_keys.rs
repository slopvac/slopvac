//! `--explain-config` lists the thresholds a profile supplies, and spells each category and
//! rule key the one qualified way the catalogue does (config.md, section 1.4.1).
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// The `settings` of the one input of `--explain-config` for `config`.
fn settings(config: &str) -> Vec<Value> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), config).unwrap();
    fs::write(dir.path().join("a.md"), "# Title\n\nThe cat sat.\n").unwrap();
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args(["lint", "--explain-config", "--format", "json", "a.md"])
        .output()
        .unwrap();
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    doc["inputs"][0]["settings"].as_array().unwrap().clone()
}

fn entry<'a>(settings: &'a [Value], key: &str) -> &'a Value {
    settings
        .iter()
        .find(|s| s["key"] == key)
        .unwrap_or_else(|| panic!("no setting {key}"))
}

#[test]
fn the_thresholds_of_the_profile_are_listed_with_value_and_origin() {
    let all = settings("schema_version = 3\n");
    let profile = entry(&all, "profile.name");
    for (key, value) in [
        ("thresholds.max_errors", serde_json::json!(0)),
        ("thresholds.max_total_per_100_words", serde_json::json!(3.0)),
        ("thresholds.max_unicode_dashes", serde_json::json!(0)),
        ("thresholds.min_score", serde_json::json!(70.0)),
    ] {
        let found = entry(&all, key);
        assert_eq!(found["value"], value, "{key}");
        assert_eq!(
            found["source"], profile["source"],
            "{key} has the origin of the profile"
        );
    }
}

#[test]
fn a_threshold_a_layer_sets_keeps_its_own_origin() {
    let all = settings("schema_version = 3\n[thresholds]\nmin_score = 50\n");
    let found = entry(&all, "thresholds.min_score");
    assert_eq!(found["value"], 50);
    assert_eq!(found["source"]["layer"], "project");
    let count = all
        .iter()
        .filter(|s| s["key"] == "thresholds.min_score")
        .count();
    assert_eq!(count, 1);
}

#[test]
fn every_category_and_rule_key_is_qualified() {
    let config = "schema_version = 3\n[categories]\n\"ste-safety\" = \"error\"\n[rules]\n\"docs-discipline.history-internal-reference\" = \"off\"\n\"core:prose-format.no-unicode-dash\" = \"off\"\n";
    let all = settings(config);
    let named: Vec<&str> = all
        .iter()
        .filter_map(|s| s["key"].as_str())
        .filter(|k| k.starts_with("categories.") || k.starts_with("rules."))
        .collect();
    assert!(named.len() > 3, "{named:?}");
    for key in &named {
        let id = key.split_once('.').unwrap().1;
        assert!(id.starts_with("\"core:"), "unqualified key {key}");
    }
    entry(&all, "categories.\"core:ste-safety\".severity");
    entry(
        &all,
        "rules.\"core:docs-discipline.history-internal-reference\"",
    );
}
