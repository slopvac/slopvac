//! Loading reports every problem with its file and line, and validates examples.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(
    clippy::allow_attributes_without_reason,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]
#![allow(clippy::single_range_in_vec_init)]

use crate::common;

use slopvac_fs::fork_fence::FencedCommand as _;
use std::path::PathBuf;

use serde_json::{Value, json};
use slopvac_model::PluginId;
use slopvac_rules::{CompileOptions, LoadErrorKind, LoadErrors, MatchKind, RuleSet};

fn plugin() -> PluginId {
    PluginId::new("core").unwrap()
}

fn tokens_rule(id: &str, token: &str, examples: &Value) -> Value {
    json!({
        "id": id, "name": "n", "message": "m",
        "match": {"kind": "tokens", "tokens": [token]},
        "examples": examples,
        "citation": {"source": "s"}
    })
}

fn category(id: &str, rules: &[Value]) -> String {
    let doc = json!({
        "schema_version": 3, "id": id, "title": "t", "description": "d", "rules": rules
    });
    serde_json::to_string_pretty(&doc).unwrap()
}

fn load(files: &[(&str, String)]) -> Result<RuleSet, LoadErrors> {
    let sources = files
        .iter()
        .map(|(name, text)| (PathBuf::from(name), text.clone()));
    RuleSet::from_sources(&plugin(), sources, &CompileOptions::default())
}

fn errors(files: &[(&str, String)]) -> LoadErrors {
    load(files).expect_err("loading should fail")
}

#[test]
fn the_core_id_alone_does_not_skip_the_example_check() {
    // Caller-supplied files under the reserved id are still checked. Only the embedded core
    // load opts out, through `CompileOptions::skip_example_check`.
    let text = category(
        "cat",
        &[tokens_rule(
            "dull",
            "leverage",
            &json!([{"bad": "Use the tool.", "good": "We leverage it."}]),
        )],
    );
    let sources = || [(PathBuf::from("cat.json"), text.clone())];
    let e = RuleSet::from_sources(
        &PluginId::new(slopvac_model::RESERVED_ID).unwrap(),
        sources(),
        &CompileOptions::default(),
    )
    .expect_err("the core id checks examples");
    let kinds: Vec<_> = e.errors().iter().map(|e| e.kind.clone()).collect();
    assert_eq!(
        kinds,
        [
            LoadErrorKind::BadExampleDoesNotMatch {
                index: 0,
                text: "Use the tool.".into()
            },
            LoadErrorKind::GoodExampleMatches {
                index: 0,
                text: "We leverage it.".into()
            },
        ]
    );
    let skipped = CompileOptions {
        skip_example_check: true,
        ..CompileOptions::default()
    };
    let set = RuleSet::from_sources(&plugin(), sources(), &skipped).unwrap();
    assert_eq!(set.len(), 1);
}

#[test]
fn a_placeholder_rule_is_checked_even_when_the_example_check_is_skipped() {
    // The caller's `allowed_words` fill the placeholder, so they can break the examples.
    let rule = json!({
        "id": "cap", "name": "n", "message": "m",
        "match": {
            "kind": "pattern", "pattern": r"\b(?!(?:ALLOWED)\b)[A-Z][a-z]+\b",
            "placeholders": {"ALLOWED": "allowed-words"}, "ignore_case": false
        },
        "examples": [{"bad": "Started", "good": "started"}],
        "citation": {"source": "s"}
    });
    let text = category("cat", &[rule]);
    let options = CompileOptions {
        allowed_words: vec!["Started".into()],
        skip_example_check: true,
        ..CompileOptions::default()
    };
    let e = RuleSet::from_sources(&plugin(), [(PathBuf::from("cat.json"), text)], &options)
        .expect_err("the placeholder rule is checked");
    let kinds: Vec<_> = e.errors().iter().map(|e| e.kind.clone()).collect();
    assert_eq!(
        kinds,
        [LoadErrorKind::BadExampleDoesNotMatch {
            index: 0,
            text: "Started".into()
        }]
    );
}

#[test]
fn a_bad_example_that_does_not_match_is_reported_at_the_rule() {
    // The rule's "id" line, found independently of the loader.
    let text = category(
        "cat",
        &[tokens_rule(
            "dull",
            "leverage",
            &json!([{"bad": "Use the tool.", "good": "Use it."}]),
        )],
    );
    let index = text
        .lines()
        .position(|l| l.trim_start().starts_with("\"id\": \"dull\""))
        .unwrap();
    let line = u32::try_from(index + 1).unwrap();
    let e = errors(&[("rules/cat.json", text)]);
    assert_eq!(e.errors().len(), 1);
    let e = &e.errors()[0];
    assert_eq!(e.file, PathBuf::from("rules/cat.json"));
    assert_eq!(e.line, Some(line));
    assert_eq!(e.rule.as_deref(), Some("cat.dull"));
    assert_eq!(
        e.kind,
        LoadErrorKind::BadExampleDoesNotMatch {
            index: 0,
            text: "Use the tool.".into()
        }
    );
    assert_eq!(
        e.to_string(),
        format!(
            "rules/cat.json:{line}: cat.dull: example 0 'bad' text does not match its own pattern: \"Use the tool.\""
        )
    );
}

#[test]
fn a_good_example_that_matches_is_reported() {
    let text = category(
        "cat",
        &[tokens_rule(
            "dull",
            "leverage",
            &json!([{"bad": "We leverage it.", "good": "We still leverage it."}]),
        )],
    );
    let e = errors(&[("cat.json", text)]);
    assert!(matches!(
        &e.errors()[0].kind,
        LoadErrorKind::GoodExampleMatches { index: 0, .. }
    ));
}

#[test]
fn an_example_without_a_good_text_checks_only_the_bad_one() {
    let text = category(
        "cat",
        &[tokens_rule(
            "dull",
            "leverage",
            &json!([{"bad": "We leverage it."}]),
        )],
    );
    assert!(load(&[("cat.json", text)]).is_ok());
}

#[test]
fn a_pattern_that_does_not_compile_is_reported() {
    let rule = json!({
        "id": "broken", "name": "n", "message": "m",
        "match": {"kind": "pattern", "pattern": "(?<=a+)b"},
        "citation": {"source": "s"}
    });
    let e = errors(&[("cat.json", category("cat", &[rule]))]);
    assert!(matches!(&e.errors()[0].kind, LoadErrorKind::Compile(_)));
    assert_eq!(e.errors()[0].rule.as_deref(), Some("cat.broken"));
}

#[test]
fn every_broken_rule_is_reported_not_only_the_first() {
    let a = tokens_rule("a", "x", &json!([{"bad": "no hit"}]));
    let b = tokens_rule("b", "y", &json!([{"bad": "no hit either"}]));
    let c = tokens_rule("c", "z", &json!([{"bad": "a z here"}]));
    let e = errors(&[("cat.json", category("cat", &[a, b, c]))]);
    let rules: Vec<_> = e.errors().iter().map(|e| e.rule.clone().unwrap()).collect();
    assert_eq!(rules, ["cat.a", "cat.b"]);
}

