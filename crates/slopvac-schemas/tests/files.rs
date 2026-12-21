//! `write` against a scratch repository root. Drift between the committed files and what `write`
//! produces is caught by `just generated`, which regenerates in place and fails on a git diff.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;

use slopvac_cli::messages::{CodeList, code_list};
use slopvac_plugins::{ProtocolCodes, protocol_codes};
use slopvac_schemas::{ARTIFACTS, write};

const CODES_FILE: &str = "docs/reference/plugin-protocol-codes.json";
const CODES_SCHEMA: &str = "schemas/v3/plugin-protocol-codes.schema.json";

#[test]
fn write_stores_the_migration_guide() {
    let root = scratch();
    write(root.path()).unwrap();
    let guide = fs::read_to_string(root.path().join("docs/migrate-2-to-3.md")).unwrap();
    assert_eq!(guide, slopvac_migrate::guide_doc());
}

#[test]
fn write_deletes_a_schema_file_that_no_artifact_generates_and_keeps_the_other_files() {
    let root = scratch();
    let dir = root.path().join("schemas/v3");
    fs::write(dir.join("dropped.schema.json"), "{}").unwrap();
    fs::write(dir.join("directions.toml"), "").unwrap();
    let written = write(root.path()).unwrap();
    assert_eq!(written.removed, [dir.join("dropped.schema.json")]);
    assert!(!dir.join("dropped.schema.json").exists());
    assert!(dir.join("directions.toml").exists());
}

fn scratch() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("schemas/v3")).unwrap();
    root
}

#[test]
fn write_stores_the_host_code_table_as_the_reference_file() {
    let root = scratch();
    write(root.path()).unwrap();
    let text = fs::read_to_string(root.path().join(CODES_FILE)).unwrap();
    assert!(text.ends_with("}\n"), "{text}");
    let parsed: ProtocolCodes = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed, protocol_codes());
}

#[test]
fn the_reference_file_validates_against_its_generated_schema() {
    let root = scratch();
    write(root.path()).unwrap();
    let schema: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.path().join(CODES_SCHEMA)).unwrap()).unwrap();
    let file: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.path().join(CODES_FILE)).unwrap()).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(validator.is_valid(&file));
    let mut extra = file.clone();
    extra["rpc"][0]["surprise"] = true.into();
    assert!(!validator.is_valid(&extra));
}

const ERROR_CODES_FILE: &str = "docs/reference/error-codes.json";
const ERROR_CODES_SCHEMA: &str = "error-codes.schema.json";

#[test]
fn write_stores_the_registry_code_list_as_the_error_codes_file() {
    let root = scratch();
    let written = write(root.path()).unwrap();
    assert!(
        written
            .generated
            .iter()
            .any(|g| g.dir == "docs/reference" && g.file == "error-codes.json"),
        "write produced no {ERROR_CODES_FILE}"
    );
    let text = fs::read_to_string(root.path().join(ERROR_CODES_FILE)).unwrap();
    assert!(text.ends_with("}\n"), "{text}");
    let parsed: CodeList = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed, code_list());
}

#[test]
fn the_error_codes_file_validates_against_its_generated_schema() {
    assert!(
        ARTIFACTS.iter().any(|a| a.file == ERROR_CODES_SCHEMA),
        "{ERROR_CODES_SCHEMA} is not in ARTIFACTS"
    );
    let root = scratch();
    write(root.path()).unwrap();
    let schema: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(root.path().join("schemas/v3").join(ERROR_CODES_SCHEMA)).unwrap(),
    )
    .unwrap();
    let file: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.path().join(ERROR_CODES_FILE)).unwrap())
            .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(validator.is_valid(&file));
    let mut extra = file.clone();
    extra["codes"][0]["surprise"] = true.into();
    assert!(!validator.is_valid(&extra));
}

#[test]
fn the_plugin_usage_summary_names_both_pre_spawn_refusals() {
    let doc: serde_json::Value = serde_json::to_value(code_list()).unwrap();
    let summary = doc["codes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["code"] == "plugin-usage" && e["catalog"] == "slopvac-plugins")
        .unwrap()["summary"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(summary.contains("program file"), "{summary}");
    assert!(summary.contains("environment variable name"), "{summary}");
    assert!(summary.contains("empty or relative PATH"), "{summary}");
}
