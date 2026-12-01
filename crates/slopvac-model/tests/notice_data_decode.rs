//! The reader checks the `data` of a typed notice code against the shape that generates the
//! schema, so it refuses what the published schema refuses.
#![allow(missing_docs, reason = "an integration test crate has no public API")]

use rstest::rstest;
use serde_json::{Value, json};
use slopvac_model::Notice;

fn wire(code: &str, data: Option<Value>) -> Value {
    let mut notice = json!({"code": code, "level": "warning", "message": "m"});
    if let Some(data) = data {
        notice["data"] = data;
    }
    notice
}

fn decodes(code: &str, data: Option<Value>) -> bool {
    serde_json::from_value::<Notice>(wire(code, data)).is_ok()
}

#[rstest]
#[case::rules_missing("rule-kind-not-implemented", json!({}))]
#[case::rules_other_key("cases-rule-unchecked", json!({"rule": ["core:a.b"]}))]
#[case::rules_not_an_array("comment-rules-not-run", json!({"rules": "core:a.b"}))]
#[case::rules_item_not_a_string("rule-style-not-implemented", json!({"rules": [1]}))]
#[case::unsupported_kind_missing("extract-unsupported", json!({"document": "a.md"}))]
#[case::unsupported_document_wrong_type("extract-unsupported", json!({"document": 5, "kind": "mermaid"}))]
#[case::budget_limit_missing("extract-budget", json!({"budget": "fragments"}))]
#[case::budget_limit_negative("extract-budget", json!({"budget": "fragments", "limit": -1}))]
#[case::budget_limit_fraction("extract-budget", json!({"budget": "fragments", "limit": 1.5}))]
#[case::budget_name_wrong_type("extract-budget", json!({"budget": 3, "limit": 1}))]
#[case::diagram_kind_missing("diagram-unchecked", json!({"line": 5}))]
#[case::diagram_kind_not_a_string("diagram-unchecked", json!({"kind": 5}))]
#[case::diagram_line_null("diagram-unchecked", json!({"kind": "mermaid", "line": null}))]
#[case::diagram_line_zero("diagram-unchecked", json!({"kind": "mermaid", "line": 0}))]
#[case::diagram_line_negative("diagram-unchecked", json!({"kind": "mermaid", "line": -1}))]
#[case::diagram_line_fraction("diagram-unchecked", json!({"kind": "mermaid", "line": 1.5}))]
#[case::content_plugin_missing("plugin-content-not-applied", json!({"kinds": ["style"]}))]
#[case::content_kinds_missing("plugin-content-not-applied", json!({"plugin": "acme"}))]
#[case::content_kinds_empty("plugin-content-not-applied", json!({"plugin": "acme", "kinds": []}))]
#[case::content_kind_twice("plugin-content-not-applied", json!({"plugin": "acme", "kinds": ["style", "style"]}))]
#[case::content_kinds_out_of_order("plugin-content-not-applied", json!({"plugin": "acme", "kinds": ["genre", "style"]}))]
#[case::content_kind_prime("plugin-content-not-applied", json!({"plugin": "acme", "kinds": ["prime"]}))]
#[case::content_kind_categories("plugin-content-not-applied", json!({"plugin": "acme", "kinds": ["categories"]}))]
#[case::rules_budget_limit_missing("rules-budget-exceeded", json!({"budget": "plugin-files", "path": "plugins/a"}))]
#[case::rules_budget_name_missing("rules-budget-exceeded", json!({"limit": 256, "path": "plugins/a"}))]
fn a_typed_code_with_data_off_its_shape_is_refused(#[case] code: &str, #[case] data: Value) {
    assert!(!decodes(code, Some(data)));
}

#[rstest]
#[case::rules("comment-rule-named-not-run", json!({"rules": ["core:a.b"], "x-extra": 1, "more": {"a": [1]}}))]
#[case::unsupported("extract-unsupported", json!({"document": "a.md", "kind": "mermaid", "extra": true}))]
#[case::budget("extract-budget", json!({"budget": "segments", "limit": 10, "extra": "k"}))]
#[case::rules_budget_with_its_path("rules-budget-exceeded", json!({"budget": "plugin-files", "limit": 256, "path": "plugins/a"}))]
#[case::diagram_kind_only("diagram-unchecked", json!({"kind": "drawio"}))]
#[case::diagram_with_line("diagram-unchecked", json!({"kind": "mermaid", "line": 5}))]
#[case::diagram_with_an_extra_key("diagram-unchecked", json!({"kind": "plantuml", "line": 5, "extra": [1]}))]
#[case::content_every_kind("plugin-content-not-applied", json!({"plugin": "acme", "kinds": ["style", "genre", "terms", "tagger", "blocklist"]}))]
#[case::content_one_kind("plugin-content-not-applied", json!({"plugin": "acme", "kinds": ["blocklist"], "extra": 1}))]
fn a_typed_code_with_its_shape_and_extra_keys_is_read(#[case] code: &str, #[case] data: Value) {
    assert!(decodes(code, Some(data)));
}

#[rstest]
#[case::rules("rule-kind-not-implemented")]
#[case::unsupported("extract-unsupported")]
#[case::budget("extract-budget")]
fn a_typed_code_without_data_is_read(#[case] code: &str) {
    assert!(decodes(code, None));
}

#[test]
fn a_code_without_a_shape_keeps_any_object() {
    assert!(decodes("lint-failed", Some(json!({"rule": 5}))));
}

#[rstest]
#[case::typed("extract-budget")]
#[case::untyped("lint-failed")]
fn data_null_is_refused_not_read_as_absent(#[case] code: &str) {
    assert!(!decodes(code, Some(Value::Null)));
}

#[test]
fn the_content_not_applied_data_lists_each_kind_once_in_order() {
    use slopvac_model::{PluginContentKind as K, PluginContentNotAppliedNoticeData};

    let data = PluginContentNotAppliedNoticeData::new(
        "acme",
        [K::Blocklist, K::Style, K::Terms, K::Style],
    )
    .expect("at least one kind");

    assert_eq!(data.kinds(), [K::Style, K::Terms, K::Blocklist]);
}

#[test]
fn content_not_applied_data_with_no_kind_is_refused() {
    let none: [slopvac_model::PluginContentKind; 0] = [];
    assert!(slopvac_model::PluginContentNotAppliedNoticeData::new("acme", none).is_none());
}
