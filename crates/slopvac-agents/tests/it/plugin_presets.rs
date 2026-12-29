//! The layer stack reads styles, genres and `<plugin>:<name>` extends targets from real plugins.
//!
//! The plugin loader lives above `slopvac-config`, so these tests sit in the first crate that
//! wires the two together.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use serde_json::json;
use slopvac_config::{ConfigLayer, ConfigSource, Inputs, LoadedConfig, Presets, Resolved, load};
use slopvac_plugin_loader::{DirSource, LoadedPlugin, MANIFEST_FILE, Plugins, Source, core_source};
use tempfile::TempDir;

const FUTURE_TENSE: &str = "core:prose-craft.future-tense";

struct Project {
    dir: TempDir,
}

impl Project {
    fn new(config: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("slopvac.toml"), config).unwrap();
        Self { dir }
    }

    fn root(&self) -> PathBuf {
        fs::canonicalize(self.dir.path()).unwrap()
    }

    fn load(&self, plugins: &Plugins) -> LoadedConfig {
        load(&self.root().join("slopvac.toml"), plugins).unwrap()
    }
}

fn resolve(config: &LoadedConfig, plugins: &Plugins) -> Resolved {
    config.resolve(
        Path::new("a.md"),
        &Inputs {
            presets: plugins,
            front_matter: &[],
            directives: &[],
            cli: &[],
            env: &[],
        },
    )
}

fn at(layer: ConfigLayer, file: &str, line: usize, column: usize) -> ConfigSource {
    ConfigSource {
        layer,
        file: Some(file.into()),
        line: NonZeroUsize::new(line),
        column: NonZeroUsize::new(column),
    }
}

fn core() -> Plugins {
    Plugins::core().unwrap()
}

#[test]
fn a_project_rule_beats_the_core_genre_when_a_style_is_also_present() {
    let project = Project::new(&format!(
        "schema_version = 3\nstyles = [\"ste\"]\n\n[rules]\n\"{FUTURE_TENSE}\" = \"warning\"\n\n[[genres]]\ngenre = \"tutorial\"\nfiles = [\"**\"]\n"
    ));
    let plugins = core();
    let resolved = resolve(&project.load(&plugins), &plugins);

    let layers: Vec<ConfigLayer> = resolved
        .history(&["rules", FUTURE_TENSE])
        .iter()
        .map(|c| c.source.layer)
        .collect();
    assert_eq!(
        layers,
        [ConfigLayer::Genre, ConfigLayer::Project],
        "the tutorial genre sets the rule off, the project file overrides it"
    );
    assert_eq!(
        resolved.get(&["rules", FUTURE_TENSE]),
        Some(&json!("warning"))
    );

    let style_rule = resolved.source(&["rules", "core:ste-nouns.multiword-noun-too-long"]);
    assert_eq!(style_rule.map(|s| s.layer), Some(ConfigLayer::Style));
}

#[test]
fn plugin_supplied_values_keep_their_file_line_and_column() {
    let project = Project::new(
        "schema_version = 3\nstyles = [\"ste\"]\n\n[[genres]]\ngenre = \"tutorial\"\nfiles = [\"**\"]\n",
    );
    let plugins = core();
    let resolved = resolve(&project.load(&plugins), &plugins);

    assert_eq!(
        resolved.source(&["rules", FUTURE_TENSE]),
        Some(&at(
            ConfigLayer::Genre,
            "plugin:core/genres/tutorial.yaml",
            15,
            3
        ))
    );
    assert_eq!(
        resolved.source(&["rules", "core:ste-nouns.multiword-noun-too-long"]),
        Some(&at(
            ConfigLayer::Style,
            "plugin:core/styles/ste.toml",
            20,
            1
        ))
    );
}

#[test]
fn a_plugin_config_resolves_as_an_extends_target() {
    let plugin_dir = tempfile::tempdir().unwrap();
    fs::write(
        plugin_dir.path().join(MANIFEST_FILE),
        "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\n[provides]\nconfigs = [\"configs/base.toml\"]\n",
    )
    .unwrap();
    fs::create_dir(plugin_dir.path().join("configs")).unwrap();
    fs::write(
        plugin_dir.path().join("configs/base.toml"),
        "schema_version = 3\n[thresholds]\nmax_errors = 7\n",
    )
    .unwrap();
    let acme = LoadedPlugin::load(&DirSource::new(plugin_dir.path()), Source::Data).unwrap();
    let core = LoadedPlugin::load(&core_source(), Source::Core).unwrap();
    let plugins = Plugins::new(vec![core, acme], &[]).unwrap();

    let project = Project::new("schema_version = 3\nextends = [\"acme:base\"]\n");
    let resolved = resolve(&project.load(&plugins), &plugins);

    assert_eq!(resolved.get(&["thresholds", "max_errors"]), Some(&json!(7)));
    assert_eq!(
        resolved.source(&["thresholds", "max_errors"]),
        Some(&at(
            ConfigLayer::Extends,
            "plugin:acme/configs/base.toml",
            3,
            1
        ))
    );
}