#[test]
fn a_rule_id_repeated_in_a_category_is_reported() {
    let rule = tokens_rule("same", "x", &json!([]));
    let e = errors(&[("cat.json", category("cat", &[rule.clone(), rule]))]);
    assert_eq!(
        e.errors()[0].kind,
        LoadErrorKind::DuplicateRule("same".into())
    );
}

#[test]
fn the_same_rule_id_in_two_categories_is_fine() {
    let rule = tokens_rule("same", "x", &json!([]));
    let set = load(&[
        ("a.json", category("a", std::slice::from_ref(&rule))),
        ("b.json", category("b", &[rule])),
    ])
    .unwrap();
    assert_eq!(set.len(), 2);
}

#[test]
fn a_category_defined_in_two_files_is_reported_at_the_second() {
    let e = errors(&[
        ("one.json", category("cat", &[])),
        ("two.json", category("cat", &[])),
    ]);
    assert_eq!(e.errors()[0].file, PathBuf::from("two.json"));
    assert_eq!(
        e.errors()[0].kind,
        LoadErrorKind::DuplicateCategory("cat".into())
    );
}

#[test]
fn a_json_syntax_error_names_its_line() {
    let e = errors(&[("cat.json", "{\n  \"id\": \"cat\",\n  oops\n}".into())]);
    assert_eq!(e.errors()[0].line, Some(3));
    assert!(matches!(&e.errors()[0].kind, LoadErrorKind::Parse(_)));
}

#[test]
fn a_toml_error_names_its_line() {
    let text = "schema_version = 3\nid = \"cat\"\ntitle = \"t\"\nweight = \n";
    let e = errors(&[("cat.toml", text.into())]);
    assert_eq!(e.errors()[0].line, Some(4));
}

#[test]
fn a_yaml_error_names_its_line() {
    let text = "schema_version: 3\nid: cat\ntitle: t\ndescription: d\nrules:\n  - id: r\n    colour: red\n    name: n\n    message: m\n    match: {kind: tokens, tokens: [x]}\n    citation: {source: s}\n";
    let e = errors(&[("cat.yaml", text.into())]);
    let e = &e.errors()[0];
    assert!(e.to_string().contains("unknown field `colour`"), "{e}");
    assert_eq!((e.line, e.column), (Some(7), Some(5)));
}

#[test]
fn an_unknown_key_is_a_parse_error_with_the_key_in_the_message() {
    let text = category("cat", &[tokens_rule("r", "x", &json!([]))])
        .replace("\"rules\"", "\"colour\": 1, \"rules\"");
    let e = errors(&[("cat.json", text)]);
    assert!(e.errors()[0].to_string().contains("unknown field `colour`"));
}

/// The one-based line and column of the first line that starts with `key`, after its indent.
fn key_position(text: &str, key: &str) -> (u32, u32) {
    let (index, line) = text
        .lines()
        .enumerate()
        .find(|(_, l)| l.trim_start().starts_with(key))
        .unwrap();
    let indent = line.len() - line.trim_start().len();
    (
        u32::try_from(index + 1).unwrap(),
        u32::try_from(indent + 1).unwrap(),
    )
}

const TOML_MISSPELLED: &str = "schema_version = 3\nid = \"cat\"\ntitle = \"t\"\ndescription = \"d\"\n\n[[rules]]\nid = \"r\"\nname = \"n\"\nmessage = \"m\"\n  severty = \"warning\"\nmatch = { kind = \"tokens\", tokens = [\"x\"] }\ncitation = { source = \"s\" }\n";

const JSON_MISSPELLED: &str = "{\n  \"schema_version\": 3,\n  \"id\": \"cat\",\n  \"title\": \"t\",\n  \"description\": \"d\",\n  \"rules\": [\n    {\n      \"id\": \"r\",\n      \"name\": \"n\",\n      \"message\": \"m\",\n      \"severty\": \"warning\",\n      \"match\": {\"kind\": \"tokens\", \"tokens\": [\"x\"]},\n      \"citation\": {\"source\": \"s\"}\n    }\n  ]\n}\n";

const YAML_MISSPELLED: &str = "schema_version: 3\nid: cat\ntitle: t\ndescription: d\nrules:\n  - id: r\n    name: n\n    message: m\n    severty: warning\n    match: {kind: tokens, tokens: [x]}\n    citation: {source: s}\n";

#[rstest::rstest]
#[case::toml("rules/cat.toml", TOML_MISSPELLED, "severty")]
#[case::json("rules/cat.json", JSON_MISSPELLED, "\"severty\"")]
#[case::yaml("rules/cat.yaml", YAML_MISSPELLED, "severty")]
fn a_misspelled_rule_key_names_its_file_line_column_and_the_nearest_valid_key(
    #[case] file: &str,
    #[case] text: &str,
    #[case] written: &str,
) {
    let (line, column) = key_position(text, written);
    let e = errors(&[(file, text.to_owned())]);
    assert_eq!(e.errors().len(), 1, "{e}");
    let e = &e.errors()[0];
    assert_eq!(
        e.to_string(),
        format!(
            "{file}:{line}:{column}: unknown field `severty`; the nearest valid key is `severity`"
        )
    );
}

/// A rule that misspells a required key with no valid twin: serde reports the missing field
/// before the flattened extension keys see the misspelling.
const TOML_MISSPELLED_REQUIRED: &str = "schema_version = 3\nid = \"cat\"\ntitle = \"t\"\ndescription = \"d\"\n\n[[rules]]\nid = \"r\"\nname = \"n\"\n  mesage = \"m\"\nmatch = { kind = \"tokens\", tokens = [\"x\"] }\ncitation = { source = \"s\" }\n";

const JSON_MISSPELLED_REQUIRED: &str = "{\n  \"schema_version\": 3,\n  \"id\": \"cat\",\n  \"title\": \"t\",\n  \"description\": \"d\",\n  \"rules\": [\n    {\n      \"id\": \"r\",\n      \"name\": \"n\",\n      \"mesage\": \"m\",\n      \"match\": {\"kind\": \"tokens\", \"tokens\": [\"x\"]},\n      \"citation\": {\"source\": \"s\"}\n    }\n  ]\n}\n";

const YAML_MISSPELLED_REQUIRED: &str = "schema_version: 3\nid: cat\ntitle: t\ndescription: d\nrules:\n  - id: r\n    name: n\n    mesage: m\n    match: {kind: tokens, tokens: [x]}\n    citation: {source: s}\n";

