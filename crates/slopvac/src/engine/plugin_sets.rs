//! The plugin sets of a lint run (per-file config design, section 3.3).
//!
//! Each input takes `[[plugins]]`, `[hooks]` and `[formats]` from its own effective config and
//! the lock under the root of its nearest config (config.md, section 1.3.5). A run that selects a
//! plugin reporter takes every plugin from the root config, as one catalogue.
//!
//! Three caches keep a success under one key from answering for another: the core catalogue,
//! which holds neither config data nor a failure; the checked load of each [`SetKey`], with its
//! failure; and the catalogue of each [`ConfigKey`], with that config's own failure. The loads of
//! a run charge one rule-load budget.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use slopvac_config::{LoadedConfig, UpgradeHelp};
use slopvac_model::PluginEnvNestedIgnoredNoticeData;
use slopvac_plugin_loader::{Budget, Limits, Plugins};
use slopvac_plugins::lock::Lockfile;

use super::messages::EngineMessage;
use crate::errors::CliError;
use crate::lint_settings::Overrides;
use crate::rule_catalog::{Catalog, Purpose, Refused, RunPlugins};

/// The most configs whose plugins one run loads. The inputs of a later config are incomplete
/// with `config-budget-exceeded` and `data.budget = "plugin-sets"`.
pub(crate) const MAX_PLUGIN_SETS: usize = 32;

/// One verified load under one launch context: the canonical config root, and a digest of the
/// canonical text of the lock under it. Two inputs share a set only when their nearest config
/// is one file.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct SetKey {
    root: PathBuf,
    lock: String,
}

impl SetKey {
    /// The key of the plugins under `root`, their canonical root, and `lock`, the lock that the
    /// bounded reader read there.
    pub(crate) fn of(root: PathBuf, lock: &Lockfile) -> Self {
        Self {
            lock: slopvac_plugins::oci::Digest::of(lock.to_toml().as_bytes()).to_string(),
            root,
        }
    }
}

/// One config: the path of its nearest config file, or the core defaults of an input under no
/// config. Its routing and validation belong to it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum ConfigKey {
    /// The core defaults.
    Core,
    /// The nearest config file.
    File(PathBuf),
}

impl ConfigKey {
    /// The key of `config`, `Core` for none.
    pub(crate) fn of(config: Option<&LoadedConfig>) -> Self {
        config.map_or(Self::Core, |c| Self::File(config_file(c)))
    }
}

/// The nearest config file of `config`: the first file its load read.
pub(crate) fn config_file(config: &LoadedConfig) -> PathBuf {
    config
        .dependencies()
        .first()
        .cloned()
        .unwrap_or_else(|| config.root.join("slopvac.toml"))
}

/// What `--explain-config` shows of the plugin set of a catalogue: the config file whose
/// plugins it loaded, and each listed plugin with the digest that the lock pins.
#[derive(Debug, Clone, Default)]
pub(crate) struct SetInfo {
    /// The config file whose `[[plugins]]` the catalogue loaded; `None` for the core set.
    pub(crate) config: Option<PathBuf>,
    /// `(id, digest, allowed variable names)` of each listed plugin, in list order.
    pub(crate) plugins: Vec<(String, String, Vec<String>)>,
}

impl SetInfo {
    /// The set of `plugins`, which `config` lists, with the digests that `lock`, the lock of
    /// its checked load, pins; the core set when it lists none.
    pub(crate) fn of(
        config: Option<&LoadedConfig>,
        plugins: &RunPlugins,
        lock: Option<&Lockfile>,
    ) -> Self {
        let Some(config) = config.filter(|_| !plugins.is_empty()) else {
            return Self::default();
        };
        let pairs = plugins
            .ids()
            .iter()
            .map(|id| {
                let lock_id = slopvac_plugin_loader::to_lock_id(id);
                let digest = lock
                    .zip(lock_id.ok())
                    .and_then(|(lock, id)| lock.get(&id).map(|p| p.digest.to_string()))
                    .unwrap_or_default();
                (
                    id.to_string(),
                    digest,
                    plugins.allowed_names(&id.to_string()),
                )
            })
            .collect();
        Self {
            config: Some(config_file(config)),
            plugins: pairs,
        }
    }
}

