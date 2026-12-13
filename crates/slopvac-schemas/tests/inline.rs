//! Inlining a definition, through the public generation boundary.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(missing_docs, reason = "an integration test crate has no public API")]
#![expect(
    clippy::unnecessary_wraps,
    reason = "every builder has the type of `Artifact::build`"
)]

use rstest::rstest;
use serde_json::{Value, json};
use slopvac_schemas::{Artifact, Error, generate_from};

const FILE: &str = "x.schema.json";

fn artifact(inline: &'static [&'static str], build: fn() -> Result<Value, Error>) -> Artifact {
    Artifact {
        file: FILE,
        title: "x",
        description: None,
        imports: &[],
        inline,
        keep: &[],
        build,
    }
}

fn generated(artifact: Artifact) -> Value {
    let files = generate_from(&[artifact]).unwrap();
    serde_json::from_str(&files[0].text).unwrap()
}

#[test]
fn an_inlined_def_is_written_in_place_with_the_reference_siblings_winning() {
    let schema = generated(artifact(&["Id"], || {
        Ok(json!({
            "properties": {
                "a": {"$ref": "#/$defs/Id", "description": "A."},
                "b": {"$ref": "#/$defs/Other"},
            },
            "$defs": {
                "Id": {"type": "string", "description": "Id."},
                "Other": {"items": {"$ref": "#/$defs/Id"}},
            },
        }))
    }));
    assert_eq!(
        schema["properties"]["a"],
        json!({"type": "string", "description": "A."})
    );
    assert_eq!(
        schema["$defs"],
        json!({"Other": {"items": {"type": "string", "description": "Id."}}})
    );
}

#[rstest]
#[case::not_generated(
    || Ok(json!({"type": "object", "$defs": {}})),
    |err: &Error| matches!(err, Error::UnknownInline { def, .. } if def == "Id")
)]
#[case::pointer_inside(
    || Ok(json!({"$ref": "#/$defs/Id/properties/n", "$defs": {"Id": {"properties": {"n": {}}}}})),
    |err: &Error| matches!(err, Error::InlinePointer { def, .. } if def == "Id")
)]
fn inlining_fails_on(
    #[case] build: fn() -> Result<Value, Error>,
    #[case] expected: fn(&Error) -> bool,
) {
    let err = generate_from(&[artifact(&["Id"], build)]).unwrap_err();
    assert!(expected(&err), "{err:?}");
}

#[rstest]
#[case::never(false)]
#[case::always(true)]
fn inlining_a_boolean_def_fails_instead_of_writing_an_empty_schema(#[case] body: bool) {
    let build = if body { always } else { never };
    let err = generate_from(&[artifact(&["Id"], build)])
        .expect_err("a boolean definition written in place must not become `{}`");
    assert!(
        matches!(&err, Error::InlineBoolean { def, .. } if def == "Id"),
        "{err:?}"
    );
}

fn never() -> Result<Value, Error> {
    Ok(json!({"properties": {"a": {"$ref": "#/$defs/Id"}}, "$defs": {"Id": false}}))
}

/// `Tree` refers to itself; nothing refers to it.
fn an_unused_recursive_def() -> Result<Value, Error> {
    Ok(json!({
        "type": "object",
        "properties": {"a": {"type": "string"}},
        "$defs": {"Tree": {"type": "object", "properties": {"child": {"$ref": "#/$defs/Tree"}}}},
    }))
}

/// `Tree` refers to itself, and the shape refers to it.
fn a_used_recursive_def() -> Result<Value, Error> {
    Ok(json!({
        "type": "object",
        "properties": {"a": {"$ref": "#/$defs/Tree"}},
        "$defs": {"Tree": {"type": "object", "properties": {"child": {"$ref": "#/$defs/Tree"}}}},
    }))
}

/// `A` and `B` refer to each other.
fn a_mutually_recursive_pair() -> Result<Value, Error> {
    Ok(json!({
        "type": "object",
        "properties": {"a": {"$ref": "#/$defs/A"}},
        "$defs": {
            "A": {"properties": {"b": {"$ref": "#/$defs/B"}}},
            "B": {"properties": {"a": {"$ref": "#/$defs/A"}}},
        },
    }))
}

#[test]
fn an_unused_recursive_def_on_the_inline_list_is_dropped_without_expanding_it() {
    let schema = generated(artifact(&["Tree"], an_unused_recursive_def));
    assert_eq!(schema.get("$defs"), None, "{schema}");
    assert_eq!(schema["properties"]["a"], json!({"type": "string"}));
}

/// A shape that refers to `A`, with the given inlined definitions.
fn refers_to_a(defs: Value) -> Result<Value, Error> {
    let mut schema = json!({"type": "object", "properties": {"a": {"$ref": "#/$defs/A"}}});
    schema["$defs"] = defs;
    Ok(schema)
}

fn a_self_alias() -> Result<Value, Error> {
    refers_to_a(json!({"A": {"$ref": "#/$defs/A"}}))
}

fn an_alias_pair() -> Result<Value, Error> {
    refers_to_a(json!({"A": {"$ref": "#/$defs/B"}, "B": {"$ref": "#/$defs/A"}}))
}

fn an_alias_chain_of_three() -> Result<Value, Error> {
    refers_to_a(json!({
        "A": {"$ref": "#/$defs/B"},
        "B": {"$ref": "#/$defs/C"},
        "C": {"$ref": "#/$defs/A"},
    }))
}

/// A reference to `Id` with a sibling that refers to `Id` again: two finite expansions.
fn a_reference_with_a_sibling_to_the_same_def() -> Result<Value, Error> {
    Ok(json!({
        "type": "object",
        "properties": {"a": {"$ref": "#/$defs/Id", "allOf": [{"$ref": "#/$defs/Id"}]}},
        "$defs": {"Id": {"type": "string"}},
    }))
}