#[rstest::rstest]
#[case::toml("rules/cat.toml", TOML_MISSPELLED_REQUIRED, "mesage")]
#[case::json("rules/cat.json", JSON_MISSPELLED_REQUIRED, "\"mesage\"")]
#[case::yaml("rules/cat.yaml", YAML_MISSPELLED_REQUIRED, "mesage")]
fn a_misspelled_required_key_names_the_key_and_the_missing_field_as_nearest(
    #[case] file: &str,
    #[case] text: &str,
    #[case] written: &str,
) {
    let (line, column) = key_position(text, written);
    let e = errors(&[(file, text.to_owned())]);
    assert_eq!(e.errors().len(), 1, "{e}");
    assert_eq!(
        e.errors()[0].to_string(),
        format!(
            "{file}:{line}:{column}: unknown field `mesage`; the nearest valid key is `message`"
        )
    );
}

/// A YAML category with one rule whose members are `members`, one per line.
fn yaml_rule(members: &[&str]) -> String {
    let mut text =
        "schema_version: 3\nid: cat\ntitle: t\ndescription: d\nrules:\n  - id: r\n".to_owned();
    for member in members {
        text.push_str("    ");
        text.push_str(member);
        text.push('\n');
    }
    text
}

/// The missing-field error of a file the loader names no misspelling for.
fn missing_field(text: String, field: &str) {
    missing_field_in("rules/cat.yaml", text, field);
}

/// The missing-field error of `file`, which the loader names no misspelling for.
fn missing_field_in(file: &str, text: String, field: &str) {
    let e = errors(&[(file, text)]);
    assert_eq!(e.errors().len(), 1, "{e}");
    let kind = &e.errors()[0].kind;
    assert!(
        matches!(kind, LoadErrorKind::Parse(reason) if reason.starts_with(&format!("missing field `{field}`"))),
        "{kind:?}"
    );
}

/// The unknown key and nearest valid key the loader names for a YAML file.
fn unknown_key(text: String) -> (String, Option<String>) {
    let e = errors(&[("rules/cat.yaml", text)]);
    assert_eq!(e.errors().len(), 1, "{e}");
    match &e.errors()[0].kind {
        LoadErrorKind::UnknownKey { key, nearest } => (key.clone(), nearest.clone()),
        kind => panic!("not an unknown key: {kind:?}"),
    }
}

/// Serde reads the internally tagged `match` whole before it finds `tokens` missing, so the
/// parser points at the rule. A rule-level `toknes` is not a misspelling of a member the rule
/// defines, so the loader keeps the missing-field error.
#[test]
fn a_key_of_the_enclosing_table_is_not_named_for_a_missing_nested_field() {
    missing_field(
        yaml_rule(&[
            "name: n",
            "message: m",
            "toknes: [x]",
            "match: {kind: tokens}",
            "citation: {source: s}",
        ]),
        "tokens",
    );
}

/// A field that is absent, with no key that misspells it, keeps the missing-field error.
#[test]
fn an_absent_required_field_keeps_the_missing_field_error() {
    missing_field(
        yaml_rule(&[
            "name: n",
            "match: {kind: tokens, tokens: [x]}",
            "citation: {source: s}",
        ]),
        "message",
    );
}

/// Of two keys that misspell the missing field, the nearer one is named, in either order.
#[rstest::rstest]
#[case::nearer_last(&["mess: m", "mesage: m"])]
#[case::nearer_first(&["mesage: m", "mess: m"])]
fn the_nearest_of_two_misspellings_is_named(#[case] keys: &[&str]) {
    let mut members = vec!["name: n"];
    members.extend(keys);
    members.extend([
        "match: {kind: tokens, tokens: [x]}",
        "citation: {source: s}",
    ]);
    assert_eq!(
        unknown_key(yaml_rule(&members)),
        ("mesage".to_owned(), Some("message".to_owned()))
    );
}

/// The one-based line and column of the first occurrence of `written` in `text`.
fn written_position(text: &str, written: &str) -> (u32, u32) {
    let at = text.find(written).unwrap();
    let line_start = text[..at].rfind('\n').map_or(0, |n| n + 1);
    let line = text[..at].matches('\n').count() + 1;
    (
        u32::try_from(line).unwrap(),
        u32::try_from(at - line_start + 1).unwrap(),
    )
}

/// The error the loader gives for `text` in `file`, which must name `written` as a
/// misspelling of `field` at the place `written` first occurs.
fn names_misspelling(file: &str, text: &str, written: &str, key: &str, field: &str) {
    let (line, column) = written_position(text, written);
    let e = errors(&[(file, text.to_owned())]);
    assert_eq!(e.errors().len(), 1, "{e}");
    assert_eq!(
        e.errors()[0].to_string(),
        format!(
            "{file}:{line}:{column}: unknown field `{key}`; the nearest valid key is `{field}`"
        )
    );
}

const CATEGORY_HEAD_TOML: &str = "schema_version = 3\nid = \"cat\"\ntitle = \"t\"\ndescription = \"d\"\n\n[[rules]]\nid = \"r\"\nname = \"n\"\nmessage = \"m\"\n";

/// Serde reads the tagged `match` whole, and `serde-saphyr` reports its missing `tokens` at
/// the rule's `match` key. The loader reads the mapping that key holds, against the matcher's
/// members, and names its `toknes` where it is written, in flow and block style. TOML and JSON
/// point at the matcher itself.
#[rstest::rstest]
#[case::yaml_flow("rules/cat.yaml", yaml_rule(&["name: n", "message: m", "match: {kind: tokens, toknes: [x]}", "citation: {source: s}"]), "toknes")]
#[case::yaml_block("rules/cat.yaml", yaml_rule(&["name: n", "message: m", "match:", "  kind: tokens", "  toknes: [x]", "citation: {source: s}"]), "toknes")]
#[case::yaml_last(
    "rules/cat.yaml",
    yaml_rule(&["name: n", "message: m", "citation: {source: s}", "match: {kind: tokens, toknes: [x]}"]),
    "toknes"
)]
#[case::toml_inline(
    "rules/cat.toml",
    format!("{CATEGORY_HEAD_TOML}match = {{ kind = \"tokens\", toknes = [\"x\"] }}\ncitation = {{ source = \"s\" }}\n"),
    "toknes"
)]
#[case::toml_table(
    "rules/cat.toml",
    format!("{CATEGORY_HEAD_TOML}citation = {{ source = \"s\" }}\n[rules.match]\nkind = \"tokens\"\ntoknes = [\"x\"]\n"),
    "toknes"
)]
#[case::json(
    "rules/cat.json",
    JSON_MISSPELLED_REQUIRED
        .replace("\"mesage\"", "\"message\"")
        .replace("\"tokens\": [", "\"toknes\": ["),
    "\"toknes\""
)]
fn a_misspelled_key_of_a_nested_match_is_named_where_it_is_written(
    #[case] file: &str,
    #[case] text: String,
    #[case] written: &str,
) {
    names_misspelling(file, &text, written, "toknes", "tokens");
}

