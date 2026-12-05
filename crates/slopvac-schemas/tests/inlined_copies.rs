//! A definition that one artifact writes in place (it is on the artifact's `inline` list) must
//! equal the definition that another artifact publishes under the same name. Nothing links
//! the two copies, so the generator compares them.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(missing_docs, reason = "an integration test crate has no public API")]

use rstest::rstest;
use serde_json::{Value, json};
use slopvac_schemas::{ARTIFACTS, Artifact, Error, generate_from};

const OWNER: &str = "common.schema.json";
const COPY: &str = "x.schema.json";

fn artifact(file: &'static str, inline: &'static [&'static str], build: fn() -> Value) -> Artifact {
    Artifact {
        file,
        title: "x",
        description: None,
        imports: &[],
        inline,
        keep: &[],
        build,
    }
}

fn published() -> Value {
    json!({"$defs": {"Id": {"type": "string", "pattern": "^a"}}})
}

fn equal_copy() -> Value {
    json!({
        "type": "object",
        "properties": {"id": {"$ref": "#/$defs/Id", "description": "The id here."}},
        "$defs": {"Id": {"type": "string", "pattern": "^a"}},
    })
}

fn drifted_copy() -> Value {
    json!({
        "type": "object",
        "properties": {"id": {"$ref": "#/$defs/Id"}},
        "$defs": {"Id": {"type": "string", "pattern": "^b"}},
    })
}

fn is_drift(err: &Error, file: &str, owner: &str) -> bool {
    matches!(err, Error::InlinedDefDiffers { file: f, def, owner: o }
        if *f == file && def == "Id" && *o == owner)
}

#[rstest]
#[case::owner_first(true)]
#[case::owner_last(false)]
fn a_copy_that_differs_from_the_published_def_is_an_error(#[case] owner_first: bool) {
    let owner = artifact(OWNER, &[], published);
    let copy = artifact(COPY, &["Id"], drifted_copy);
    let order = if owner_first {
        [owner, copy]
    } else {
        [copy, owner]
    };
    let err = generate_from(&order).unwrap_err();
    assert!(is_drift(&err, COPY, OWNER), "{err:?}");
}

#[test]
fn an_equal_copy_passes_and_keeps_the_description_beside_its_reference() {
    let files = generate_from(&[
        artifact(OWNER, &[], published),
        artifact(COPY, &["Id"], equal_copy),
    ])
    .unwrap();
    let schema: Value = serde_json::from_str(&files[1].text).unwrap();
    assert_eq!(
        schema["properties"]["id"],
        json!({"type": "string", "pattern": "^a", "description": "The id here."})
    );
}

#[test]
fn a_def_that_no_other_artifact_publishes_may_be_written_in_place() {
    generate_from(&[artifact(COPY, &["Id"], drifted_copy)]).unwrap();
}

fn copy_with_a_sibling_constraint() -> Value {
    json!({
        "type": "object",
        "properties": {"id": {"$ref": "#/$defs/Id", "pattern": "^b", "description": "Here."}},
        "$defs": {"Id": {"type": "string", "pattern": "^a"}},
    })
}

/// The body equals the published one, but a keyword beside the reference replaces its
/// pattern where it is written, so the emitted copy differs.
#[test]
fn a_constraint_beside_the_reference_that_changes_the_copy_is_an_error() {
    let err = generate_from(&[
        artifact(OWNER, &[], published),
        artifact(COPY, &["Id"], copy_with_a_sibling_constraint),
    ])
    .unwrap_err();
    assert!(is_drift(&err, COPY, OWNER), "{err:?}");
}

fn copy_with_a_sibling_default() -> Value {
    json!({
        "type": "object",
        "properties": {"id": {"$ref": "#/$defs/Id", "default": "abc", "title": "Id"}},
        "$defs": {"Id": {"type": "string", "pattern": "^a"}},
    })
}

/// A `default` or `title` beside the reference annotates the copy and accepts the same
/// values, so it is not drift.
#[test]
fn an_annotation_beside_the_reference_passes_and_stays_where_it_is_written() {
    let files = generate_from(&[
        artifact(OWNER, &[], published),
        artifact(COPY, &["Id"], copy_with_a_sibling_default),
    ])
    .unwrap();
    let schema: Value = serde_json::from_str(&files[1].text).unwrap();
    assert_eq!(
        schema["properties"]["id"],
        json!({"type": "string", "pattern": "^a", "default": "abc", "title": "Id"})
    );
}

fn published_with_a_shared_leaf() -> Value {
    json!({"$defs": {
        "Id": {"items": {"$ref": "#/$defs/Leaf"}},
        "Leaf": {"type": "string"},
    }})
}

fn copy_through_the_import() -> Value {
    json!({
        "type": "object",
        "properties": {"id": {"$ref": "#/$defs/Id"}},
        "$defs": {"Id": {"items": {"$ref": "#/$defs/Leaf"}}, "Leaf": {"type": "string"}},
    })
}

fn copy_with_its_own_leaf() -> Value {
    json!({
        "type": "object",
        "properties": {"id": {"$ref": "#/$defs/Id"}},
        "$defs": {"Id": {"items": {"$ref": "#/$defs/Own"}}, "Own": {"type": "string"}},
    })
}

#[test]
fn a_copy_whose_reference_reaches_the_published_def_through_an_import_passes() {
    let owner = artifact(OWNER, &[], published_with_a_shared_leaf);
    let through_import = Artifact {
        imports: &[OWNER],
        ..artifact(COPY, &["Id"], copy_through_the_import)
    };
    generate_from(&[owner, through_import]).unwrap();
}

#[test]
fn a_copy_whose_reference_reaches_its_own_def_differs() {
    let owner = artifact(OWNER, &[], published_with_a_shared_leaf);
    let own_leaf = Artifact {
        imports: &[OWNER],
        ..artifact(COPY, &["Id"], copy_with_its_own_leaf)
    };
    let err = generate_from(&[owner, own_leaf]).unwrap_err();
    assert!(is_drift(&err, COPY, OWNER), "{err:?}");
}

fn real(file: &str) -> Artifact {
    *ARTIFACTS.iter().find(|a| a.file == file).unwrap()
}

fn drift_category_id(mut schema: Value) -> Value {
    schema["$defs"]["CategoryId"]["pattern"] = "^drifted$".into();
    schema
}

fn drifted_category() -> Value {
    drift_category_id((real("category.schema.json").build)())
}

fn drifted_rules_output() -> Value {
    drift_category_id((real("rules-output.schema.json").build)())
}

/// Give the first reference to `CategoryId` found a `pattern` of its own beside it, and leave
/// every other reference as it is. Returns whether it found one.
fn add_sibling_pattern(schema: &mut Value) -> bool {
    match schema {
        Value::Object(map) => {
            if map.get("$ref").and_then(Value::as_str) == Some("#/$defs/CategoryId") {
                map.insert("pattern".into(), "^drifted$".into());
                return true;
            }
            map.values_mut().any(add_sibling_pattern)
        }
        Value::Array(items) => items.iter_mut().any(add_sibling_pattern),
        _ => false,
    }
}

/// rules-output with one `CategoryId` site changed, so a check that compares only one copy
/// per definition can miss it.
fn rules_output_with_a_sibling_pattern() -> Value {
    let mut schema = (real("rules-output.schema.json").build)();
    assert!(
        add_sibling_pattern(&mut schema),
        "rules-output has no reference to CategoryId"
    );
    schema
}

#[rstest]
#[case::category("category.schema.json", drifted_category)]
#[case::rules_output("rules-output.schema.json", drifted_rules_output)]
#[case::rules_output_sibling("rules-output.schema.json", rules_output_with_a_sibling_pattern)]
fn the_published_artifacts_compare_their_category_id_copy(
    #[case] file: &'static str,
    #[case] build: fn() -> Value,
) {
    let artifacts: Vec<Artifact> = ARTIFACTS
        .iter()
        .map(|a| {
            if a.file == file {
                Artifact { build, ..*a }
            } else {
                *a
            }
        })
        .collect();
    let err = generate_from(&artifacts).unwrap_err();
    assert!(
        matches!(&err, Error::InlinedDefDiffers { file: f, def, owner: "lint-report.schema.json" }
            if *f == file && def == "CategoryId"),
        "{err:?}"
    );
}

#[test]
fn the_published_artifacts_generate() {
    generate_from(ARTIFACTS).unwrap();
}
