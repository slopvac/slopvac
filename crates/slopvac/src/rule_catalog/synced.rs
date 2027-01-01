//! The synced plugins of a run: the `[[plugins]]` list of the run's root config, loaded from
//! the project's lock and the plugin store (config.md, section 1.3.1). A run loads one plugin
//! set, once, and every settings group shares its rule sets.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use slopvac_agents::prime::PluginNote;
use slopvac_config::{LoadedConfig, UpgradeHelp};
use slopvac_model::{PluginContentNotAppliedNoticeData, PluginId};
use slopvac_plugin_loader::{Budget, Plugins, SyncedError, TrustQueryError};
use slopvac_plugins::lock::{Lockfile, read_project_lock};
use slopvac_plugins::provenance::ProvenanceError;
use slopvac_plugins::sync::Store;
use slopvac_plugins::trust::TrustEnv;
use slopvac_rules::RuleSet;

use super::{Purpose, RunContext};
use crate::errors::CliError;
use crate::plugin_loader::{AllowedNames, LoadRefusal, RecordedTrust};

/// The plugins one run loads: the ids its root config lists, and the project root whose lock
/// pins them.
#[derive(Debug, Default)]
pub(crate) struct RunPlugins {
    root: PathBuf,
    ids: Vec<PluginId>,
    /// The `[formats]` mappings of the root config.
    formats: super::formats::FormatMap,
    /// The help of a refusal for a plugin terms file newer than this build.
    upgrade: UpgradeHelp,
    /// The run calls the hooks that the config routes ([`Self::calling_hooks`]).
    calls_hooks: bool,
    /// The variables that each `[[plugins]]` entry allows its plugin.
    allowed: AllowedNames,
    /// The plugins whose entries in the config file itself list variables that this set does
    /// not grant, because the config is not the run's root config.
    env_ignored: Vec<String>,
    /// The first read of the lock ([`Self::lock`]), which every later read of this set returns,
    /// so the notices of the set and its load see the same lock.
    lock: std::sync::OnceLock<Result<Lockfile, CliError>>,
}

impl RunPlugins {
    /// The plugins that `config` lists. With no config, or a config with no `plugins` key, the
    /// run loads none. Its `env` entries grant only when `config` is the run's root config,
    /// whose nearest file is `run_root`; any other config, and every config of a run with no
    /// run root, gives its plugins the baseline alone (config.md, section 1.3.1).
    ///
    /// # Errors
    /// `config-invalid-value` for an entry whose id is not a valid plugin id, as every
    /// `plugins` command refuses it.
    pub(crate) fn of(
        config: Option<&LoadedConfig>,
        run_root: Option<&Path>,
    ) -> Result<Self, CliError> {
        let Some(config) = config else {
            return Ok(Self::default());
        };
        let mut ids = Vec::new();
        if let Some(serde_json::Value::Array(entries)) = config.project_value(&["plugins"]) {
            for (index, entry) in entries.iter().enumerate() {
                let Some(id) = entry.get("id").and_then(|v| v.as_str()) else {
                    continue;
                };
                let locked = slopvac_plugins::config_id(index + 1, id)
                    .map_err(crate::run::plugin_config_invalid)?;
                // A lock id is a valid plugin id, so this refuses nothing `config_id` accepted.
                let id = slopvac_plugin_loader::from_lock_id(&locked).map_err(|_| {
                    crate::run::plugin_config_invalid(
                        slopvac_plugins::config_id(index + 1, "")
                            .err()
                            .unwrap_or_default(),
                    )
                })?;
                ids.push(id);
            }
        }
        let grants_env =
            run_root == Some(crate::engine::plugin_sets::config_file(config).as_path());
        Ok(Self {
            root: config.plugins_root(),
            ids,
            formats: super::formats::FormatMap::of(Some(config)).granting_env(grants_env),
            upgrade: UpgradeHelp::default(),
            calls_hooks: false,
            allowed: AllowedNames::of(Some(config), run_root),
            env_ignored: if grants_env {
                Vec::new()
            } else {
                AllowedNames::listed_by(config)
            },
            lock: std::sync::OnceLock::new(),
        })
    }