/// A merged mapping's keys count as present, and `<<` is no key of the rule, so the rule's own
/// misspelling is named, wherever the merge is written.
#[rstest::rstest]
#[case::flow(&["<<: {name: n}", "mesage: m"])]
#[case::block(&["<<:", "  name: n", "mesage: m"])]
#[case::sequence(&["<<: [{name: n}, {fix: f}]", "mesage: m"])]
#[case::after(&["mesage: m", "<<: {name: n}"])]
#[case::merge_in_a_merge(&["<<: {<<: {name: n}, fix: f}", "mesage: m"])]
fn a_misspelling_beside_a_yaml_merge_is_named(#[case] keys: &[&str]) {
    let mut members = keys.to_vec();
    members.extend([
        "match: {kind: tokens, tokens: [x]}",
        "citation: {source: s}",
    ]);
    names_misspelling(
        "rules/cat.yaml",
        &yaml_rule(&members),
        "mesage",
        "mesage",
        "message",
    );
}

/// A key of a merged mapping is never named, since the mapping can stand in more than one
/// table, so these keep the missing-field error: a misspelling merged in, one merged in that is
/// nearer than the rule's own, and a merge of an alias, whose keys the loader does not read.
#[rstest::rstest]
#[case::merged_in(yaml_rule(&["<<: {name: n, mesage: m}", "match: {kind: tokens, tokens: [x]}", "citation: {source: s}"]), "message")]
#[case::merged_in_nearer(yaml_rule(&["<<: {name: n, mesage: m}", "mess: m", "match: {kind: tokens, tokens: [x]}", "citation: {source: s}"]), "message")]
#[case::merged_alias(
    "schema_version: 3\nid: cat\ntitle: t\ndescription: d\nx-d: &d {name: n}\nrules:\n  - id: r\n    <<: *d\n    mesage: m\n    match: {kind: tokens, tokens: [x]}\n    citation: {source: s}\n".to_owned(),
    "message"
)]
#[case::merged_match(yaml_rule(&["name: n", "message: m", "<<: {match: {kind: tokens, toknes: [x]}}", "citation: {source: s}"]), "tokens")]
#[case::anchored_match(yaml_rule(&["name: n", "message: m", "match: &m {kind: tokens, toknes: [x]}", "citation: {source: s}"]), "tokens")]
fn a_merged_or_anchored_key_is_never_named(#[case] text: String, #[case] field: &str) {
    missing_field(text, field);
}

/// Serde never reads the value of an `x-` key, so a misspelling inside one is not the table's,
/// even when the key is the last one read, where `serde-saphyr` reports the missing field, and
/// an undeclared key keeps the table from fitting. The value of an undeclared key is not read
/// either, nor an `x-` value inside a matcher.
#[rstest::rstest]
#[case::rule_flow(yaml_rule(&["name: n", "match: {kind: tokens, tokens: [x]}", "citation: {source: s}", "x-note: {mesage: m}"]), "message")]
#[case::rule_block(yaml_rule(&["name: n", "match: {kind: tokens, tokens: [x]}", "citation: {source: s}", "x-note:", "  mesage: m"]), "message")]
#[case::category(
    "schema_version: 3\nid: cat\ndescription: d\nrules: []\nx-meta: {sitle: t}\n".to_owned(),
    "title"
)]
#[case::rule_beside_an_undeclared_key(yaml_rule(&["name: n", "zzzzzz: 0", "match: {kind: tokens, tokens: [x]}", "citation: {source: s}", "x-note: {mesage: m}"]), "message")]
#[case::rule_block_beside_an_undeclared_key(yaml_rule(&["name: n", "zzzzzz: 0", "match: {kind: tokens, tokens: [x]}", "citation: {source: s}", "x-note:", "  mesage: m"]), "message")]
#[case::rule_undeclared_key_value(yaml_rule(&["name: n", "zzzzzz: 0", "match: {kind: tokens, tokens: [x]}", "citation: {source: s}", "zzzzzy: {mesage: m}"]), "message")]
#[case::category_beside_an_undeclared_key(
    "schema_version: 3\nid: cat\ndescription: d\nrules: []\nzzzzzz: 0\nx-meta: {sitle: t}\n".to_owned(),
    "title"
)]
#[case::matcher(yaml_rule(&["name: n", "message: m", "citation: {source: s}", "match: {kind: tokens, zzzzzz: 0, x-note: {toknes: [x]}}"]), "tokens")]
fn a_key_inside_an_extension_value_is_never_named(#[case] text: String, #[case] field: &str) {
    missing_field(text, field);
}

/// The rule's own misspelling is named when an `x-` value after it holds the same spelling.
#[test]
fn an_own_misspelling_beside_one_inside_an_extension_value_is_named() {
    names_misspelling(
        "rules/cat.yaml",
        &yaml_rule(&[
            "name: n",
            "mesage: m",
            "match: {kind: tokens, tokens: [x]}",
            "citation: {source: s}",
            "x-note: {mesage: m}",
        ]),
        "mesage",
        "mesage",
        "message",
    );
}

/// `serde-saphyr` drops a merged key that the table writes itself, so the table's own
/// misspelling is named where it is written, whether the merge comes before or after it.
#[rstest::rstest]
#[case::flow_before(&["<<: {mesage: inherited}", "mesage: explicit"])]
#[case::block_before(&["<<:", "  mesage: inherited", "mesage: explicit"])]
#[case::flow_after(&["mesage: explicit", "<<: {mesage: inherited}"])]
#[case::block_after(&["mesage: explicit", "<<:", "  mesage: inherited"])]
#[case::sequence(&["<<: [{name: n}, {mesage: inherited}]", "mesage: explicit"])]
fn an_own_misspelling_shadowing_a_merged_one_is_named(#[case] keys: &[&str]) {
    let mut members = vec!["name: n"];
    members.extend(keys);
    members.extend([
        "match: {kind: tokens, tokens: [x]}",
        "citation: {source: s}",
    ]);
    names_misspelling(
        "rules/cat.yaml",
        &yaml_rule(&members),
        "mesage: explicit",
        "mesage",
        "message",
    );
}

