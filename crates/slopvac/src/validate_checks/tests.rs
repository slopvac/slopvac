//! The genre catalogues of a `slopvac validate` run: one core catalogue for the run, and the
//! plugin-sets limit of a lint run across the plugin configs.

use std::fs;
use std::path::Path;

use slopvac_config::frontmatter::{self, Policy};
use slopvac_config::validate::ContentChecks;
use slopvac_config::{Discovery, LoadedConfig, UpgradeHelp, directives};

use super::RunLoaders;
use crate::engine::plugin_sets::MAX_PLUGIN_SETS;
use crate::rule_catalog::loads;

/// A document that names the genre `nosuch`, which no registry holds.
const DOC: &str = "---\nslopvac:\n  v: 3\n  genre: nosuch\n---\n# Title\n\nText.\n";

/// Write the config `config` and the document `doc.md` in `dir`, and return the loaded config.
fn project(root: &Path, dir: &str, config: &str) -> std::sync::Arc<LoadedConfig> {
    let dir = root.join(dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("slopvac.toml"), config).unwrap();
    fs::write(dir.join("doc.md"), DOC).unwrap();
    Discovery::new(crate::lint_settings::presets())
        .nearest(&dir)
        .unwrap()
        .expect("the project has a config")
}

/// The finding of the genre check of `dir/doc.md` under `config`.
fn genre_finding(
    loaders: &RunLoaders,
    root: &Path,
    dir: &str,
    config: &LoadedConfig,
) -> Option<slopvac_config::validate::Finding> {
    let file = root.join(dir).join("doc.md");
    let policy = Policy::from_config(config);
    let front_matter = frontmatter::read(DOC, "doc.md", &policy);
    let inline = directives::read(DOC, "doc.md", &policy);
    loaders.document_genre(Some(config), &file, &front_matter, &inline)
}

/// Two configs that list no plugin both check their documents against the run's one core
/// catalogue: the run builds the core rules once.
#[test]
fn two_plugin_free_configs_build_the_core_once() {
    let dir = tempfile::tempdir().unwrap();
    let a = project(dir.path(), "a", "schema_version = 3\n");
    let b = project(dir.path(), "b", "schema_version = 3\n");
    let loaders = RunLoaders::new(dir.path().to_path_buf(), UpgradeHelp::default());
    loads::take();

    let found_a = genre_finding(&loaders, dir.path(), "a", &a).expect("a genre finding");
    let found_b = genre_finding(&loaders, dir.path(), "b", &b).expect("a genre finding");

    assert_eq!(loads::take(), 1, "one core catalogue for the run");
    for found in [&found_a, &found_b] {
        assert!(!found.unreadable, "{}", found.rendered);
        assert!(
            found.rendered.contains("names no registered genre"),
            "{}",
            found.rendered
        );
    }
}

/// A run checks the plugins of at most [`MAX_PLUGIN_SETS`] configs: with every slot taken, the
/// document of the next plugin config is refused with `config-budget-exceeded`, once, before
/// its plugins are read.
#[test]
fn a_plugin_config_past_the_plugin_sets_limit_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let plain = project(dir.path(), "plain", "schema_version = 3\n");
    let listed = project(
        dir.path(),
        "listed",
        "schema_version = 3\n\n[[plugins]]\nid = \"alpha\"\nsource = \"plugins/alpha\"\n",
    );
    let loaders = RunLoaders::new(dir.path().to_path_buf(), UpgradeHelp::default());
    genre_finding(&loaders, dir.path(), "plain", &plain).expect("a genre finding");
    loaders
        .sets
        .get()
        .expect("the first genre built the sets")
        .as_ref()
        .unwrap()
        .borrow_mut()
        .occupy(MAX_PLUGIN_SETS);

    let refused = genre_finding(&loaders, dir.path(), "listed", &listed).expect("a refusal");

    assert!(refused.unreadable, "{}", refused.rendered);
    assert!(
        refused.rendered.contains("config-budget-exceeded"),
        "{}",
        refused.rendered
    );
    assert_eq!(refused.file, "listed/doc.md");
    assert!(
        genre_finding(&loaders, dir.path(), "listed", &listed).is_none(),
        "one refusal for the config"
    );
}