    /// The plugins `ids`, pinned by the lock of the project at `root`, as a run whose root
    /// config listed them would load them. Doctor checks each locked plugin this way.
    pub(crate) fn listed(root: PathBuf, ids: Vec<PluginId>) -> Self {
        Self {
            root,
            ids,
            formats: super::formats::FormatMap::default(),
            upgrade: UpgradeHelp::default(),
            calls_hooks: false,
            allowed: AllowedNames::default(),
            env_ignored: Vec::new(),
            lock: std::sync::OnceLock::new(),
        }
    }

    /// These plugins with `upgrade` as the help of a refusal for a terms file newer than this
    /// build.
    #[must_use]
    pub(crate) fn with_upgrade(mut self, upgrade: UpgradeHelp) -> Self {
        self.upgrade = upgrade;
        self
    }

    /// These plugins for a run that calls the hooks the config routes: `lint`, and
    /// `lint --explain-config`, which starts a mapped extractor to read a binary input. The
    /// limit on the code plugins a config routes applies to such a run ([`Self::check_hosts`]),
    /// whatever its [`Purpose`].
    #[must_use]
    pub(crate) fn calling_hooks(mut self) -> Self {
        self.calls_hooks = true;
        self
    }

    /// These plugins without the `[formats]` mappings, for a check that reads the genres only
    /// and has no use for binary routing.
    #[must_use]
    pub(crate) fn without_formats(mut self) -> Self {
        self.formats = super::formats::FormatMap::default();
        self
    }

    /// These plugins without the `[hooks]` routes, for the language server, which ignores
    /// `[hooks]` in 3.0 (config.md, section 1.3.4).
    #[must_use]
    pub(crate) fn without_hooks(mut self) -> Self {
        self.formats = self.formats.without_hooks();
        self
    }

    /// Whether the root config names any `[hooks]` route.
    pub(crate) const fn has_hooks(&self) -> bool {
        self.formats.has_hooks()
    }

    /// The suffixes that the config's `[hooks.extractors]` maps, which discovery selects for
    /// the files under it.
    pub(crate) fn extractor_suffixes(&self) -> Vec<String> {
        self.formats.extractor_suffixes()
    }

    /// These plugins with `budget` as the output budget of their hosts, which every config of
    /// the run shares (threat model P3).
    #[must_use]
    pub(crate) fn with_budget(mut self, budget: Arc<slopvac_plugins::RunBudget>) -> Self {
        self.formats = self.formats.with_budget(budget);
        self
    }

    /// These plugins with the places of their `[formats]` and `[hooks]` settings shown as the run
    /// shows a file of `config` (`shown`): relative to the project root, so a refusal of a
    /// nested config's setting names that config.
    #[must_use]
    pub(crate) fn with_shown_places(
        mut self,
        config: &LoadedConfig,
        shown: &dyn Fn(&Path) -> String,
    ) -> Self {
        let labels = crate::plugin_host::FileLabels::of(config, shown);
        self.formats = self.formats.labeled(config, labels);
        self
    }

    /// These plugins for a run whose `--offline` flag is `offline`.
    #[must_use]
    pub(crate) fn offline(mut self, offline: bool) -> Self {
        self.formats = self.formats.offline(offline);
        self
    }

    /// These plugins for a run whose `--format` selects the reporter `reporter`.
    #[must_use]
    pub(crate) fn with_reporter(mut self, reporter: Option<crate::output::PluginFormat>) -> Self {
        self.formats = self.formats.with_reporter(reporter);
        self
    }

    /// Whether the run lists no plugin.
    pub(crate) const fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// The rule set of each listed plugin and of each plugin it requires, in dependency order.
    /// The core plugin loads first under the same run budget, and a plugin tagger may not emit a
    /// tag in `reserved`, the context tags that the run's genres declare. The rules of
    /// `built_in`, the sets the binary ships, count as the core's, so a plugin rule with one of
    /// their local ids is refused.
    ///
    /// # Errors
    /// The refusal of the first plugin that does not load, under its own code, such as
    /// `plugin-not-locked`, `plugin-revoked`, `revocation-cache-invalid`,
    /// `lock-provenance-downgrade`, `plugin-untrusted`,
    /// `plugin-tampered` or `plugin-rule-id-collision`, `plugins-store-failed` when the
    /// provenance record is damaged, `trust-env-invalid` when a code
    /// plugin needs a trust answer and `SLOPVAC_TRUST` holds an entry that is not a content hash,
    /// and `plugin-not-loaded` for a refusal with no code of its own. Each makes the run
    /// incomplete.
    ///
    /// With the rule sets comes each listed plugin that provides files the run does not apply,
    /// and the genres and taggers of the run: the core's, then the plugins'.
    ///
    /// The plugin patterns compile for the JIT for [`Purpose::Match`], within the run's JIT
    /// budget, and for the interpreter otherwise.
    pub(crate) fn load_typed(
        &self,
        reserved: &[String],
        built_in: &[&RuleSet],
        purpose: Purpose,
    ) -> Result<Synced, Refused> {
        self.load_locked(reserved, built_in, purpose)
            .map(|(synced, _)| synced)
    }

