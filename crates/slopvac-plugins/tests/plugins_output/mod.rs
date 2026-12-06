//! The machine output of the registry-reaching `plugins` commands, for the tests that run them:
//! each document parses as one JSON value and validates against the published
//! `schemas/v3/plugins-output.schema.json` (plugins.md, section 8.1).
#![allow(
    dead_code,
    unreachable_pub,
    reason = "shared by several test binaries, each of which uses part of it"
)]

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

const BASE: &str = "https://slopvac.github.io/slopvac/schemas/v3";

fn schemas() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v3")
}

/// The published schema, with its siblings registered for `$ref`.
pub fn validator() -> jsonschema::Validator {
    let mut registry = jsonschema::Registry::new();
    for entry in fs::read_dir(schemas()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "json") {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let doc: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            registry = registry.add(format!("{BASE}/{name}"), doc).unwrap();
        }
    }
    let registry = registry.prepare().unwrap();
    jsonschema::options()
        .with_registry(&registry)
        .build(&json!({ "$ref": format!("{BASE}/plugins-output.schema.json") }))
        .unwrap()
}

/// The one document that `out` holds, checked against the schema.
pub fn document(out: &str) -> Value {
    let doc = serde_json::from_str::<Value>(out);
    assert!(doc.is_ok(), "not one JSON document: {out}");
    let doc = doc.unwrap();
    let errors: Vec<String> = validator()
        .iter_errors(&doc)
        .map(|e| e.to_string())
        .collect();
    assert!(errors.is_empty(), "schema errors: {errors:?}\n{out}");
    doc
}

/// The codes of the document's notices, in order.
pub fn notice_codes(doc: &Value) -> Vec<String> {
    doc["notices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["code"].as_str().unwrap().to_owned())
        .collect()
}
