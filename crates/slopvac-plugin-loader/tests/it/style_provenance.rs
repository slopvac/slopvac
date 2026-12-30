//! A style value names the style file inside the plugin that ships it, as
//! `plugin:<id>/<path>` with layer `style` (docs/contract/config.md, section 1.4). A style of
//! the built-in core names `plugin:core/<path>`.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;

use rstest::rstest;
use slopvac_config::{ConfigLayer, Presets};
use slopvac_plugin_loader::{DirSource, LoadedPlugin, MANIFEST_FILE, Plugins, Source};

/// The files that every setting of `settings` names, each once, after checking that every
/// setting has layer `style`.
fn files(settings: &[slopvac_config::Setting]) -> Vec<String> {
    assert!(!settings.is_empty(), "the style sets something");
    let mut files: Vec<String> = settings
        .iter()
        .map(|s| {
            assert_eq!(s.source.layer, ConfigLayer::Style, "{s:?}");
            s.source.file.clone().unwrap()
        })
        .collect();
    files.dedup();
    files
}

#[rstest]
#[case::ste("ste")]
#[case::google("core:google")]
fn a_built_in_style_value_names_its_file_in_the_core(#[case] name: &str) {
    let plugins = Plugins::core().unwrap();
    let bare = name.rsplit_once(':').map_or(name, |(_, n)| n);
    assert_eq!(
        files(&plugins.style(name).unwrap()),
        [format!("plugin:core/styles/{bare}.toml")]
    );
}

#[rstest]
fn a_plugin_style_value_names_its_file_in_the_plugin(
    #[values(Source::Data, Source::Plugin)] origin: Source,
) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(MANIFEST_FILE),
        "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\n[provides]\nstyles = [\"styles/house/s.toml\"]\n",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("styles/house")).unwrap();
    fs::write(
        dir.path().join("styles/house/s.toml"),
        "schema_version = 3\n\n[rules]\n\"ste-verbs.passive-voice\" = \"off\"\n",
    )
    .unwrap();
    let plugin = LoadedPlugin::load(&DirSource::new(dir.path()), origin).unwrap();
    let plugins = Plugins::new(vec![plugin], &[]).unwrap();
    assert_eq!(
        files(&plugins.style("acme:s").unwrap()),
        ["plugin:acme/styles/house/s.toml"]
    );
}