    /// As [`RunPlugins::load_typed`], with the lock the load checked against: `None` when no
    /// plugin is listed, so no lock is read.
    ///
    /// # Errors
    /// As [`RunPlugins::load_typed`].
    pub(crate) fn load_locked(
        &self,
        reserved: &[String],
        built_in: &[&RuleSet],
        purpose: Purpose,
    ) -> Result<(Synced, Option<Lockfile>), Refused> {
        self.check_hosts()?;
        if self.ids.is_empty() {
            return Ok((self.synced_from(None, purpose)?, None));
        }
        let lock = self.lock()?;
        let plugins = self.plugins(
            &lock,
            reserved,
            built_in,
            &mut Budget::new(purpose.limits()),
        )?;
        #[cfg(test)]
        test_seam::loaded();
        let synced = self.synced_from(Some((Arc::new(plugins), &lock)), purpose)?;
        Ok((synced, Some(lock)))
    }

    /// The limit on the code plugins whose hooks a config routes, for a run that calls hooks
    /// ([`Self::calling_hooks`]), checked from the config alone, before any lock, manifest or
    /// install is read. A run that calls no hook, such as `rules` or `inspect`, starts no host,
    /// so it is not limited.
    ///
    /// # Errors
    /// `config-budget-exceeded` with `data.budget = "plugin-hosts"` past
    /// [`MAX_LIVE_HOSTS`](crate::engine::plugin_sets::MAX_LIVE_HOSTS).
    pub(crate) fn check_hosts(&self) -> Result<(), CliError> {
        if !self.calls_hooks {
            return Ok(());
        }
        crate::engine::plugin_sets::check_live_hosts(
            self.formats.config(),
            self.formats.lint_hosts(),
        )
    }

    /// The lock under the root of these plugins, read once by the bounded lock reader. A later
    /// call returns that read, the refusal included, so a lock replaced during the run changes
    /// nothing for this set.
    ///
    /// # Errors
    /// `plugins-lock-unreadable` or `plugins-lock-invalid`, as the reader refuses it.
    pub(crate) fn lock(&self) -> Result<Lockfile, CliError> {
        self.lock
            .get_or_init(|| {
                read_project_lock(&self.root, false)
                    .map_err(|e| CliError::escaping(e.code(), &e.to_string()))
            })
            .clone()
    }

    /// The checked load of the listed plugins under `lock`, the lock that [`Self::lock`] read,
    /// as [`RunPlugins::load_typed`] loads them, charging `budget`, the rule-load budget that
    /// the loads of one run share. The limits of `budget` hold the JIT allowance of the run's
    /// purpose ([`Purpose::limits`]).
    ///
    /// # Errors
    /// As [`RunPlugins::load_typed`], and `rules-budget-exceeded` when the load would cross a
    /// limit of the run budget.
    pub(crate) fn plugins(
        &self,
        lock: &Lockfile,
        reserved: &[String],
        built_in: &[&RuleSet],
        budget: &mut Budget,
    ) -> Result<Plugins, Refused> {
        self.checked(lock, reserved, LoadFor::Run(built_in), budget)
    }

