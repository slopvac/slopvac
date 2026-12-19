//! The registry summary of `plugin-usage` covers the pre-spawn refusals
//! (plugin-protocol.md section 10).
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use serde_json::Value;

#[test]
fn the_plugin_usage_summary_names_both_pre_spawn_refusals() {
    const REGISTRY: &str = include_str!("../../../docs/reference/error-codes.json");
    let doc: Value = serde_json::from_str(REGISTRY).unwrap();
    let entry = doc
        .as_object()
        .unwrap()
        .values()
        .filter_map(Value::as_array)
        .flatten()
        .find(|e| e["code"] == "plugin-usage" && e["catalog"] == "slopvac-plugins")
        .unwrap();
    let summary = entry["summary"].as_str().unwrap();
    assert!(summary.contains("program file"), "{summary}");
    assert!(summary.contains("environment variable"), "{summary}");
}
