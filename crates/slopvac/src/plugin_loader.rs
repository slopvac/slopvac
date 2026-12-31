//! The loader that gives `plugins trust` and `plugins status` the files of a code plugin.
//!
//! It reads the lock entry, finds where sync left the tree (the store, or the project directory
//! for a path source) and pins the load to a hash derived from the lock: the locked digest, or
//! the hash of the cached archive that the digest names. The cache is not trusted (threat model
//! E8), so no record in the store sets that hash. One pass hashes the tree and keeps the
//! manifest bytes it read, and the load parses only those bytes: a tree that hashes to anything
//! else is a refusal before any parse.
//!
//! It also answers the trust question that a lint run's load of synced plugins asks for each
//! code plugin, from the same trust store.

use std::path::{Path, PathBuf};

use slopvac_messages::Catalog as _;
use slopvac_plugin_loader::{
    CodePluginContext, CodePluginError, LivePins, SourceCause, SyncedError, TooLargePart, Trust,
    TrustQuery, TrustQueryError, TrustSubject, checked_signer, load_code_plugin,
};
use slopvac_plugins::extract::{ExecSource, ExtractError, Limits, TreeHash};
use slopvac_plugins::host::PluginSpec;
use slopvac_plugins::lock::{LockedPlugin, SourceKind};
use slopvac_plugins::revoke::Revocations;
use slopvac_plugins::sign::{KeyPolicy, PublicKey};
use slopvac_plugins::sync::{InPlace, InspectedDir, Store, SyncError, VerifiedTree};
use slopvac_plugins::trust::{
    DataKey, TrustEnv, TrustError, TrustGate, TrustState, TrustStore, VerifiedPlugin,
};
use slopvac_plugins::{EnvValue, LoadError, PluginLoader};

pub(crate) mod messages;
use messages::PluginLoadMessage;

/// Why a plugin did not load. Each cause renders catalog text and has a stable code.
#[derive(Debug, thiserror::Error)]
pub(crate) enum LoadRefusal {
    /// The plugin is not locked, not installed or changed since sync.
    #[error(transparent)]
    Synced(#[from] SyncedError),
    /// The installed files break the plugin contract.
    #[error(transparent)]
    Code(#[from] CodePluginError),
    /// A signed entry whose OCI source does not parse. Sync parses the same source before it
    /// fetches or verifies anything, so it installed nothing for the entry, and the refusal has
    /// the text and the code of a plugin that is not installed.
    #[error("{}", not_installed(.id))]
    SourceUnparsed {
        /// The plugin id.
        id: String,
        /// The kind of the parse failure.
        #[source]
        cause: SourceCause,
    },
}

/// Refuse the project directory `opened`, which a load reads in place, when `plugins validate`
/// refuses it for its entries, as the synced load of a lint run does: a code plugin that
/// `plugins trust` records is one that lint loads. The listing reads names only, through the
/// handle that the hash pass read. It is a second walk, so a directory that grows between the two
/// is still refused by the lint load, which checks the entries of the tree it reads.
fn check_in_place_entries(opened: &slopvac_plugins::sync::OpenedDir) -> Result<(), LoadRefusal> {
    match slopvac_plugin_loader::list_files_in(opened.dir()) {
        Err(e @ slopvac_plugin_loader::SourceError::TooManyEntries) => {
            Err(SyncedError::Plugin(e.into()).into())
        }
        // The hash pass has refused a link or a name that the listing refuses.
        _ => Ok(()),
    }
}

/// The refusal of a plugin that sync did not install.
fn not_installed(id: &str) -> SyncedError {
    SyncedError::NotInstalled { id: id.to_owned() }
}

/// The code of a plugin refusal that has no code of its own, `plugin-not-loaded`.
pub(crate) fn not_loaded_code() -> &'static str {
    PluginLoadMessage::NotLoaded.code()
}

impl LoadRefusal {
    /// The stable code of the text of this refusal.
    pub(crate) fn code(&self) -> &'static str {
        match self {
            // The code is the catalog's, so the literal is not written twice.
            Self::Synced(e) => e
                .code()
                .unwrap_or_else(|| PluginLoadMessage::NotLoaded.code()),
            Self::Code(e) => e.code(),
            Self::SourceUnparsed { id, .. } => {
                not_installed(id).code().unwrap_or("plugin-not-loaded")
            }
        }
    }
}

/// The listing of `plugins list --format json`: the files each plugin provides, as the loader
/// expands the globs of its manifest.
impl slopvac_plugins::Inventory for InstalledPlugins<'_> {
    fn core(&self) -> Result<slopvac_plugins::ListedProvides, slopvac_plugins::ListedFailure> {
        slopvac_plugin_loader::core_provides()
            .map(|p| listed(&p))
            .map_err(|e| failure(e.code(), &e))
    }

    fn compat_styles(&self) -> Vec<String> {
        crate::lint_settings::compat_style_names()
    }

    fn provides(
        &self,
        locked: &LockedPlugin,
    ) -> Result<slopvac_plugins::ListedProvides, slopvac_plugins::ListedFailure> {
        slopvac_plugin_loader::installed_provides(locked, &self.project_root, &self.store)
            .map(|p| listed(&p))
            .map_err(|e| failure(e.code(), &e))
    }
}

/// The refusal `error` with its catalogued `code`, or `plugin-not-loaded` for one without.
fn failure(code: Option<&str>, error: &dyn std::fmt::Display) -> slopvac_plugins::ListedFailure {
    slopvac_plugins::ListedFailure::new(
        code.unwrap_or_else(|| not_loaded_code()),
        &error.to_string(),
    )
}

/// `provides` as the document of `plugins list` holds it.
fn listed(provides: &slopvac_plugin_loader::Provides) -> slopvac_plugins::ListedProvides {
    let paths = |list: &[slopvac_plugin_loader::PluginPath]| {
        list.iter().map(|p| p.as_str().to_owned()).collect()
    };
    slopvac_plugins::ListedProvides {
        categories: paths(&provides.categories),
        styles: paths(&provides.styles),
        genres: paths(&provides.genres),
        terms: paths(&provides.terms),
        taggers: paths(&provides.taggers),
        configs: paths(&provides.configs),
        blocklists: paths(&provides.blocklists),
        prime: paths(&provides.prime),
    }
}

/// The variable names that the `env` key of each `[[plugins]]` entry allows, by plugin id. It
/// holds names only; [`AllowedNames::resolve`] reads the values.
#[derive(Debug, Clone, Default)]
pub(crate) struct AllowedNames(std::collections::BTreeMap<String, Vec<String>>);

impl AllowedNames {
    /// The names that the `[[plugins]]` entries of the root config file itself allow, when
    /// `config` is the run's root config, whose nearest file is `run_root`; none otherwise. A
    /// nested config grants none, even one that owns its lock and trust, so a config checked
    /// in below the run root cannot release the user's variables. A file that the root config
    /// extends, such as a config that a plugin ships, grants none either, even when its
    /// `[[plugins]]` list is the one the run loads, so no plugin grants itself a variable
    /// (config.md, section 1.3.1). With no run root, as in the language server, nothing is
    /// granted.
    pub(crate) fn of(
        config: Option<&slopvac_config::LoadedConfig>,
        run_root: Option<&Path>,
    ) -> Self {
        match config {
            Some(c)
                if run_root
                    .is_some_and(|root| crate::engine::plugin_sets::config_file(c) == root) =>
            {
                own_entries(c).map_or_else(Self::default, Self::from_entries)
            }
            _ => Self::default(),
        }
    }

    /// The ids of the plugins whose `[[plugins]]` entries in the config file `config` itself
    /// list a variable, in list order: what [`Self::of`] drops for a config that is not the
    /// run's root config.
    pub(crate) fn listed_by(config: &slopvac_config::LoadedConfig) -> Vec<String> {
        own_entries(config)
            .unwrap_or_default()
            .iter()
            .filter(|entry| {
                entry
                    .get("env")
                    .and_then(|v| v.as_array())
                    .is_some_and(|names| !names.is_empty())
            })
            .filter_map(|entry| entry.get("id").and_then(|v| v.as_str()))
            .map(str::to_owned)
            .collect()
    }

    /// The names that the config allows the plugin `id`.
    pub(crate) fn names(&self, id: &str) -> Vec<String> {
        self.0.get(id).cloned().unwrap_or_default()
    }

    /// The names that the `[[plugins]]` entries `entries` allow.
    fn from_entries(entries: &[serde_json::Value]) -> Self {
        let mut by_id = std::collections::BTreeMap::new();
        for entry in entries {
            let Some(id) = entry.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            let names = entry
                .get("env")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
                .filter_map(|n| n.as_str().map(str::to_owned))
                .collect();
            by_id.insert(id.to_owned(), names);
        }
        Self(by_id)
    }

    /// The allowed names with the values that `env` holds. Each name is read once, however
    /// many entries list it, and an unlisted variable is never read, so it cannot reach a
    /// plugin. A value that is not valid UTF-8 counts as unset.
    pub(crate) fn resolve(&self, env: &dyn crate::env::Env) -> AllowedEnv {
        let wanted: std::collections::BTreeSet<&String> = self.0.values().flatten().collect();
        let values = wanted
            .into_iter()
            .filter_map(|n| env.var(n).map(|v| (n.clone(), EnvValue::from(v))))
            .collect();
        AllowedEnv {
            names: self.clone(),
            values,
        }
    }
}

/// The `[[plugins]]` entries of the config file `config` itself, not of a file it extends.
fn own_entries(config: &slopvac_config::LoadedConfig) -> Option<&[serde_json::Value]> {
    let own = config
        .files
        .last()
        .and_then(|file| file.settings.iter().rfind(|s| s.path == ["plugins"]));
    match own.map(|s| &s.value) {
        Some(serde_json::Value::Array(entries)) => Some(entries),
        _ => None,
    }
}