    /// What `loaded`, the checked load of these plugins with the lock it checked them against,
    /// adds to the built-in catalogue, with the routes of these plugins' `[formats]` for
    /// `purpose`. The preflight of each routed plugin reads its entry from that lock, so the run
    /// reads no second lock. With no load, no plugin claims a format, so a mapping can name a
    /// built-in extractor only.
    ///
    /// # Errors
    /// As [`RunPlugins::load_typed`], after the load.
    pub(crate) fn synced_from(
        &self,
        loaded: Option<(Arc<Plugins>, &Lockfile)>,
        purpose: Purpose,
    ) -> Result<Synced, Refused> {
        let Some((plugins, lock)) = loaded else {
            super::formats::Routing::new(None, None, &self.formats, purpose)?;
            return Ok(Synced::default());
        };
        let not_applied = super::not_applied::of(&self.ids, plugins.plugins());
        let terms = crate::lint_terms::plugin_terms(&self.ids, plugins.plugins(), &self.upgrade)?;
        let ignored = plugins.ignored_settings();
        // The core plugin comes first. The binary's core rules come from the catalogue itself.
        let sets = plugins.shared_rule_sets().into_iter().skip(1).collect();
        let context = RunContext::of(plugins, lock, &self.ids, &self.formats, purpose)?;
        Ok(Synced {
            sets,
            not_applied,
            terms,
            ignored,
            context: Some(context),
        })
    }

    /// The project root whose lock pins these plugins.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// The ids these plugins list, in config order.
    pub(crate) fn ids(&self) -> &[PluginId] {
        &self.ids
    }

    /// Whether the config sets `[formats]`, `[hooks]` or `[hooks.options]`, which its routes
    /// and option checks read.
    pub(crate) fn maps_formats(&self) -> bool {
        self.formats.config().is_some()
    }

    /// The `prime` snippets of each listed plugin and of each plugin it requires, in dependency
    /// order, read by the checked prime load. The lock, provenance-floor, revocation and trust
    /// checks of [`RunPlugins::load_typed`] apply, and a code plugin whose `prime` list is not empty
    /// needs trust. The binary's built-in rule sets are not loaded, so no plugin rule is checked
    /// against them.
    ///
    /// # Errors
    /// As [`RunPlugins::load_typed`], and the refusal of a snippet that the load cannot read.
    pub(crate) fn prime_notes(&self, reserved: &[String]) -> Result<Vec<PluginNote>, CliError> {
        if self.ids.is_empty() {
            return Ok(Vec::new());
        }
        let plugins = self
            .checked(
                &self.lock()?,
                reserved,
                LoadFor::Prime,
                &mut Budget::default(),
            )
            .map_err(|r| *r.error)?;
        Ok(plugins.prime_snippets().map(PluginNote::from).collect())
    }

    /// The ids of the plugins whose `env` entries the config lists but this set does not
    /// grant, because the config is not the run's root config.
    pub(crate) fn env_ignored(&self) -> &[String] {
        &self.env_ignored
    }

    /// The names of the variables that the config allows the plugin `id`.
    pub(crate) fn allowed_names(&self, id: &str) -> Vec<String> {
        self.allowed.names(id)
    }

    /// The core plugin and the listed plugins under `lock`, through the checked load for
    /// `load_for`: the lock pin, the provenance floor, the revocations and the trust answer each
    /// apply.
    fn checked(
        &self,
        lock: &Lockfile,
        reserved: &[String],
        load_for: LoadFor<'_>,
        budget: &mut Budget,
    ) -> Result<Plugins, Refused> {
        #[cfg(not(test))]
        let env: &dyn crate::env::Env = &crate::env::SystemEnv;
        #[cfg(test)]
        let seam_env = test_seam::env();
        #[cfg(test)]
        let env: &dyn crate::env::Env = seam_env
            .as_ref()
            .map_or(&crate::env::SystemEnv, |e| e as &dyn crate::env::Env);
        let dirs = crate::run::plugin_dirs(env, self.root.clone())?;
        // One policy, with the user's pins, decides the key a trust answer binds, and the pin
        // check of each entry that no trust store pin decides. The pin check of a signed OCI
        // entry reads the pins again ([`RecordedTrust`]), so a rotation committed after this
        // snapshot decides it. The load and the trust answer read the same revocation cache,
        // and neither fetches.
        let (policy, revocations, trusted_env) =
            crate::run::trust_inputs(env, &dirs.state_dir, &self.root)?;
        #[cfg(test)]
        test_seam::after_snapshot();
        #[cfg(test)]
        let trusted_env = test_trust::get().unwrap_or(trusted_env);
        // The variable is checked where the load asks a trust answer, after the install's
        // integrity pass, so a plugin that the load never asks about leaves the run unchanged.
        let trust = RecordedTrust::new(&dirs.state_dir, revocations.clone(), trusted_env.clone())
            .with_python_envs(
                crate::run::PythonEnvs::new(&crate::env::SystemEnv, &dirs)
                    .store()
                    .clone(),
            )
            .with_allowed_env(self.allowed.resolve(env));
        let store = Store::new(&dirs.data_dir);
        // The provenance floors that verified syncs recorded. The load reads the record only and
        // keys it on the same project root as the `plugins` commands.
        let floors = slopvac_plugins::provenance::ProvenanceStore::open(&dirs.state_dir);
        let loaded = match load_for {
            LoadFor::Run(built_in) => Plugins::with_synced_charging(
                &self.ids,
                lock,
                &self.root,
                &store,
                &trust,
                &policy,
                &revocations,
                &floors,
                budget,
                reserved,
                built_in,
            ),
            LoadFor::Prime => Plugins::with_synced_for_prime(
                &self.ids,
                lock,
                &self.root,
                &store,
                &trust,
                &policy,
                &revocations,
                &floors,
                reserved,
            ),
        };
        loaded.map_err(|error| {
            // Only a plugin with no recorded approval waits for `plugins trust`. A launch that no
            // trust covers has the same code and is a refusal like any other.
            let awaiting_trust = match &error {
                SyncedError::Untrusted { id, .. } => Some(id.clone()),
                _ => None,
            };
            let unreadable = match &error {
                SyncedError::StoreUnreadable { id, .. } => Some(id.clone()),
                _ => None,
            };
            let provenance_downgrade = matches!(
                &error,
                SyncedError::Provenance {
                    source: ProvenanceError::Downgrade { .. },
                    ..
                }
            );
            Refused {
                error: Box::new(refusal(error, &trusted_env, &self.root)),
                awaiting_trust,
                unreadable,
                provenance_downgrade,
            }
        })
    }
}