/// The notice data for `config` when its `[[plugins]]` entries list variables that `plugins`,
/// its set, does not grant, because `config` is not the run's root config. `shown` names the
/// config file as the report shows it. A plugin that the config's lock records as a data plugin
/// has no process, so its list has no effect and the notice leaves it out (config.md,
/// section 1.3.1). The kinds come from the lock of `plugins`, which the load of the set reads
/// too ([`RunPlugins::lock`] returns one read), so the notice and the load see the same lock. A
/// lock that cannot be read records no kind, and the notice keeps every id.
pub(crate) fn env_ignored(
    config: &LoadedConfig,
    plugins: &RunPlugins,
    shown: &dyn Fn(&Path) -> String,
) -> Option<PluginEnvNestedIgnoredNoticeData> {
    let ids = plugins.env_ignored();
    if ids.is_empty() {
        return None;
    }
    let data: BTreeSet<String> = plugins.lock().map_or_else(
        |_| BTreeSet::new(),
        |lock| {
            lock.plugins()
                .iter()
                .filter(|p| p.kind == slopvac_plugins::lock::PluginKind::Data)
                .map(|p| p.id.to_string())
                .collect()
        },
    );
    let ids: Vec<String> = ids
        .iter()
        .filter(|id| !data.contains(*id))
        .cloned()
        .collect();
    (!ids.is_empty())
        .then(|| PluginEnvNestedIgnoredNoticeData::new(shown(&config_file(config)), ids))
}

/// The checked load of one set, and the lock it was checked against.
type Loaded = (Arc<Plugins>, Arc<Lockfile>);

/// The catalogues of one run.
pub(crate) struct PluginSets {
    /// Each distinct catalogue with its set, in the order of first use. The first is the core
    /// catalogue of a per-config run, or the one catalogue of any other run.
    catalogs: Vec<(Arc<Catalog>, SetInfo)>,
    /// Whether every input takes the first catalogue.
    single: bool,
    /// The config whose catalogue the first is, in a run where every input takes it.
    root: ConfigKey,
    /// The catalogue of each config, as an index into `catalogs`, or the failure of its load.
    configs: BTreeMap<ConfigKey, Result<usize, Failure>>,
    /// The checked load of each set, with the lock it checked against, and its failure kept.
    loads: BTreeMap<SetKey, Result<Loaded, Failure>>,
    /// The rule-load budget that every load of the run charges.
    budget: Budget,
    /// The output budget that every plugin host of every config of the run charges.
    output: Arc<slopvac_plugins::RunBudget>,
    /// The catalogues whose plugins [`Self::reap`] shut down, and the message of each failure
    /// it returned.
    reaped: std::sync::Mutex<(BTreeSet<usize>, BTreeSet<String>)>,
    purpose: Purpose,
    /// How a config's `[formats]` mappings reach its catalogue.
    formats: Formats,
    upgrade: UpgradeHelp,
    reserved: Vec<String>,
    /// Whether the run checked its `--category` and `--disable` names against every catalogue
    /// ([`Self::check_selection`]).
    selection_checked: bool,
    /// The id of each plugin that a config lists whose set failed to load.
    failed: BTreeSet<String>,
    /// The nearest config file of the run's root config: the `--config` file, or the config
    /// nearest the working directory. Only its `env` entries grant (config.md, section 1.3.1);
    /// with none, no config grants.
    run_root: Option<PathBuf>,
    /// Each config of the run, other than the run root, whose `[[plugins]]` entries list
    /// variables that the run did not grant, once, in the order the run met it.
    env_ignored: Vec<PluginEnvNestedIgnoredNoticeData>,
}

/// How the catalogues of a run take each config's `[formats]` mappings.
#[derive(Debug, Clone, Copy)]
enum Formats {
    /// As routes, offline or not as the run is.
    Routed { offline: bool },
    /// Not at all: the catalogues hold the genres of each config, as `slopvac validate` checks
    /// a document's genre.
    Ignored,
}

/// Why a config's catalogue did not build: the error, and the id of the plugin whose store
/// could not be read when that is the cause.
#[derive(Debug, Clone)]
struct Failure {
    error: Box<CliError>,
    unreadable: Option<String>,
}

impl From<CliError> for Failure {
    fn from(error: CliError) -> Self {
        Self {
            error: Box::new(error),
            unreadable: None,
        }
    }
}