/// Two occurrences of one misspelling are a tie, so the missing-field error stays. TOML and
/// YAML refuse the duplicate key itself first.
#[rstest::rstest]
#[case::json_rule(
    "rules/cat.json",
    JSON_MISSPELLED_REQUIRED.replace("\"mesage\": \"m\",", "\"mesage\": \"m\",\n      \"mesage\": \"m\","),
    Some("message")
)]
#[case::json_match(
    "rules/cat.json",
    JSON_MISSPELLED_REQUIRED
        .replace("\"mesage\"", "\"message\"")
        .replace("\"tokens\": [\"x\"]", "\"toknes\": [\"x\"], \"toknes\": [\"y\"]"),
    Some("tokens")
)]
#[case::toml("rules/cat.toml", TOML_MISSPELLED_REQUIRED.replace("  mesage = \"m\"\n", "mesage = \"m\"\nmesage = \"m\"\n"), None)]
#[case::yaml("rules/cat.yaml", YAML_MISSPELLED_REQUIRED.replace("    mesage: m\n", "    mesage: m\n    mesage: m\n"), None)]
fn one_misspelling_written_twice_names_no_key(
    #[case] file: &str,
    #[case] text: String,
    #[case] field: Option<&str>,
) {
    if let Some(field) = field {
        missing_field_in(file, text, field);
        return;
    }
    let e = errors(&[(file, text)]);
    assert_eq!(e.errors().len(), 1, "{e}");
    let kind = &e.errors()[0].kind;
    assert!(
        matches!(kind, LoadErrorKind::Parse(reason) if reason.contains("duplicate")),
        "{kind:?}"
    );
}

/// Two keys equally near the missing field name no misspelling.
#[test]
fn two_equally_near_misspellings_keep_the_missing_field_error() {
    missing_field(
        yaml_rule(&[
            "name: n",
            "messag: m",
            "messae: m",
            "match: {kind: tokens, tokens: [x]}",
            "citation: {source: s}",
        ]),
        "message",
    );
}

/// The nearest valid key comes from the members of the rejected table, not from another table
/// of the schema: a category's `sitle` is nearer a matcher's `style` than `title`.
#[test]
fn a_misspelled_category_key_is_matched_against_the_category_members() {
    let text = "schema_version: 3\nid: cat\nsitle: t\ndescription: d\nrules: []\n".to_owned();
    assert_eq!(
        unknown_key(text),
        ("sitle".to_owned(), Some("title".to_owned()))
    );
}

/// A rule that misspells `severity` and holds the same misspelling as a key of a later `x-`
/// extension object, which the loader ignores.
const JSON_MISSPELLED_WITH_EXTENSION: &str = "{\n  \"schema_version\": 3,\n  \"id\": \"cat\",\n  \"title\": \"t\",\n  \"description\": \"d\",\n  \"rules\": [\n    {\n      \"id\": \"r\",\n      \"name\": \"n\",\n      \"message\": \"m\",\n      \"severty\": \"warning\",\n      \"match\": {\"kind\": \"tokens\", \"tokens\": [\"x\"]},\n      \"citation\": {\"source\": \"s\"},\n      \"x-notes\": {\n        \"severty\": \"kept\"\n      }\n    }\n  ]\n}\n";

/// The rejected key is the rule's own `severty` on line 11, column 7, and not the key of the
/// same name inside the rule's later `x-notes` object on line 15.
#[test]
fn a_json_unknown_key_is_located_in_its_own_object_not_in_a_later_extension() {
    let e = errors(&[("cat.json", JSON_MISSPELLED_WITH_EXTENSION.to_owned())]);
    assert_eq!(e.errors().len(), 1, "{e}");
    let e = &e.errors()[0];
    assert!(
        matches!(&e.kind, LoadErrorKind::UnknownKey { key, .. } if key == "severty"),
        "{e}"
    );
    assert_eq!((e.line, e.column), (Some(11), Some(7)), "{e}");
}

/// As [`JSON_MISSPELLED_WITH_EXTENSION`], with the `x-notes` object closed right before the
/// rule's own brace, so the two closing braces are adjacent.
const JSON_MISSPELLED_WITH_ADJACENT_EXTENSION: &str = "{\n  \"schema_version\": 3,\n  \"id\": \"cat\",\n  \"title\": \"t\",\n  \"description\": \"d\",\n  \"rules\": [\n    {\n      \"id\": \"r\",\n      \"name\": \"n\",\n      \"message\": \"m\",\n      \"severty\": \"warning\",\n      \"match\": {\"kind\": \"tokens\", \"tokens\": [\"x\"]},\n      \"citation\": {\"source\": \"s\"},\n      \"x-notes\": {\"severty\": \"kept\"}}\n  ]\n}\n";

/// The rejected key is still the rule's own `severty` on line 11, column 7, when the `x-notes`
/// object that holds the same name closes right before the rule does.
#[test]
fn a_json_unknown_key_is_located_in_its_own_object_when_an_extension_closes_beside_it() {
    let e = errors(&[(
        "cat.json",
        JSON_MISSPELLED_WITH_ADJACENT_EXTENSION.to_owned(),
    )]);
    assert_eq!(e.errors().len(), 1, "{e}");
    let e = &e.errors()[0];
    assert!(
        matches!(&e.kind, LoadErrorKind::UnknownKey { key, .. } if key == "severty"),
        "{e}"
    );
    assert_eq!((e.line, e.column), (Some(11), Some(7)), "{e}");
}

/// A TOML rule file whose rule holds `body` as its `message`, before the rule's own misspelled
/// `severty` key on line 12, column 3.
fn toml_with_message(body: &str) -> String {
    format!(
        "schema_version = 3\nid = \"cat\"\ntitle = \"t\"\ndescription = \"d\"\n\n[[rules]]\nid = \"r\"\nname = \"n\"\nmessage = {body}\n  severty = \"warning\"\nmatch = {{ kind = \"tokens\", tokens = [\"x\"] }}\ncitation = {{ source = \"s\" }}\n"
    )
}

/// A YAML rule file whose rule holds `body` as its `message`, before the rule's own misspelled
/// `severty` key on line 10, column 5.
fn yaml_with_message(body: &str) -> String {
    format!(
        "schema_version: 3\nid: cat\ntitle: t\ndescription: d\nrules:\n  - id: r\n    name: n\n    message: {body}\n    severty: warning\n    match: {{kind: tokens, tokens: [x]}}\n    citation: {{source: s}}\n"
    )
}

/// Text inside a multiline string or block scalar that reads like the misspelled key never
/// stands for it: the error names where the rule writes the key.
#[rstest::rstest]
#[case::toml_literal("cat.toml", toml_with_message("'''\nseverty = \"inside\"\n'''"), 12, 3)]
#[case::toml_basic(
    "cat.toml",
    toml_with_message("\"\"\"\nseverty = \"inside\"\n\"\"\""),
    12,
    3
)]
#[case::yaml_literal("cat.yaml", yaml_with_message("|\n      severty: inside"), 10, 5)]
#[case::yaml_folded("cat.yaml", yaml_with_message(">\n      severty: inside"), 10, 5)]
#[case::yaml_quoted("cat.yaml", yaml_with_message("\"m\n      severty: inside\""), 10, 5)]
fn an_unknown_key_is_located_where_it_is_written_not_inside_a_multiline_value(
    #[case] file: &str,
    #[case] text: String,
    #[case] line: u32,
    #[case] column: u32,
) {
    let e = errors(&[(file, text)]);
    assert_eq!(e.errors().len(), 1, "{e}");
    let e = &e.errors()[0];
    assert!(
        matches!(&e.kind, LoadErrorKind::UnknownKey { key, nearest } if key == "severty" && nearest.as_deref() == Some("severity")),
        "{e}"
    );
    assert_eq!((e.line, e.column), (Some(line), Some(column)), "{e}");
}