/// The variables of the parent environment that the config allows each code plugin, with their
/// values. A plugin receives at most the names that its manifest also lists. Each value is
/// held once, and `Debug` shows names only.
#[derive(Debug, Clone, Default)]
pub(crate) struct AllowedEnv {
    names: AllowedNames,
    values: std::collections::BTreeMap<String, EnvValue>,
}

impl AllowedEnv {
    /// The pairs for the plugin `id`, or none when the config allows it nothing.
    fn for_plugin(&self, id: &str) -> Vec<(String, EnvValue)> {
        self.names
            .0
            .get(id)
            .into_iter()
            .flatten()
            .filter_map(|n| self.values.get(n).map(|v| (n.clone(), v.clone())))
            .collect()
    }
}

/// Loads code plugins from the lock of one project and the plugin store.
pub(crate) struct InstalledPlugins<'a> {
    project_root: PathBuf,
    store: Store,
    policy: &'a KeyPolicy,
    /// The trust store whose pins the pin check of each signed OCI entry reads again, or none to
    /// use the pins of `policy` as they stand.
    live_pins: Option<TrustStore>,
    /// The variables the config allows each plugin.
    allowed_env: AllowedEnv,
}

impl<'a> InstalledPlugins<'a> {
    /// A loader over `<project_root>/.slopvac/plugins.lock` and the store at `store_dir`.
    pub(crate) fn new(project_root: &Path, store_dir: &Path, policy: &'a KeyPolicy) -> Self {
        Self {
            project_root: project_root.to_path_buf(),
            store: Store::new(store_dir),
            policy,
            live_pins: None,
            allowed_env: AllowedEnv::default(),
        }
    }

    /// Give each plugin the variables the config allows it. The trust hash covers them.
    #[must_use]
    pub(crate) fn with_allowed_env(mut self, allowed: AllowedEnv) -> Self {
        self.allowed_env = allowed;
        self
    }

    /// Check each signed OCI entry against the pins of the trust store in `state_dir` as they
    /// are at its pin check, and not against the pins of the policy snapshot. A rotation that
    /// another process commits before that check then refuses the entry that the old key
    /// signed ([`slopvac_plugin_loader::checked_signer`]).
    #[must_use]
    pub(crate) fn with_live_pins(mut self, state_dir: &Path) -> Self {
        self.live_pins = Some(TrustStore::open(state_dir));
        self
    }

    /// The fingerprint of the key that signed `locked`: the key that sync's verification
    /// selected for the registry and namespace of its OCI source. Only an OCI source is signed.
    ///
    /// A signed entry whose source does not parse is refused as not installed: sync parses the
    /// same source before it fetches or verifies anything, so it installed no tree for it.
    fn fingerprint(&self, locked: &LockedPlugin) -> Result<Option<String>, LoadRefusal> {
        let live = self.live_pins.as_ref().map(|s| s as &dyn LivePins);
        match checked_signer(locked, &self.store, self.policy, live) {
            Ok(key) => Ok(key.as_ref().map(PublicKey::fingerprint)),
            Err(SyncedError::SourceUnparsed { id, cause }) => {
                Err(LoadRefusal::SourceUnparsed { id, cause })
            }
            Err(e) => Err(e.into()),
        }
    }

    /// The directory sync left for `locked` and the tree hash the lock pins for it, as the
    /// synced load resolves them ([`Store::installed_tree`]).
    fn synced_tree(&self, locked: &LockedPlugin) -> Result<VerifiedTree, LoadRefusal> {
        let id = locked.id.to_string();
        match self
            .store
            .installed_tree(&self.project_root, locked, Limits::default())
        {
            Ok(Some(tree)) => Ok(tree),
            Ok(None) => Err(SyncedError::NotInstalled { id }.into()),
            Err(SyncError::DigestMismatch { .. }) => Err(SyncedError::Tampered { id }.into()),
            Err(source) => Err(SyncedError::StoreUnreadable {
                id,
                source: Box::new(source),
            }
            .into()),
        }
    }

    /// Load the plugin with the cause of a refusal kept typed.
    pub(crate) fn try_load(
        &self,
        locked: &LockedPlugin,
    ) -> Result<(VerifiedPlugin, PluginSpec), LoadRefusal> {
        let name = locked.id.to_string();
        // A tree that sync did not install is reported first. The pin check then runs before
        // the load reads a file of the tree.
        let tree = self.synced_tree(locked)?;
        let fingerprint = self.fingerprint(locked)?;
        // One pass hashes the tree and keeps the manifest bytes it read. The hash is checked
        // before anything is parsed, and the parse reads only the kept bytes. A directory used
        // in place is hashed from the handle that resolved it.
        let (hash, manifest) = match tree.hash_capturing("slopvac-plugin.toml") {
            Ok((hash, _)) if !tree.holds(&hash) => {
                return Err(SyncedError::Tampered { id: name }.into());
            }
            Ok(done) => done,
            Err(ExtractError::CaptureLimit { cap, .. }) => {
                return Err(SyncedError::TooLarge {
                    id: name,
                    part: TooLargePart::Manifest,
                    cap,
                }
                .into());
            }
            // A failed read, a link or another file that is not regular: the walk did not
            // finish, so nothing was compared and this is not tampering.
            Err(source) => {
                return Err(SyncedError::StoreUnreadable {
                    id: name,
                    source: Box::new(SyncError::Extract {
                        id: locked.id.clone(),
                        source,
                    }),
                }
                .into());
            }
        };
        let VerifiedTree {
            dir: root,
            exec,
            opened,
            ..
        } = tree;
        if let Some(opened) = &opened {
            check_in_place_entries(opened)?;
        }
        // A directory read in place pins no content: this pass gives its hash.
        self.built(
            locked,
            &root,
            exec,
            opened.is_some(),
            hash,
            manifest.as_deref(),
            fingerprint,
        )
    }

    /// Load the plugin of the directory that `plugins status` read in place as `inspected`, from
    /// the hash and the manifest bytes of that read, with the cause of a refusal kept typed. No
    /// file is read and the path is not resolved again.
    pub(crate) fn try_load_inspected(
        &self,
        locked: &LockedPlugin,
        inspected: &InspectedDir,
    ) -> Result<(VerifiedPlugin, PluginSpec), LoadRefusal> {
        let fingerprint = self.fingerprint(locked)?;
        check_in_place_entries(&inspected.opened)?;
        self.built(
            locked,
            &inspected.dir,
            ExecSource::Modes,
            true,
            inspected.hash.clone(),
            inspected.manifest.as_deref(),
            fingerprint,
        )
    }

    /// The plugin of the tree at `root`, whose one pass gave `hash` and `manifest`, with execute
    /// bits from `exec`. `in_place` says that `root` is a project directory read in place.
    #[expect(
        clippy::too_many_arguments,
        reason = "a build takes the entry, the tree, its pass and the checked signer apart"
    )]
    fn built(
        &self,
        locked: &LockedPlugin,
        root: &Path,
        exec: ExecSource,
        in_place: bool,
        hash: TreeHash,
        manifest: Option<&[u8]>,
        fingerprint: Option<String>,
    ) -> Result<(VerifiedPlugin, PluginSpec), LoadRefusal> {
        let mut context = CodePluginContext::new(hash, slopvac_plugins::host::plugin_path_env())
            .with_exec(exec)
            .with_allowed_env(self.allowed_env.for_plugin(&locked.id.to_string()));
        // A directory used in place is resolved again through handles when a spawn snapshots it.
        if let (true, SourceKind::Path(rel)) = (in_place, locked.source.kind()) {
            context = context.with_in_place(InPlace {
                project_root: self.project_root.clone(),
                id: locked.id.clone(),
                rel: rel.clone(),
            });
        }
        if let Some(fingerprint) = fingerprint {
            context = context.with_key_fingerprint(fingerprint);
        }
        Ok(load_code_plugin(locked, root, manifest, &context)?)
    }
}

/// The trust state of each code plugin that a lint run loads, as `plugins trust` recorded it.
/// The answer comes from the same trust store, revocation cache and launch context as
/// `plugins status` reads, built from what the load verified, so the tree is not read again.
pub(crate) struct RecordedTrust {
    trust_dir: PathBuf,
    /// The same trust store, whose pins the pin check of each signed OCI entry reads again.
    pins: TrustStore,
    revocations: Revocations,
    trusted_env: TrustEnv,
    /// The managed Python environments, so the answer for a Python plugin hashes the launch that
    /// `plugins trust` recorded: the environment's interpreter, its identity and its listing.
    python_envs: Option<slopvac_plugins::pyenv::EnvStore>,
    /// The variables the config allows each plugin, so the answer hashes the launch that
    /// `plugins trust` recorded.
    allowed_env: AllowedEnv,
}

impl RecordedTrust {
    /// The trust store in `state_dir`, the revocation cache `revocations` and the value of
    /// `SLOPVAC_TRUST`, which is parsed only when a code plugin asks for a trust answer.
    pub(crate) fn new(state_dir: &Path, revocations: Revocations, trusted_env: TrustEnv) -> Self {
        Self {
            trust_dir: state_dir.to_path_buf(),
            pins: TrustStore::open(state_dir),
            revocations,
            trusted_env,
            python_envs: None,
            allowed_env: AllowedEnv::default(),
        }
    }

    /// Answer for each plugin with the variables the config allows it.
    #[must_use]
    pub(crate) fn with_allowed_env(mut self, allowed: AllowedEnv) -> Self {
        self.allowed_env = allowed;
        self
    }

    /// Answer for a managed Python plugin with the launch of its environment in `envs`, as
    /// `plugins trust` records it.
    pub(crate) fn with_python_envs(mut self, envs: slopvac_plugins::pyenv::EnvStore) -> Self {
        self.python_envs = Some(envs);
        self
    }
}

impl TrustQuery for RecordedTrust {
    /// The pins of the trust store that the run's policy was read from, read again at the pin
    /// check of each signed OCI entry, so `lint`, the language server and every other checked
    /// load decide a signed entry on the pins as they are then.
    fn live_pins(&self) -> Option<&dyn LivePins> {
        Some(&self.pins)
    }