impl From<Refused> for Failure {
    fn from(refused: Refused) -> Self {
        Self {
            error: refused.error,
            unreadable: refused.unreadable,
        }
    }
}

impl PluginSets {
    /// The sets of a run in which every input takes `catalog`, the catalogue of the root
    /// config `root`, whose set is `info`.
    pub(crate) fn single(catalog: Catalog, info: SetInfo, root: ConfigKey) -> Self {
        Self {
            catalogs: vec![(Arc::new(catalog), info)],
            single: true,
            root,
            configs: BTreeMap::new(),
            loads: BTreeMap::new(),
            budget: Budget::default(),
            output: Arc::default(),
            reaped: std::sync::Mutex::default(),
            purpose: Purpose::Match,
            formats: Formats::Routed { offline: false },
            upgrade: UpgradeHelp::default(),
            reserved: Vec::new(),
            selection_checked: false,
            failed: BTreeSet::new(),
            run_root: None,
            env_ignored: Vec::new(),
        }
    }

    /// The sets of a per-config run for `purpose`, whose loads charge one budget under the
    /// limits of `purpose`. `offline` and `upgrade` are the run's. `run_root` is the nearest
    /// file of the run's root config, the one config whose `env` entries grant; with `None`,
    /// no config grants.
    ///
    /// # Errors
    /// As [`Catalog::load_for`].
    pub(crate) fn per_config(
        purpose: Purpose,
        offline: bool,
        upgrade: UpgradeHelp,
        run_root: Option<PathBuf>,
    ) -> Result<Self, CliError> {
        let mut sets = Self::per_config_within(purpose, purpose.limits(), offline, upgrade)?;
        sets.run_root = run_root;
        Ok(sets)
    }

    /// These sets with `ignored` as the configs whose `env` entries the run did not grant, for
    /// a run where every input takes one catalogue.
    #[must_use]
    pub(crate) fn with_env_ignored(
        mut self,
        ignored: Vec<PluginEnvNestedIgnoredNoticeData>,
    ) -> Self {
        self.env_ignored = ignored;
        self
    }

    /// Each config of the run, other than the run root, whose `[[plugins]]` entries list
    /// variables that the run did not grant, once, in the order the run met it.
    pub(crate) fn env_ignored(&self) -> &[PluginEnvNestedIgnoredNoticeData] {
        &self.env_ignored
    }

    /// [`Self::per_config`] under `limits`, which a test makes small.
    pub(crate) fn per_config_within(
        purpose: Purpose,
        limits: Limits,
        offline: bool,
        upgrade: UpgradeHelp,
    ) -> Result<Self, CliError> {
        Ok(Self {
            catalogs: vec![(Arc::new(Catalog::load_for(purpose)?), SetInfo::default())],
            single: false,
            root: ConfigKey::Core,
            configs: BTreeMap::new(),
            loads: BTreeMap::new(),
            budget: Budget::new(limits),
            output: Arc::default(),
            reaped: std::sync::Mutex::default(),
            purpose,
            formats: Formats::Routed { offline },
            upgrade,
            reserved: crate::lint_settings::declared_contexts(),
            selection_checked: false,
            failed: BTreeSet::new(),
            run_root: None,
            env_ignored: Vec::new(),
        })
    }

    /// The sets of a `slopvac validate` run, which checks the genre a document names against
    /// the plugins of its own config: one core catalogue, one rule-load budget and the
    /// [`MAX_PLUGIN_SETS`] limit across the run, as a lint run has, and no `[formats]` route.
    ///
    /// # Errors
    /// As [`Catalog::load_for`].
    pub(crate) fn for_genres(upgrade: UpgradeHelp) -> Result<Self, CliError> {
        Self::declarative(Purpose::Describe, upgrade)
    }

    /// The sets of a run for `purpose` that reads the declarative catalogue of each config and
    /// calls no hook, as `slopvac genre` and `slopvac validate` do: no `[formats]` or `[hooks]`
    /// route, so no plugin host starts and no route is preflighted.
    ///
    /// # Errors
    /// As [`Catalog::load_for`].
    pub(crate) fn declarative(purpose: Purpose, upgrade: UpgradeHelp) -> Result<Self, CliError> {
        // No hook is called, so no plugin starts and no variable is granted.
        let mut sets = Self::per_config(purpose, false, upgrade, None)?;
        sets.formats = Formats::Ignored;
        Ok(sets)
    }

