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

/// A core style or genre file reads a bare key as a core rule, so the alias would apply there.
/// No shipped file names the old id, which keeps that path unused.
#[test]
fn no_shipped_core_style_or_genre_names_the_old_spelling_rule() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    let mut stack = vec![
        root.join("slopvac-styles/presets"),
        root.join("slopvac-context/src/builtin"),
    ];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("a shipped directory") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                files.push(path);
            }
        }
    }
    assert!(files.len() > 2, "{files:?}");
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        assert!(!text.contains("ste-words.spelling"), "{}", file.display());
    }
}
