//! The core plugin loads from the copy in the binary and from a copy on disk.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::collections::BTreeSet;
use std::fs;

use rstest::rstest;
use slopvac_config::Presets;
use slopvac_model::PluginId;
use slopvac_plugin_loader::{
    DirSource, EmbeddedSource, LoadedPlugin, MANIFEST_FILE, PluginLoadError, PluginSource, Plugins,
    RuleFault, Source, core_source,
};
use slopvac_rules::CompileOptions;

fn rule_ids(plugin: &LoadedPlugin) -> BTreeSet<String> {
    plugin.rules().rules().map(|r| r.id().to_string()).collect()
}

/// The ids of the core rules whose patterns run on the JIT, and the number of rules with a
/// pattern.
fn jit_split(loaded: &Plugins) -> (Vec<String>, usize) {
    let mut jit = Vec::new();
    let mut with_pattern = 0;
    for rule in loaded.rule_sets().flat_map(slopvac_rules::RuleSet::rules) {
        if let Some(m) = rule.matcher() {
            with_pattern += 1;
            if m.is_jit() {
                jit.push(rule.id().to_string());
            }
        }
    }
    (jit, with_pattern)
}

/// Whether this target has a JIT: a one-rule core set compiled for it runs on it.
fn target_has_jit() -> bool {
    let file = r#"{"schema_version": 3, "id": "c", "title": "t", "description": "d",
        "rules": [{"id": "r", "name": "n", "message": "Found {match}.", "severity": "warning",
        "match": {"kind": "tokens", "tokens": ["leverage"]}, "citation": {"source": "s"}}]}"#;
    let set = slopvac_rules::RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        vec![(std::path::PathBuf::from("c.json"), file.to_owned())],
        &CompileOptions {
            jit: true,
            ..CompileOptions::default()
        },
    )
    .unwrap();
    set.rules().any(|r| {
        r.matcher()
            .is_some_and(slopvac_rules::LexicalMatcher::is_jit)
    })
}

/// A JIT request reaches the core patterns: they run on the JIT where the target has one.
#[test]
fn core_with_the_jit_compiles_the_core_patterns_for_the_jit() {
    let options = CompileOptions {
        jit: true,
        ..CompileOptions::default()
    };
    let (jit, with_pattern) = jit_split(&Plugins::core_with(&options).unwrap());
    assert!(with_pattern > 0, "the core rules have patterns");
    assert_eq!(
        !jit.is_empty(),
        target_has_jit(),
        "core patterns on the JIT exactly when the target has one"
    );
}

/// Without a JIT request the core patterns compile for the interpreter alone.
#[rstest]
#[case::core(Plugins::core().unwrap())]
#[case::default_options(Plugins::core_with(&CompileOptions::default()).unwrap())]
fn the_core_compiles_for_the_interpreter_by_default(#[case] core: Plugins) {
    let (jit, with_pattern) = jit_split(&core);
    assert!(with_pattern > 0, "the core rules have patterns");
    assert_eq!(jit, Vec::<String>::new());
}

/// Write the embedded core plugin to `dir` as a plugin folder.
fn write_copy(source: &EmbeddedSource, dir: &std::path::Path) {
    fs::write(dir.join(MANIFEST_FILE), source.manifest_text().unwrap()).unwrap();
    for (path, text) in source.files() {
        let target = dir.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, text).unwrap();
    }
}

