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
/// No shipped file names the old id, which keeps that path unused. The files are those the core
/// pack embeds in the binary, so a file added to that pack alone is checked too.
#[test]
fn no_shipped_core_style_or_genre_names_the_old_spelling_rule() {
    let (mut styles, mut genres) = (0, 0);
    for (path, text) in slopvac_plugin_loader::core_source().files() {
        if let Some(name) = path
            .strip_prefix("styles/")
            .and_then(|f| f.strip_suffix(".toml"))
        {
            styles += 1;
            let style = slopvac_styles::Style::parse(name, text)
                .unwrap_or_else(|e| panic!("the shipped style {path} does not parse: {e}"));
            assert_eq!(
                old_spelling_keys(style.rules.keys()),
                Vec::<&str>::new(),
                "{path}"
            );
        } else if path.starts_with("genres/") {
            genres += 1;
            let spec = slopvac_context::GenreSpec::from_yaml(text)
                .unwrap_or_else(|e| panic!("the shipped genre {path} does not parse: {e}"));
            assert_eq!(
                old_spelling_keys(spec.rules.keys()),
                Vec::<&str>::new(),
                "{path}"
            );
        }
    }
    assert!(
        styles >= 2 && genres >= 2,
        "{styles} styles, {genres} genres"
    );
}

/// The `core:legacy-*` presets are not in the core pack: the binary embeds them apart, and they
/// read a bare key as a core rule too. Each must parse, and none names the old id.
#[test]
fn no_legacy_preset_names_the_old_spelling_rule() {
    assert_eq!(slopvac_cli::lint_settings::LEGACY.len(), 6);
    for (name, text) in slopvac_cli::lint_settings::LEGACY {
        let style = slopvac_styles::Style::parse(name, text)
            .unwrap_or_else(|e| panic!("the legacy preset {name} does not parse: {e}"));
        assert_eq!(
            old_spelling_keys(style.rules.keys()),
            Vec::<&str>::new(),
            "{name}"
        );
    }
}