    fn trust(&self, subject: &TrustSubject<'_>) -> Result<Trust, TrustQueryError> {
        // `SLOPVAC_TRUST` is checked here, at the first trust answer that a load asks, after
        // the install's integrity pass. A bad entry gives no answer, and the lint run reports
        // that failure as `trust-env-invalid`.
        let Ok(trusted_env) = self.trusted_env.hashes() else {
            return Err(TrustQueryError::StoreUnreadable);
        };
        if subject.locked.kind == slopvac_plugins::lock::PluginKind::Data {
            return self.data_trust(subject, trusted_env);
        }
        let mut context = CodePluginContext::new(
            subject.tree.clone(),
            slopvac_plugins::host::plugin_path_env(),
        )
        .with_exec(subject.exec)
        .with_allowed_env(self.allowed_env.for_plugin(&subject.locked.id.to_string()));
        // The key that the load's pin check verified, as `plugins trust` takes it.
        if let Some(key) = subject.signer {
            context = context.with_key_fingerprint(key.fingerprint());
        }
        // A plugin whose files break the code plugin contract has no launch to hash, so
        // `plugins trust` cannot record it and no approval clears it.
        let Ok((plugin, mut spec)) = load_code_plugin(
            subject.locked,
            subject.root,
            Some(subject.manifest_bytes),
            &context,
        ) else {
            return Ok(Trust::NoTrustableLaunch);
        };
        // The read that finds a match gives the refusal, with the matched entry, and nothing
        // reads the cache again after it. A cache that does not verify gives its own code.
        if let Err(refusal) = slopvac_plugins::sync::refuse_revoked(
            subject.locked,
            subject.in_place.is_some(),
            &self.revocations,
        ) {
            return if slopvac_messages::Catalog::code(&refusal) == "plugin-revoked" {
                Ok(Trust::Revoked(refusal))
            } else {
                Err(TrustQueryError::RevocationInvalid(refusal))
            };
        }
        let gate = TrustGate::new(
            TrustStore::open(&self.trust_dir),
            trusted_env.to_vec(),
            vec![plugin.clone()],
        )
        .with_revocation_cache(self.revocations.clone());
        // A managed Python plugin is trusted for the launch of its environment, so the answer
        // hashes that launch. A request with no Python form selects no managed launch, and the
        // answer reads the recorded hash of the plain one (plugins.md, K4a). A plugin whose
        // environment is not built has no launch that trust covers.
        let gate = match (&self.python_envs, &plugin.runtime) {
            (Some(envs), Ok(Some(_))) => {
                let Ok(gate) = gate.with_python_plugins(envs) else {
                    return Ok(Trust::NoTrustableLaunch);
                };
                if let Some((program, args)) = gate.python_launch(&plugin.name) {
                    spec.program = program;
                    spec.args = args;
                }
                gate
            }
            _ => gate,
        };
        match gate.state(&plugin, &spec) {
            Ok((_, TrustState::Trusted | TrustState::TrustedByEnv)) => Ok(Trust::Trusted),
            // The list names the plugin, so its records are inert. The load refuses it as
            // revoked, not as untrusted, because `plugins trust` cannot help.
            // The gate matched where the check above did not: a refresh cached a list in
            // between, or the store holds a local revocation.
            Ok((_, TrustState::Revoked)) => Ok(Trust::Revoked(
                slopvac_plugins::sync::revoked_refusal(subject.locked),
            )),
            // A record holds no path, so a record of this plugin's name does not tell a moved
            // tree from a changed one: a hash with no record is untrusted (threat model,
            // section 5.4, TM-82), and `plugins trust` clears it.
            Ok((_, TrustState::Untrusted { .. })) => Ok(Trust::Untrusted),
            // A launch that can never be trusted, such as a missing or linked program, is not
            // trusted either, and no approval clears it.
            Err(TrustError::Program(_) | TrustError::Environment(_)) => {
                Ok(Trust::NoTrustableLaunch)
            }
            // The cache that the load checked stopped verifying since, so the run reports
            // `revocation-cache-invalid`, as the load's own check does.
            Err(TrustError::Revocation(error)) => Err(TrustQueryError::RevocationInvalid(
                slopvac_plugins::sync::revocation_failure(&error),
            )),
            Err(error) => {
                tracing::debug!(code = ?error.code(), plugin = %subject.locked.id, "trust store gave no answer");
                Err(TrustQueryError::StoreUnreadable)
            }
        }
    }
}

impl RecordedTrust {
    /// The trust answer for a data plugin: its trust hash named in `SLOPVAC_TRUST` or recorded by
    /// `plugins trust`, and the lock entry not revoked. The hash covers the lock's digest, which
    /// the load verified the tree against, or, for a project directory read in place, its
    /// location ([`DataKey`]).
    fn data_trust(
        &self,
        subject: &TrustSubject<'_>,
        trusted_env: &[slopvac_plugins::oci::Digest],
    ) -> Result<Trust, TrustQueryError> {
        if let Err(refusal) = slopvac_plugins::sync::refuse_revoked(
            subject.locked,
            subject.in_place.is_some(),
            &self.revocations,
        ) {
            return if slopvac_messages::Catalog::code(&refusal) == "plugin-revoked" {
                Ok(Trust::Revoked(refusal))
            } else {
                Err(TrustQueryError::RevocationInvalid(refusal))
            };
        }
        // A project directory read in place is keyed on its location and path text, never on
        // the lock's digest, which a lock can copy from another plugin (plugins.md, section 5).
        let key = match (subject.locked.source.kind(), subject.in_place) {
            (slopvac_plugins::lock::SourceKind::Path(rel), Some(opened)) => DataKey::InPlace {
                rel,
                dir: subject.root,
                opened: opened.dir(),
            },
            _ => DataKey::Locked(subject.locked.digest.as_str()),
        };
        let state = slopvac_plugins::trust::data_state(
            &TrustStore::open(&self.trust_dir),
            trusted_env,
            subject.locked.id.as_str(),
            &key,
        );
        match state {
            Ok((_, TrustState::Trusted | TrustState::TrustedByEnv)) => Ok(Trust::Trusted),
            Ok((_, TrustState::Revoked)) => Ok(Trust::Revoked(
                slopvac_plugins::sync::revoked_refusal(subject.locked),
            )),
            Ok((_, TrustState::Untrusted { .. })) => Ok(Trust::Untrusted),
            Err(error) => {
                tracing::debug!(code = ?error.code(), plugin = %subject.locked.id, "trust store gave no answer");
                Err(TrustQueryError::StoreUnreadable)
            }
        }
    }
}

impl PluginLoader for InstalledPlugins<'_> {
    /// The command withholds the text of a refusal, so the cause is logged here, as a code and a
    /// plugin id only.
    fn load(&self, locked: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        self.try_load(locked)
            .map_err(|refusal| load_error(locked, refusal))
    }

    /// The cause of a refusal is logged here, as for [`PluginLoader::load`].
    fn load_inspected(
        &self,
        locked: &LockedPlugin,
        inspected: &InspectedDir,
    ) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        self.try_load_inspected(locked, inspected)
            .map_err(|refusal| load_error(locked, refusal))
    }

    /// The cause of a refusal is logged here, as a code and a plugin id only, as for
    /// [`PluginLoader::load`].
    fn check_data(
        &self,
        locked: &LockedPlugin,
        tree: &slopvac_plugins::sync::VerifiedTree,
    ) -> Result<(), LoadError> {
        slopvac_plugin_loader::check_installed_data(locked, tree)
            .map_err(|refusal| {
                tracing::debug!(code = ?refusal.code(), plugin = %locked.id, "data plugin check refused");
                match refusal {
                    SyncedError::StoreUnreadable { .. } => LoadError::store_unreadable(&locked.id),
                    SyncedError::ManifestMismatch { field, .. } => {
                        LoadError::manifest_mismatch(&locked.id, field)
                    }
                    _ => LoadError::from(refusal.to_string()),
                }
            })
    }
}

/// The refusal that the command reports for the load of `locked`, logged here as a code and a
/// plugin id only. A cache that cannot be read and a manifest that differs from the lock are
/// reported under their own codes; every other refusal reaches the command as an opaque refusal.
fn load_error(locked: &LockedPlugin, refusal: LoadRefusal) -> LoadError {
    tracing::debug!(code = refusal.code(), plugin = %locked.id, "plugin loader refused");
    match refusal {
        LoadRefusal::Synced(SyncedError::StoreUnreadable { .. }) => {
            LoadError::store_unreadable(&locked.id)
        }
        LoadRefusal::Code(CodePluginError::Mismatch { field, .. }) => {
            LoadError::manifest_mismatch(&locked.id, field)
        }
        LoadRefusal::Synced(SyncedError::Signature(e)) => LoadError::key_refused(&e),
        // The pins could not be read for the signature check: a trust store failure, under its
        // own code, whose text names no path.
        LoadRefusal::Synced(
            e @ SyncedError::TrustUnchecked {
                source: TrustQueryError::PinsUnreadable,
                ..
            },
        ) => LoadError::trust_store(e.to_string()),
        _ => LoadError::from(refusal.to_string()),
    }
}

/// The fixed test keys and the artifacts they sign, shared with the plugins test suites.
#[cfg(test)]
#[path = "../../slopvac-plugins/tests/it/signed_fixture/mod.rs"]
pub(crate) mod signed_fixture;

/// The cases every trust answer gives alike, shared with the plugins test suite.
#[cfg(test)]
#[path = "../../slopvac-plugin-loader/tests/it/trust_conformance/mod.rs"]
mod trust_conformance;

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]
mod tests {
    use super::*;
    use slopvac_plugins::extract::TreeHash;
    use std::fs;
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt;

    use rstest::rstest;
    use slopvac_plugins::extract::{Extracted, Limits, extract_targz};
    use slopvac_plugins::lock::read_project_lock;
    use slopvac_plugins::oci::Digest;
    use slopvac_plugins::sign::PinScope;