/// Only the copy compiled into the binary is trusted. The same files on disk, loaded as
/// `Source::Core`, are checked like a plugin's, and the only rules they lose are the ones whose
/// patterns scan a long run inside one counted step (threat-model.md, X1).
#[test]
fn an_on_disk_copy_of_the_core_is_checked_for_unbounded_scans() {
    let embedded = core_source();
    let dir = tempfile::tempdir().unwrap();
    write_copy(&embedded, dir.path());

    let from_binary = LoadedPlugin::load(&embedded, Source::Core).unwrap();
    let Err(PluginLoadError::Rules { problems }) =
        LoadedPlugin::load(&DirSource::new(dir.path()), Source::Core)
    else {
        panic!("the on-disk copy is checked");
    };

    let ids = rule_ids(&from_binary);
    assert!(
        ids.len() > 100,
        "the core pack carries the converted 2.x rules"
    );
    assert!(ids.iter().all(|id| id.starts_with("core:")));
    assert_ne!(problems.len(), 0);
    for problem in &problems {
        let RuleFault::Core { detail, .. } = &problem.fault else {
            panic!("a core fault: {problem:?}");
        };
        assert!(
            detail.contains("repeats one item without a bound"),
            "{detail}"
        );
    }
}

#[test]
fn owned_rule_sets_keep_load_order_and_the_rules_of_each_plugin() {
    let plugins = Plugins::core().unwrap();
    let expected: Vec<(String, usize)> = plugins
        .rule_sets()
        .map(|s| (s.plugin().to_string(), s.rules().count()))
        .collect();

    let owned = Plugins::core().unwrap().shared_rule_sets();

    let got: Vec<(String, usize)> = owned
        .iter()
        .map(|s| (s.plugin().to_string(), s.rules().count()))
        .collect();
    assert_eq!(got, expected);
    assert_eq!(got[0].0, "core");
    assert!(got[0].1 > 100);
}

#[test]
fn core_genres_keep_the_registration_order_of_the_built_ins() {
    let plugins = Plugins::core().unwrap();
    let ids: Vec<&str> = plugins.genres().map(|g| g.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "consumer",
            "reference",
            "change-comms",
            "internal",
            "informal",
            "security",
            "ui-copy",
            "agent-instructions",
            "tutorial",
            "how-to",
            "reference-page",
            "explanation",
            "decision-record",
        ]
    );
}

#[test]
fn core_taggers_load_in_file_order() {
    let plugins = Plugins::core().unwrap();
    assert_eq!(plugins.taggers().count(), 21);
}

#[test]
fn a_genre_chain_lists_the_parent_before_the_genre() {
    let plugins = Plugins::core().unwrap();
    let chain = plugins.genre_chain("core:tutorial");
    let sets_rule = |layer: &Vec<slopvac_config::Setting>| {
        layer
            .iter()
            .any(|s| s.path == ["rules", "core:prose-craft.future-tense"] && s.value == "off")
    };
    assert!(
        sets_rule(chain.last().unwrap()),
        "the tutorial layer comes last"
    );
    assert!(!chain[..chain.len() - 1].iter().any(sets_rule));
    assert!(chain.len() >= 2, "the consumer parent comes first");
}

#[test]
fn an_unknown_genre_has_no_chain() {
    let chain = Plugins::core().unwrap().genre_chain("core:nope");
    assert_eq!(chain, Vec::<Vec<slopvac_config::Setting>>::new());
}

#[test]
fn an_outside_source_that_serves_the_core_files_is_checked_for_unbounded_scans() {
    /// A source outside this crate that serves the embedded core's files. It cannot
    /// override `is_builtin_core`, so its load takes no trust from the files it serves.
    struct Outside(EmbeddedSource);
    impl PluginSource for Outside {
        fn manifest_text(&self) -> Result<String, slopvac_plugin_loader::SourceError> {
            self.0.manifest_text()
        }
        fn read(
            &self,
            path: &slopvac_plugin_loader::PluginPath,
        ) -> Result<String, slopvac_plugin_loader::SourceError> {
            self.0.read(path)
        }
        fn files(&self) -> Result<Vec<String>, slopvac_plugin_loader::SourceError> {
            PluginSource::files(&self.0)
        }
    }

    let Err(PluginLoadError::Rules { problems }) =
        LoadedPlugin::load(&Outside(core_source()), Source::Core)
    else {
        panic!("the outside source is checked");
    };
    assert_ne!(problems.len(), 0);
    for problem in &problems {
        let RuleFault::Core { detail, .. } = &problem.fault else {
            panic!("a core fault: {problem:?}");
        };
        assert!(
            detail.contains("repeats one item without a bound"),
            "{detail}"
        );
    }
}

