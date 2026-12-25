//! The plugin sets of a data-plugin run, through the production checked load: one core
//! catalogue for the run, one load for each config, and one rule-load budget across the loads.
//!
//! PR-justified: each case builds the core catalogue (about 0.3 s in a debug build) and runs
//! the real checked load, because the budget and JIT sharing under test live in that load; a PR
//! that touches plugin loading must catch a regression before merge.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use slopvac_config::{Discovery, LoadedConfig, UpgradeHelp};
use slopvac_plugin_loader::Limits;

use super::{ConfigKey, MAX_LIVE_HOSTS, MAX_PLUGIN_SETS, PluginSets, SetKey, check_live_hosts};
use crate::env::MapEnv;
use crate::rule_catalog::{Catalog, Purpose, loads, test_seam, test_trust};

/// A tree of projects, each with its own config, lock and in-place data plugins, and per-user
/// directories of its own.
struct Tree {
    dir: tempfile::TempDir,
    /// The `SLOPVAC_TRUST` hash of every plugin written, so each is trusted.
    trust: Vec<String>,
}

impl Tree {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            trust: Vec::new(),
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    /// Give project `project` a config that lists the data plugin `id`, in place under
    /// `plugins/<id>`, with one rule `r<n>` for each pattern of `patterns`, and the lock that
    /// pins it.
    fn project(&mut self, project: &str, id: &str, patterns: &[&str]) {
        let root = self.path(project);
        let plugin = root.join("plugins").join(id);
        fs::create_dir_all(plugin.join("categories")).unwrap();
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            format!(
                "schema_version = 3\nid = \"{id}\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
                 kind = \"data\"\n\n[provides]\ncategories = [\"categories/c.json\"]\n"
            ),
        )
        .unwrap();
        let rules: Vec<String> = patterns
            .iter()
            .enumerate()
            .map(|(n, pattern)| {
                format!(
                    r#"{{"id":"r{n}","name":"N","message":"m","match":{{"kind":"pattern","pattern":"{pattern}"}},"citation":{{"source":"s"}}}}"#
                )
            })
            .collect();
        fs::write(
            plugin.join("categories/c.json"),
            format!(
                r#"{{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{}]}}"#,
                rules.join(",")
            ),
        )
        .unwrap();
        let digest = slopvac_plugins::extract::tree_hash_as(
            &plugin,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap()
        .to_string();
        fs::create_dir_all(root.join(".slopvac")).unwrap();
        fs::write(
            root.join("slopvac.toml"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"{id}\"\nsource = \"plugins/{id}\"\n"
            ),
        )
        .unwrap();
        fs::write(
            root.join(".slopvac/plugins.lock"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"{id}\"\nkind = \"data\"\n\
                 version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/{id}\"\n\
                 digest = \"{digest}\"\n"
            ),
        )
        .unwrap();
        self.trust
            .push(slopvac_plugins::trust::data_trust_hash(id, &digest).to_string());
    }

    /// The loaded config of project `project`.
    fn config(&self, project: &str) -> Arc<LoadedConfig> {
        Discovery::new(crate::lint_settings::presets())
            .nearest(&self.path(project))
            .unwrap()
            .expect("the project has a config")
    }

    /// Run `f` in this tree's per-user directories, with every plugin trusted.
    fn run<T>(&self, f: impl FnOnce() -> T) -> T {
        let path = |p: &str| self.path(p).display().to_string();
        let env = MapEnv::new(
            &[
                ("XDG_DATA_HOME", &path("data")),
                ("XDG_STATE_HOME", &path("state")),
                ("HOME", &path("home")),
            ],
            false,
        );
        test_seam::with(env, None, || test_trust::with(&self.trust.join(","), f))
    }

    /// [`Self::run`], with `step` run once in the checked load, after the lock is read.
    fn run_with_step<T>(&self, step: impl FnOnce() + 'static, f: impl FnOnce() -> T) -> T {
        let path = |p: &str| self.path(p).display().to_string();
        let env = MapEnv::new(
            &[
                ("XDG_DATA_HOME", &path("data")),
                ("XDG_STATE_HOME", &path("state")),
                ("HOME", &path("home")),
            ],
            false,
        );
        test_seam::with(env, Some(Box::new(step)), || {
            test_trust::with(&self.trust.join(","), f)
        })
    }
}

