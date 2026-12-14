//! The alias table for the old spelling rule id points at the id that the engine generates.
#![allow(missing_docs, reason = "an integration test crate has no public API")]

const NEW: &str = "core:spelling.locale-variant";

/// The table in `slopvac-model` cannot see the engine's constants, so this pins its target.
#[test]
fn the_alias_target_is_the_id_the_engine_generates() {
    for old in ["core:ste-words.spelling", "ste-words.spelling"] {
        assert_eq!(
            slopvac_model::renamed_rule(old),
            Some(slopvac_cli::spelling::rule_id().as_str())
        );
    }
    assert_eq!(slopvac_cli::spelling::rule_id().as_str(), NEW);
}