#[rstest::rstest]
#[case::toml(
    "cat.toml",
    "schema_version = 3\nid = \"cat\"\n  title = = 1\n",
    "cat.toml:3:11: "
)]
#[case::json("cat.json", "{\n  \"id\": \"cat\",\n  oops\n}", "cat.json:3:3: ")]
#[case::yaml("cat.yaml", "schema_version: 3\nid: [cat\n", "cat.yaml:2:5: ")]
fn a_parse_error_names_its_line_and_column(
    #[case] file: &str,
    #[case] text: &str,
    #[case] prefix: &str,
) {
    let e = errors(&[(file, text.to_owned())]);
    let e = &e.errors()[0];
    assert!(matches!(&e.kind, LoadErrorKind::Parse(_)), "{e}");
    let shown = e.to_string();
    assert!(shown.starts_with(prefix), "{shown}");
}

#[test]
fn a_file_with_an_unsupported_extension_is_reported() {
    let e = errors(&[("cat.txt", category("cat", &[]))]);
    assert_eq!(e.errors()[0].kind, LoadErrorKind::UnsupportedFormat);
}

#[test]
fn categories_load_from_json_yaml_and_toml_in_file_name_order() {
    let yaml = "schema_version: 3\nid: bee\ntitle: t\ndescription: d\nrules:\n  - id: r\n    name: n\n    message: m\n    match:\n      kind: judgement\n      question: q?\n    citation:\n      source: s\n";
    let toml = "schema_version = 3\nid = \"ay\"\ntitle = \"t\"\ndescription = \"d\"\nrules = []\n";
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("2-bee.yaml"), yaml).unwrap();
    std::fs::write(dir.path().join("1-ay.toml"), toml).unwrap();
    std::fs::write(dir.path().join("3-cee.json"), category("cee", &[])).unwrap();
    std::fs::write(dir.path().join("notes.md"), "not a rule file").unwrap();
    let set = RuleSet::load_dir(&plugin(), dir.path(), &CompileOptions::default()).unwrap();
    let ids: Vec<_> = set
        .categories()
        .iter()
        .map(|c| c.id().to_string())
        .collect();
    assert_eq!(ids, ["ay", "bee", "cee"]);
    assert_eq!(set.rules_of_kind(MatchKind::Judgement).count(), 1);
}

#[test]
fn a_missing_directory_is_a_read_error() {
    let e = RuleSet::load_dir(
        &plugin(),
        std::path::Path::new("/nonexistent/slopvac-rules"),
        &CompileOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(&e.errors()[0].kind, LoadErrorKind::Read(_)));
}

#[test]
fn an_allowed_word_exempts_the_heading_rule_it_is_injected_into() {
    let rule = json!({
        "id": "caps", "name": "n", "message": "m",
        "match": {
            "kind": "pattern",
            "pattern": r"\b(?!(?:ALLOWED)\b)[A-Z][a-z]+",
            "placeholders": {"ALLOWED": "allowed-words"},
            "ignore_case": false
        },
        "citation": {"source": "s"}
    });
    let sources = vec![(PathBuf::from("c.json"), category("cat", &[rule]))];
    let options = CompileOptions {
        allowed_words: vec!["Acme".into()],
        ..CompileOptions::default()
    };
    let set = RuleSet::from_sources(&plugin(), sources, &options).unwrap();
    let rule = set.rules().next().unwrap();
    assert_eq!(rule.find_all("Acme Gizmo").unwrap(), [5..10]);
}

#[test]
fn substitution_keys_keep_their_2x_meaning_through_the_loader() {
    let rule = json!({
        "id": "latin", "name": "n", "message": "m",
        "match": {"kind": "substitution", "substitutions": {
            "i.e.": "that is", "e.g.": "for example", "whitelist": "allowlist"
        }},
        "examples": [{"bad": "Use e.g. a hammer.", "good": "Use for example a hammer."}],
        "citation": {"source": "s"}
    });
    let set = load(&[("c.json", category("cat", &[rule]))]).unwrap();
    let rule = set.rules().next().unwrap();
    let text = "i.e. here, e.g. there, iXeX, whitelisted, anti-whitelist, whitelist.";
    let found: Vec<&str> = rule
        .find_all(text)
        .unwrap()
        .into_iter()
        .map(|r| &text[r])
        .collect();
    assert_eq!(found, ["i.e.", "e.g.", "whitelist"]);
}

#[test]
fn a_rule_file_one_byte_over_the_cap_is_refused_with_its_code() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("big.yml");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(slopvac_rules::MAX_RULE_FILE_BYTES + 1)
        .unwrap();
    let e = RuleSet::load_dir(&plugin(), dir.path(), &CompileOptions::default()).unwrap_err();
    assert_eq!(
        e.errors()[0].kind,
        LoadErrorKind::TooLarge(slopvac_rules::MAX_RULE_FILE_BYTES)
    );
    assert_eq!(e.errors()[0].kind.code(), Some("rules-file-too-large"));
    assert!(!e.to_string().contains("rules-file-too-large"), "{e}");
}

fn one_rule_category(id: &str) -> String {
    let rule = tokens_rule("r", "foo", &json!([{"bad": "a foo b", "good": "a bar b"}]));
    category(id, &[rule])
}

#[cfg(unix)]
#[test]
fn many_names_for_one_rule_file_load_it_once() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.json"), one_rule_category("cat")).unwrap();
    // 300 aliases is past the file budget, so only deduplication lets the plugin load.
    for i in 0..300 {
        std::os::unix::fs::symlink("a.json", dir.path().join(format!("alias{i:03}.json"))).unwrap();
    }
    let set = RuleSet::load_dir(&plugin(), dir.path(), &CompileOptions::default()).unwrap();
    assert_eq!(set.categories().len(), 1);
}

fn write_categories(dir: &std::path::Path, count: usize) {
    for i in 0..count {
        let id = format!("cat{i:04}");
        std::fs::write(dir.join(format!("{id}.json")), one_rule_category(&id)).unwrap();
    }
}

fn budget_error(e: &LoadErrors) -> (&'static str, u64, &str) {
    match &e.errors()[0].kind {
        LoadErrorKind::BudgetExceeded {
            budget,
            limit,
            path,
        } => (budget.as_str(), *limit, path),
        other => panic!("expected a budget refusal, got {other:?}"),
    }
}

#[test]
fn a_plugin_with_exactly_the_file_limit_loads() {
    let dir = tempfile::tempdir().unwrap();
    write_categories(dir.path(), slopvac_rules::MAX_PLUGIN_FILES);
    let set = RuleSet::load_dir(&plugin(), dir.path(), &CompileOptions::default()).unwrap();
    assert_eq!(set.categories().len(), slopvac_rules::MAX_PLUGIN_FILES);
}

