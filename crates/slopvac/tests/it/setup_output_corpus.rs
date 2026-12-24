//! The `schemas/v3/conformance/setup-output` corpus against the published
//! `setup-output.schema.json`: every valid document passes, and every invalid one fails at the
//! pointer that `invalid/cases.toml` names.

#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
use crate::support;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;

use rstest::rstest;
use serde_json::Value;

/// The published validator, built once for every case.
fn validator() -> &'static jsonschema::Validator {
    static VALIDATOR: OnceLock<jsonschema::Validator> = OnceLock::new();
    VALIDATOR.get_or_init(|| support::published_validator("setup-output.schema.json"))
}

/// The pointer table of the invalid cases, parsed once.
#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn pointers(dir: &std::path::Path) -> &'static BTreeMap<String, String> {
    static CASES: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    CASES.get_or_init(|| {
        toml::from_str(&fs::read_to_string(dir.join("cases.toml")).expect("cases.toml"))
            .expect("cases.toml parses")
    })
}

#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn document(path: &PathBuf) -> Value {
    serde_json::from_str(&fs::read_to_string(path).expect("read case")).expect("case parses")
}

#[rstest]
fn a_valid_document_fits_the_schema(
    #[files("../../schemas/v3/conformance/setup-output/valid/*.json")] path: PathBuf,
) {
    let errors: Vec<String> = validator()
        .iter_errors(&document(&path))
        .map(|e| format!("{}: {e}", e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "{}: {errors:#?}", path.display());
}

#[rstest]
fn an_invalid_document_fails_where_cases_toml_says(
    #[files("../../schemas/v3/conformance/setup-output/invalid/*.json")] path: PathBuf,
) {
    let cases = pointers(path.parent().unwrap());
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let want = cases
        .get(&name)
        .unwrap_or_else(|| panic!("{name} is not in cases.toml"));
    let at: Vec<String> = validator()
        .iter_errors(&document(&path))
        .map(|e| e.instance_path().to_string())
        .collect();
    assert!(
        at.iter().any(|p| p == want),
        "{name}: want a failure at {want:?}, got {at:?}"
    );
}