/// Load plugin `acme` from a directory that holds `files`, each listed in `provides` under the
/// table named by its directory. The directory lives as long as the returned guard.
fn acme(files: &[(&str, &str)]) -> (TempDir, LoadedPlugin) {
    let dir = tempfile::tempdir().unwrap();
    let provides: String = ["genres", "styles"]
        .iter()
        .filter_map(|table| {
            let listed: Vec<String> = files
                .iter()
                .filter(|(path, _)| path.starts_with(&format!("{table}/")))
                .map(|(path, _)| format!("{path:?}"))
                .collect();
            (!listed.is_empty()).then(|| format!("{table} = [{}]\n", listed.join(", ")))
        })
        .collect();
    fs::write(
        dir.path().join(MANIFEST_FILE),
        format!(
            "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\n[provides]\n{provides}"
        ),
    )
    .unwrap();
    for (path, text) in files {
        let at = dir.path().join(path);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(at, text).unwrap();
    }
    let plugin = LoadedPlugin::load(&DirSource::new(dir.path()), Source::Data).unwrap();
    (dir, plugin)
}

/// The core plugin and plugin `acme` with `files`, as the plugins of one run.
fn with_acme(files: &[(&str, &str)]) -> Result<Plugins, slopvac_plugin_loader::PluginLoadError> {
    let (_dir, acme) = acme(files);
    let core = LoadedPlugin::load(&core_source(), Source::Core).unwrap();
    Plugins::new(vec![core, acme], &[])
}

/// A plugin genre or style may extend only a preset of its own plugin (threat-model.md, X6).
/// One whose parent is a preset of `core`, which would bring the parent's core settings such as
/// the tutorial genre's `prose-craft.future-tense = off`, is refused at load with
/// `config-preset-parent-foreign`, and nothing from the plugin loads.
#[rstest::rstest]
#[case::genre_qualified(
    "genres/g.yaml",
    "schema_version: 3\nid: g\nextends: [\"core:tutorial\"]\n"
)]
#[case::style_qualified(
    "styles/s.toml",
    "schema_version = 3\ndescription = \"S.\"\nextends = [\"core:ste\"]\n"
)]
#[case::style_bare(
    "styles/s.toml",
    "schema_version = 3\ndescription = \"S.\"\nextends = [\"ste\"]\n"
)]
#[case::style_core_unregistered(
    "styles/s.toml",
    "schema_version = 3\ndescription = \"S.\"\nextends = [\"core:legacy-normal\"]\n"
)]
#[case::style_other_plugin_unregistered(
    "styles/s.toml",
    "schema_version = 3\ndescription = \"S.\"\nextends = [\"beta:base\"]\n"
)]
#[case::genre_core_unregistered(
    "genres/g.yaml",
    "schema_version: 3\nid: g\nextends: [\"core:nowhere\"]\n"
)]
fn a_plugin_preset_that_extends_a_core_preset_is_refused(#[case] path: &str, #[case] text: &str) {
    let error = with_acme(&[(path, text)]).unwrap_err();

    assert_eq!(
        error.code(),
        Some("config-preset-parent-foreign"),
        "{error}"
    );
    assert!(error.to_string().contains("`acme`"), "{error}");
}

/// A plugin genre or style that extends a preset of its own plugin loads, and the genre
/// resolves through its parent.
#[test]
fn a_plugin_preset_that_extends_its_own_plugins_preset_loads() {
    let plugins = with_acme(&[
        (
            "genres/base.yaml",
            "schema_version: 3\nid: base\nprofile: strict\n",
        ),
        (
            "genres/g.yaml",
            "schema_version: 3\nid: g\nextends: [base]\n",
        ),
        (
            "styles/base.toml",
            "schema_version = 3\ndescription = \"B.\"\n",
        ),
        (
            "styles/s.toml",
            "schema_version = 3\ndescription = \"S.\"\nextends = [\"acme:base\"]\n",
        ),
    ])
    .unwrap();

    assert_eq!(plugins.genre_chain("acme:g").len(), 2);
}

/// Core-to-core inheritance is unchanged by the refusal of a foreign parent: with a plugin in
/// the run, the tutorial genre still resolves through its core parent `consumer`, with the
/// same layers, values and sources as in a run of the core plugin alone.
#[test]
fn a_core_genre_keeps_its_core_parent_chain_in_a_run_with_a_plugin() {
    let plugins = with_acme(&[("genres/g.yaml", "schema_version: 3\nid: g\n")]).unwrap();

    let chain = plugins.genre_chain("tutorial");

    assert_eq!(chain, core().genre_chain("tutorial"));
    assert_eq!(chain.len(), 2, "consumer, then tutorial");
    let future_tense = chain[1]
        .iter()
        .find(|s| s.path == ["rules", FUTURE_TENSE])
        .unwrap();
    assert_eq!(future_tense.value, json!("off"));
    // A core genre keeps its profile: only a plugin genre's profile is dropped.
    let profile = chain[0].iter().find(|s| s.path == ["profile", "name"]);
    assert_eq!(profile.map(|s| &s.value), Some(&json!("normal")));
    assert_eq!(
        future_tense.source,
        at(
            ConfigLayer::Genre,
            "plugin:core/genres/tutorial.yaml",
            15,
            3
        )
    );
}
