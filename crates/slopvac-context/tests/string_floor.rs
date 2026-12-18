//! The length floor of a genre file's text fields, read through `GenreSpec::from_yaml` and
//! `validate`. One character is enough and none is refused, whichever field holds the text.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(missing_docs, reason = "an integration test crate has no public API")]

use rstest::rstest;
use serde_json::Value;
use slopvac_context::{GenreSpec, genre_schema};

fn verdict(template: &str, text: &str) -> bool {
    let body = template
        .replace("{}", text)
        .replace("{{", "{")
        .replace("}}", "}");
    let text = format!("schema_version: 3\nid: t\n{body}");
    GenreSpec::from_yaml(&text).unwrap().validate().is_ok()
}

/// The `minLength` that the published genre schema gives the property `field`, wherever it sits.
fn floor(node: &Value, field: &str) -> Option<u64> {
    match node {
        Value::Object(map) => map
            .get("properties")
            .and_then(|props| props.get(field))
            .and_then(|prop| prop.get("minLength"))
            .and_then(Value::as_u64)
            .or_else(|| map.values().find_map(|child| floor(child, field))),
        Value::Array(items) => items.iter().find_map(|child| floor(child, field)),
        _ => None,
    }
}

/// Run one field with `ch` repeated to the floor, or to one below it, and compare the verdict.
fn check(field: &str, template: &str, ch: &str, at_floor: bool) {
    let schema = serde_json::to_value(genre_schema().unwrap()).unwrap();
    let floor = usize::try_from(floor(&schema, field).unwrap()).unwrap();
    let count = if at_floor { floor } else { floor - 1 };
    let text = ch.repeat(count);
    assert_eq!(
        verdict(template, &text),
        at_floor,
        "{field}: {count} x {ch:?} at a floor of {floor}"
    );
    if !at_floor && floor > 1 && ch.len() > 1 {
        // The point of the multibyte cases: a byte count would let this string through.
        assert!(
            text.len() >= floor,
            "the input must be long enough in bytes"
        );
    }
}

macro_rules! by_field {
    ($name:ident, $ch:expr, $at_floor:expr) => {
        #[rstest]
        #[case::title("title", "title: '{}'\n")]
        #[case::description("description", "description: '{}'\n")]
        #[case::surfaces("surfaces", "surfaces: '{}'\n")]
        #[case::path_glob("glob", "detect:\n  signals:\n    - {{kind: path, glob: '{}'}}\n")]
        #[case::front_matter_key(
            "key",
            "detect:\n  signals:\n    - {{kind: front-matter, key: '{}'}}\n"
        )]
        #[case::heading_pattern(
            "pattern",
            "detect:\n  signals:\n    - {{kind: heading, pattern: '{}'}}\n"
        )]
        fn $name(#[case] field: &str, #[case] template: &str) {
            check(field, template, $ch, $at_floor);
        }
    };
}

by_field!(ascii_at_the_floor_is_accepted, "a", true);
by_field!(ascii_below_the_floor_is_rejected, "a", false);
by_field!(multibyte_at_the_floor_is_accepted, "\u{e9}", true);
by_field!(multibyte_below_the_floor_is_rejected, "\u{e9}", false);
