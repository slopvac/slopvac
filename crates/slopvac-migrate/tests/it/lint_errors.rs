//! A lint failure keeps the engine error as its source and names the document, through
//! the real lint entry.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use crate::support;

use std::error::Error as _;

use slopvac_engine::EngineError;
use slopvac_migrate::{EngineLinter, Error, Linter, Phase};

#[test]
fn nightly_a_document_the_engine_refuses_keeps_the_engine_error_as_the_source() {
    let dir = tempfile::tempdir().unwrap();
    // 300000 sentences of 4 bytes are over the engine's sentence budget.
    std::fs::write(dir.path().join("big.md"), "Go. ".repeat(300_000)).unwrap();
    let linter = EngineLinter::new(
        Vec::<slopvac_rules::RuleSet>::new(),
        Box::new(support::NoConfig),
    );
    let error = linter.lint(dir.path(), Phase::Before, &[]).unwrap_err();
    assert!(matches!(error, Error::LintDocument { .. }), "{error}");
    assert_eq!(error.code(), "migrate-lint-failed");
    assert!(error.to_string().contains("big.md"), "{error}");
    let source = error.source().expect("the engine error is the source");
    assert!(
        matches!(
            source.downcast_ref::<EngineError>(),
            Some(EngineError::SentenceBudget { .. })
        ),
        "{source}"
    );
}