#[test]
fn a_plugin_one_file_past_the_limit_is_refused_with_its_budget() {
    let dir = tempfile::tempdir().unwrap();
    write_categories(dir.path(), slopvac_rules::MAX_PLUGIN_FILES + 1);
    let e = RuleSet::load_dir(&plugin(), dir.path(), &CompileOptions::default()).unwrap_err();
    let (budget, limit, path) = budget_error(&e);
    assert_eq!(budget, "plugin-files");
    assert_eq!(limit, slopvac_rules::MAX_PLUGIN_FILES as u64);
    assert!(!path.starts_with('/'), "{path}");
    assert!(!e.to_string().contains("rules-budget-exceeded"), "{e}");
}

/// Sixteen valid category files of exactly the per-file cap, so the plugin holds the byte limit.
fn write_full_plugin(dir: &std::path::Path) {
    let cap = usize::try_from(slopvac_rules::MAX_RULE_FILE_BYTES).unwrap();
    for i in 0..(slopvac_rules::MAX_PLUGIN_BYTES / slopvac_rules::MAX_RULE_FILE_BYTES) {
        let id = format!("cat{i:04}");
        let mut text = one_rule_category(&id);
        // Trailing whitespace is valid JSON, so the file stays a category.
        text.push_str(&" ".repeat(cap - text.len()));
        std::fs::write(dir.join(format!("{id}.json")), text).unwrap();
    }
}

#[test]
fn a_plugin_with_exactly_the_byte_limit_loads() {
    let dir = tempfile::tempdir().unwrap();
    write_full_plugin(dir.path());
    assert!(RuleSet::load_dir(&plugin(), dir.path(), &CompileOptions::default()).is_ok());
}

#[test]
fn a_plugin_one_byte_past_the_byte_limit_is_refused_with_its_budget() {
    let dir = tempfile::tempdir().unwrap();
    write_full_plugin(dir.path());
    // A seventeenth file sorts last and adds one byte.
    std::fs::write(dir.path().join("zz.json"), " ").unwrap();
    let e = RuleSet::load_dir(&plugin(), dir.path(), &CompileOptions::default()).unwrap_err();
    let (budget, limit, _) = budget_error(&e);
    assert_eq!(budget, "plugin-bytes");
    assert_eq!(limit, slopvac_rules::MAX_PLUGIN_BYTES);
}

#[test]
fn a_budget_refusal_for_a_plugin_outside_the_working_directory_shows_no_absolute_path() {
    // The temporary directory is absolute and outside the working directory of the test.
    let dir = tempfile::tempdir().unwrap();
    write_categories(dir.path(), slopvac_rules::MAX_PLUGIN_FILES + 1);
    let name = dir.path().file_name().unwrap().to_str().unwrap().to_owned();
    let e = RuleSet::load_dir(&plugin(), dir.path(), &CompileOptions::default()).unwrap_err();
    let (_, _, path) = budget_error(&e);
    assert_eq!(path, format!("<external>/{name}"));
    let absolute = dir.path().to_str().unwrap();
    for shown in [e.to_string(), format!("{e:?}")] {
        assert!(shown.contains(&format!("<external>/{name}")), "{shown}");
        assert!(
            !shown.contains(absolute),
            "an absolute path leaked: {shown}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_flood_of_aliases_past_the_entry_limit_is_refused_as_too_many_entries() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.json"), one_rule_category("cat")).unwrap();
    for i in 0..slopvac_rules::MAX_PLUGIN_ENTRIES {
        std::os::unix::fs::symlink("a.json", dir.path().join(format!("alias{i:05}.json"))).unwrap();
    }
    let e = RuleSet::load_dir(&plugin(), dir.path(), &CompileOptions::default()).unwrap_err();
    let (budget, limit, _) = budget_error(&e);
    assert_eq!(budget, "plugin-entries");
    assert_eq!(limit, slopvac_rules::MAX_PLUGIN_ENTRIES as u64);
}

#[test]
fn a_flood_of_unrelated_entries_past_the_entry_limit_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..=slopvac_rules::MAX_PLUGIN_ENTRIES {
        std::fs::write(dir.path().join(format!("note{i:05}.txt")), "").unwrap();
    }
    let e = RuleSet::load_dir(&plugin(), dir.path(), &CompileOptions::default()).unwrap_err();
    let (budget, limit, _) = budget_error(&e);
    assert_eq!(budget, "plugin-entries");
    assert_eq!(limit, 1024);
}

#[test]
fn a_plugin_with_exactly_the_entry_limit_of_unrelated_entries_still_loads() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.json"), one_rule_category("cat")).unwrap();
    for i in 1..slopvac_rules::MAX_PLUGIN_ENTRIES {
        std::fs::write(dir.path().join(format!("note{i:05}.txt")), "").unwrap();
    }
    let set = RuleSet::load_dir(&plugin(), dir.path(), &CompileOptions::default()).unwrap();
    assert_eq!(set.categories().len(), 1);
}

fn load_plugin_dir(dir: &std::path::Path) -> Result<RuleSet, LoadErrors> {
    RuleSet::load_dir(&plugin(), dir, &CompileOptions::default())
}

#[test]
fn a_fifo_plugin_file_is_refused_as_a_read_failure() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("cat.json");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status_fenced()
            .unwrap()
            .success()
    );
    let path = dir.path().to_path_buf();
    let e = common::within_timeout(&fifo, move || load_plugin_dir(&path).unwrap_err());
    let first = &e.errors()[0];
    assert!(
        matches!(&first.kind, LoadErrorKind::Read(m) if m.contains("not a regular file")),
        "{first:?}"
    );
}

#[test]
fn a_symlinked_plugin_file_still_loads() {
    let dir = tempfile::tempdir().unwrap();
    let real = tempfile::tempdir().unwrap();
    std::fs::write(real.path().join("real.txt"), category("cat", &[])).unwrap();
    let link = dir.path().join("cat.json");
    std::os::unix::fs::symlink(real.path().join("real.txt"), &link).unwrap();
    let path = dir.path().to_path_buf();
    let set = common::within_timeout(&link, move || load_plugin_dir(&path));
    assert!(set.is_ok(), "{:?}", set.err());
}

/// A category whose one tokens rule lists `count` distinct tokens, `foo` first so its example matches.
fn token_list_category(count: usize) -> String {
    let tokens: Vec<String> = std::iter::once("foo".to_owned())
        .chain((1..count).map(|i| format!("t{i}")))
        .collect();
    let mut rule = tokens_rule("r", "foo", &json!([{"bad": "a foo b", "good": "a bar b"}]));
    rule["match"]["tokens"] = json!(tokens);
    category("cat", &[rule])
}

