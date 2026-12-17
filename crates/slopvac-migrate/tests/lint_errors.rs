//! A lint failure keeps the engine error as its source and names the document.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::error::Error as _;

use slopvac_engine::EngineError;
use slopvac_migrate::Error;

#[test]
fn a_document_failure_keeps_the_engine_error_as_its_source() {
    let engine = EngineError::Context("tagger failed".to_owned());
    let error = Error::LintDocument {
        label: "docs/a.md".to_owned(),
        source: engine.clone(),
    };
    assert_eq!(error.code(), "migrate-lint-failed");
    assert!(error.to_string().contains("docs/a.md"), "{error}");
    assert_eq!(error.source().unwrap().to_string(), engine.to_string());
}

#[test]
fn an_engine_failure_keeps_the_engine_error_as_its_source() {
    let engine = EngineError::Context("tagger failed".to_owned());
    let error = Error::LintEngine(engine.clone());
    assert_eq!(error.code(), "migrate-lint-failed");
    assert_eq!(error.source().unwrap().to_string(), engine.to_string());
}
