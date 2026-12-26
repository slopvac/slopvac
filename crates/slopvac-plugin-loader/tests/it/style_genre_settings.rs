//! Only a style from the core pack can turn the genre layer off. A plugin style that sets
//! `genre_settings` fails to load as a style with an unknown key fails (docs/contract/config.md,
//! section 1.1). `Packs::new` refuses such a plugin with the config code of the problem, so the
//! style is never dropped without a report.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;

use rstest::rstest;
use slopvac_config::Presets;
use slopvac_plugin_loader::{DirSource, LoadedPack, MANIFEST_FILE, PackError, Packs, Source};

/// A data pack `id` from `origin` whose one style `styles/s.toml` is `style`, assembled.
fn packs(id: &str, origin: Source, style: &str) -> (tempfile::TempDir, Result<Packs, PackError>) {
    let dir = tempfile::tempdir().unwrap();
    let manifest = format!(
        "schema_version = 3\nid = \"{id}\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\n[provides]\nstyles = [\"styles/s.toml\"]\n"
    );
    fs::write(dir.path().join(MANIFEST_FILE), manifest).unwrap();
    fs::create_dir(dir.path().join("styles")).unwrap();
    fs::write(dir.path().join("styles/s.toml"), style).unwrap();
    let pack = LoadedPack::load(&DirSource::new(dir.path()), origin).unwrap();
    (dir, Packs::new(vec![pack], &[]))
}

#[test]
fn a_core_style_turns_the_genre_layer_off() {
    let (_dir, packs) = packs(
        "core",
        Source::Core,
        "schema_version = 3\ngenre_settings = false\n",
    );
    let packs = packs.unwrap();
    assert!(packs.style("core:s").is_some());
    assert!(!packs.genre_settings(&["core:s".to_owned()]));
}

#[rstest]
fn a_plugin_style_with_a_core_only_key_is_refused_like_an_unknown_key(
    #[values(Source::Pack, Source::Plugin)] origin: Source,
    #[values(
        "schema_version = 3\ngenre_settings = false\n",
        "schema_version = 3\nzqsecretkey = false\n"
    )]
    style: &str,
) {
    let (_dir, packs) = packs("acme", origin, style);
    let err = packs.err().unwrap();
    assert!(
        matches!(&err, PackError::Style { plugin, path, .. } if plugin == "acme" && path == "styles/s.toml"),
        "{err:?}"
    );
    assert_eq!(err.code(), Some("config-unknown-key"), "{err}");
    let text = err.to_string();
    assert!(text.contains("plugin `acme`"), "{text}");
    assert!(text.contains("`styles/s.toml`"), "{text}");
    assert!(!text.contains("zqsecretkey"), "{text}");
}

#[rstest]
#[case::malformed_toml("schema_version = 3\n[[[\n", "config-parse")]
#[case::newer_version("schema_version = 9\n", "config-unsupported-version")]
#[case::no_version("extends = []\n", "config-legacy-version")]
fn a_plugin_style_that_does_not_load_keeps_its_code(#[case] style: &str, #[case] code: &str) {
    let (_dir, packs) = packs("acme", Source::Plugin, style);
    let err = packs.err().unwrap();
    assert!(matches!(err, PackError::Style { .. }), "{err:?}");
    assert_eq!(err.code(), Some(code), "{err}");
}

#[test]
fn a_valid_plugin_style_loads() {
    let (_dir, packs) = packs("acme", Source::Plugin, "schema_version = 3\n");
    assert!(packs.unwrap().style("acme:s").is_some());
}
