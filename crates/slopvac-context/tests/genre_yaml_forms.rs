//! Forms that the genre reader has always accepted: a name of a unit variant written as a
//! one-entry map with a null value. Sharing the spellings with `slopvac-config` must not narrow
//! what `GenreSpec::from_yaml` reads, so each form is read here through `from_yaml`.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(clippy::panic, reason = "test code: a panic is a failed test")]
#![allow(missing_docs, reason = "an integration test crate has no public API")]

use slopvac_context::{Budget, CategorySettings, GenreSpec, NoBudget, RuleLevel, SignalKind};

fn parse(body: &str) -> GenreSpec {
    let text = format!("schema_version: 3\nid: t\n{body}");
    GenreSpec::from_yaml(&text).unwrap()
}

fn table(spec: &GenreSpec) -> &slopvac_context::CategoryTable {
    match &spec.categories["c"] {
        CategorySettings::Table(table) => table,
        CategorySettings::Level(level) => panic!("a bare level {level:?}, not a table"),
    }
}

#[test]
fn a_signal_kind_is_read_as_a_map_with_a_null_value() {
    let spec = parse("detect:\n  signals:\n    - kind: {heading: ~}\n      pattern: x\n");
    assert_eq!(spec.detect.unwrap().signals[0].kind, SignalKind::Heading);
}

#[test]
fn a_rule_level_is_read_as_a_map_with_a_null_value() {
    let spec = parse("rules:\n  r.a: {error: ~}\n");
    assert_eq!(spec.rules["r.a"], RuleLevel::Error);
}

#[test]
fn a_category_level_is_read_as_a_map_with_a_null_value() {
    let spec =
        parse("categories:\n  c:\n    severity: {warning: ~}\n    minimum_severity: {off: ~}\n");
    let t = table(&spec);
    assert_eq!(t.severity, Some(RuleLevel::Warning));
    assert_eq!(t.minimum_severity, Some(RuleLevel::Off));
}

#[test]
fn the_budget_sentinel_is_read_as_a_map_with_a_null_value() {
    let spec = parse("categories:\n  c:\n    max_per_100_words: {none: ~}\n");
    assert_eq!(
        table(&spec).max_per_100_words,
        Some(Budget::None(NoBudget::None))
    );
}

// A derived enum also took a variant's numeric index as the key of the one-entry map. That form
// is in no document and in no schema, so the reader refuses it, as the schema does.

#[test]
fn a_signal_kind_is_refused_as_a_numeric_index_map() {
    let text =
        "schema_version: 3\nid: t\ndetect:\n  signals:\n    - kind: {2: ~}\n      pattern: x\n";
    assert!(GenreSpec::from_yaml(text).is_err());
}

#[test]
fn a_rule_level_is_refused_as_a_numeric_index_map() {
    let text = "schema_version: 3\nid: t\nrules:\n  r.a: {0: ~}\n";
    assert!(GenreSpec::from_yaml(text).is_err());
}

#[test]
fn a_category_level_is_refused_as_a_numeric_index_map() {
    let text = "schema_version: 3\nid: t\ncategories:\n  c:\n    severity: {1: ~}\n";
    assert!(GenreSpec::from_yaml(text).is_err());
}

#[test]
fn the_budget_sentinel_is_refused_as_a_numeric_index_map() {
    let text = "schema_version: 3\nid: t\ncategories:\n  c:\n    max_per_100_words: {0: ~}\n";
    assert!(GenreSpec::from_yaml(text).is_err());
}
