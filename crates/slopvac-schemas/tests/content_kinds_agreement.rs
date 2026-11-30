//! The published schema of the `plugin-content-not-applied` notice data and the data's reader
//! (`PluginContentNotAppliedNoticeData`'s `Deserialize`) give the same verdict on each payload
//! below. The reader takes `kinds` only as each kind once, in the order `style`, `genre`,
//! `terms`, `tagger`, `blocklist`, with at least one item, and the schema must say the same.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(missing_docs, reason = "an integration test crate has no public API")]

use std::fs;
use std::path::{Path, PathBuf};

use rstest::rstest;
use serde_json::{Value, json};
use slopvac_model::PluginContentNotAppliedNoticeData;

const BASE: &str = "https://slopvac.github.io/slopvac/schemas/v3/";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A validator for the committed `PluginContentNotAppliedNoticeData` definition, with every
/// committed schema reachable by its `$id`.
fn validator() -> jsonschema::Validator {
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
    let data = json!({
        "$ref": format!("{BASE}lint-report.schema.json#/$defs/PluginContentNotAppliedNoticeData")
    });
    jsonschema::options()
        .with_registry(&refs.prepare().unwrap())
        .build(&data)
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
    let schema = validator().is_valid(&data);
    assert_eq!((reader, schema), (accepted, accepted), "reader, schema");
}