/// The sets of a match run under `limits`, with `projects` prepared in that order.
fn prepared(tree: &Tree, limits: Limits, projects: &[&str]) -> PluginSets {
    tree.run(|| {
        let mut sets =
            PluginSets::per_config_within(Purpose::Match, limits, false, UpgradeHelp::default())
                .unwrap();
        for project in projects {
            sets.prepare(Some(&tree.config(project)), &|p| p.display().to_string());
        }
        sets
    })
}

/// Whether each lexical rule of the plugin `id` in `catalog` runs on the JIT.
fn plugin_jit(catalog: &Catalog, id: &str) -> Vec<bool> {
    catalog
        .sets()
        .iter()
        .filter(|set| set.pack().as_str() == id)
        .flat_map(|set| set.categories())
        .flat_map(slopvac_rules::LoadedCategory::rules)
        .filter_map(slopvac_rules::LoadedRule::matcher)
        .map(slopvac_rules::LexicalMatcher::is_jit)
        .collect()
}

/// The rules of the embedded core pack, which the first load of a run charges.
fn core_rules() -> usize {
    Catalog::load_for(Purpose::Describe).unwrap().sets()[0]
        .categories()
        .iter()
        .map(|c| c.rules().len())
        .sum()
}

/// Two configs that list plugins get two catalogues, which hold one copy of the core rules:
/// the run builds its core catalogue once.
#[test]
fn two_sets_build_two_catalogues_and_share_the_core() {
    let mut tree = Tree::new();
    tree.project("a", "alpha", &["alphaword"]);
    tree.project("b", "beta", &["betaword"]);
    loads::take();

    let sets = prepared(&tree, Limits::default(), &["a", "b"]);

    assert_eq!(loads::take(), 1, "one core catalogue for the run");
    let (ia, a) = sets.of(Some(&tree.config("a"))).unwrap();
    let (ib, b) = sets.of(Some(&tree.config("b"))).unwrap();
    assert_ne!(ia, ib);
    assert!(Arc::ptr_eq(&a.sets()[0], &b.sets()[0]), "one core rule set");
    assert_eq!(plugin_jit(a, "alpha").len(), 1);
    assert!(
        plugin_jit(a, "beta").is_empty(),
        "a takes no rule of b's plugin"
    );
    assert_eq!(plugin_jit(b, "beta").len(), 1);
}

/// Each set fits the run's rule limit alone and the two together do not: the second set's
/// inputs are refused with `plugin-run-rules`, and the first set loads.
#[test]
fn two_under_cap_rule_sets_cross_the_run_rule_limit() {
    let mut tree = Tree::new();
    tree.project("a", "alpha", &["alphaword"]);
    tree.project("b", "beta", &["betaword"]);
    let mut limits = Limits::default();
    // The core counts once, then one rule of each plugin: room for one of them.
    limits.run_rules = core_rules() + 1;

    let sets = prepared(&tree, limits, &["a", "b"]);

    assert!(sets.of(Some(&tree.config("a"))).is_ok());
    let refused = sets.of(Some(&tree.config("b"))).unwrap_err();
    assert_eq!(refused.code, "rules-budget-exceeded");
    let data = data_of(&refused);
    assert_eq!(data["budget"], "plugin-run-rules", "{data}");
    // Alone, under the same limits, the second set loads.
    let alone = prepared(&tree, limits, &["b"]);
    assert!(alone.of(Some(&tree.config("b"))).is_ok());
}