/// What a checked load reads the plugins for.
#[derive(Debug, Clone, Copy)]
enum LoadFor<'a> {
    /// A run, whose plugin rules may not take the local id of a rule in the built-in sets. The
    /// run budget's limits decide the JIT allowance of the purpose.
    Run(&'a [&'a RuleSet]),
    /// The prime command, which also reads each plugin's `prime` snippets.
    Prime,
}

/// A plugin load that did not succeed: the error a run reports, and the cause doctor reads.
#[derive(Debug)]
pub(crate) struct Refused {
    /// The error a run reports, under the code of its cause.
    pub(crate) error: Box<CliError>,
    /// The id of the code plugin that has no recorded approval, when that is the cause: the
    /// plugin that `plugins trust` clears, which may be a dependency of the plugin listed.
    /// `None` for every other cause.
    pub(crate) awaiting_trust: Option<String>,
    /// The id of the plugin whose store could not be read, when that is the cause. `None` for
    /// every other cause.
    pub(crate) unreadable: Option<String>,
    /// Whether the cause is a lock entry below its provenance floor. The sentence of `error`
    /// then names the remedy for the way the entry fell below it.
    pub(crate) provenance_downgrade: bool,
}

impl From<CliError> for Refused {
    fn from(error: CliError) -> Self {
        Self {
            error: Box::new(error),
            awaiting_trust: None,
            unreadable: None,
            provenance_downgrade: false,
        }
    }
}

/// What the synced plugins of a run add to the built-in catalogue.
#[derive(Debug, Default)]
pub(crate) struct Synced {
    /// The rule set of each plugin, in dependency order.
    pub(crate) sets: Vec<Arc<RuleSet>>,
    /// Each listed plugin that provides files the run does not apply.
    pub(crate) not_applied: Vec<PluginContentNotAppliedNoticeData>,
    /// The entries of the listed plugins' terms files, in config order.
    pub(crate) terms: crate::lint_terms::PluginTerms,
    /// Each `(plugin, key)` that a plugin's genre or style sets for another plugin, dropped.
    pub(crate) ignored: Vec<(PluginId, String)>,
    /// The genres and taggers of the run, or `None` when no plugin loaded and the engine's
    /// built-in ones serve.
    pub(crate) context: Option<RunContext>,
}