    /// Build the catalogue of `config` unless the run has it. A config is built once, in the
    /// order the run first meets it; `shown` names a config file in a refusal.
    pub(crate) fn prepare(
        &mut self,
        config: Option<&LoadedConfig>,
        shown: &dyn Fn(&Path) -> String,
    ) {
        if self.single {
            return;
        }
        let key = ConfigKey::of(config);
        if self.configs.contains_key(&key) {
            return;
        }
        let built = config.map_or(Ok(0), |config| self.build(config, shown));
        self.configs.insert(key, built);
    }

    /// The catalogue of `config`: the core one for a config with no plugin and no `[formats]`,
    /// else one of its own. When it fails, the plugins that the config lists join
    /// [`Self::failed`].
    fn build(
        &mut self,
        config: &LoadedConfig,
        shown: &dyn Fn(&Path) -> String,
    ) -> Result<usize, Failure> {
        let plugins = RunPlugins::of(Some(config), self.run_root.as_deref())?
            .with_shown_places(config, shown);
        if let Some(data) = env_ignored(config, &plugins, shown) {
            self.env_ignored.push(data);
        }
        let ids: Vec<String> = plugins.ids().iter().map(ToString::to_string).collect();
        let built = self.build_from(config, plugins, shown);
        if built.is_err() {
            self.failed.extend(ids);
        }
        built
    }

    /// [`Self::build`] once the plugins of `config` are read.
    fn build_from(
        &mut self,
        config: &LoadedConfig,
        plugins: RunPlugins,
        shown: &dyn Fn(&Path) -> String,
    ) -> Result<usize, Failure> {
        let plugins = match self.formats {
            Formats::Ignored => plugins.without_formats(),
            // A routed run calls hooks: `lint`, or `lint --explain-config`.
            // Offline for document hooks: `offline` folds the flag, the environment and every
            // participating config (config.md, section 1.3.5); the config's own `[network]`
            // covers a config that no input of the run reaches.
            Formats::Routed { offline } => plugins
                .offline(offline || crate::preflight::Network::of(config).offline)
                .calling_hooks()
                .with_budget(Arc::clone(&self.output)),
        }
        .with_upgrade(self.upgrade.clone());
        if plugins.is_empty() && !plugins.maps_formats() {
            return Ok(0);
        }
        plugins.check_hosts()?;
        let core = Arc::clone(&self.catalogs[0].0);
        let (loaded_plugins, lock) = if plugins.is_empty() {
            (None, None)
        } else {
            let (loaded_plugins, lock) =
                self.load(&plugins, &core, &shown(&config_file(config)))?;
            // The test seam of the handoff tests: between the checked load and the routes'
            // preflight.
            #[cfg(test)]
            crate::rule_catalog::test_seam::loaded();
            (Some(loaded_plugins), Some(lock))
        };
        let checked = loaded_plugins.zip(lock.as_deref());
        let synced = plugins.synced_from(checked, self.purpose)?;
        let catalog = core.share_core().with_synced(synced);
        let info = SetInfo::of(Some(config), &plugins, lock.as_deref());
        self.catalogs.push((Arc::new(catalog), info));
        Ok(self.catalogs.len() - 1)
    }

    /// The checked load of `plugins`, once for each set. A set past [`MAX_PLUGIN_SETS`] is
    /// refused, naming `shown`, its config file. A config under a root that no admitted set has
    /// is refused at the limit before its lock is read; any other lock is read once, by the
    /// bounded lock reader, and the load checks the plugins against that read.
    fn load(
        &mut self,
        plugins: &RunPlugins,
        core: &Catalog,
        shown: &str,
    ) -> Result<Loaded, Failure> {
        let root = std::fs::canonicalize(plugins.root()).unwrap_or_else(|_| plugins.root().into());
        let full = self.loads.len() >= MAX_PLUGIN_SETS;
        if full && !self.loads.keys().any(|key| key.root == root) {
            return Err(plugin_sets_exceeded(shown).into());
        }
        let lock = plugins.lock()?;
        let key = SetKey::of(root, &lock);
        if full && !self.loads.contains_key(&key) {
            return Err(plugin_sets_exceeded(shown).into());
        }
        let budget = &mut self.budget;
        let reserved = &self.reserved;
        self.loads
            .entry(key)
            .or_insert_with(|| {
                plugins
                    .plugins(&lock, reserved, &core.built_in(), budget)
                    .map(|loaded_plugins| (Arc::new(loaded_plugins), Arc::new(lock)))
                    .map_err(Failure::from)
            })
            .clone()
    }