/// The JIT allowance is the run's: `b`'s pattern takes the JIT when `b` loads alone, and runs
/// on the interpreter when `a` used the allowance first. Both sets still load. A host whose
/// PCRE2 has no JIT, as a direct compile shows, has no allowance to share; on any other host
/// `b` alone must run on the JIT.
#[test]
fn two_sets_past_the_run_jit_allowance_still_lint() {
    let mut tree = Tree::new();
    tree.project("a", "alpha", &["alpha(?:word|term)s?"]);
    tree.project("b", "beta", &["beta(?:word|term)s?"]);
    let host_jit = slopvac_pcre2::Regex::new(
        "beta(?:word|term)s?",
        slopvac_pcre2::Options::new().jit(true),
    )
    .unwrap()
    .is_jit();
    let alone = prepared(&tree, Limits::default(), &["b"]);
    let (_, b_alone) = alone.of(Some(&tree.config("b"))).unwrap();
    assert_eq!(
        plugin_jit(b_alone, "beta"),
        [host_jit],
        "b alone takes the JIT exactly when the host has one"
    );
    if !host_jit {
        return;
    }
    let size = b_alone
        .sets()
        .iter()
        .find(|s| s.pack().as_str() == "beta")
        .unwrap();
    let jit = size.rules().next().unwrap().matcher().unwrap().jit_size() as u64;
    let mut limits = Limits::default();
    // Room for one of the two patterns' JIT code, not both.
    limits.run_jit_bytes = jit * 3 / 2;

    let alone = prepared(&tree, limits, &["b"]);
    let both = prepared(&tree, limits, &["a", "b"]);

    let (_, b_alone) = alone.of(Some(&tree.config("b"))).unwrap();
    assert_eq!(
        plugin_jit(b_alone, "beta"),
        [true],
        "b alone fits the allowance"
    );
    let (_, a) = both.of(Some(&tree.config("a"))).unwrap();
    let (_, b) = both.of(Some(&tree.config("b"))).unwrap();
    assert_eq!(plugin_jit(a, "alpha"), [true]);
    assert_eq!(
        plugin_jit(b, "beta"),
        [false],
        "b after a runs on the interpreter"
    );
    // The interpreted pattern still matches.
    let beta = b
        .sets()
        .iter()
        .find(|s| s.pack().as_str() == "beta")
        .unwrap();
    let matcher = beta.rules().next().unwrap().matcher().unwrap();
    assert_eq!(matcher.is_match("the betawords here").ok(), Some(true));
}

/// A run loads the plugins of at most [`MAX_PLUGIN_SETS`] configs: the config that makes the
/// last set loads, and the next config is refused with `config-budget-exceeded` and
/// `data.budget = "plugin-sets"`, naming its config file, before its lock is read. Its lock is
/// a FIFO with no writer, which a read would block on.
#[cfg(unix)]
#[test]
fn a_config_past_the_plugin_sets_limit_is_refused() {
    let mut tree = Tree::new();
    tree.project("a", "alpha", &["alphaword"]);
    tree.project("b", "beta", &["betaword"]);
    fifo(&tree.path("b/.slopvac/plugins.lock"));
    let mut sets = tree.run(|| {
        PluginSets::per_config_within(
            Purpose::Describe,
            Limits::default(),
            false,
            UpgradeHelp::default(),
        )
        .unwrap()
    });
    // The run has loaded one set fewer than the limit allows.
    for n in 1..MAX_PLUGIN_SETS {
        let key = SetKey {
            root: PathBuf::from(format!("/other/{n}")),
            lock: String::new(),
        };
        sets.loads
            .insert(key, Err(super::plugin_sets_exceeded("other").into()));
    }

    tree.run(|| {
        sets.prepare(Some(&tree.config("a")), &|_| "a/slopvac.toml".to_owned());
        sets.prepare(Some(&tree.config("b")), &|_| "b/slopvac.toml".to_owned());
    });

    let (_, a) = sets.of(Some(&tree.config("a"))).unwrap();
    assert_eq!(plugin_jit(a, "alpha").len(), 1, "the last set loads");
    assert_eq!(sets.loads.len(), MAX_PLUGIN_SETS);
    let refused = sets.of(Some(&tree.config("b"))).unwrap_err();
    assert_eq!(refused.code, "config-budget-exceeded");
    let data = data_of(&refused);
    assert_eq!(data["budget"], "plugin-sets", "{data}");
    assert_eq!(data["limit"], MAX_PLUGIN_SETS, "{data}");
    assert_eq!(data["path"], "b/slopvac.toml", "{data}");
}

