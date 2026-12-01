//! The published schema of the `plugin-content-not-applied` notice data and the data's reader
//! (`PluginContentNotAppliedNoticeData`'s `Deserialize`) give the same verdict on each payload
//! below. The reader takes `kinds` only as each kind once, in the order `style`, `genre`,
//! `terms`, `tagger`, `blocklist`, with at least one item, and the schema must say the same.
//! A whole lint report that carries the notice with such `kinds` gets the same verdict from the
//! published `lint-report.schema.json` and from the report reader.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(missing_docs, reason = "an integration test crate has no public API")]

use std::fs;
use std::path::{Path, PathBuf};

use rstest::rstest;
use serde_json::{Value, json};
use slopvac_model::{PluginContentNotAppliedNoticeData, Report};

const BASE: &str = "https://slopvac.github.io/slopvac/schemas/v3/";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A validator for `target`, a `$ref` into the committed schemas, with every committed schema
/// reachable by its `$id`.
fn validator(target: &str) -> jsonschema::Validator {
    let mut files: Vec<(String, Value)> = Vec::new();
    for entry in fs::read_dir(root().join("schemas/v3")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        if name.ends_with(".schema.json") {
            let schema = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            files.push((name, schema));
        }
    }
    let mut refs = jsonschema::Registry::new();
    for (name, schema) in &files {
        refs = refs.add(format!("{BASE}{name}"), schema).unwrap();
    }
    jsonschema::options()
        .with_registry(&refs.prepare().unwrap())
        .build(&json!({"$ref": format!("{BASE}{target}")}))
        .unwrap()
}

#[rstest]
#[case::one_kind(json!(["genre"]), true)]
#[case::every_kind_in_order(json!(["style", "genre", "terms", "tagger", "blocklist"]), true)]
#[case::two_kinds_in_order(json!(["style", "blocklist"]), true)]
#[case::two_kinds_out_of_order(json!(["genre", "style"]), false)]
#[case::a_repeated_kind(json!(["terms", "terms"]), false)]
#[case::no_kind(json!([]), false)]
fn the_schema_and_the_reader_give_the_same_verdict_on_the_kinds(
    #[case] kinds: Value,
    #[case] accepted: bool,
) {
    let data = json!({"plugin": "acme", "kinds": kinds});
    let reader = serde_json::from_value::<PluginContentNotAppliedNoticeData>(data.clone()).is_ok();
    let schema = validator("lint-report.schema.json#/$defs/PluginContentNotAppliedNoticeData")
        .is_valid(&data);
    assert_eq!((reader, schema), (accepted, accepted), "reader, schema");
}

/// The schema requires the data to be an object, so the reader refuses the same fields given
/// as a positional array.
#[test]
fn the_schema_and_the_reader_both_refuse_the_data_as_a_positional_array() {
    let data = json!(["acme", ["style"]]);
    let reader = serde_json::from_value::<PluginContentNotAppliedNoticeData>(data.clone()).is_ok();
    let schema = validator("lint-report.schema.json#/$defs/PluginContentNotAppliedNoticeData")
        .is_valid(&data);
    assert_eq!((reader, schema), (false, false), "reader, schema");
}

/// The schema allows a field it does not name, so the reader skips one, however deep it nests:
/// here 128 nested arrays beside a valid `plugin` and `kinds`.
#[test]
fn the_reader_skips_an_unknown_field_that_nests_deep() {
    let depth = 128;
    let text = format!(
        r#"{{"plugin": "acme", "kinds": ["style"], "x": {}{}}}"#,
        "[".repeat(depth),
        "]".repeat(depth)
    );
    let data = serde_json::from_str::<PluginContentNotAppliedNoticeData>(&text);
    assert!(data.is_ok(), "{data:?}");
}

/// A lint report with no document, which the published schema and the reader both take, that
/// carries one `plugin-content-not-applied` notice with `kinds`.
fn report_with(kinds: &Value) -> Value {
    let path = root().join("schemas/v3/conformance/lint-report/valid/empty-run.json");
    let mut report: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    report["notices"] = json!([{
        "code": "plugin-content-not-applied",
        "level": "warning",
        "message": "m",
        "data": {"plugin": "acme", "kinds": kinds},
    }]);
    report
}

/// A whole report whose notice has `kinds` that are empty, out of order or repeated is refused
/// by the published report schema, at that notice's `kinds` and nowhere else, and by the reader.
#[rstest]
#[case::no_kind(json!([]))]
#[case::two_kinds_out_of_order(json!(["genre", "style"]))]
#[case::a_repeated_kind(json!(["terms", "terms"]))]
fn a_report_whose_notice_has_kinds_off_the_shape_is_refused_at_those_kinds(#[case] kinds: Value) {
    let schema = validator("lint-report.schema.json");
    let valid = report_with(&json!(["style"]));
    assert!(
        schema.is_valid(&valid),
        "the report with valid kinds is valid"
    );
    assert!(
        serde_json::from_value::<Report>(valid).is_ok(),
        "the reader takes it"
    );

    let report = report_with(&kinds);
    let paths: Vec<String> = schema
        .iter_errors(&report)
        .map(|e| e.instance_path().to_string())
        .collect();
    assert!(
        paths.iter().any(|p| p == "/notices/0/data/kinds"),
        "an error names the kinds: {paths:?}"
    );
    assert!(
        paths.iter().all(|p| p.starts_with("/notices/0")),
        "every error is in the notice: {paths:?}"
    );
    assert!(
        serde_json::from_value::<Report>(report).is_err(),
        "the reader refuses it"
    );
}
