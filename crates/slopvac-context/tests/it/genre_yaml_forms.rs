//! How the genre reader reads a unit enum written as a name. Each case is read through
//! `from_yaml`: a refusal carries its code and the position of the value.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(clippy::panic, reason = "test code: a panic is a failed test")]

use rstest::rstest;
use slopvac_context::{
    Budget, CategorySettings, Error, GenreSpec, NoBudget, RuleLevel, Scalar, SignalKind, TaggerSpec,
};

fn text(body: &str) -> String {
    format!("schema_version: 3\nid: t\n{body}")
}

fn refusal(body: &str) -> Error {
    GenreSpec::from_yaml(&text(body)).unwrap_err()
}

fn parse(body: &str) -> GenreSpec {
    GenreSpec::from_yaml(&text(body)).unwrap()
}

fn table(spec: &GenreSpec) -> &slopvac_context::CategoryTable {
    match &spec.categories["c"] {
        CategorySettings::Table(table) => table,
        CategorySettings::Level(level) => panic!("a bare level {level:?}, not a table"),
    }
}

// The one-entry map form `{<name>: ~}` of a unit enum is in no schema and not in the config
// reader, so the reader refuses it at every enum field, at the position of the map.
#[rstest]
#[case::profile("profile: {strict: ~}\n", (3, 10))]
#[case::rule_level("rules:\n  r.a: {error: ~}\n", (4, 8))]
#[case::signal_kind(
    "detect:\n  signals:\n    - kind: {heading: ~}\n      pattern: x\n",
    (5, 13)
)]
#[case::category_severity("categories:\n  c:\n    severity: {warning: ~}\n", (5, 15))]
#[case::category_minimum("categories:\n  c:\n    minimum_severity: {off: ~}\n", (5, 23))]
#[case::budget_none("categories:\n  c:\n    max_per_100_words: {none: ~}\n", (5, 24))]
fn a_unit_enum_in_the_one_entry_map_form_is_refused(#[case] body: &str, #[case] at: (u64, u64)) {
    let error = refusal(body);
    assert_eq!(error.code(), "context-yaml-invalid", "{error}");
    assert_eq!(error.yaml_position(), Some(at), "{error}");
}

#[rstest]
#[case::scope("scope: {section: ~}\n", (6, 8))]
#[case::unit("unit: {paragraph: ~}\n", (6, 7))]
fn a_tagger_enum_in_the_one_entry_map_form_is_refused(#[case] body: &str, #[case] at: (u64, u64)) {
    let yaml = format!("schema_version: 3\nid: t\ntag: procedure\nwhen:\n  sentence: x\n{body}");
    let error = TaggerSpec::from_yaml(&yaml).unwrap_err();
    assert_eq!(error.code(), "context-yaml-invalid", "{error}");
    assert_eq!(error.yaml_position(), Some(at), "{error}");
}

// A YAML 1.1 boolean is no level: `false` once read as `off` and disabled the rule. The refusal
// sits at the field `r.a`, where the parser reports a name it does not know. The plain
// name `off` still reads.
#[test]
fn a_false_rule_level_is_refused_at_the_value_and_off_still_reads() {
    let error = refusal("rules: {r.a: false}\n");
    assert_eq!(error.code(), "context-yaml-invalid", "{error}");
    assert_eq!(error.yaml_position(), Some((3, 9)), "{error}");
    assert_eq!(parse("rules: {r.a: off}\n").rules["r.a"], RuleLevel::Off);
}

// The standard mapping tag names the table form, so a tagged table reads as an untagged one.
#[rstest]
#[case::untagged("categories: {c: {severity: warning}}\n")]
#[case::short_tag("categories: {c: !!map {severity: warning}}\n")]
#[case::long_tag("categories: {c: !<tag:yaml.org,2002:map> {severity: warning}}\n")]
fn a_category_table_reads_with_or_without_the_mapping_tag(#[case] body: &str) {
    assert_eq!(table(&parse(body)).severity, Some(RuleLevel::Warning));
}

// The mapping tag belongs to the table form: it is refused on a bare level.
#[test]
fn the_mapping_tag_is_refused_on_a_bare_category_level() {
    let error = refusal("categories: {c: !!map warning}\n");
    assert_eq!(error.code(), "context-yaml-invalid", "{error}");
}

#[test]
fn the_plain_names_of_every_unit_enum_still_read() {
    let spec = parse(
        "profile: strict\nrules:\n  r.a: error\ndetect:\n    signals:\n    - kind: heading\n      pattern: x\ncategories:\n  c:\n    severity: warning\n    minimum_severity: off\n    max_per_100_words: none\n",
    );
    assert_eq!(spec.rules["r.a"], RuleLevel::Error);
    assert_eq!(
        spec.detect.as_ref().unwrap().signals[0].kind,
        SignalKind::Heading
    );
    let t = table(&spec);
    assert_eq!(t.severity, Some(RuleLevel::Warning));
    assert_eq!(t.minimum_severity, Some(RuleLevel::Off));
    assert_eq!(t.max_per_100_words, Some(Budget::None(NoBudget::None)));
    let tagger = "schema_version: 3\nid: t\ntag: procedure\nwhen:\n  sentence: x\nscope: section\nunit: paragraph\n";
    assert!(TaggerSpec::from_yaml(tagger).is_ok());
}

// A derived enum also took a variant's numeric index as the key of the one-entry map. That form
// is in no document and in no schema, so the reader refuses it, as the schema does.
#[rstest]
#[case::signal_kind("detect:\n  signals:\n    - kind: {2: ~}\n      pattern: x\n")]
#[case::rule_level("rules:\n  r.a: {0: ~}\n")]
#[case::category_level("categories:\n  c:\n    severity: {1: ~}\n")]
#[case::budget_sentinel("categories:\n  c:\n    max_per_100_words: {0: ~}\n")]
fn a_numeric_index_map_is_refused_with_a_position(#[case] body: &str) {
    let error = refusal(body);
    assert_eq!(error.code(), "context-yaml-invalid", "{error}");
    assert!(error.yaml_position().is_some(), "{error}");
}

#[rstest]
#[case::base64("rules:\n  r: !!binary ZXJyb3I=\n")]
#[case::literal("rules:\n  r: !!binary error\n")]
#[case::profile("profile: !!binary c3RyaWN0\n")]
#[case::bare_category_level("categories:\n  c: !!binary d2FybmluZw==\n")]
fn a_binary_tag_is_refused_on_a_unit_enum_in_both_spellings(#[case] body: &str) {
    let error = refusal(body);
    assert_eq!(error.code(), "context-yaml-invalid", "{error}");
    assert!(error.yaml_position().is_some(), "{error}");
}

#[rstest]
#[case::null("rules:\n  r: ~\n")]
#[case::sequence("rules:\n  r: [error]\n")]
#[case::number("rules:\n  r: 3\n")]
fn a_value_that_is_no_name_is_refused_with_a_position(#[case] body: &str) {
    let error = refusal(body);
    assert_eq!(error.code(), "context-yaml-invalid", "{error}");
    assert!(error.yaml_position().is_some(), "{error}");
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
    assert_eq!(equals, Some(Scalar::Bool(true)));
}

#[test]
fn a_yes_in_case_sensitive_is_still_a_boolean() {
    let yaml = "schema_version: 3\nid: t\ntag: procedure\nmatch:\n  - pattern: a\n    case_sensitive: yes\n";
    assert!(TaggerSpec::from_yaml(yaml).is_ok());
}
