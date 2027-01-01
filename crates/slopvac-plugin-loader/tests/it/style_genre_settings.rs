//! Only a style from the core plugin can turn the genre layer off. A plugin style that sets
//! `genre_settings` fails to load as a style with an unknown key fails (docs/contract/config.md,
//! section 1.1). `Plugins::new` refuses such a plugin with the config code of the problem, so the
//! style is never dropped without a report.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;

use rstest::rstest;
use slopvac_config::Presets;
use slopvac_plugin_loader::{
    DirSource, LoadedPlugin, MANIFEST_FILE, PluginLoadError, Plugins, Source,
};

/// A data plugin `id` from `origin` whose one style `styles/s.toml` is `style`, assembled.
fn plugins(
    id: &str,
    origin: Source,
    style: &str,
) -> (tempfile::TempDir, Result<Plugins, PluginLoadError>) {
    let dir = tempfile::tempdir().unwrap();
    let manifest = format!(
        "schema_version = 3\nid = \"{id}\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\n[provides]\nstyles = [\"styles/s.toml\"]\n"
    );
    fs::write(dir.path().join(MANIFEST_FILE), manifest).unwrap();
    fs::create_dir(dir.path().join("styles")).unwrap();
    fs::write(dir.path().join("styles/s.toml"), style).unwrap();
    let plugin = LoadedPlugin::load(&DirSource::new(dir.path()), origin).unwrap();
    (dir, Plugins::new(vec![plugin], &[]))
}

#[test]
fn a_core_style_turns_the_genre_layer_off() {
    let (_dir, plugins) = plugins(
        "core",
        Source::Core,
        "schema_version = 3\ngenre_settings = false\n",
    );
    let plugins = plugins.unwrap();
    assert!(plugins.style("core:s").is_some());
    assert!(!plugins.genre_settings(&["core:s".to_owned()]));
}

/// A listed style that is also reached first as another listed style's parent, under the
/// bare name: it is still listed, so it turns the genre layer off. Reached only as a parent,
/// it does not.
#[test]
fn a_listed_style_turns_the_genre_layer_off_however_it_was_reached_first() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = "schema_version = 3\nid = \"core\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
                    kind = \"data\"\n\n[provides]\nstyles = [\"styles/*.toml\"]\n";
    fs::write(dir.path().join(MANIFEST_FILE), manifest).unwrap();
    fs::create_dir(dir.path().join("styles")).unwrap();
    fs::write(
        dir.path().join("styles/base.toml"),
        "schema_version = 3\ngenre_settings = false\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("styles/leaf.toml"),
        "schema_version = 3\nextends = [\"base\"]\n",
    )
    .unwrap();
    let plugin = LoadedPlugin::load(&DirSource::new(dir.path()), Source::Core).unwrap();
    let plugins = Plugins::new(vec![plugin], &[]).unwrap();

    let listed = ["core:leaf".to_owned(), "core:base".to_owned()];
    assert!(!plugins.genre_settings(&listed));
    assert!(plugins.genre_settings(&["core:leaf".to_owned()]));
}

#[rstest]
fn a_plugin_style_with_a_core_only_key_is_refused_like_an_unknown_key(
    #[values(Source::Data, Source::Plugin)] origin: Source,
    #[values(
        "schema_version = 3\ngenre_settings = false\n",
        "schema_version = 3\nzqsecretkey = false\n"
    )]
    style: &str,
) {
    let (_dir, plugins) = plugins("acme", origin, style);
    let err = plugins.err().unwrap();
    assert!(
        matches!(&err, PluginLoadError::Style { plugin, path, .. } if plugin == "acme" && path == "styles/s.toml"),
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
    let (_dir, plugins) = plugins("acme", Source::Plugin, style);
    let err = plugins.err().unwrap();
    assert!(matches!(err, PluginLoadError::Style { .. }), "{err:?}");
    assert_eq!(err.code(), Some(code), "{err}");
}

#[test]
fn a_valid_plugin_style_loads() {
    let (_dir, plugins) = plugins("acme", Source::Plugin, "schema_version = 3\n");
    assert!(plugins.unwrap().style("acme:s").is_some());
}