/// The refusal of a plugin load, under the code of its cause. A trust answer that the store
/// did not give while `SLOPVAC_TRUST` holds a bad entry is reported as `trust-env-invalid`,
/// by the entry's position only: [`RecordedTrust`] checks the variable before it reads the
/// store, so the bad entry is the cause. A budget refusal also carries its `data.budget`,
/// `data.limit` and `data.path`, the plugin tree shown against `root`.
fn refusal(error: SyncedError, trusted_env: &TrustEnv, root: &Path) -> CliError {
    if let SyncedError::TrustUnchecked {
        source: TrustQueryError::StoreUnreadable,
        ..
    } = error
        && let Err(bad) = trusted_env.hashes()
    {
        return crate::run::trust_env_error(&bad, root);
    }
    let data = crate::engine::synced_budget_data(&error, root);
    let refusal = LoadRefusal::Synced(error);
    let out = CliError::escaping(refusal.code(), &refusal.to_string());
    match data {
        Some(data) => out.with_data(data),
        None => out,
    }
}

/// The per-user directories of the loads of one thread of a unit test, in place of the process
/// environment, and a step that runs once after a load took its policy snapshot, so a test can
/// commit a change to the trust store between the snapshot and the pin checks as another
/// process would. The load itself is the production one.
#[cfg(test)]
pub(crate) mod test_seam {
    use std::cell::RefCell;

    use crate::env::MapEnv;

    type Step = Box<dyn FnOnce()>;

    thread_local! {
        static ENV: RefCell<Option<MapEnv>> = const { RefCell::new(None) };
        static AFTER_SNAPSHOT: RefCell<Option<Step>> = const { RefCell::new(None) };
        static AFTER_LOAD: RefCell<Option<Step>> = const { RefCell::new(None) };
    }

    /// Clears both overrides when the test's closure returns or unwinds.
    struct Reset;

    impl Drop for Reset {
        fn drop(&mut self) {
            ENV.with_borrow_mut(|v| *v = None);
            AFTER_SNAPSHOT.with_borrow_mut(|v| *v = None);
            AFTER_LOAD.with_borrow_mut(|v| *v = None);
        }
    }

    /// Run `f` with `env` as the environment the loads of this thread read their directories
    /// and their policy from, and `after_snapshot`, when given, run once after the first load
    /// took its snapshot.
    pub(crate) fn with<T>(env: MapEnv, after_snapshot: Option<Step>, f: impl FnOnce() -> T) -> T {
        let _reset = Reset;
        ENV.with_borrow_mut(|v| *v = Some(env));
        AFTER_SNAPSHOT.with_borrow_mut(|v| *v = after_snapshot);
        f()
    }

    /// Run `f` with `env` as in [`with`], and `after_load` run once after the checked load of
    /// a run's listed plugins returned, before its routes are checked against the lock that
    /// the load read, so a test can commit another lock there as a `plugins sync` would.
    pub(crate) fn with_after_load<T>(env: MapEnv, after_load: Step, f: impl FnOnce() -> T) -> T {
        let _reset = Reset;
        ENV.with_borrow_mut(|v| *v = Some(env));
        AFTER_LOAD.with_borrow_mut(|v| *v = Some(after_load));
        f()
    }

    pub(crate) fn env() -> Option<MapEnv> {
        ENV.with_borrow(Clone::clone)
    }

    pub(crate) fn loaded() {
        if let Some(step) = AFTER_LOAD.with_borrow_mut(Option::take) {
            step();
        }
    }

    pub(super) fn after_snapshot() {
        if let Some(step) = AFTER_SNAPSHOT.with_borrow_mut(Option::take) {
            step();
        }
    }
}

/// `SLOPVAC_TRUST` for the loads of one thread of a unit test, in place of the process
/// environment, so a test trusts the plugin it installs as a user would, without the user's own
/// trust store or an environment change.
#[cfg(test)]
pub(crate) mod test_trust {
    use std::cell::RefCell;

    use slopvac_plugins::trust::TrustEnv;

    thread_local! {
        static VALUE: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    /// Run `f` with `value` as this thread's `SLOPVAC_TRUST`.
    pub(crate) fn with<T>(value: &str, f: impl FnOnce() -> T) -> T {
        VALUE.with_borrow_mut(|v| *v = Some(value.to_owned()));
        let out = f();
        VALUE.with_borrow_mut(|v| *v = None);
        out
    }

    pub(super) fn get() -> Option<TrustEnv> {
        VALUE.with_borrow(|v| v.as_deref().map(|s| TrustEnv::from_os(s.as_ref())))
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
mod lock_handoff_tests;
#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
mod tests;
#[cfg(test)]
pub(crate) use tests::rotate_pin;