    /// Only the `[[plugins]]` entries of the root config file itself grant variables. An
    /// extended file, such as a config that a plugin ships, lists plugins for the run but
    /// grants none, so a plugin cannot grant itself a variable (config.md, section 1.3.1).
    #[rstest]
    #[case::only_an_extended_file_lists_the_plugin("", &[])]
    #[case::the_root_file_lists_it_too(
        "[[plugins]]\nid = \"fmt\"\nsource = \"plugins/fmt\"\nenv = [\"TOKEN\"]\n",
        &["TOKEN"]
    )]
    fn only_the_root_config_file_grants_variables(
        #[case] root_entries: &str,
        #[case] want: &[&str],
    ) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("base.toml"),
            "schema_version = 3\n\n[[plugins]]\nid = \"fmt\"\nsource = \"plugins/fmt\"\nenv = [\"TOKEN\", \"AWS_SECRET_ACCESS_KEY\"]\n",
        )
        .unwrap();
        let root = dir.path().join("slopvac.toml");
        fs::write(
            &root,
            format!("schema_version = 3\nextends = [\"base.toml\"]\n\n{root_entries}"),
        )
        .unwrap();
        let loaded = slopvac_config::load(&root, crate::lint_settings::presets()).unwrap();
        let own = crate::engine::plugin_sets::config_file(&loaded);
        assert_eq!(
            AllowedNames::of(Some(&loaded), Some(&own)).names("fmt"),
            want
        );
    }

    /// A config with three entries: one that lists a variable, one with an empty `env` and one
    /// with none.
    const THREE_ENTRIES: [&str; 13] = [
        "schema_version = 3",
        "[[plugins]]",
        "id = \"fmt\"",
        "source = \"plugins/fmt\"",
        "env = [\"TOKEN\"]",
        "[[plugins]]",
        "id = \"empty\"",
        "source = \"plugins/empty\"",
        "env = []",
        "[[plugins]]",
        "id = \"none\"",
        "source = \"plugins/none\"",
        "",
    ];

    /// A config grants only as the root config of the run: under another run root, or with none as
    /// in the language server, its own entries grant nothing, and [`AllowedNames::listed_by`]
    /// names the plugins whose non-empty `env` it dropped.
    #[test]
    fn a_config_that_is_not_the_run_root_grants_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("slopvac.toml");
        fs::write(&path, THREE_ENTRIES.join("\n")).unwrap();
        let loaded = slopvac_config::load(&path, crate::lint_settings::presets()).unwrap();
        let other = dir.path().join("other/slopvac.toml");
        let none: Vec<String> = Vec::new();
        assert_eq!(
            AllowedNames::of(Some(&loaded), Some(&other)).names("fmt"),
            none
        );
        assert_eq!(AllowedNames::of(Some(&loaded), None).names("fmt"), none);
        assert_eq!(AllowedNames::listed_by(&loaded), ["fmt"]);
    }

    /// An environment that records each variable read.
    struct Counted(crate::env::MapEnv, std::cell::RefCell<Vec<String>>);

    impl crate::env::Env for Counted {
        fn var(&self, name: &str) -> Option<String> {
            self.1.borrow_mut().push(name.to_owned());
            self.0.var(name)
        }
        fn stdout_is_terminal(&self) -> bool {
            false
        }
    }

    /// A variable that several entries allow is read from the parent environment once, so the
    /// values held do not grow with the number of plugins that list it.
    #[test]
    fn a_variable_that_several_entries_allow_is_read_once() {
        let entries = serde_json::json!([
            {"id": "a", "source": "plugins/a", "env": ["TOKEN"]},
            {"id": "b", "source": "plugins/b", "env": ["TOKEN"]},
            {"id": "c", "source": "plugins/c", "env": ["TOKEN", "OTHER"]},
        ]);
        let env = Counted(
            crate::env::MapEnv::new(&[("TOKEN", "t"), ("OTHER", "o")], false),
            std::cell::RefCell::default(),
        );
        let _allowed = AllowedNames::from_entries(entries.as_array().unwrap()).resolve(&env);
        let mut reads = env.1.take();
        reads.sort();
        assert_eq!(reads, ["OTHER", "TOKEN"]);
    }

    /// The variables that reach a code plugin are those its `[[plugins]]` entry allows and its
    /// manifest lists, and only when the parent environment sets them.
    #[test]
    fn a_plugin_receives_only_the_variables_the_config_and_manifest_both_name() {
        let entries = serde_json::json!([
            {"id": "fmt", "source": "plugins/fmt", "env": ["TOKEN", "UNSET_ONE", "NOT_IN_MANIFEST"]},
            {"id": "other", "source": "plugins/other", "env": ["AWS_SECRET_ACCESS_KEY"]},
        ]);
        let entries = entries.as_array().unwrap();
        let parent = crate::env::MapEnv::new(
            &[
                ("TOKEN", "t"),
                ("NOT_IN_MANIFEST", "n"),
                ("AWS_SECRET_ACCESS_KEY", "s"),
                ("HOME", "/home/me"),
            ],
            false,
        );
        let allowed = AllowedNames::from_entries(entries).resolve(&parent);

        let world = World::new();
        let plugin = world.project().join("plugins/fmt");
        fs::create_dir_all(plugin.join("bin")).unwrap();
        let manifest =
            PLUGIN_TOML.replace("hooks = []", "hooks = []\nenv = [\"TOKEN\", \"UNSET_ONE\"]");
        fs::write(plugin.join("slopvac-plugin.toml"), &manifest).unwrap();
        fs::write(plugin.join("bin/fmt"), "").unwrap();
        let tree = slopvac_plugins::extract::tree_hash_as(
            &plugin,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        world.lock("plugins/fmt", &format!("sha256:{}", tree.hex()));

        let (_, spec) = world
            .loader()
            .with_allowed_env(allowed)
            .try_load(&world.fmt())
            .unwrap();
        assert_eq!(spec.env, [("TOKEN".to_owned(), "t".into())]);

        let (_, bare) = world.loader().try_load(&world.fmt()).unwrap();
        assert!(bare.env.is_empty(), "no config key, no variable");
    }

    /// A [`RecordedTrust`] that owns its state directory and its revocation cache, as
    /// `trust_inputs` builds them for a run.
    struct OwnedTrust {
        _dir: tempfile::TempDir,
        state: PathBuf,
        revocations: Revocations,
    }

    impl OwnedTrust {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let state = dir.path().join("state");
            fs::create_dir_all(&state).unwrap();
            // An empty environment, so the run's `SLOPVAC_TRUST` cannot reach the shared cases.
            let (_, revocations, _) =
                crate::run::trust_inputs(&crate::env::MapEnv::new(&[], false), &state, dir.path())
                    .unwrap();
            Self {
                _dir: dir,
                state,
                revocations,
            }
        }

        /// Record trust for `subject` through the gate, for the plugin and the launch that the
        /// load builds and the key that signed it, as `plugins trust` records it.
        fn record(&self, subject: &TrustSubject<'_>) {
            let mut context = CodePluginContext::new(
                subject.tree.clone(),
                slopvac_plugins::host::plugin_path_env(),
            )
            .with_exec(subject.exec);
            if let Some(key) = subject.signer {
                context = context.with_key_fingerprint(key.fingerprint());
            }
            let (plugin, spec) = load_code_plugin(
                subject.locked,
                subject.root,
                Some(subject.manifest_bytes),
                &context,
            )
            .unwrap();
            TrustGate::new(
                TrustStore::open(&self.state),
                Vec::new(),
                vec![plugin.clone()],
            )
            .with_revocation_cache(self.revocations.clone())
            .record_trust(&plugin, &spec, "2026-11-29T00:00:00Z")
            .unwrap();
        }
    }

    impl TrustQuery for OwnedTrust {
        fn trust(&self, subject: &TrustSubject<'_>) -> Result<Trust, TrustQueryError> {
            RecordedTrust::new(&self.state, self.revocations.clone(), TrustEnv::default())
                .trust(subject)
        }
    }

    /// The trust store that `RecordedTrust` reads, filled by the shared cases.
    struct RecordedStore;

    impl trust_conformance::TrustStore for RecordedStore {
        fn trusting(&self, trusted: &[TrustSubject<'_>]) -> Box<dyn TrustQuery> {
            let owned = OwnedTrust::new();
            for subject in trusted {
                owned.record(subject);
            }
            Box::new(owned)
        }

        fn failing(&self) -> Box<dyn TrustQuery> {
            let owned = OwnedTrust::new();
            fs::write(owned.state.join("trust.json"), "not json").unwrap();
            Box::new(owned)
        }
    }

    /// The trust answer a lint run reads agrees with every other trust answer.
    #[rstest]
    #[case::trusted(trust_conformance::trusted)]
    #[case::untrusted(trust_conformance::untrusted)]
    #[case::another_root(trust_conformance::another_root)]
    #[case::signer(trust_conformance::signer)]
    #[case::store_error(trust_conformance::store_error)]
    fn recorded_trust_answers_the_shared_trust_cases(
        #[case] case: fn(&dyn trust_conformance::TrustStore),
    ) {
        case(&RecordedStore);
    }

    /// A trusted code plugin, its lock entry and its revocation cache.
    struct Revocable {
        _trees: tempfile::TempDir,
        root: std::path::PathBuf,
        tree: slopvac_plugins::extract::TreeHash,
        locked: slopvac_plugins::lock::LockedPlugin,
        manifest: slopvac_plugin_loader::Manifest,
        owned: OwnedTrust,
        list_root: super::signed_fixture::Key,
        key_id: String,
        digest: String,
    }

    impl Revocable {
        fn subject(&self) -> TrustSubject<'_> {
            TrustSubject::new(
                &self.locked,
                &self.root,
                &self.tree,
                PLUGIN_TOML.as_bytes(),
                &self.manifest,
                None,
            )
        }
    }

    /// A code plugin with trust recorded and no list cached yet.
    fn trusted_revocable() -> Revocable {
        let trees = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(trees.path()).unwrap().join("fmt");
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("slopvac-plugin.toml"), PLUGIN_TOML).unwrap();
        fs::write(root.join("bin/fmt"), "").unwrap();
        let tree = slopvac_plugins::extract::tree_hash_as(
            &root,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        let key_id = super::signed_fixture::Key::primary().public().key_id();
        let digest = format!("sha256:{}", "1".repeat(64));
        let lock = slopvac_plugins::lock::Lockfile::parse(&format!(
            "schema_version = 3\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\n\
             slopvac_api = 1\nsource = \"oci://registry.example/acme/fmt:1.0.0\"\n\
             digest = \"{digest}\"\n[plugins.signature]\nkey_id = \"{key_id}\"\n\
             not_before = \"2026-11-01T00:00:00Z\"\n"
        ))
        .unwrap();
        let locked = lock.plugins()[0].clone();
        let manifest = slopvac_plugin_loader::Manifest::parse(PLUGIN_TOML).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        fs::create_dir_all(&state).unwrap();
        let list_root = super::signed_fixture::Key::secondary();
        let source =
            slopvac_plugins::oci::Reference::parse(slopvac_plugins::revoke::DEFAULT_SOURCE)
                .unwrap();
        let revocations = Revocations::new(
            &state,
            vec![list_root.public()],
            source,
            "2026-11-29T00:00:00Z",
        )
        .unwrap();
        let owned = OwnedTrust {
            _dir: dir,
            state,
            revocations,
        };
        let fixture = Revocable {
            _trees: trees,
            root,
            tree,
            locked,
            manifest,
            owned,
            list_root,
            key_id,
            digest,
        };
        fixture.owned.record(&fixture.subject());
        assert_eq!(
            fixture.owned.trust(&fixture.subject()),
            Ok(Trust::Trusted),
            "trust is recorded"
        );
        fixture
    }

    /// A trusted managed-Python plugin whose `python` request has a pre-release suffix, which no
    /// Python form expresses. Only the launch of a managed environment needs that form, so the
    /// trust answer, which reads the recorded hash and starts nothing, is still `Trusted`, and a
    /// lint run loads the plugin's rules.
    #[test]
    fn a_trusted_python_plugin_with_a_pre_release_request_reads_as_trusted() {
        const TOML: &str = "schema_version = 3\nid = \"fmt\"\nversion = \"1.0.0\"\n\
            slopvac_api = 1\nkind = \"code\"\n[provides]\ncategories = [\"categories/c.json\"]\n\
            [plugin]\nruntime = \"python\"\npython = \"3.13.0-rc.1\"\ncommand = \"fmt.py\"\n\
            network = false\nhooks = []\nfeatures = { required = [], optional = [] }\n";
        let trees = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(trees.path()).unwrap().join("fmt");
        fs::create_dir_all(root.join("categories")).unwrap();
        fs::write(root.join("slopvac-plugin.toml"), TOML).unwrap();
        fs::write(root.join("fmt.py"), "").unwrap();
        fs::write(root.join("categories/c.json"), "{}").unwrap();
        let tree = slopvac_plugins::extract::tree_hash_as(
            &root,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        let lock = slopvac_plugins::lock::Lockfile::parse(&format!(
            "schema_version = 3\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\n\
             slopvac_api = 1\nsource = \"plugins/fmt\"\ndigest = \"sha256:{}\"\n",
            "1".repeat(64)
        ))
        .unwrap();
        let locked = lock.plugins()[0].clone();
        let manifest = slopvac_plugin_loader::Manifest::parse(TOML).unwrap();
        let subject = TrustSubject::new(&locked, &root, &tree, TOML.as_bytes(), &manifest, None);
        let owned = OwnedTrust::new();

        owned.record(&subject);

        assert_eq!(owned.trust(&subject), Ok(Trust::Trusted));
    }

    /// A trusted code plugin whose manifest digest or signing key the cached revocation list
    /// names is revoked, not untrusted: its records are inert, and `plugins trust` cannot help.
    #[rstest]
    #[case::by_its_manifest_digest(true)]
    #[case::by_its_signing_key(false)]
    fn recorded_trust_answers_revoked_for_a_trusted_plugin_the_cached_list_names(
        #[case] by_digest: bool,
    ) {
        let f = trusted_revocable();
        let (keys, digests) = if by_digest {
            (vec![], vec![f.digest.as_str()])
        } else {
            (vec![f.key_id.as_str()], vec![])
        };
        super::signed_fixture::cache_revocations(
            &f.owned.revocations.cache_file(),
            &f.list_root,
            &keys,
            &digests,
        );

        let Ok(Trust::Revoked(refusal)) = f.owned.trust(&f.subject()) else {
            panic!("expected a revoked answer");
        };
        assert_eq!(slopvac_messages::Catalog::code(&refusal), "plugin-revoked");
    }

    /// A cached list that stops verifying between the load's own check and its trust answer
    /// gives `revocation-cache-invalid`, not a store failure that the run reports as
    /// `plugins-store-failed`.
    #[test]
    fn recorded_trust_reports_a_cached_list_that_stops_verifying_as_revocation_cache_invalid() {
        let f = trusted_revocable();
        fs::write(
            f.owned.revocations.cache_file(),
            r#"{"schema_version":1,"fetched_at":"2026-11-10T00:00:00Z","statement":"{}","minisig":"x"}"#,
        )
        .unwrap();

        let Err(TrustQueryError::RevocationInvalid(refusal)) = f.owned.trust(&f.subject()) else {
            panic!("expected a revocation-cache-invalid answer");
        };
        assert_eq!(
            slopvac_messages::Catalog::code(&refusal),
            "revocation-cache-invalid"
        );
    }

    /// The tree hash of the fixture below (`bin/fmt` empty, `PLUGIN_TOML` as the manifest),
    /// worked out by hand from the hash format in the threat model and not by the code under
    /// test.
    const FMT_TREE: &str =
        "sha256:d37e9bde3d46a84776306e32374fad0485d40b2f9bb885ebfe7de720dc91b34a";

    const PLUGIN_TOML: &str = "schema_version = 3\nid = \"fmt\"\nversion = \"1.0.0\"\n\
        slopvac_api = 1\nkind = \"code\"\n[provides]\n[plugin]\ncommand = \"bin/fmt\"\n\
        args = [\"--serve\"]\nnetwork = false\nhooks = []\n\
        features = { required = [], optional = [] }\n";

    struct World {
        dir: tempfile::TempDir,
        policy: KeyPolicy,
    }

    impl World {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            fs::create_dir_all(dir.path().join("project/.slopvac")).unwrap();
            fs::create_dir_all(dir.path().join("store")).unwrap();
            Self {
                dir,
                policy: KeyPolicy::compiled().unwrap(),
            }
        }

        fn project(&self) -> PathBuf {
            self.dir.path().join("project")
        }

        fn lock_path(&self) -> PathBuf {
            self.project().join(".slopvac/plugins.lock")
        }

        /// A code plugin in the project at `plugins/fmt`, locked by its tree hash. Returns that hash.
        fn path_plugin(&self) -> String {
            let plugin = self.project().join("plugins/fmt");
            fs::create_dir_all(plugin.join("bin")).unwrap();
            fs::write(plugin.join("slopvac-plugin.toml"), PLUGIN_TOML).unwrap();
            fs::write(plugin.join("bin/fmt"), "").unwrap();
            fs::write(
                self.lock_path(),
                format!(
                    "schema_version = 3\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\n\
                     slopvac_api = 1\nsource = \"plugins/fmt\"\ndigest = \"{FMT_TREE}\"\n"
                ),
            )
            .unwrap();
            FMT_TREE.to_owned()
        }

        fn store(&self) -> PathBuf {
            self.dir.path().join("store")
        }

        /// A lock with one code plugin from `source` pinned to `digest`.
        fn lock(&self, source: &str, digest: &str) {
            fs::write(
                self.lock_path(),
                format!(
                    "schema_version = 3\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\n\
                     slopvac_api = 1\nsource = \"{source}\"\ndigest = \"{digest}\"\n"
                ),
            )
            .unwrap();
        }

        /// The files of `archive` as the tree that sync keeps under `name`.
        fn install_as(&self, archive: &[u8], name: &TreeHash) {
            let done = extract(archive, &self.dir.path().join("scratch"));
            fs::set_permissions(&done.root, fs::Permissions::from_mode(0o755)).unwrap();
            let trees = self.store().join("trees");
            fs::create_dir_all(&trees).unwrap();
            fs::rename(&done.root, trees.join(format!("tree-{}", name.hex()))).unwrap();
        }

        fn loader(&self) -> InstalledPlugins<'_> {
            InstalledPlugins::new(
                &self.project(),
                &self.dir.path().join("store"),
                &self.policy,
            )
        }

        /// The lock entry of `fmt`, as the command reads it once and hands it to the loader.
        fn fmt(&self) -> LockedPlugin {
            let lock = read_project_lock(&self.project(), false).unwrap();
            lock.get(&"fmt".parse().unwrap()).unwrap().clone()
        }
    }

    fn extract(archive: &[u8], store: &Path) -> Extracted {
        extract_targz(archive, store, Limits::default()).unwrap()
    }

    /// A `.tar.gz` of a plugin with this manifest and an empty script.
    fn plugin_archive(manifest: &str) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for (name, bytes) in [
            ("bin/fmt", &b""[..]),
            ("slopvac-plugin.toml", manifest.as_bytes()),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            tar.append_data(&mut header, name, bytes).unwrap();
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&tar.into_inner().unwrap()).unwrap();
        gz.finish().unwrap()
    }

    #[derive(Debug, Clone, Copy)]
    enum Origin {
        Git,
        Archive,
    }

    /// An attacker who can write the store puts an evil tree where the locked one belongs and
    /// writes a record that points at a second copy of it. Nothing the store holds may set the
    /// hash that trust is pinned to.
    #[rstest]
    #[case::git(Origin::Git)]
    #[case::archive(Origin::Archive)]
    fn a_swapped_tree_with_a_forged_record_is_refused_as_tampered(#[case] origin: Origin) {
        let world = World::new();
        let honest = plugin_archive(PLUGIN_TOML);
        let evil = plugin_archive(&PLUGIN_TOML.replace("--serve", "--evil"));
        let honest_tree = extract(&honest, &world.dir.path().join("honest")).hash;
        let (source, digest) = match origin {
            Origin::Git => (
                format!(
                    "git+https://example.invalid/acme/fmt.git@{}",
                    "0".repeat(40)
                ),
                honest_tree.as_str().to_owned(),
            ),
            Origin::Archive => {
                let digest = Digest::of(&honest);
                let blobs = world.store().join("blobs");
                fs::create_dir_all(&blobs).unwrap();
                fs::write(blobs.join(digest.hex()), &honest).unwrap();
                ("plugins/fmt.tar.gz".to_owned(), digest.to_string())
            }
        };
        world.lock(&source, &digest);
        world.install_as(&evil, &honest_tree);
        let forged = extract(&evil, &world.store().join("trees")).hash;
        let refs = world.store().join("refs");
        fs::create_dir_all(&refs).unwrap();
        fs::write(refs.join(&digest[7..]), forged.hex()).unwrap();

        let refusal = world.loader().try_load(&world.fmt()).unwrap_err();

        assert!(
            matches!(refusal, LoadRefusal::Synced(SyncedError::Tampered { .. })),
            "{refusal:?}"
        );
    }

    /// A minisign public key with the key id of `key` and other key bytes.
    fn twin_of(key: &minisign::PublicKey) -> String {
        let mut bytes = key.to_bytes();
        let last = bytes.len() - 1;
        bytes[last] ^= 0x01;
        minisign::PublicKey::from_bytes(&bytes).unwrap().to_base64()
    }

    /// Two registries pin keys that share one minisign key id. A plugin from the second
    /// registry is recorded with the key that its own registry pins: the key that verification
    /// on that registry selects, never the first key with the id in another scope.
    #[test]
    fn the_recorded_fingerprint_is_the_key_pinned_on_the_plugins_own_registry() {
        let mut world = World::new();
        // The key that signs the plugin is pinned on its own registry. Its twin, with the same
        // key id and other key bytes, is pinned on another registry, which sorts first.
        let signer = super::signed_fixture::Key::primary();
        let pk = minisign::PublicKey::from_base64(&signer.public().to_base64()).unwrap();
        let on_ghcr = PublicKey::from_base64(&twin_of(&pk)).unwrap();
        let on_example = signer.public();
        assert_eq!(on_ghcr.key_id(), on_example.key_id());
        assert_ne!(on_ghcr.fingerprint(), on_example.fingerprint());
        world.policy.pinned = std::collections::BTreeMap::from([
            (PinScope::new("ghcr.io", "acme"), vec![on_ghcr]),
            (
                PinScope::new("registry.example", "acme"),
                vec![on_example.clone()],
            ),
        ]);
        // What sync leaves in the store for an OCI plugin: the manifest that the lock pins, its
        // plugin layer and signature files, and the tree that sync unpacks from that layer.
        cache_published_fmt(&world, &signer, &signature_table(&on_example.key_id()));

        let (plugin, _) = world.loader().try_load(&world.fmt()).unwrap();

        assert_eq!(
            plugin.key_fingerprint.as_deref(),
            Some(on_example.fingerprint().as_str())
        );
    }

    /// A code plugin cached the way sync leaves an OCI entry on `registry.example/acme`, with
    /// a lock entry signed by `key_id`.
    fn cache_signed_fmt(world: &World, key_id: &str) {
        let archive = plugin_archive(PLUGIN_TOML);
        let layer = Digest::of(&archive);
        let manifest = format!(
            "{{\"schemaVersion\":2,\"mediaType\":\"application/vnd.oci.image.manifest.v1+json\",\
             \"config\":{{\"mediaType\":\"application/vnd.oci.empty.v1+json\",\"digest\":\"{}\",\"size\":2}},\
             \"layers\":[{{\"mediaType\":\"application/vnd.slopvac.plugin.layer.v1.tar+gzip\",\"digest\":\"{layer}\",\"size\":{}}}]}}",
            Digest::of(b"{}"),
            archive.len()
        );
        let manifest_digest = Digest::of(manifest.as_bytes());
        let blobs = world.store().join("blobs");
        fs::create_dir_all(&blobs).unwrap();
        fs::write(blobs.join(layer.hex()), &archive).unwrap();
        fs::write(blobs.join(manifest_digest.hex()), &manifest).unwrap();
        let tree = extract(&archive, &world.dir.path().join("hash")).hash;
        world.install_as(&archive, &tree);
        fs::write(
            world.lock_path(),
            format!(
                "schema_version = 3\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\n\
                 slopvac_api = 1\nsource = \"oci://registry.example/acme/fmt:1.0.0\"\n\
                 digest = \"{manifest_digest}\"\n[plugins.signature]\nkey_id = \"{key_id}\"\n\
                 not_before = \"2026-11-01T00:00:00Z\"\n"
            ),
        )
        .unwrap();
    }

    /// Which keys a key-selection case pins on `registry.example`.
    #[derive(Debug, Clone, Copy)]
    enum Pins {
        /// No key at all.
        None,
        /// Another key for `acme`, as after a rotation.
        OtherKeyForTheNamespace,
        /// The signing key, for the namespace `other` only.
        SignerForAnotherNamespace,
    }

    /// Every file under `dir`, by path, with its bytes.
    fn tree_bytes(dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        fn walk(dir: &Path, base: &Path, out: &mut std::collections::BTreeMap<String, Vec<u8>>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, base, out);
                } else {
                    let name = path.strip_prefix(base).unwrap().display().to_string();
                    out.insert(name, fs::read(&path).unwrap());
                }
            }
        }
        let mut out = std::collections::BTreeMap::new();
        walk(dir, dir, &mut out);
        out
    }

    /// A signed code plugin loads only while the policy pins its key for its registry and
    /// namespace. With no key for the pair, the next step is to pin one, also when the signing
    /// key is pinned for another namespace on the same registry. With another key for the pair,
    /// as after a rotation, the next step is to update.
    #[rstest]
    #[case::unpinned(
        Pins::None,
        "is not pinned for namespace `acme`; pin it with `slopvac plugins pin acme <fingerprint> --key <file> --registry registry.example`"
    )]
    #[case::rotated(
        Pins::OtherKeyForTheNamespace,
        "is not pinned for namespace `acme`, which pins another key; run `slopvac plugins update` for a release that key signs"
    )]
    #[case::pinned_for_another_namespace(
        Pins::SignerForAnotherNamespace,
        "is not pinned for namespace `acme`; pin it with `slopvac plugins pin acme <fingerprint> --key <file> --registry registry.example`"
    )]
    fn a_signed_code_plugin_whose_key_is_not_pinned_is_refused(
        #[case] pins: Pins,
        #[case] next_step: &str,
    ) {
        let mut world = World::new();
        let key = |pair: minisign::KeyPair| PublicKey::from_base64(&pair.pk.to_base64()).unwrap();
        let signer = key(minisign::KeyPair::generate_unencrypted_keypair().unwrap());
        let pinned = |namespace: &str, k: PublicKey| {
            std::collections::BTreeMap::from([(
                PinScope::new("registry.example", namespace),
                vec![k],
            )])
        };
        match pins {
            Pins::None => {}
            Pins::OtherKeyForTheNamespace => {
                let other = key(minisign::KeyPair::generate_unencrypted_keypair().unwrap());
                world.policy.pinned = pinned("acme", other);
            }
            Pins::SignerForAnotherNamespace => {
                world.policy.pinned = pinned("other", signer.clone());
            }
        }
        cache_signed_fmt(&world, &signer.key_id());
        let (lock_before, store_before) = (
            fs::read(world.lock_path()).unwrap(),
            tree_bytes(&world.store()),
        );

        let result = world.loader().try_load(&world.fmt());

        assert_eq!(
            result.as_ref().map(|(p, _)| p.name.clone()).ok(),
            None,
            "nothing from the entry loads"
        );
        let Err(refusal) = result else { return };
        assert_eq!(refusal.code(), "signature-invalid");
        assert_eq!(
            refusal.to_string(),
            format!(
                "plugin `fmt`: signature check failed: key {} {next_step}",
                signer.key_id()
            )
        );
        assert_eq!(
            fs::read(world.lock_path()).unwrap(),
            lock_before,
            "the load changed the lock"
        );
        assert_eq!(
            tree_bytes(&world.store()),
            store_before,
            "the load changed the store"
        );
    }

    /// The files of `fmt`.
    const FMT_FILES: [(&str, &[u8]); 2] = [
        ("bin/fmt", b""),
        ("slopvac-plugin.toml", PLUGIN_TOML.as_bytes()),
    ];

    /// `fmt` cached the way a sync of the artifact `key` signed leaves it, on
    /// `registry.example/acme`, with `signature` as the signature table of its lock entry.
    fn cache_published_fmt(world: &World, key: &super::signed_fixture::Key, signature: &str) {
        let published = super::signed_fixture::publish_as(
            super::signed_fixture::CODE_TYPE,
            key,
            "acme",
            "fmt",
            "1.0.0",
            "2026-11-01T00:00:00Z",
            &FMT_FILES,
        );
        cache_fmt_as(world, &published, signature);
    }

    /// `published` cached and its lock entry written, with the tree of [`FMT_FILES`] installed.
    fn cache_fmt_as(world: &World, published: &super::signed_fixture::Published, signature: &str) {
        cache_fmt_in(world, published, "acme", signature);
    }

    /// As [`cache_fmt_as`], with a lock source in `namespace`.
    fn cache_fmt_in(
        world: &World,
        published: &super::signed_fixture::Published,
        namespace: &str,
        signature: &str,
    ) {
        published.cache_into(&world.store());
        let archive = super::signed_fixture::targz(&FMT_FILES);
        let tree = extract(&archive, &world.dir.path().join("hash")).hash;
        world.install_as(&archive, &tree);
        fs::write(
            world.lock_path(),
            format!(
                "schema_version = 3\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\n\
                 slopvac_api = 1\nsource = \"oci://registry.example/{namespace}/fmt:1.0.0\"\n\
                 digest = \"{}\"\n{signature}",
                published.digest
            ),
        )
        .unwrap();
    }

    fn signature_table(key_id: &str) -> String {
        format!(
            "[plugins.signature]\nkey_id = \"{key_id}\"\nnot_before = \"2026-11-01T00:00:00Z\"\n"
        )
    }

    fn pin(world: &mut World, key: &super::signed_fixture::Key) {
        world.policy.pinned = std::collections::BTreeMap::from([(
            PinScope::new("registry.example", "acme"),
            vec![key.public()],
        )]);
    }

    #[test]
    fn an_intact_signed_code_plugin_loads_with_the_key_that_signed_its_cached_bytes() {
        let mut world = World::new();
        let old = super::signed_fixture::Key::primary();
        pin(&mut world, &old);
        cache_published_fmt(&world, &old, &signature_table(&old.public().key_id()));

        let (plugin, _) = world.loader().try_load(&world.fmt()).unwrap();

        assert_eq!(
            plugin.key_fingerprint.as_deref(),
            Some(old.public().fingerprint().as_str())
        );
    }

    /// The lock is project text, so a `signature` table that someone deleted does not turn a
    /// signed artifact into one that needs no signature.
    #[test]
    fn a_code_plugin_whose_lock_records_no_signature_is_refused_as_unsigned() {
        let mut world = World::new();
        let old = super::signed_fixture::Key::primary();
        pin(&mut world, &old);
        cache_published_fmt(&world, &old, "");

        let result = world.loader().try_load(&world.fmt());

        assert!(
            result.is_err(),
            "the plugin loads: {:?}",
            result.map(|(p, _)| p.name)
        );
        let Err(refusal) = result else { return };
        assert_eq!(refusal.code(), "sync-unsigned");
        assert_eq!(
            refusal.to_string(),
            "plugin `fmt`: the lock has no signature for an OCI plugin; pin its key, then update"
        );
    }

    /// After a rotation the policy pins only the new key. A lock edited to name the new key
    /// does not make the bytes that the old key signed load: the signer is read from the
    /// verified bytes.
    #[test]
    fn a_code_plugin_whose_lock_names_the_new_key_while_the_old_key_signed_it_is_refused() {
        let mut world = World::new();
        let (old, new) = (
            super::signed_fixture::Key::primary(),
            super::signed_fixture::Key::secondary(),
        );
        pin(&mut world, &new);
        cache_published_fmt(&world, &old, &signature_table(&new.public().key_id()));

        let result = world.loader().try_load(&world.fmt());

        assert!(
            result.is_err(),
            "the plugin loads: {:?}",
            result.map(|(p, _)| p.name)
        );
        let Err(refusal) = result else { return };
        assert_eq!(refusal.code(), "signature-invalid");
        assert_eq!(
            refusal.to_string(),
            format!(
                "plugin `fmt`: signature check failed: key {} is not pinned for namespace `acme`, \
                 which pins another key; run `slopvac plugins update` for a release that key signs",
                old.public().key_id()
            )
        );
    }

    /// A run takes its policy before it loads. A rotation that commits between the snapshot
    /// and the load makes the load refuse an entry that the old key signed. The same loader
    /// loads the entry before the rotation.
    #[test]
    fn a_rotation_committed_after_the_policy_snapshot_refuses_the_old_keys_entry() {
        let mut world = World::new();
        let (old, new) = (
            super::signed_fixture::Key::primary(),
            super::signed_fixture::Key::secondary(),
        );
        // The snapshot pins the old key, as does the store the rotation then replaces.
        pin(&mut world, &old);
        let state = world.dir.path().join("state");
        let scope = PinScope::new("registry.example", "acme");
        let store = slopvac_plugins::trust::TrustStore::open(&state);
        store
            .pin_key(&scope, &old.public(), "2026-11-01T00:00:00Z")
            .unwrap();
        cache_published_fmt(&world, &old, &signature_table(&old.public().key_id()));
        let loader = world.loader().with_live_pins(&state);
        assert!(
            loader.try_load(&world.fmt()).is_ok(),
            "loads before the rotation"
        );

        crate::rule_catalog::rotate_pin(&state, &scope, &old, &new);

        let result = loader.try_load(&world.fmt());

        assert_eq!(
            result.as_ref().map(|(p, _)| p.name.clone()).ok(),
            None,
            "the old key's entry loads after the rotation"
        );
        let Err(refusal) = result else { return };
        assert_eq!(refusal.code(), "signature-invalid");
    }

    /// A trust store whose pins cannot be read at the load refuses a signed entry as a trust
    /// store failure, under `plugins-store-failed`, and not as an unreadable plugin cache.
    #[test]
    fn a_trust_store_unreadable_at_the_load_is_a_trust_store_failure() {
        let mut world = World::new();
        let old = super::signed_fixture::Key::primary();
        pin(&mut world, &old);
        cache_published_fmt(&world, &old, &signature_table(&old.public().key_id()));
        let state = damaged_trust_store(&world);

        let result = world.loader().with_live_pins(&state).load(&world.fmt());

        let Err(error) = result else {
            panic!("the plugin loads with a damaged trust store");
        };
        assert!(
            matches!(error, LoadError::TrustStore { .. }),
            "not a trust store failure: {error:?}"
        );
        assert_eq!(error.code(), Some("plugins-store-failed"));
        assert_eq!(
            error.to_string(),
            "plugin `fmt` cannot be checked against the trust store, so nothing from it loads"
        );
    }

    /// Only a signed OCI entry reads the pins again: a path plugin and an OCI entry with no
    /// signature are decided without the trust store, so a damaged one changes neither.
    #[test]
    fn only_a_signed_oci_entry_reads_the_trust_store_at_the_load() {
        let world = World::new();
        world.path_plugin();
        let state = damaged_trust_store(&world);
        assert!(
            world
                .loader()
                .with_live_pins(&state)
                .try_load(&world.fmt())
                .is_ok(),
            "a path plugin reads the trust store"
        );

        let mut world = World::new();
        let old = super::signed_fixture::Key::primary();
        pin(&mut world, &old);
        cache_published_fmt(&world, &old, "");
        let state = damaged_trust_store(&world);
        let result = world.loader().with_live_pins(&state).try_load(&world.fmt());
        let Err(refusal) = result else {
            panic!("an unsigned entry loads in a pinned namespace");
        };
        assert_eq!(refusal.code(), "sync-unsigned");
    }

    /// A state directory whose trust store does not parse.
    fn damaged_trust_store(world: &World) -> PathBuf {
        let state = world.dir.path().join("state");
        fs::create_dir_all(&state).unwrap();
        fs::write(state.join("trust.json"), "not json").unwrap();
        state
    }

    /// A statement and signature that the pinned key made for another artifact of `fmt`, at the
    /// same version in the same namespace, verify for that key but do not sign this artifact:
    /// the statement lists the layers of the other one.
    #[test]
    fn a_code_plugin_whose_valid_signature_was_made_for_another_artifact_is_refused() {
        let mut world = World::new();
        let key = super::signed_fixture::Key::primary();
        pin(&mut world, &key);
        let other = super::signed_fixture::publish_as(
            super::signed_fixture::CODE_TYPE,
            &key,
            "acme",
            "fmt",
            "1.0.0",
            "2026-11-01T00:00:00Z",
            &[
                ("bin/fmt", b"other"),
                ("slopvac-plugin.toml", PLUGIN_TOML.as_bytes()),
            ],
        );
        let own = super::signed_fixture::publish_as(
            super::signed_fixture::CODE_TYPE,
            &key,
            "acme",
            "fmt",
            "1.0.0",
            "2026-11-01T00:00:00Z",
            &FMT_FILES,
        );
        cache_fmt_as(
            &world,
            &own.signed_as(&other),
            &signature_table(&key.public().key_id()),
        );
        let (lock_before, store_before) = (
            fs::read(world.lock_path()).unwrap(),
            tree_bytes(&world.store()),
        );

        let result = world.loader().try_load(&world.fmt());

        assert_eq!(
            result.as_ref().map(|(p, _)| p.name.clone()).ok(),
            None,
            "nothing from the entry loads"
        );
        let Err(refusal) = result else { return };
        assert_eq!(refusal.code(), "signature-invalid");
        assert_eq!(
            refusal.to_string(),
            "plugin `fmt`: signature check failed: the signed statement does not match the \
             manifest: the layers differ from the signed list"
        );
        assert_eq!(
            fs::read(world.lock_path()).unwrap(),
            lock_before,
            "the load changed the lock"
        );
        assert_eq!(
            tree_bytes(&world.store()),
            store_before,
            "the load changed the store"
        );
    }

    /// A first-party entry that the first-party key does not sign is refused by key selection,
    /// with a phrase that names neither the namespace nor a key id. Nothing loads.
    #[rstest]
    #[case::the_statement_claims_another_key(false, None)]
    #[case::the_statement_claims_lowercase_hex(false, Some("0123456789abcdef"))]
    #[case::the_statement_claims_a_non_hex_character(false, Some("0123456789ABCDEG"))]
    #[case::the_lock_names_another_key(true, None)]
    fn a_first_party_code_plugin_signed_with_another_key_is_refused_by_key_selection(
        #[case] lock_names_the_other_key: bool,
        #[case] malformed: Option<&str>,
    ) {
        let mut world = World::new();
        let other = super::signed_fixture::Key::primary();
        world.policy = KeyPolicy {
            first_party: vec![super::signed_fixture::Key::secondary().public()],
            ..KeyPolicy::default()
        };
        let compiled_id = super::signed_fixture::Key::secondary().public().key_id();
        let other_id = other.public().key_id();
        let claimed_id = malformed.map_or_else(|| other_id.clone(), str::to_owned);
        let published = super::signed_fixture::publish_claiming_as(
            super::signed_fixture::CODE_TYPE,
            &other,
            &claimed_id,
            "slopvac",
            "fmt",
            "1.0.0",
            "2026-11-01T00:00:00Z",
            &FMT_FILES,
        );
        let named = if lock_names_the_other_key {
            &other_id
        } else {
            &compiled_id
        };
        cache_fmt_in(&world, &published, "slopvac", &signature_table(named));
        let (lock_before, store_before) = (
            fs::read(world.lock_path()).unwrap(),
            tree_bytes(&world.store()),
        );

        let result = world.loader().try_load(&world.fmt());

        assert_eq!(
            result.as_ref().map(|(p, _)| p.name.clone()).ok(),
            None,
            "nothing from the entry loads"
        );
        let Err(refusal) = result else { return };
        assert_eq!(refusal.code(), "signature-invalid");
        assert_eq!(
            refusal.to_string(),
            "plugin `fmt`: signature check failed: the signature is not from the first-party key"
        );
        let mut next: Option<&dyn std::error::Error> = Some(&refusal);
        while let Some(e) = next {
            let text = e.to_string();
            for needle in [
                compiled_id.as_str(),
                other_id.as_str(),
                claimed_id.as_str(),
                "slopvac",
            ] {
                assert!(!text.contains(needle), "{needle}: {text}");
            }
            next = e.source();
        }
        assert_eq!(
            fs::read(world.lock_path()).unwrap(),
            lock_before,
            "the load changed the lock"
        );
        assert_eq!(
            tree_bytes(&world.store()),
            store_before,
            "the load changed the store"
        );
    }

    /// A signed entry whose OCI source does not parse names no registry or namespace, so the
    /// policy holds no key for it. Sync parses that source first and installs nothing for it.
    /// `try_load` returns `NotInstalled` for the entry, so a signed entry loads only with its
    /// fingerprint.
    #[test]
    fn a_signed_entry_whose_oci_source_does_not_parse_is_refused() {
        let mut world = World::new();
        let pk = minisign::KeyPair::generate_unencrypted_keypair()
            .unwrap()
            .pk;
        let key = PublicKey::from_base64(&pk.to_base64()).unwrap();
        world.policy.pinned = std::collections::BTreeMap::from([(
            PinScope::new("registry.example", "acme"),
            vec![key.clone()],
        )]);
        let archive = plugin_archive(PLUGIN_TOML);
        let layer = Digest::of(&archive);
        let manifest = format!(
            "{{\"schemaVersion\":2,\"mediaType\":\"application/vnd.oci.image.manifest.v1+json\",\
             \"config\":{{\"mediaType\":\"application/vnd.oci.empty.v1+json\",\"digest\":\"{}\",\"size\":2}},\
             \"layers\":[{{\"mediaType\":\"application/vnd.slopvac.plugin.layer.v1.tar+gzip\",\"digest\":\"{layer}\",\"size\":{}}}]}}",
            Digest::of(b"{}"),
            archive.len()
        );
        let manifest_digest = Digest::of(manifest.as_bytes());
        let blobs = world.store().join("blobs");
        fs::create_dir_all(&blobs).unwrap();
        fs::write(blobs.join(layer.hex()), &archive).unwrap();
        fs::write(blobs.join(manifest_digest.hex()), &manifest).unwrap();
        let tree = extract(&archive, &world.dir.path().join("hash")).hash;
        world.install_as(&archive, &tree);
        // No tag and no digest: the lock reader keeps the text, and a reference needs a target.
        fs::write(
            world.lock_path(),
            format!(
                "schema_version = 3\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\n\
                 slopvac_api = 1\nsource = \"oci://registry.example/acme/fmt\"\n\
                 digest = \"{manifest_digest}\"\n[plugins.signature]\nkey_id = \"{}\"\n\
                 not_before = \"2026-11-01T00:00:00Z\"\n",
                key.key_id()
            ),
        )
        .unwrap();

        let refusal = world.loader().try_load(&world.fmt()).unwrap_err();

        assert!(
            matches!(
                &refusal,
                LoadRefusal::SourceUnparsed { id, cause: SourceCause::Invalid } if id == "fmt"
            ),
            "{refusal:?}"
        );
        assert_eq!(refusal.code(), "plugin-not-installed");
        assert_eq!(
            refusal.to_string(),
            "plugin `fmt` is locked but not installed; run `slopvac plugins sync`"
        );
        // The chain keeps the kind of the parse failure, and no text in it names the source or
        // the registry.
        let source = std::error::Error::source(&refusal).expect("the refusal keeps its cause");
        assert_eq!(
            source.downcast_ref::<SourceCause>(),
            Some(&SourceCause::Invalid),
            "{source:?}"
        );
        let mut next: Option<&dyn std::error::Error> = Some(&refusal);
        while let Some(e) = next {
            let text = e.to_string();
            for named in ["oci://", "registry.example", "acme/fmt"] {
                assert!(!text.contains(named), "{text}");
            }
            next = e.source();
        }
    }

    /// An in-place plugin has no locked hash to compare first, so a manifest broken after sync
    /// is a manifest error and not tampering.
    #[test]
    fn a_manifest_broken_after_sync_in_a_path_plugin_is_refused_as_a_manifest_error() {
        let world = World::new();
        world.path_plugin();
        fs::write(
            world.project().join("plugins/fmt/slopvac-plugin.toml"),
            "not toml [[[",
        )
        .unwrap();
        let refusal = world.loader().try_load(&world.fmt()).unwrap_err();
        assert!(
            !matches!(refusal, LoadRefusal::Synced(SyncedError::Tampered { .. })),
            "{refusal:?}"
        );
        assert_eq!(refusal.code(), "plugin-loader-manifest-invalid");
    }

    /// The cap that stops a code plugin is the one on its manifest, so the message names the
    /// manifest and not the tree.
    #[test]
    fn a_code_plugin_manifest_over_1_mib_says_the_manifest_is_too_large() {
        let world = World::new();
        world.path_plugin();
        fs::write(
            world.project().join("plugins/fmt/slopvac-plugin.toml"),
            vec![b'#'; (1 << 20) + 1],
        )
        .unwrap();

        let refusal = world.loader().try_load(&world.fmt()).unwrap_err();

        assert_eq!(refusal.code(), "plugin-too-large");
        assert_eq!(
            refusal.to_string(),
            "the manifest `slopvac-plugin.toml` of plugin `fmt` is over the 1048576 byte limit for a load"
        );
    }

    /// A failed read is a failure of the store, not evidence of tampering.
    #[test]
    fn a_file_that_cannot_be_read_is_a_store_failure_and_not_tampering() {
        let world = World::new();
        world.path_plugin();
        let script = world.project().join("plugins/fmt/bin/fmt");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::File::open(&script).is_ok() {
            return; // the test runs with rights that ignore modes
        }
        let refusal = world.loader().try_load(&world.fmt()).unwrap_err();
        assert!(
            matches!(
                refusal,
                LoadRefusal::Synced(SyncedError::StoreUnreadable { .. })
            ),
            "{refusal:?}"
        );
    }

    /// A link is not a regular file, so the walk cannot finish: nothing was compared.
    #[test]
    fn a_link_planted_in_an_in_place_plugin_is_a_store_failure_and_not_tampering() {
        let world = World::new();
        world.path_plugin();
        std::os::unix::fs::symlink(
            "slopvac-plugin.toml",
            world.project().join("plugins/fmt/link"),
        )
        .unwrap();
        let refusal = world.loader().try_load(&world.fmt()).unwrap_err();
        assert!(
            matches!(
                refusal,
                LoadRefusal::Synced(SyncedError::StoreUnreadable { .. })
            ),
            "{refusal:?}"
        );
    }

    #[test]
    fn a_locked_code_plugin_with_no_installed_tree_is_refused_as_not_installed() {
        let world = World::new();
        fs::write(
            world.lock_path(),
            "schema_version = 3\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\n\
             slopvac_api = 1\nsource = \"oci://registry.invalid/acme/fmt:1.0.0\"\n\
             digest = \"sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"\n",
        )
        .unwrap();
        let refusal = world.loader().try_load(&world.fmt()).unwrap_err();
        assert!(
            matches!(
                refusal,
                LoadRefusal::Synced(SyncedError::NotInstalled { .. })
            ),
            "{refusal:?}"
        );
    }

    #[test]
    fn an_intact_in_place_plugin_carries_the_hash_the_lock_pins() {
        let world = World::new();
        let digest = world.path_plugin();
        let (plugin, _) = world.loader().try_load(&world.fmt()).unwrap();
        assert_eq!(plugin.tree.as_str(), digest);
        // The spawn's snapshot resolves the directory again from the project root.
        let Some(in_place) = plugin.in_place else {
            panic!("an in-place plugin names its source");
        };
        assert_eq!(in_place.project_root, world.project());
        assert_eq!(in_place.rel, "plugins/fmt");
    }

    /// The lock pins the path of an in-place plugin, not its content, so a change since sync
    /// loads. The plugin carries the hash of the tree as it is now, which the trust check of a
    /// code plugin then holds against its records.
    #[test]
    fn an_in_place_plugin_that_changed_since_sync_carries_the_hash_it_has_now() {
        let world = World::new();
        let before = world.path_plugin();
        let manifest = world.project().join("plugins/fmt/slopvac-plugin.toml");
        fs::write(&manifest, PLUGIN_TOML.replace("--serve", "--other")).unwrap();
        let (plugin, _) = world.loader().try_load(&world.fmt()).unwrap();
        let now = slopvac_plugins::extract::tree_hash_as(
            &world.project().join("plugins/fmt"),
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        assert_eq!(plugin.tree, now);
        assert_ne!(plugin.tree.as_str(), before);
    }
}
