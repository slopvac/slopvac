//! Forms that the genre reader refuses: a name of a unit variant written as a one-entry map
//! with a null value, or as a numeric index. `slopvac-config` and `genre.schema.json` take the
//! plain name only, so the reader does too. Each refusal is read through `from_yaml`, and
//! carries its own code, the plain form to write, and the position of the map.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(clippy::panic, reason = "test code: a panic is a failed test")]
#![allow(missing_docs, reason = "an integration test crate has no public API")]

use rstest::rstest;
use slopvac_context::{Budget, CategorySettings, Error, GenreSpec, NoBudget, RuleLevel};

const MAP_CODE: &str = "context-unit-map-form";

fn text(body: &str) -> String {
    format!("schema_version: 3\nid: t\n{body}")
}

fn refusal(body: &str) -> Error {
    GenreSpec::from_yaml(&text(body)).unwrap_err()
}

fn parse(body: &str) -> GenreSpec {
    GenreSpec::from_yaml(&text(body)).unwrap()
}

#[rstest]
#[case::signal_kind("detect:\n  signals:\n    - kind: {heading: ~}\n      pattern: x\n", "heading", (5, 13))]
#[case::rule_level("rules:\n  r.a: {error: ~}\n", "error", (4, 8))]
#[case::category_level("categories:\n  c:\n    severity: {warning: ~}\n", "warning", (5, 15))]
#[case::minimum_severity("categories:\n  c:\n    minimum_severity: {off: ~}\n", "off", (5, 23))]
#[case::budget_sentinel("categories:\n  c:\n    max_per_100_words: {none: ~}\n", "none", (5, 24))]
#[case::profile("profile: {strict: ~}\n", "strict", (3, 10))]
fn a_map_form_is_refused_with_its_own_code_and_names_the_plain_form(
    #[case] body: &str,
    #[case] name: &str,
    #[case] at: (u64, u64),
) {
    let error = refusal(body);
    assert_eq!(error.code(), MAP_CODE, "{error}");
    assert!(
        error
            .to_string()
            .contains(&format!("write `{name}`, not a map")),
        "{error}"
    );
    assert_eq!(error.yaml_position(), Some(at), "{error}");
}

// A derived enum also took a variant's numeric index as the key of the one-entry map. That form
// is in no document and in no schema, so the reader refuses it, as the schema does.

#[rstest]
#[case::signal_kind("detect:\n  signals:\n    - kind: {2: ~}\n      pattern: x\n", (5, 13))]
#[case::rule_level("rules:\n  r.a: {0: ~}\n", (4, 8))]
#[case::category_level("categories:\n  c:\n    severity: {1: ~}\n", (5, 15))]
#[case::budget_sentinel("categories:\n  c:\n    max_per_100_words: {0: ~}\n", (5, 24))]
fn a_numeric_index_map_is_refused_with_the_map_code(#[case] body: &str, #[case] at: (u64, u64)) {
    let error = refusal(body);
    assert_eq!(error.code(), MAP_CODE, "{error}");
    assert_eq!(error.yaml_position(), Some(at), "{error}");
}

#[test]
fn a_binary_scalar_is_no_name() {
    let error = refusal("rules:\n  r: !!binary ZXJyb3I=\n");
    assert_eq!(error.code(), "context-yaml-invalid", "{error}");
}

#[rstest]
#[case::null("rules:\n  r: ~\n")]
#[case::sequence("rules:\n  r: [error]\n")]
#[case::number("rules:\n  r: 3\n")]
#[case::budget_sequence("categories:\n  c:\n    max_per_100_words: [1]\n")]
fn a_value_that_is_no_map_keeps_the_parsers_own_refusal(#[case] body: &str) {
    let error = refusal(body);
    assert_eq!(error.code(), "context-yaml-invalid", "{error}");
    assert!(!error.to_string().contains("not a map"), "{error}");
}

#[test]
fn a_plain_name_and_a_number_still_read() {
    let spec = parse(
        "rules:\n  r.a: off\n  r.b: error\ncategories:\n  c:\n    max_per_100_words: 2\n  d:\n    max_per_100_words: none\n",
    );
    assert_eq!(spec.rules["r.a"], RuleLevel::Off);
    assert_eq!(spec.rules["r.b"], RuleLevel::Error);
    let budget = |key: &str| match &spec.categories[key] {
        CategorySettings::Table(table) => table.max_per_100_words,
        CategorySettings::Level(level) => panic!("a bare level {level:?}"),
    };
    assert_eq!(budget("c"), Some(Budget::Limit(2.0)));
    assert_eq!(budget("d"), Some(Budget::None(NoBudget::None)));
}

#[rstest]
#[case::unit("unit: {heading: ~}\n", "heading", (6, 7))]
#[case::scope("scope: {section: ~}\n", "section", (6, 8))]
fn a_tagger_enum_in_map_form_is_refused(
    #[case] body: &str,
    #[case] name: &str,
    #[case] at: (u64, u64),
) {
    let yaml = format!("schema_version: 3\nid: t\ntag: procedure\nwhen:\n  sentence: x\n{body}");
    let error = slopvac_context::TaggerSpec::from_yaml(&yaml).unwrap_err();
    assert_eq!(error.code(), MAP_CODE, "{error}");
    assert!(error.to_string().contains(&format!("`{name}`")), "{error}");
    assert_eq!(error.yaml_position(), Some(at), "{error}");
}

#[rstest]
#[case::base64("rules:\n  r: !!binary ZXJyb3I=\n")]
#[case::literal("rules:\n  r: !!binary error\n")]
#[case::profile("profile: !!binary c3RyaWN0\n")]
fn a_binary_tag_is_refused_on_a_unit_enum_in_both_spellings(#[case] body: &str) {
    let error = refusal(body);
    assert_ne!(error.code(), MAP_CODE, "{error}");
}

#[rstest]
#[case::double_quoted("rules:\n  r: \"error\"\n")]
#[case::single_quoted("rules:\n  r: 'error'\n")]
fn a_quoted_plain_name_still_reads(#[case] body: &str) {
    assert_eq!(parse(body).rules["r"], RuleLevel::Error);
}

#[test]
fn a_yes_in_front_matter_equals_is_still_a_boolean() {
    let spec =
        parse("detect:\n  signals:\n    - kind: front-matter\n      key: k\n      equals: yes\n");
    let equals = spec.detect.unwrap().signals.remove(0).equals;
    assert_eq!(equals, Some(slopvac_context::Scalar::Bool(true)));
}

#[test]
fn a_yes_in_case_sensitive_is_still_a_boolean() {
    let yaml = "schema_version: 3\nid: t\ntag: procedure\nmatch:\n  - pattern: a\n    case_sensitive: yes\n";
    assert!(slopvac_context::TaggerSpec::from_yaml(yaml).is_ok());
}

#[test]
fn an_extension_may_hold_any_value() {
    parse("x-note: {error: ~}\n");
}