    /// The index and the catalogue of `config`, or the failure of its load.
    ///
    /// # Errors
    /// The failure of the config's catalogue, under its own code.
    pub(crate) fn of(&self, config: Option<&LoadedConfig>) -> Result<(usize, &Catalog), CliError> {
        if self.single {
            return Ok((0, &self.catalogs[0].0));
        }
        match self.configs.get(&ConfigKey::of(config)) {
            Some(Ok(index)) => Ok((*index, &self.catalogs[*index].0)),
            Some(Err(failure)) => Err((*failure.error).clone()),
            // Every config of the run is prepared before it is read, so this is a defect; the
            // input is refused rather than linted under another config's rules.
            None => Err(CliError::from(
                crate::rule_catalog::messages::RuleCatalogError::RulesUnavailable {
                    detail: "no catalogue was built for the config".to_owned(),
                },
            )),
        }
    }

    /// Check the `--category` and `--disable` names of `cli` against every catalogue of a
    /// per-config run, once its configs are prepared: each name must select in one of them, or
    /// be qualified with a plugin of a config whose set failed to load. It
    /// then selects nothing in a catalogue that lacks it. A run with one catalogue checks each
    /// name against it as it builds the settings.
    ///
    /// # Errors
    /// As [`crate::lint_settings::check_selection`].
    pub(crate) fn check_selection(&mut self, cli: &Overrides) -> Result<(), CliError> {
        if self.single {
            return Ok(());
        }
        crate::lint_settings::check_selection(
            &self.catalogs().collect::<Vec<_>>(),
            &self.failed,
            cli,
        )?;
        self.selection_checked = true;
        Ok(())
    }

    /// `cli` as the settings of this run read it: with the selection checked when
    /// [`Self::check_selection`] checked it.
    pub(crate) fn overrides<'a>(&self, cli: &'a Overrides) -> Cow<'a, Overrides> {
        if self.selection_checked {
            Cow::Owned(Overrides {
                selection_checked: true,
                ..cli.clone()
            })
        } else {
            Cow::Borrowed(cli)
        }
    }

    /// The catalogue that `config` is validated against: its own, or its failure, when the run
    /// prepared it; the core one when it lists no plugin and no `[formats]`; else `None`, for a
    /// config that no input of the run reaches, whose plugins the run does not load. In a run
    /// where every input takes one catalogue, only the root config takes it; any other config
    /// is one that the diff scope dropped, so it is `None` (config.md, section 1.3.5).
    pub(crate) fn for_validation(
        &self,
        config: &LoadedConfig,
    ) -> Option<Result<(usize, &Catalog), CliError>> {
        let key = ConfigKey::of(Some(config));
        if self.single {
            return (key == self.root).then(|| self.of(Some(config)));
        }
        if self.configs.contains_key(&key) {
            return Some(self.of(Some(config)));
        }
        RunPlugins::of(Some(config), None)
            .is_ok_and(|plugins| plugins.is_empty() && !plugins.maps_formats())
            .then(|| Ok((0, self.first())))
    }

    /// The id of the plugin whose store could not be read, when that stopped the catalogue of
    /// `config`.
    pub(crate) fn unreadable(&self, config: Option<&LoadedConfig>) -> Option<&str> {
        match self.configs.get(&ConfigKey::of(config)) {
            Some(Err(failure)) => failure.unreadable.as_deref(),
            _ => None,
        }
    }

    /// The catalogue at `index`.
    pub(crate) fn get(&self, index: usize) -> &Catalog {
        &self.catalogs[index].0
    }

    /// The set of the catalogue at `index`.
    pub(crate) fn info(&self, index: usize) -> &SetInfo {
        &self.catalogs[index].1
    }

    /// The first catalogue: the core one of a per-config run, or the root config's.
    pub(crate) fn first(&self) -> &Catalog {
        &self.catalogs[0].0
    }

    /// The run is over: shut down the code plugins of every catalogue but the selected
    /// reporter's, and return the failures that their shutdowns found, each once. A breach of
    /// the whole-run budget that only a final drain reads is one of them, so it makes the run
    /// incomplete. A catalogue that [`Self::reap`] ended is not shut down again.
    pub(crate) fn finish(&self) -> Vec<CliError> {
        let mut out: Vec<CliError> = Vec::new();
        for index in 0..self.catalogs.len() {
            out.extend(self.reap(index));
        }
        out
    }

    /// The inputs of the catalogue at `index` are done: shut down its code plugins and return
    /// the failures that their shutdowns found, each failure once for the run. A second call
    /// for one catalogue returns nothing.
    pub(crate) fn reap(&self, index: usize) -> Vec<CliError> {
        let mut reaped = self
            .reaped
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !reaped.0.insert(index) {
            return Vec::new();
        }
        let mut out = Vec::new();
        for error in self.catalogs[index].0.finish() {
            if !reaped.1.contains(&error.message) {
                reaped.1.insert(error.message.clone());
                out.push(error);
            }
        }
        out
    }

    /// Take `n` set slots, as `n` loads of other configs would, so a test reaches the
    /// plugin-sets limit without building `n` plugins.
    #[cfg(test)]
    pub(crate) fn occupy(&mut self, n: usize) {
        for slot in 0..n {
            let key = SetKey {
                root: PathBuf::from(format!("/occupied/{slot}")),
                lock: String::new(),
            };
            self.loads
                .insert(key, Err(plugin_sets_exceeded("occupied").into()));
        }
    }

    /// Every distinct catalogue, in the order of first use.
    pub(crate) fn catalogs(&self) -> impl Iterator<Item = &Catalog> {
        self.catalogs.iter().map(|(catalog, _)| catalog.as_ref())
    }
}

