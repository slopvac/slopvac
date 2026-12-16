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

/// The rule keys that a shipped file sets: the parsed keys, so an escaped or quoted spelling of
/// the old id is caught as the key it is. A file that does not read or parse fails the test.
fn old_spelling_keys<'a>(keys: impl Iterator<Item = &'a String>) -> Vec<&'a str> {
    keys.map(String::as_str)
        .filter(|key| slopvac_model::renamed_rule(key).is_some())
        .collect()
}

/// A core style or genre file reads a bare key as a core rule, so the alias would apply there.
/// No shipped file names the old id, which keeps that path unused.
#[test]
fn no_shipped_core_style_or_genre_names_the_old_spelling_rule() {
    let styles: Vec<_> = slopvac_styles::BuiltinSource::names().collect();
    assert!(styles.len() >= 2, "{styles:?}");
    for name in styles {
        let style = slopvac_styles::StyleSource::load(&slopvac_styles::BuiltinSource, name)
            .unwrap_or_else(|e| panic!("the shipped style {name} does not load: {e}"));
        assert_eq!(
            old_spelling_keys(style.rules.keys()),
            Vec::<&str>::new(),
            "{name}"
        );
    }
    assert!(slopvac_context::GENRE_FILES.len() >= 2);
    for (path, text) in slopvac_context::GENRE_FILES {
        let spec = slopvac_context::GenreSpec::from_yaml(text)
            .unwrap_or_else(|e| panic!("the shipped genre {path} does not parse: {e}"));
        assert_eq!(
            old_spelling_keys(spec.rules.keys()),
            Vec::<&str>::new(),
            "{path}"
        );
    }
}