#[test]
fn core_styles_resolve_by_bare_and_qualified_name() {
    let plugins = Plugins::core().unwrap();
    assert!(plugins.style("ste").is_some());
    assert!(plugins.style("core:google").is_some());
    assert!(plugins.style("nope").is_none());
}

#[test]
fn the_core_plugin_takes_the_binary_version() {
    let plugin = LoadedPlugin::load(&core_source(), Source::Core).unwrap();
    assert_eq!(
        plugin.manifest().version.to_string(),
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(plugin.manifest().id, PluginId::new("core").unwrap());
}

#[rstest]
#[case::plugin(Source::Plugin)]
#[case::data(Source::Data)]
fn the_core_manifest_is_refused_from_any_other_origin(#[case] origin: Source) {
    let err = LoadedPlugin::load(&core_source(), origin).unwrap_err();
    assert!(matches!(err, PluginLoadError::ReservedId));
}

fn write_plugin(provides: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let manifest = format!(
        "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\n[provides]\n{provides}\n"
    );
    fs::write(dir.path().join(MANIFEST_FILE), manifest).unwrap();
    fs::create_dir(dir.path().join("taggers")).unwrap();
    fs::write(
        dir.path().join("taggers/t.yaml"),
        "schema_version: 3\nid: t\ntag: procedure\nmatch:\n  - pattern: 'a'\n",
    )
    .unwrap();
    dir
}

#[test]
fn a_non_core_plugin_loads_its_taggers() {
    let dir = write_plugin("taggers = [\"taggers/t.yaml\"]");
    let plugin = LoadedPlugin::load(&DirSource::new(dir.path()), Source::Data).unwrap();
    let ids: Vec<&str> = plugin.taggers().iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["t"]);
}

/// A caller's `allowed_words` reach the core patterns through the `allowed-words` placeholder,
/// so the embedded core load still checks those rules' examples. Allowing `Replication` and
/// `Lag` makes the `Check Replication Lag` example of `title-case-heading` stop matching, and
/// the load fails.
#[test]
fn core_with_allowed_words_that_break_a_core_example_fails_the_load() {
    let options = CompileOptions {
        allowed_words: vec!["Replication".into(), "Lag".into()],
        ..CompileOptions::default()
    };
    let Err(PluginLoadError::Rules { problems }) = Plugins::core_with(&options) else {
        panic!("allowing `Replication` and `Lag` breaks a core example");
    };
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].file, "categories/ai-tells-formatting.json");
    let slopvac_plugin_loader::RuleFault::Core { detail, .. } = &problems[0].fault else {
        panic!("{problems:?}");
    };
    assert!(
        detail.contains("ai-tells-formatting.title-case-heading")
            && detail.contains("'bad' text does not match its own pattern")
            && detail.contains("Check Replication Lag"),
        "{detail}"
    );
}

/// The first rule set of `plugins`: the core's.
fn core_set(plugins: &Plugins) -> std::sync::Arc<slopvac_rules::RuleSet> {
    plugins.shared_rule_sets().into_iter().next().unwrap()
}

#[test]
fn each_purpose_compiles_the_core_once_and_every_load_for_it_shares_that_set() {
    let jit = CompileOptions {
        jit: true,
        ..CompileOptions::default()
    };

    let interpreted = core_set(&Plugins::core().unwrap());
    let jitted = core_set(&Plugins::core_with(&jit).unwrap());

    assert!(std::sync::Arc::ptr_eq(
        &interpreted,
        &core_set(&Plugins::core_with(&CompileOptions::default()).unwrap())
    ));
    assert!(std::sync::Arc::ptr_eq(
        &jitted,
        &core_set(&Plugins::core_with(&jit).unwrap())
    ));
    assert!(!std::sync::Arc::ptr_eq(&interpreted, &jitted));
}