#[test]
fn a_sibling_that_refers_to_the_same_def_is_not_recursion() {
    let schema = generated(artifact(
        &["Id"],
        a_reference_with_a_sibling_to_the_same_def,
    ));
    assert_eq!(
        schema["properties"]["a"],
        json!({"type": "string", "allOf": [{"type": "string"}]})
    );
}

#[rstest]
#[case::itself(&["Tree"], a_used_recursive_def, "Tree")]
#[case::a_pair(&["A", "B"], a_mutually_recursive_pair, "A")]
#[case::a_self_alias(&["A"], a_self_alias, "A")]
#[case::an_alias_pair(&["A", "B"], an_alias_pair, "A")]
#[case::an_alias_chain_of_three(&["A", "B", "C"], an_alias_chain_of_three, "A")]
fn inlining_a_recursive_def_that_is_used_fails_with_a_typed_error(
    #[case] inline: &'static [&'static str],
    #[case] build: fn() -> Result<Value, Error>,
    #[case] expected: &str,
) {
    let err = generate_from(&[artifact(inline, build)]).unwrap_err();
    assert!(
        matches!(&err, Error::InlineRecursive { def, .. } if def == expected),
        "{err:?}"
    );
}

fn always() -> Result<Value, Error> {
    Ok(json!({"properties": {"a": {"$ref": "#/$defs/Id"}}, "$defs": {"Id": true}}))
}

fn with_a_spare_def() -> Result<Value, Error> {
    Ok(json!({
        "type": "object",
        "properties": {"a": {"$ref": "#/$defs/Used"}},
        "$defs": {"Used": {"type": "string"}, "Spare": {"type": "integer"}},
    }))
}

#[rstest]
#[case::dropped_by_default(&[], &["Used"])]
#[case::kept_when_named(&["Spare"], &["Spare", "Used"])]
fn a_def_that_nothing_reaches_stays_only_when_the_artifact_keeps_it(
    #[case] keep: &'static [&'static str],
    #[case] defs: &[&str],
) {
    let artifact = Artifact {
        keep,
        ..artifact(&[], with_a_spare_def)
    };
    let schema = generated(artifact);
    let mut names: Vec<&str> = schema["$defs"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    names.sort_unstable();
    assert_eq!(names, defs);
}

#[test]
fn keeping_a_def_that_the_build_does_not_generate_fails() {
    let artifact = Artifact {
        keep: &["Missing"],
        ..artifact(&[], with_a_spare_def)
    };
    let err = generate_from(&[artifact]).unwrap_err();
    assert!(
        matches!(&err, Error::UnknownKeep { def, .. } if def == "Missing"),
        "{err:?}"
    );
}

fn spare_def_with_references() -> Result<Value, Error> {
    Ok(json!({
        "type": "object",
        "properties": {"a": {"type": "string"}},
        "$defs": {
            "Spare": {"properties": {
                "own": {"$ref": "#/$defs/Helper"},
                "shared": {"$ref": "#/$defs/Shared"},
            }},
            "Helper": {"type": "integer"},
            "Shared": {"type": "boolean"},
        },
    }))
}

fn the_shared_defs() -> Result<Value, Error> {
    Ok(json!({"$defs": {"Shared": {"type": "boolean"}}}))
}

fn a_forward_to_the_shared_def() -> Result<Value, Error> {
    Ok(json!({"type": "object"}))
}

fn a_forward_to_another_def() -> Result<Value, Error> {
    Ok(json!({
        "type": "object",
        "$defs": {"Shared": {"$ref": "common.schema.json#/$defs/Other"}},
    }))
}

#[test]
fn a_kept_def_that_an_import_publishes_is_an_alias_not_a_duplicate() {
    let owner = Artifact {
        file: "common.schema.json",
        ..artifact(&[], the_shared_defs)
    };
    let importer = Artifact {
        imports: &["common.schema.json"],
        keep: &["Shared"],
        ..artifact(&[], a_forward_to_the_shared_def)
    };
    let files = generate_from(&[owner, importer]).unwrap();
    let schema: Value = serde_json::from_str(&files[1].text).unwrap();
    assert_eq!(
        schema["$defs"],
        json!({"Shared": {"$ref": "common.schema.json#/$defs/Shared"}})
    );
}

#[test]
fn a_ref_only_def_that_forwards_to_another_def_is_a_duplicate() {
    let owner = Artifact {
        file: "common.schema.json",
        ..artifact(&[], the_shared_defs)
    };
    let other = Artifact {
        keep: &["Shared"],
        ..artifact(&[], a_forward_to_another_def)
    };
    let err = generate_from(&[owner, other]).unwrap_err();
    assert!(
        matches!(&err, Error::DuplicateDef { def, .. } if def == "Shared"),
        "{err:?}"
    );
}

#[test]
fn a_kept_def_is_a_root_so_its_references_resolve_and_qualify() {
    let owner = Artifact {
        file: "common.schema.json",
        ..artifact(&[], the_shared_defs)
    };
    let importer = Artifact {
        imports: &["common.schema.json"],
        keep: &["Spare"],
        ..artifact(&[], spare_def_with_references)
    };
    let files = generate_from(&[owner, importer]).unwrap();
    let schema: Value = serde_json::from_str(&files[1].text).unwrap();
    assert_eq!(
        schema["$defs"],
        json!({
            "Spare": {"properties": {
                "own": {"$ref": "#/$defs/Helper"},
                "shared": {"$ref": "common.schema.json#/$defs/Shared"},
            }},
            "Helper": {"type": "integer"},
        })
    );
}
