//! The examples of the rule sets the binary builds in agree with their patterns.
//!
//! The loader skips the example check for the reserved `core` id, because those sets are
//! compiled in and a load cannot change them. These tests load each one under a plugin id,
//! which runs the check, so a broken example still fails a test.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::path::PathBuf;

use slopvac_engine::{diagram_rule_set, locale, terms_rule_set};
use slopvac_model::PackId;
use slopvac_rules::{CompileOptions, RuleSet};

/// Not the reserved id, so the loader checks every example.
fn checked() -> PackId {
    PackId::new("builtin-examples").unwrap()
}

#[test]
fn every_terms_example_agrees_with_its_pattern() {
    let set = terms_rule_set(&checked()).unwrap_or_else(|e| panic!("{e}"));
    assert!(!set.is_empty());
}

#[test]
fn every_diagram_example_agrees_with_its_pattern() {
    let set = diagram_rule_set(&checked()).unwrap_or_else(|e| panic!("{e}"));
    assert!(!set.is_empty());
}

#[test]
fn every_generated_spelling_example_agrees_with_its_pattern() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../slopvac-plugin-loader/core/categories/ste-words.json");
    let text = std::fs::read_to_string(&path).unwrap();
    let base = RuleSet::from_sources(&checked(), [(path, text)], &CompileOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    for tag in ["en-US", "en-GB"] {
        let set = locale::spelling_rules(&checked(), &base, tag, &[], &CompileOptions::default())
            .unwrap_or_else(|e| panic!("{tag}: {e}"))
            .unwrap();
        assert!(
            set.rules().any(|r| !r.rule().examples().is_empty()),
            "{tag}: the generated rule has examples"
        );
    }
}
