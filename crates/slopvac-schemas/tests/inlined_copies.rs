//! A definition that one artifact writes in place (it is on the artifact's `inline` list) must
//! equal the definition that another artifact publishes under the same name. Nothing links
//! the two copies, so the generator compares them.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(missing_docs, reason = "an integration test crate has no public API")]
#![expect(
    clippy::unnecessary_wraps,
    reason = "every builder has the type of `Artifact::build`"
)]

use rstest::rstest;
use serde_json::{Value, json};
use slopvac_schemas::{ARTIFACTS, Artifact, Error, generate_from};

const OWNER: &str = "common.schema.json";
const COPY: &str = "x.schema.json";

fn artifact(
    file: &'static str,
    inline: &'static [&'static str],
    build: fn() -> Result<Value, Error>,
) -> Artifact {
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

fn published() -> Result<Value, Error> {
    Ok(json!({"$defs": {"Id": {"type": "string", "pattern": "^a"}}}))
}

fn equal_copy() -> Result<Value, Error> {
    Ok(json!({
        "type": "object",
        "properties": {"id": {"$ref": "#/$defs/Id", "description": "The id here."}},
        "$defs": {"Id": {"type": "string", "pattern": "^a"}},
    }))
}

fn drifted_copy() -> Result<Value, Error> {
    Ok(json!({
        "type": "object",
        "properties": {"id": {"$ref": "#/$defs/Id"}},
        "$defs": {"Id": {"type": "string", "pattern": "^b"}},
    }))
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

fn copy_with_a_sibling_constraint() -> Result<Value, Error> {
    Ok(json!({
        "type": "object",
        "properties": {"id": {"$ref": "#/$defs/Id", "pattern": "^b", "description": "Here."}},
        "$defs": {"Id": {"type": "string", "pattern": "^a"}},
    }))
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

fn copy_with_a_sibling_default() -> Result<Value, Error> {
    Ok(json!({
        "type": "object",
        "properties": {"id": {"$ref": "#/$defs/Id", "default": "abc", "title": "Id"}},
        "$defs": {"Id": {"type": "string", "pattern": "^a"}},
    }))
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

fn published_with_a_shared_leaf() -> Result<Value, Error> {
    Ok(json!({"$defs": {
        "Id": {"items": {"$ref": "#/$defs/Leaf"}},
        "Leaf": {"type": "string"},
    }}))
}

fn copy_through_the_import() -> Result<Value, Error> {
    Ok(json!({
        "type": "object",
        "properties": {"id": {"$ref": "#/$defs/Id"}},
        "$defs": {"Id": {"items": {"$ref": "#/$defs/Leaf"}}, "Leaf": {"type": "string"}},
    }))
}

fn copy_with_its_own_leaf() -> Result<Value, Error> {
    Ok(json!({
        "type": "object",
        "properties": {"id": {"$ref": "#/$defs/Id"}},
        "$defs": {"Id": {"items": {"$ref": "#/$defs/Own"}}, "Own": {"type": "string"}},
    }))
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

fn drift_def(mut schema: Value, def: &str) -> Value {
    schema["$defs"][def]["pattern"] = "^drifted$".into();
    schema
}

fn drifted_category() -> Result<Value, Error> {
    Ok(drift_def(
        (real("category.schema.json").build)().unwrap(),
        "Density",
    ))
}

/// Give the first reference to `def` found a `pattern` of its own beside it, and leave every
/// other reference as it is. Returns whether it found one.
fn add_sibling_pattern(schema: &mut Value, def: &str) -> bool {
    match schema {
        Value::Object(map) => {
            if map.get("$ref").and_then(Value::as_str) == Some(&format!("#/$defs/{def}")) {
                map.insert("pattern".into(), "^drifted$".into());
                return true;
            }
            map.values_mut()
                .any(|member| add_sibling_pattern(member, def))
        }
        Value::Array(items) => items.iter_mut().any(|item| add_sibling_pattern(item, def)),
        _ => false,
    }
}

/// category with one `Density` site changed, so a check that compares only one copy per
/// definition can miss it.
fn category_with_a_sibling_pattern() -> Result<Value, Error> {
    let mut schema = (real("category.schema.json").build)().unwrap();
    assert!(
        add_sibling_pattern(&mut schema, "Density"),
        "category has no reference to Density"
    );
    Ok(schema)
}

#[rstest]
#[case::category("category.schema.json", "Density", drifted_category)]
#[case::category_sibling("category.schema.json", "Density", category_with_a_sibling_pattern)]
fn the_published_artifacts_compare_their_inlined_copies(
    #[case] file: &'static str,
    #[case] def_name: &'static str,
    #[case] build: fn() -> Result<Value, Error>,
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
            if *f == file && def == def_name),
        "{err:?}"
    );
}

#[test]
fn the_published_artifacts_generate() {
    generate_from(ARTIFACTS).unwrap();
}