/// The lock of a set is read by the bounded lock reader: a lock one byte over
/// [`MAX_LOCK_BYTES`] is refused as unreadable, as is a lock that is a FIFO with no writer, which an
/// unbounded read would block on. No set loads for either.
#[cfg(unix)]
#[test]
fn a_lock_past_the_reader_bounds_is_refused_by_the_bounded_reader() {
    use slopvac_plugins::lock::MAX_LOCK_BYTES;

    let mut tree = Tree::new();
    tree.project("big", "alpha", &["alphaword"]);
    tree.project("pipe", "beta", &["betaword"]);
    let big = tree.path("big/.slopvac/plugins.lock");
    let mut text = fs::read_to_string(&big).unwrap();
    text.push_str(&"#".repeat(MAX_LOCK_BYTES + 1 - text.len()));
    fs::write(&big, &text).unwrap();
    assert_eq!(fs::metadata(&big).unwrap().len(), MAX_LOCK_BYTES as u64 + 1);
    fifo(&tree.path("pipe/.slopvac/plugins.lock"));

    let sets = prepared(&tree, Limits::default(), &["big", "pipe"]);

    let big = sets.of(Some(&tree.config("big"))).unwrap_err();
    assert_eq!(big.code, "plugins-lock-unreadable", "{}", big.message);
    let pipe = sets.of(Some(&tree.config("pipe"))).unwrap_err();
    assert_eq!(pipe.code, "plugins-lock-unreadable", "{}", pipe.message);
    assert!(sets.loads.is_empty(), "no set loads");
}

/// Make a FIFO at `path`, replacing the file there.
#[cfg(unix)]
fn fifo(path: &Path) {
    fs::remove_file(path).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .unwrap();
    assert!(made.success());
}

/// A config with no plugin and no `[formats]` takes the core catalogue of the run, as an input
/// under no config does.
#[test]
fn a_config_without_plugins_takes_the_core_catalogue() {
    let tree = Tree::new();
    fs::create_dir_all(tree.path("plain")).unwrap();
    fs::write(tree.path("plain/slopvac.toml"), "schema_version = 3\n").unwrap();
    let sets = prepared(&tree, Limits::default(), &["plain"]);
    let mut sets = sets;
    sets.prepare(None, &|p| p.display().to_string());

    assert_eq!(sets.of(Some(&tree.config("plain"))).unwrap().0, 0);
    assert_eq!(sets.of(None).unwrap().0, 0);
    assert_eq!(ConfigKey::of(None), ConfigKey::Core);
}

/// The set that `--explain-config` shows carries the digest of the lock that the checked load
/// verified: a lock removed during the load, after the read, leaves the shown digest as loaded.
#[test]
fn the_shown_set_takes_the_digest_of_the_loaded_lock() {
    let mut tree = Tree::new();
    tree.project("a", "alpha", &["alphaword"]);
    let lock = tree.path("a/.slopvac/plugins.lock");
    let pinned = slopvac_plugins::lock::Lockfile::parse(&fs::read_to_string(&lock).unwrap())
        .unwrap()
        .packs()[0]
        .digest
        .to_string();
    let removed = lock.clone();

    let sets = tree.run_with_step(
        move || fs::remove_file(removed).unwrap(),
        || {
            let mut sets = PluginSets::per_config_within(
                Purpose::Match,
                Limits::default(),
                false,
                UpgradeHelp::default(),
            )
            .unwrap();
            sets.prepare(Some(&tree.config("a")), &|p| p.display().to_string());
            sets
        },
    );

    assert!(!lock.exists(), "the step ran");
    let (index, _) = sets.of(Some(&tree.config("a"))).unwrap();
    assert_eq!(
        sets.info(index).plugins,
        [("alpha".to_owned(), pinned)],
        "the digest the load verified"
    );
}

/// The `data` of the report notice of `error`.
fn data_of(error: &crate::errors::CliError) -> serde_json::Value {
    let notice = crate::engine::failure_notice(error, Path::new("/"));
    serde_json::to_value(notice).unwrap()["data"].clone()
}

#[test]
fn a_config_past_the_plugin_hosts_limit_is_refused_before_any_start() {
    assert!(check_live_hosts(None, MAX_LIVE_HOSTS).is_ok());

    let err = check_live_hosts(None, MAX_LIVE_HOSTS + 1).unwrap_err();

    assert_eq!(err.code, "config-budget-exceeded");
    let data = data_of(&err);
    assert_eq!(data["budget"], "plugin-hosts", "{data}");
    assert_eq!(data["limit"], MAX_LIVE_HOSTS, "{data}");
    assert_eq!(data["path"], "slopvac.toml", "{data}");
}
