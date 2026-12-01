//! Only a style from the core pack can turn the genre layer off. A plugin style that sets
//! `genre_settings` fails to load as a style with an unknown key fails, so it contributes
//! nothing (docs/contract/config.md, section 1.1).
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;

use rstest::rstest;
use slopvac_config::Presets;
use slopvac_packs::{DirSource, LoadedPack, MANIFEST_FILE, Packs, Source};

/// A data pack `id` from `origin` whose one style `styles/s.toml` is `style`.
fn packs(id: &str, origin: Source, style: &str) -> (tempfile::TempDir, Packs) {
    let dir = tempfile::tempdir().unwrap();
    let manifest = format!(
        "schema_version = 3\nid = \"{id}\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\n[provides]\nstyles = [\"styles/s.toml\"]\n"
    );
    fs::write(dir.path().join(MANIFEST_FILE), manifest).unwrap();
    fs::create_dir(dir.path().join("styles")).unwrap();
    fs::write(dir.path().join("styles/s.toml"), style).unwrap();
    let pack = LoadedPack::load(&DirSource::new(dir.path()), origin).unwrap();
    (dir, Packs::new(vec![pack], &[]).unwrap())
}

#[test]
fn a_core_style_turns_the_genre_layer_off() {
    let (_dir, packs) = packs(
        "core",
        Source::Core,
        "schema_version = 3\ngenre_settings = false\n",
    );
    assert!(packs.style("core:s").is_some());
    assert!(!packs.genre_settings(&["core:s".to_owned()]));
}

#[rstest]
fn a_plugin_style_with_a_core_only_key_is_refused_like_an_unknown_key(
    #[values(Source::Pack, Source::Plugin)] origin: Source,
    #[values(
        "schema_version = 3\ngenre_settings = false\n",
        "schema_version = 3\nfoo = false\n"
    )]
    style: &str,
) {
    let (_dir, packs) = packs("acme", origin, style);
    assert!(packs.style("acme:s").is_none());
    assert!(packs.genre_settings(&["acme:s".to_owned()]));
}
