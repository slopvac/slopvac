//! The engine library over a whole diagram file that no diagram checker reads: the document
//! gets one `diagram-unchecked` entry with the diagram's kind and no line, and the entry
//! matches the published `lint-report` schema (docs/contract/lint-report.md).
//!
//! The test lives in this crate because it has the schema files and `jsonschema` at hand. It
//! drives `slopvac-engine` through its public API, not the binary, because `lint` refuses a
//! named diagram file as `input-unsupported` before the file reaches the engine.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::path::PathBuf;

use serde_json::{Value, json};
use slopvac_diagrams::Format;
use slopvac_engine::{Engine, Input, Settings};
use slopvac_model::{GenreRef, GenreResult, GenreSource, NonEmptyString, NoticeLevel};

const BASE: &str = "https://slopvac.github.io/slopvac/schemas/v3/";

/// A validator for one `Notice` of the published `lint-report` schema.
fn notice_validator() -> jsonschema::Validator {
    let schemas = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v3");
    let read = |name: &str| -> Value {
        serde_json::from_str(&fs::read_to_string(schemas.join(name)).expect("schema file"))
            .expect("schema json")
    };
    let registry = jsonschema::Registry::new()
        .add(
            format!("{BASE}common.schema.json"),
            read("common.schema.json"),
        )
        .expect("register common")
        .add(
            format!("{BASE}lint-report.schema.json"),
            read("lint-report.schema.json"),
        )
        .expect("register lint-report")
        .prepare()
        .expect("prepare registry");
    jsonschema::options()
        .with_registry(&registry)
        .build(&json!({"$ref": format!("{BASE}lint-report.schema.json#/$defs/Notice")}))
        .expect("compile the Notice schema")
}

/// D13: a Mermaid file with no diagram checker is one `diagram-unchecked` warning whose data
/// has the kind and no `line` key.
#[test]
fn a_diagram_file_no_checker_reads_is_one_entry_without_a_line() {
    let settings = Settings::new(
        NonEmptyString::new("normal").expect("profile"),
        GenreResult {
            id: GenreRef::new("reference").expect("genre"),
            source: GenreSource::Default,
            reasons: Vec::new(),
        },
    );
    let engine = Engine::new(Vec::new(), settings).expect("the engine builds");
    let source = "flowchart TD\n  A[Start] --> B[End]\n";
    let doc = engine
        .lint(&Input::diagram("d.mmd", source, Format::Mermaid))
        .expect("the file lints");
    let found: Vec<(&str, NoticeLevel, Option<&str>, Value)> = doc
        .unchecked
        .iter()
        .map(|n| {
            (
                n.code.as_str(),
                n.level,
                n.path.as_deref(),
                Value::Object(n.data.clone()),
            )
        })
        .collect();
    assert_eq!(
        found,
        [(
            "diagram-unchecked",
            NoticeLevel::Warning,
            Some("d.mmd"),
            json!({"kind": "mermaid"})
        )]
    );
    let entry = serde_json::to_value(&doc.unchecked[0]).expect("the notice serializes");
    let errors: Vec<String> = notice_validator()
        .iter_errors(&entry)
        .map(|e| format!("{e} at {}", e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
}