#[test]
fn a_rule_listing_exactly_the_entry_limit_loads() {
    let text = token_list_category(slopvac_rules::MAX_RULE_ENTRIES);
    let set = load(&[("a.json", text)]).unwrap();
    assert_eq!(set.categories().len(), 1);
}

#[test]
fn a_rule_listing_one_entry_past_the_limit_is_refused_with_its_budget() {
    let text = token_list_category(slopvac_rules::MAX_RULE_ENTRIES + 1);
    let e = errors(&[("a.json", text)]);
    let (budget, limit, path) = budget_error(&e);
    assert_eq!(budget, "rule-entries");
    assert_eq!(limit, slopvac_rules::MAX_RULE_ENTRIES as u64);
    assert!(path.ends_with("a.json") && !path.starts_with('/'), "{path}");
    assert_eq!(e.errors()[0].rule.as_deref(), Some("cat.r"));
    assert!(!e.to_string().contains("rules-budget-exceeded"), "{e}");
}

/// A category whose one substitution rule maps `count` distinct patterns (`s1`, `s2`, ...) to a
/// replacement. `extra` adds one more key, such as a pattern that does not compile.
fn substitution_category(count: usize, extra: Option<&str>) -> String {
    let mut map = serde_json::Map::new();
    for i in 1..=count {
        map.insert(format!("s{i}"), json!("r"));
    }
    if let Some(key) = extra {
        map.insert(key.to_owned(), json!("r"));
    }
    let rule = json!({
        "id": "r", "name": "n", "message": "m",
        "match": {"kind": "substitution", "substitutions": map},
        "examples": [{"bad": "a s1 b", "good": "a bar b"}],
        "citation": {"source": "s"}
    });
    category("cat", &[rule])
}

#[test]
fn a_rule_with_exactly_the_substitution_limit_loads() {
    let text = substitution_category(slopvac_rules::MAX_RULE_ENTRIES, None);
    let set = load(&[("a.json", text)]).unwrap();
    assert_eq!(set.categories().len(), 1);
}

#[test]
fn a_rule_with_one_substitution_past_the_limit_is_refused_with_its_budget() {
    let text = substitution_category(slopvac_rules::MAX_RULE_ENTRIES + 1, None);
    let e = errors(&[("a.json", text)]);
    let (budget, limit, path) = budget_error(&e);
    assert_eq!(budget, "rule-entries");
    assert_eq!(limit, slopvac_rules::MAX_RULE_ENTRIES as u64);
    assert!(path.ends_with("a.json") && !path.starts_with('/'), "{path}");
    assert_eq!(e.errors()[0].rule.as_deref(), Some("cat.r"));
    assert!(!e.to_string().contains("rules-budget-exceeded"), "{e}");
}

/// The budget is checked before any pattern compiles, so the bad pattern is never reported.
#[test]
fn an_over_limit_substitution_map_is_refused_before_its_patterns_compile() {
    let text = substitution_category(slopvac_rules::MAX_RULE_ENTRIES, Some("("));
    let e = errors(&[("a.json", text)]);
    assert_eq!(e.errors().len(), 1, "{e}");
    let (budget, _, _) = budget_error(&e);
    assert_eq!(budget, "rule-entries");
}

#[test]
fn the_rule_count_of_a_file_is_known_before_any_pattern_compiles() {
    // The second rule's pattern does not compile, and counting never compiles it.
    let bad = json!({
        "id": "bad", "name": "n", "message": "m",
        "match": {"kind": "pattern", "pattern": "("},
        "citation": {"source": "s"}
    });
    let text = category("cat", &[tokens_rule("one", "leverage", &json!([])), bad]);

    assert_eq!(
        slopvac_rules::count_rules(std::path::Path::new("cat.json"), &text).unwrap(),
        2
    );
}

#[test]
fn counting_the_rules_of_a_file_that_does_not_parse_is_the_load_error() {
    let err = slopvac_rules::count_rules(std::path::Path::new("cat.json"), "{").unwrap_err();

    assert_eq!(err.file, PathBuf::from("cat.json"));
}

mod compile_budget {
    use std::path::PathBuf;

    use slopvac_rules::{
        BudgetHit, CompileBudget, CompileOptions, LoadErrorKind, PluginBudget, RuleSet,
    };

    /// Refuses once more than `allowed` pattern bytes were reserved; records every call.
    struct Spy {
        allowed: usize,
        reserved: usize,
        reserves: usize,
        settles: usize,
    }

    impl CompileBudget for Spy {
        fn reserve(&mut self, source_bytes: usize) -> Result<(), BudgetHit> {
            self.reserves += 1;
            self.reserved += source_bytes;
            if self.reserved > self.allowed {
                return Err(BudgetHit {
                    budget: PluginBudget::RunPatternBytes,
                    limit: 7,
                });
            }
            Ok(())
        }

        fn settle(&mut self, _: usize, compiled: usize) -> Result<(), BudgetHit> {
            self.settles += 1;
            assert!(compiled > 0);
            Ok(())
        }
    }

    fn category(patterns: &[&str]) -> (PathBuf, String) {
        let rules: Vec<String> = patterns
            .iter()
            .enumerate()
            .map(|(i, p)| {
                format!(
                    r#"{{"id":"r{i}","name":"N","message":"m","match":{{"kind":"pattern","pattern":"{p}"}},"citation":{{"source":"s"}}}}"#
                )
            })
            .collect();
        (
            PathBuf::from("c.json"),
            format!(
                r#"{{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{}]}}"#,
                rules.join(",")
            ),
        )
    }

    #[test]
    fn a_refusing_budget_stops_the_load_before_the_next_pattern_compiles() {
        let mut spy = Spy {
            allowed: 0,
            reserved: 0,
            reserves: 0,
            settles: 0,
        };
        // The second pattern would not compile, so a load that reached it would say so.
        let sources = [category(&["a", "("])];

        let err = RuleSet::from_sources_budgeted(
            &slopvac_model::PluginId::new("core").unwrap(),
            sources,
            &CompileOptions::default(),
            &mut spy,
        )
        .unwrap_err();

        assert_eq!((spy.reserves, spy.settles), (1, 0));
        assert!(matches!(
            err.errors().last().map(|e| &e.kind),
            Some(LoadErrorKind::BudgetExceeded {
                budget: PluginBudget::RunPatternBytes,
                limit: 7,
                ..
            })
        ));
    }

    #[test]
    fn an_allowing_budget_sees_each_pattern_reserved_then_settled() {
        let mut spy = Spy {
            allowed: usize::MAX,
            reserved: 0,
            reserves: 0,
            settles: 0,
        };

        RuleSet::from_sources_budgeted(
            &slopvac_model::PluginId::new("core").unwrap(),
            [category(&["a", "b"])],
            &CompileOptions::default(),
            &mut spy,
        )
        .unwrap();

        assert_eq!((spy.reserves, spy.settles), (2, 2));
    }
}
