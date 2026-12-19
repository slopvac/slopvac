//! The typed notice codes of `slopvac-model` are the codes the catalogs register.
//!
//! `slopvac-model` cannot depend on the crates that own the catalogs, so it writes each typed
//! code as a literal. This test reads the codes from the notice schema, where the model
//! publishes them, and checks that a catalog registers each one as a notice or an error.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(missing_docs, reason = "an integration test crate has no public API")]

use std::collections::BTreeSet;

use slopvac_cli::messages::catalogs;
use slopvac_messages::Kind;

/// The codes with a typed `data` shape, as the `allOf` conditions of the notice schema name them.
fn typed_codes() -> BTreeSet<String> {
    let schema = serde_json::to_value(schemars::schema_for!(slopvac_model::Notice)).unwrap();
    schema["allOf"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["if"]["properties"]["code"]["const"].as_str())
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_typed_notice_code_is_registered_by_a_catalog() {
    let registered: BTreeSet<&str> = catalogs()
        .into_iter()
        .flat_map(|(_, entries)| entries.iter())
        .filter(|e| e.kind != Kind::Text)
        .map(|e| e.code)
        .collect();
    let typed = typed_codes();
    assert!(
        typed.len() >= 19,
        "the schema names its typed codes: {typed:?}"
    );
    let missing: Vec<&String> = typed
        .iter()
        .filter(|c| !registered.contains(c.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "typed codes no catalog registers: {missing:?}"
    );
}
