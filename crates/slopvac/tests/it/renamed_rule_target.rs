//! The alias table for merged rule ids points at rules that ship, and nothing shipped uses it.

/// The table in `slopvac-model` cannot see the core plugin, so this pins its targets.
#[test]
fn every_alias_target_is_a_shipped_core_rule() {
    let catalog = slopvac_cli::rule_catalog::Catalog::load().expect("catalogue");
    let shipped: Vec<String> = catalog.rules().map(|r| r.id().to_string()).collect();
    for (old, new) in slopvac_model::RENAMED_RULES {
        assert!(shipped.iter().any(|id| id == new), "{old} -> {new}");
    }
}

/// The rule keys that a shipped file sets: the parsed keys, so an escaped or quoted spelling of
/// an old id is caught as the key it is. A file that does not read or parse fails the test.
fn old_id_keys<'a>(keys: impl Iterator<Item = &'a String>) -> Vec<&'a str> {
    keys.map(String::as_str)
        .filter(|key| slopvac_model::renamed_rule(key).is_some())
        .collect()
}

/// A core style or genre file reads a bare key as a core rule, so the alias would apply there.
/// No shipped file names an old id, which keeps that path unused. The files are those the core
/// plugin embeds in the binary, so a file added to that plugin alone is checked too.
#[test]
fn no_shipped_core_style_or_genre_names_an_old_rule_id() {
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
                old_id_keys(style.rules.keys()),
                Vec::<&str>::new(),
                "{path}"
            );
        } else if path.starts_with("genres/") {
            genres += 1;
            let spec = slopvac_context::GenreSpec::from_yaml(text)
                .unwrap_or_else(|e| panic!("the shipped genre {path} does not parse: {e}"));
            assert_eq!(old_id_keys(spec.rules.keys()), Vec::<&str>::new(), "{path}");
        }
    }
    assert!(
        styles >= 2 && genres >= 2,
        "{styles} styles, {genres} genres"
    );
}