/// The code plugins whose hooks one config may route for `lint`, each with its own host
/// process. Provisional: task M4 of the per-file config design measures it on the slice-4
/// branch and sets the value before 3.0.0.
pub(crate) const MAX_LIVE_HOSTS: usize = 8;

/// `config-budget-exceeded` with `data.budget = "plugin-hosts"` when `config` routes the hooks
/// of more than [`MAX_LIVE_HOSTS`] code plugins, `routed` of them, before any of them is
/// checked or started.
pub(crate) fn check_live_hosts(
    config: Option<&LoadedConfig>,
    routed: usize,
) -> Result<(), CliError> {
    if routed <= MAX_LIVE_HOSTS {
        return Ok(());
    }
    let shown = config.map_or_else(|| "slopvac.toml".to_owned(), shown_nearest);
    let message = EngineMessage::PluginHostsExceeded {
        path: shown.clone(),
        limit: MAX_LIVE_HOSTS,
        routed,
    };
    Err(CliError::from_text(
        "config-budget-exceeded",
        slopvac_sanitize::line(&slopvac_messages::render(&message)),
    )
    .with_data(slopvac_model::NoticeData::config_budget_exceeded(
        "plugin-hosts",
        MAX_LIVE_HOSTS as u64,
        &shown,
    )))
}

/// The report label of the nearest config file of `config` (see [`config_file`]).
fn shown_nearest(config: &LoadedConfig) -> String {
    let nearest = config_file(config);
    config
        .files
        .iter()
        .zip(config.file_labels())
        .find(|(file, _)| file.resolved.as_deref() == Some(nearest.as_path()))
        .map_or_else(|| "slopvac.toml".to_owned(), |(_, label)| label)
}

/// The refusal of a config past [`MAX_PLUGIN_SETS`], naming its config file `shown`.
fn plugin_sets_exceeded(shown: &str) -> CliError {
    let message = EngineMessage::PluginSetsExceeded {
        path: shown.to_owned(),
        limit: MAX_PLUGIN_SETS,
    };
    CliError::from_text(
        "config-budget-exceeded",
        slopvac_sanitize::line(&slopvac_messages::render(&message)),
    )
    .with_data(slopvac_model::NoticeData::config_budget_exceeded(
        "plugin-sets",
        MAX_PLUGIN_SETS as u64,
        shown,
    ))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a failed test"
)]
mod tests;
