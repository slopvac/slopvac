//! The `slopvac plugins` command group: its clap tree, the context the binary builds and the
//! subcommands that run on the library.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, ArgMatches, Command};
use slopvac_fs::display_under_root;
use slopvac_messages::{Catalog, render};
use slopvac_model::{KebabName, Notice, NoticeLevel};
use slopvac_sanitize::line;
use slopvac_update::messages::UpdateMessage;

use crate::PluginSpec;
use crate::cause::{self, withheld};
use crate::error::{PluginError, TrustTarget};
use crate::host::{HostConfig, Plugin};
use crate::index::{
    DEFAULT_INDEX_NAME, Index, IndexCache, IndexKey, IndexNotice, IndexRead, IndexReader,
    IndexSpec, MergedHit, PublisherKey, SearchHit, listings_for_id, merge_search,
};
use crate::lock::{
    ConfiguredPlugin, ConfiguredSource, LockReadError, LockedPlugin, Lockfile,
    OutdatedLockedPlugin, PluginId, PluginKind, Source, SourceKind, VersionReq, config_drift,
    entry_drift, outdated as lock_outdated, read_project_lock,
};
use crate::messages::cli::{AddNotice, CliText, Redacted, Reported, RunError, SearchNotice};
use crate::messages::trust::TrustPhrase;
use crate::oci::{Client, Digest, HelperFallback, OciError};
use crate::output::{
    self, AddResult, CommandName, CommandResult, DeclarationChange, ListResult, ListedBy,
    ListedCore, ListedFailure, ListedKey, ListedPlugin, ListedProvides, ListedState,
    OutdatedFailure, OutdatedPlugin, OutdatedResult, PluginsOutput, PublishResult, SearchListing,
    SearchResult, SyncChange, SyncResult, SyncedPlugin, UpdateOutcome, UpdateResult, UpdatedPlugin,
};
use crate::provenance::{DowngradeCause, HeldRecord, ProvenanceError, ProvenanceStore};
use crate::publish::{PushError, Pushed, Verified, VerifyError};
use crate::pyenv::{EnvStore, ManifestReader, PyEnvError};
use crate::revoke::{RevocationError, RevocationNotice, Revocations};
use crate::sign::{DEFAULT_REGISTRY, KeyPolicy, PinScope};
use crate::sync::{
    Change, InspectedDir, Network, PluginState, PluginStatus, PublishStep, PythonBuild,
    PythonState, Store, SyncError, SyncReport, Syncer, coded_update_notices, plugin_notices,
    status, status_each, status_with_python,
};
use crate::trust::{
    DataKey, NamedFile, RotationFiles, TrustEnv, TrustError, TrustGate, TrustState, TrustStore,
    VerifiedPlugin,
};
use crate::update::{
    AddError, Added, LISTING_BUDGET_BYTES, Outcome, UpdateError, UpdateFailure, UpdateReport,
    Updater, list_candidates,
};

/// Parse the id of the plugin entry at `position` (counted from 1) in the config.
///
/// # Errors
/// The sentence that names the entry and never the value, when the id is not a valid plugin id.
pub fn config_id(position: usize, text: &str) -> Result<PluginId, String> {
    text.parse()
        .map_err(|_| render(&CliText::ConfigIdInvalid { position }))
}

/// Parse the version range that the config sets for plugin `id`.
///
/// # Errors
/// The sentence that names the plugin and never the value, when the range is not valid.
pub fn config_range(id: &str, text: &str) -> Result<VersionReq, String> {
    crate::lock::parse_version_req(text)
        .map_err(|_| render(&CliText::ConfigRangeInvalid { id: line(id) }))
}

/// Parse the source that the config sets for plugin `id`. `root` is the project root and `dir`
/// the directory of the config file that declares the source, both absolute.
///
/// # Errors
/// The sentence that names the plugin and never the value, when the source is not valid.
pub fn config_source(
    id: &str,
    text: &str,
    root: &Path,
    dir: &Path,
) -> Result<ConfiguredSource, String> {
    ConfiguredSource::parse(text, root, dir)
        .map_err(|_| render(&CliText::ConfigSourceInvalid { id: line(id) }))
}

/// Where `slopvac plugins` reads and writes. The caller resolves the directories: the plugin
/// store and the state directory belong to the user, never to the project.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Dirs {
    /// The project root, which holds `.slopvac/plugins.lock`.
    pub project_root: PathBuf,
    /// The plugin store: the per-user data directory that holds installed plugin trees.
    pub data_dir: PathBuf,
    /// The per-user directory that holds the trust store.
    pub state_dir: PathBuf,
}

impl Dirs {
    /// The three directories.
    #[must_use]
    pub fn new(
        project_root: impl Into<PathBuf>,
        data_dir: impl Into<PathBuf>,
        state_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            project_root: project_root.into(),
            data_dir: data_dir.into(),
            state_dir: state_dir.into(),
        }
    }
}

/// The project config file that `plugins add` edits, as the binary resolved it.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ProjectConfig {
    /// The nearest `slopvac.toml`, as an absolute path.
    pub path: PathBuf,
    /// The same file as provenance names it, relative to the project root.
    pub display: String,
    /// The extended file that declares the `plugins` list, as provenance names it, when the
    /// project config does not declare the list itself.
    pub plugins_from: Option<String>,
}

impl ProjectConfig {
    /// The config at `path`, shown as `display`. `plugins_from` names the extended file that
    /// declares the `plugins` list, when it is not this file.
    #[must_use]
    pub fn new(
        path: impl Into<PathBuf>,
        display: impl Into<String>,
        plugins_from: Option<String>,
    ) -> Self {
        Self {
            path: path.into(),
            display: display.into(),
            plugins_from,
        }
    }
}

/// Loads the files of a locked code plugin, for `plugins trust` and the trust state in
/// `plugins status`. The binary implements it over the installed trees and the resolved
/// config; the library never decides which program a plugin runs.
pub trait PluginLoader {
    /// The verified plugin and the spec it would start with, for the lock entry `locked`.
    ///
    /// The caller read the lock once and passes that entry, so the loader never reads the lock
    /// again: the entry that is loaded is the entry that was checked and the one that is
    /// recorded.
    ///
    /// # Errors
    /// The reason the plugin cannot be loaded, as one sentence with no document text and no
    /// path outside the project, and the stable code of the refusal when it has one.
    fn load(&self, locked: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError>;

    /// The verified plugin and the spec it would start with, for the lock entry `locked` of a
    /// project directory that `plugins status` read in place as `inspected`. The plugin is built
    /// from the tree hash and the manifest bytes of that one pass, at the directory whose handle
    /// the pass read: nothing resolves the path or reads the tree again, so the trust state that
    /// status reports belongs to the tree whose install state it reports.
    ///
    /// The default refuses, so a loader that cannot build a plugin from an inspection gives no
    /// trust state for one.
    ///
    /// # Errors
    /// As [`PluginLoader::load`].
    fn load_inspected(
        &self,
        locked: &LockedPlugin,
        inspected: &crate::sync::InspectedDir,
    ) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        let _ = (locked, inspected);
        Err(LoadError::Refused)
    }
    /// Check the installed data plugin `locked`, read as `tree`, as a load checks it, short of its
    /// revocation, provenance, signature and trust, which `plugins trust` checks itself: one pass
    /// reads the tree under the load's cap, and the manifest is parsed and compared with the lock
    /// entry and the plugin's files are read as a load reads them. `plugins trust` runs it for a
    /// project directory read in place, whose lock pins no content, before it records trust.
    ///
    /// `tree` is the value that `plugins trust` resolved once and derives the recorded key from,
    /// so the check and the record see the same directory handle: the check takes no path and
    /// opens nothing of its own.
    ///
    /// The default refuses, so a loader that cannot check a data plugin records no trust for
    /// one.
    ///
    /// # Errors
    /// As [`PluginLoader::load`].
    fn check_data(
        &self,
        locked: &LockedPlugin,
        tree: &crate::sync::VerifiedTree,
    ) -> Result<(), LoadError> {
        let _ = (locked, tree);
        Err(LoadError::Refused)
    }
}

/// Names the files that a plugin provides, for `plugins list --format json`. The binary implements
/// it over the loader, so the lists are the ones that a load would use: the library never
/// expands a glob of its own.
pub trait Inventory {
    /// The files of the built-in core plugin, or the refusal when the loader cannot list them.
    ///
    /// # Errors
    /// The failure that kept the loader from listing them.
    fn core(&self) -> Result<ListedProvides, ListedFailure>;

    /// The files of the installed plugin `locked`, or the refusal when its tree does not hash to
    /// the lock, cannot be read or holds a manifest or a glob that the loader refuses. A plugin
    /// that provides nothing is `Ok` with empty lists.
    ///
    /// # Errors
    /// The failure that kept the loader from listing the files.
    fn provides(&self, locked: &LockedPlugin) -> Result<ListedProvides, ListedFailure>;

    /// The compat styles of the core, as `styles` names them. They have no file in the core
    /// plugin, so [`Inventory::core`] does not list them. The default lists none.
    fn compat_styles(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Why a plugin could not be loaded. The set is closed and each text comes from the catalog, so
/// no refusal carries a path or document text. A loader keeps its own detail in its log and
/// returns [`LoadError::Refused`], whose detail is withheld.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LoadError {
    /// The cached files of the plugin cannot be read. The code is `plugin-store-unreadable`.
    #[error("{}", render(&CliText::LoadStoreUnreadable { id: id.as_str().to_owned() }))]
    StoreUnreadable {
        /// The plugin id. `plugins trust` names the locked plugin and ignores this value.
        id: PluginId,
    },
    /// The installed manifest differs from the lock entry in `field`: `id`, `version`, `kind`,
    /// `slopvac_api` or `requires`. The code is `plugin-manifest-mismatch`.
    #[error("{}", render(&CliText::LoadManifestMismatch { id: line(id.as_str()), field: (*field).to_owned() }))]
    ManifestMismatch {
        /// The plugin id. `plugins trust` names the locked plugin and ignores this value.
        id: PluginId,
        /// The field that differs.
        field: &'static str,
    },
    /// The signature check of the load refused the entry: its signing key has no pin for its
    /// registry host and namespace, the pair pins another key, or its cached signature is
    /// missing or does not verify. The refusal keeps its code. Its text shows only where it
    /// names no path and gives the next step, and is withheld otherwise.
    #[error("{refusal}")]
    KeyRefused {
        /// The code and the text that `plugins trust` reports.
        refusal: Reported,
    },
    /// The trust store could not give the pins that the signature check of a signed entry reads
    /// at the load, so no check ran. The refusal is a trust store failure with the code
    /// `plugins-store-failed`, and its text names no path.
    #[error("{refusal}")]
    TrustStore {
        /// The code and the text that the command reports.
        refusal: Reported,
    },
    /// Any other refusal. Its detail can name a path, so it is not kept.
    #[error("{}", withheld(TRUST_INPUTS))]
    Refused,
}

impl LoadError {
    /// The cached files of plugin `id` cannot be read.
    #[must_use]
    pub fn store_unreadable(id: &PluginId) -> Self {
        Self::StoreUnreadable { id: id.clone() }
    }

    /// The installed manifest of plugin `id` differs from its lock entry in `field`.
    #[must_use]
    pub fn manifest_mismatch(id: &PluginId, field: &'static str) -> Self {
        Self::ManifestMismatch {
            id: id.clone(),
            field,
        }
    }

    /// A load that the signature check refused with `e`. A failure that is not a signature
    /// refusal is [`Self::Refused`], whose detail is withheld.
    #[must_use]
    pub fn key_refused(e: &SyncError) -> Self {
        match e {
            SyncError::Unsigned { .. }
            | SyncError::Sign { .. }
            | SyncError::SignatureDiffersFromLock { .. } => Self::KeyRefused {
                refusal: cause::load_signature(e),
            },
            _ => Self::Refused,
        }
    }

    /// A load whose signature check could not read the trust store's pins: a trust store
    /// failure under the code of [`RunError::store_failed`]. `text` is the loader's sentence,
    /// which names the plugin and no path.
    #[must_use]
    pub fn trust_store(text: String) -> Self {
        Self::TrustStore {
            refusal: Reported::new(RunError::store_failed(String::new()).code(), text),
        }
    }

    /// The stable code of the refusal, when it has one of its own.
    #[must_use]
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::StoreUnreadable { .. } => Some("plugin-store-unreadable"),
            Self::ManifestMismatch { .. } => Some("plugin-manifest-mismatch"),
            Self::KeyRefused { refusal } | Self::TrustStore { refusal } => Some(refusal.code()),
            Self::Refused => None,
        }
    }
}

/// A refusal given as text: the text is dropped, because it can name a path.
impl From<String> for LoadError {
    fn from(_: String) -> Self {
        Self::Refused
    }
}

/// Everything the commands need from outside the library: directories, the network, keys,
/// revocations and the inputs that only the resolved config knows. The binary builds it once.
#[derive(Clone)]
#[non_exhaustive]
pub struct Runner<'a> {
    dirs: Dirs,
    network: Network<'a>,
    policy: &'a KeyPolicy,
    revocations: &'a Revocations,
    now: String,
    configured: Vec<ConfiguredPlugin>,
    core_version: String,
    trusted_env: TrustEnv,
    loader: Option<&'a dyn PluginLoader>,
    inventory: Option<&'a dyn Inventory>,
    python: Option<PythonBuild<'a>>,
    envs: Option<(&'a EnvStore, &'a dyn ManifestReader)>,
    locked: bool,
    indexes: Vec<IndexSpec>,
    /// The index cache, or why the binary could not resolve its directory.
    index_cache: Option<Result<IndexCache, String>>,
    project_config: Option<ProjectConfig>,
    /// The highest extension API that `update` takes as implemented, when a test sets one.
    #[cfg(feature = "test-support")]
    host_api: Option<u64>,
    /// `update` fails to write the lock, when a test sets it.
    #[cfg(feature = "test-support")]
    lock_write_fault: bool,
    /// The hooks at the provenance record's guard, when a test sets them.
    #[cfg(feature = "test-support")]
    provenance_hooks: crate::provenance::ProvenanceHooks,
    /// The hooks around the trust store's held pins, when a test sets them.
    #[cfg(feature = "test-support")]
    trust_hooks: crate::trust::TrustStoreHooks,
    /// The plugins key that the default index verifies against, when a test sets one.
    #[cfg(feature = "test-support")]
    index_key: Option<IndexKey>,
    /// The launcher program, and the URL prefix with its stand-in, that `sync` and `add` fetch
    /// git sources with, when a test sets them.
    #[cfg(feature = "test-support")]
    git: Option<(PathBuf, String, String)>,
    /// Called with each tree that `status` inspected, right after the inspection, when a test
    /// sets it.
    #[cfg(feature = "test-support")]
    status_observer: Option<StatusObserver>,
    /// Applied to the store of `add`, when a test sets it.
    #[cfg(feature = "test-support")]
    add_store: Option<AddStoreHook>,
}

/// What a test applies to the store of `add` ([`Runner::with_add_store_for_tests`]).
#[cfg(feature = "test-support")]
type AddStoreHook = std::sync::Arc<dyn Fn(Store) -> Store + Send + Sync>;

/// What a test hangs on each tree that `status` inspected
/// ([`Runner::with_status_observer_for_tests`]).
#[cfg(feature = "test-support")]
type StatusObserver = std::sync::Arc<dyn Fn(&Path) + Send + Sync>;

impl<'a> Runner<'a> {
    /// A runner over `dirs` and the network mode, with the keys and the revocation source.
    /// `now` is the clock as `YYYY-MM-DDTHH:MM:SSZ`, for trust records.
    #[must_use]
    pub fn new(
        dirs: Dirs,
        network: Network<'a>,
        policy: &'a KeyPolicy,
        revocations: &'a Revocations,
        now: impl Into<String>,
    ) -> Self {
        Self {
            dirs,
            network,
            policy,
            revocations,
            now: now.into(),
            configured: Vec::new(),
            core_version: String::new(),
            trusted_env: TrustEnv::default(),
            loader: None,
            inventory: None,
            python: None,
            envs: None,
            locked: false,
            indexes: vec![IndexSpec::default_index()],
            index_cache: None,
            project_config: None,
            #[cfg(feature = "test-support")]
            host_api: None,
            #[cfg(feature = "test-support")]
            lock_write_fault: false,
            #[cfg(feature = "test-support")]
            provenance_hooks: crate::provenance::ProvenanceHooks::default(),
            #[cfg(feature = "test-support")]
            trust_hooks: crate::trust::TrustStoreHooks::default(),
            #[cfg(feature = "test-support")]
            index_key: None,
            #[cfg(feature = "test-support")]
            git: None,
            #[cfg(feature = "test-support")]
            status_observer: None,
            #[cfg(feature = "test-support")]
            add_store: None,
        }
    }

    /// The `[[plugins]]` entries of the config, in config order: the one list of configured
    /// plugins. `list` names the ones that are not locked, `outdated` and `update` read their
    /// version requirements (a plugin with none is never updated), and `sync` in CI compares
    /// them with the lock.
    #[must_use]
    pub fn with_configured_plugins(mut self, plugins: Vec<ConfiguredPlugin>) -> Self {
        self.configured = plugins;
        self
    }

    /// The indexes that `search`, and `add` without a source, read in search order
    /// (plugin-index.md, section 5). The default is the default index alone, as outside a
    /// project or without `[index]`.
    #[must_use]
    pub fn with_indexes(mut self, indexes: Vec<IndexSpec>) -> Self {
        self.indexes = indexes;
        self
    }

    /// The cache of the indexes, in the per-user cache directory. Without one, `search` and
    /// `add` keep no cache and read none.
    #[must_use]
    pub fn with_index_cache(mut self, cache: IndexCache) -> Self {
        self.index_cache = Some(Ok(cache));
        self
    }

    /// The binary could not resolve the directory of the index cache, as `detail` says: one
    /// sentence that names a variable or a role and never a value or a path. A command fails
    /// with the setup failure only when it reads an index, and never reads one over a scratch
    /// cache, which would hold no rollback floor.
    #[must_use]
    pub fn with_index_cache_unavailable(mut self, detail: impl Into<String>) -> Self {
        self.index_cache = Some(Err(detail.into()));
        self
    }

    /// The index cache, if any.
    ///
    /// # Errors
    /// The setup failure when the binary could not resolve its directory.
    fn index_cache(&self) -> Result<Option<IndexCache>, RunError> {
        self.index_cache
            .clone()
            .transpose()
            .map_err(RunError::setup_failed)
    }

    /// The version requirement of each configured plugin that sets one, by plugin id.
    fn ranges(&self) -> BTreeMap<PluginId, VersionReq> {
        self.configured
            .iter()
            .filter_map(|p| Some((p.id.clone(), p.range.clone()?)))
            .collect()
    }

    /// The version of the built-in core, which is the binary's own version.
    #[must_use]
    pub fn with_core_version(mut self, version: impl Into<String>) -> Self {
        self.core_version = version.into();
        self
    }

    /// The value of `SLOPVAC_TRUST`. It is parsed only when a command asks for a trust answer.
    #[must_use]
    pub fn with_trusted_env(mut self, env: TrustEnv) -> Self {
        self.trusted_env = env;
        self
    }

    /// The hashes that `SLOPVAC_TRUST` names, or the failure `trust-env-invalid` when it holds an
    /// entry that is not a content hash.
    fn trusted_hashes(&self) -> Result<&[Digest], RunError> {
        self.trusted_env
            .hashes()
            .map_err(|e| store_failed(&self.dirs.project_root, &e))
    }

    /// Fail with `trust-env-invalid` when `SLOPVAC_TRUST` holds an entry that is not a content
    /// hash. A command that loads or starts a code plugin asks before it loads anything, so the
    /// failure comes before any failure of the install.
    ///
    /// # Errors
    /// `trust-env-invalid`, with the position of the first bad entry.
    pub fn require_trust_env(&self) -> Result<(), RunError> {
        self.trusted_hashes().map(|_| ())
    }

    /// The loader of code plugin files.
    #[must_use]
    pub fn with_loader(mut self, loader: &'a dyn PluginLoader) -> Self {
        self.loader = Some(loader);
        self
    }

    /// The lister of the files that a plugin provides, for `plugins list --format json`.
    #[must_use]
    pub fn with_inventory(mut self, inventory: &'a dyn Inventory) -> Self {
        self.inventory = Some(inventory);
        self
    }

    /// Where `sync` builds managed Python environments.
    #[must_use]
    pub fn with_python(mut self, python: PythonBuild<'a>) -> Self {
        self.python = Some(python);
        self
    }

    /// The store of managed Python environments, which `status` checks in full, and the reader
    /// that selects each plugin's runtime from its manifest bytes.
    #[must_use]
    pub fn with_envs(mut self, envs: &'a EnvStore, manifests: &'a dyn ManifestReader) -> Self {
        self.envs = Some((envs, manifests));
        self
    }

    /// Run `sync` as CI does: from the lock only. A missing lock file is a failure, because an
    /// empty lock would let the run pass with nothing installed (policies.md, section 1.4).
    #[must_use]
    pub fn with_locked(mut self, locked: bool) -> Self {
        self.locked = locked;
        self
    }

    /// The project config that `add` edits: the nearest `slopvac.toml`.
    #[must_use]
    pub fn with_project_config(mut self, config: ProjectConfig) -> Self {
        self.project_config = Some(config);
        self
    }

    /// Test seam: `update` takes `api` as the highest extension API this build implements
    /// ([`Updater::with_host_api`]). Not part of the supported API.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_host_api(mut self, api: u64) -> Self {
        self.host_api = Some(api);
        self
    }

    /// Test seam: `update` fails to write the lock ([`Updater::with_lock_write_fault`]). Not
    /// part of the supported API.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_update_lock_write_fault(mut self) -> Self {
        self.lock_write_fault = true;
        self
    }

    /// Test seam: run `hooks` at the provenance record's guard
    /// ([`ProvenanceStore::with_hooks`]). Not part of the supported API.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_provenance_hooks(mut self, hooks: crate::provenance::ProvenanceHooks) -> Self {
        self.provenance_hooks = hooks;
        self
    }

    /// Test seam: run `hooks` around the pins that the trust store holds
    /// ([`TrustStore::with_hooks`]). Not part of the supported API.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_trust_hooks(mut self, hooks: crate::trust::TrustStoreHooks) -> Self {
        self.trust_hooks = hooks;
        self
    }

    /// Test seam: `add` without `--source` verifies the default index against `key` in place
    /// of the compiled plugins key. Not part of the supported API.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_index_key_for_tests(mut self, key: IndexKey) -> Self {
        self.index_key = Some(key);
        self
    }

    /// Test seam: `sync` and `add` run `git` through the program `launcher` and fetch a git
    /// source whose URL starts with `from` from `to` instead
    /// ([`Syncer::with_git_rewrite_for_tests`]). Not part of the supported API.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_git_for_tests(mut self, launcher: PathBuf, from: &str, to: &str) -> Self {
        self.git = Some((launcher, from.to_owned(), to.to_owned()));
        self
    }

    /// Test seam: `status` calls `observer` with each tree that it inspected, right after the
    /// inspection and before it reads the entry's trust state ([`Store::with_read_observer`]).
    /// Not part of the supported API.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_status_observer_for_tests(mut self, observer: StatusObserver) -> Self {
        self.status_observer = Some(observer);
        self
    }

    /// Test seam: `add` passes its store through `hook`, so a test can hang a lock hook on it
    /// ([`Store::with_lock_hook`]) to change the cache between the check of an entry and its
    /// install, or count extractions ([`Store::with_extraction_counter`]). Not part of the
    /// supported API.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_add_store_for_tests(
        mut self,
        hook: std::sync::Arc<dyn Fn(Store) -> Store + Send + Sync>,
    ) -> Self {
        self.add_store = Some(hook);
        self
    }

    /// The plugins key that the default index verifies against, or `None` when the compiled
    /// one does not parse.
    #[cfg_attr(
        not(feature = "test-support"),
        expect(clippy::unused_self, reason = "only the test seam reads the runner")
    )]
    fn index_key(&self) -> Option<IndexKey> {
        #[cfg(feature = "test-support")]
        if let Some(key) = &self.index_key {
            return Some(key.clone());
        }
        IndexKey::compiled().ok()
    }

    fn trust_store(&self) -> TrustStore {
        let store = TrustStore::open(&self.dirs.state_dir);
        #[cfg(feature = "test-support")]
        let store = store.with_hooks(self.trust_hooks.clone());
        store
    }

    /// Take the trust store's lock and check that the key that verified each signed OCI entry of
    /// `plugins` against the snapshot in `policy` is still the key pinned for its pair. `policy`
    /// is a snapshot taken when the run started; the guard keeps a `pin` or `rotate` waiting
    /// until the caller has published, so a rotation that returned before this check takes
    /// effect at once. Only a pin can change under the run, so `None`, with no lock taken, when
    /// no entry of `plugins` was verified by a pinned key: the compiled first-party key cannot.
    ///
    /// # Errors
    /// `signature-invalid` for an entry whose key is no longer pinned for its pair, and
    /// `plugins-store-failed` when the store cannot be locked or read.
    fn hold_live_pins<'p>(
        &self,
        plugins: impl IntoIterator<Item = &'p LockedPlugin>,
    ) -> Result<Option<crate::trust::HeldPins>, RunError> {
        let root = &self.dirs.project_root;
        let refused = |e: &SyncError| RunError::Failed {
            source: cause::sync(root, e),
        };
        let mut verified_by_a_pin = Vec::new();
        for plugin in plugins {
            if let Some(then) =
                crate::sync::pinned_signer(plugin, self.policy).map_err(|e| refused(&e))?
                && !self.policy.is_first_party(&namespace_of(plugin))
            {
                verified_by_a_pin.push((plugin, then));
            }
        }
        if verified_by_a_pin.is_empty() {
            return Ok(None);
        }
        let held = self
            .trust_store()
            .hold_pins()
            .map_err(|e| store_failed(root, &e))?;
        let live = KeyPolicy {
            pinned: held.pinned().clone(),
            ..self.policy.clone()
        };
        for (plugin, then) in verified_by_a_pin {
            let now = crate::sync::pinned_signer(plugin, &live).map_err(|e| refused(&e))?;
            // A key id is a claim that any key can make, so the key itself must be the same.
            if now.map(crate::sign::PublicKey::fingerprint) != Some(then.fingerprint()) {
                return Err(refused(&SyncError::Sign {
                    id: plugin.id.clone(),
                    source: crate::sign::SignError::KeyReplaced {
                        key_id: then.key_id(),
                        namespace: namespace_of(plugin),
                    },
                }));
            }
        }
        Ok(Some(held))
    }

    fn provenance_store(&self) -> ProvenanceStore {
        let store = ProvenanceStore::open(&self.dirs.state_dir);
        #[cfg(feature = "test-support")]
        let store = store.with_hooks(self.provenance_hooks.clone());
        store
    }

    /// [`Self::locked_code`], refused with `lock-provenance-downgrade` when the entry is below
    /// the provenance floor of its id, unless `allow_downgrade` (plugins.md, section 7). The
    /// record is read under its write guard and must be valid even with `allow_downgrade`. The
    /// caller keeps the returned guard until it has recorded trust, so no other command moves
    /// the floor in between.
    fn locked_code_above_floor(
        &self,
        lock: &Lockfile,
        id: &str,
        allow_downgrade: bool,
    ) -> Result<(LockedPlugin, HeldRecord), RunError> {
        let plugin = locked_code_in(lock, id)?;
        let held = self
            .provenance_store()
            .hold()
            .map_err(|e| provenance_failed(&e))?;
        held.check(&self.dirs.project_root, [&plugin], allow_downgrade)
            .map_err(|e| provenance_failed(&e))?;
        Ok((plugin, held))
    }

    /// The gate that the host spawns through, built over `vp`, and the spec to hash. A managed
    /// Python plugin runs the interpreter of its environment, so the gate is wired to that
    /// environment and the spec takes the launch the gate gives: the trust hash then matches
    /// what the spawn gate checks.
    ///
    /// # Errors
    /// The reason, as one sentence, when the plugin needs an environment that is not there.
    fn prepared(
        &self,
        env: &[Digest],
        vp: &VerifiedPlugin,
        spec: PluginSpec,
        code: &'static str,
    ) -> Result<(TrustGate, PluginSpec), String> {
        self.gate_for(env, vp, spec).map_err(|why| why.text(code))
    }

    /// [`Self::prepared`] for a launch: the gate and spec that [`Self::trust_state`] hashes and
    /// [`Self::start`] spawns through. A managed Python plugin whose tree, as it is now, has no
    /// environment that `sync` built has no launch that any trust covers, because the trust
    /// hash covers the environment. That is the state of a plugin directory edited after `sync`
    /// and `trust`, so it is refused with `plugin-untrusted`, naming no trust command, before
    /// anything spawns (plugins.md, section 8; plugin-protocol.md, section 10). The
    /// synced-plugin load refuses the same plugin the same way.
    ///
    /// # Errors
    /// `plugin-untrusted` as above; `plugin-spawn-failed` with the withheld sentence for any
    /// other environment that cannot be wired.
    fn launch_gate(
        &self,
        env: &[Digest],
        vp: &VerifiedPlugin,
        spec: PluginSpec,
    ) -> Result<(TrustGate, PluginSpec), Reported> {
        const SPAWN_FAILED: &str = "plugin-spawn-failed";
        self.gate_for(env, vp, spec).map_err(|why| match why {
            Unprepared::EnvMissing => {
                let refusal = PluginError::Untrusted(TrustTarget::new(vp.name.clone()));
                Reported::new(refusal.slopvac_code(), refusal.to_string())
            }
            why @ Unprepared::Failed(_) => Reported::new(SPAWN_FAILED, why.text(SPAWN_FAILED)),
        })
    }

    /// The gate and spec of [`Self::prepared`], with the reason there is none.
    fn gate_for(
        &self,
        env: &[Digest],
        vp: &VerifiedPlugin,
        mut spec: PluginSpec,
    ) -> Result<(TrustGate, PluginSpec), Unprepared> {
        let mut gate = TrustGate::new(self.trust_store(), env.to_vec(), vec![vp.clone()])
            .with_revocation_cache(self.revocations.clone())
            .with_configured(self.configured.iter().map(|p| p.id.clone()));
        // The loader read the runtime from the manifest bytes its hash pass read. A request with
        // no Python form is refused here, where the managed launch is selected.
        let managed = vp.runtime.clone().map_err(|_| Unprepared::Failed(None))?;
        if managed.is_some() {
            let (envs, _) = self
                .envs
                .ok_or_else(|| Unprepared::Failed(Some(render(&CliText::WhyNoEnvs))))?;
            gate = gate.with_python_plugins(envs).map_err(|e| match e {
                PyEnvError::EnvMissing { .. } => Unprepared::EnvMissing,
                _ => Unprepared::Failed(None),
            })?;
            if let Some((program, args)) = gate.python_launch(&vp.name) {
                spec.program = program;
                spec.args = args;
            }
        }
        Ok((gate, spec))
    }

    /// The lock entry of the code plugin `id`, read once from the project's lock.
    ///
    /// # Errors
    /// The lock cannot be read or is invalid (`plugins-lock-unreadable`,
    /// `plugins-lock-invalid`), the lock has no plugin `id` (`plugins-unknown-plugin`), or the
    /// plugin is a data plugin (`plugin-not-code`).
    pub fn locked_code(&self, id: &str) -> Result<LockedPlugin, RunError> {
        locked_code_in(&read_lock(self, false)?, id)
    }

    /// The lock entry of the code plugin `id` in `lock`, a lock the caller already read, so a
    /// run checks the entry of the lock its catalogue checked and reads no second one.
    ///
    /// # Errors
    /// As [`Self::locked_code`], after the read.
    pub fn locked_code_of(&self, lock: &Lockfile, id: &str) -> Result<LockedPlugin, RunError> {
        locked_code_in(lock, id)
    }

    /// The entry of the plugin `id` in the project's lock, read once, whatever its kind: `None`
    /// when the lock has no such entry. A start compares it with the entry its run checked
    /// before it classifies the kind, so an entry that was removed or turned into a data plugin
    /// reads as a changed lock.
    ///
    /// # Errors
    /// The lock cannot be read or is invalid (`plugins-lock-unreadable`,
    /// `plugins-lock-invalid`).
    pub fn lock_entry(&self, id: &str) -> Result<Option<LockedPlugin>, RunError> {
        let lock = read_lock(self, false)?;
        Ok(id
            .parse::<PluginId>()
            .ok()
            .and_then(|plugin_id| lock.get(&plugin_id).cloned()))
    }

    /// The id of the plugin `id` when the config lists it, as the trust command of a refusal
    /// names it. A plugin that only a listed plugin requires has none.
    #[must_use]
    pub fn configured_id(&self, id: &str) -> Option<&PluginId> {
        self.configured
            .iter()
            .map(|p| &p.id)
            .find(|p| p.as_str() == id)
    }

    /// Whether a run loads the plugin `id`: the config lists it, or a plugin that a run loads
    /// requires it, as the lock records. A plugin that is locked but no longer listed or
    /// required is not loaded, so no route can reach it.
    ///
    /// # Errors
    /// The lock cannot be read.
    pub fn loads(&self, id: &str) -> Result<bool, RunError> {
        let lock = read_lock(self, false)?;
        let mut pending: Vec<&PluginId> = self.configured.iter().map(|p| &p.id).collect();
        let mut seen: BTreeSet<&PluginId> = BTreeSet::new();
        while let Some(next) = pending.pop() {
            if !seen.insert(next) {
                continue;
            }
            if next.as_str() == id {
                return Ok(true);
            }
            pending.extend(lock.get(next).iter().flat_map(|p| &p.requires));
        }
        Ok(false)
    }

    /// The trust state of a loaded code plugin, from the gate that [`Runner::start`] spawns
    /// through: the same trust store, `SLOPVAC_TRUST` hashes, revocation cache and managed
    /// Python launch. Nothing is spawned, so a run can refuse an untrusted or revoked plugin
    /// before it lints anything (plugin-protocol.md, section 1). The digest is the trust hash
    /// of the prepared launch, which [`Runner::start_pinned`] takes as the launch's pin.
    ///
    /// # Errors
    /// `SLOPVAC_TRUST` does not parse (`trust-env-invalid`), the plugin is a managed Python
    /// plugin with no environment for its tree as it is now (`plugin-untrusted`), its
    /// environment cannot be wired (`plugin-spawn-failed`), or the store cannot answer.
    pub fn trust_state(
        &self,
        vp: &VerifiedPlugin,
        spec: PluginSpec,
    ) -> Result<(Digest, TrustState), RunError> {
        let env = self.trusted_hashes()?;
        let (gate, spec) = self.launch_gate(env, vp, spec)?;
        gate.state(vp, &spec)
            .map_err(|e| store_failed(&self.dirs.project_root, &e))
    }

    /// Start a loaded code plugin through the gate that `plugins trust` records against: the
    /// same trust store, `SLOPVAC_TRUST` hashes, revocation cache and managed Python launch. The
    /// gate refuses an untrusted or revoked plugin before anything is spawned.
    ///
    /// # Errors
    /// The refusals of [`Runner::trust_state`] for a managed environment, or
    /// [`Plugin::start`](crate::Plugin::start) failed, under the code of its error. A failure
    /// whose text can carry what the plugin sent keeps its code and shows the withheld sentence
    /// in place of that text.
    pub fn start(
        &self,
        vp: &VerifiedPlugin,
        spec: PluginSpec,
        cfg: &HostConfig,
    ) -> Result<Plugin, RunError> {
        self.start_with(vp, spec, cfg, None)
    }

    /// [`Runner::start`] with the launch pinned to `launch`, the trust hash that
    /// [`Runner::trust_state`] returned for this plugin before the run linted. A prepared launch
    /// that hashes to another value is refused with `plugin-launch-changed` before the spawn.
    ///
    /// # Errors
    /// `plugin-launch-changed`, or the failures of [`Runner::start`].
    pub fn start_pinned(
        &self,
        vp: &VerifiedPlugin,
        spec: PluginSpec,
        cfg: &HostConfig,
        launch: Digest,
    ) -> Result<Plugin, RunError> {
        self.start_with(vp, spec, cfg, Some(launch))
    }

    fn start_with(
        &self,
        vp: &VerifiedPlugin,
        spec: PluginSpec,
        cfg: &HostConfig,
        launch: Option<Digest>,
    ) -> Result<Plugin, RunError> {
        let env = self.trusted_hashes()?;
        let (gate, spec) = self.launch_gate(env, vp, spec)?;
        let gate = match launch {
            Some(launch) => gate.with_expected_launch(&vp.name, launch),
            None => gate,
        };
        Plugin::start(&spec, cfg, &gate).map_err(|e| {
            let code = e.error.slopvac_code();
            let text = if e.error.text_is_host_only() {
                e.error.to_string()
            } else {
                cause::plugin_text_withheld(code)
            };
            RunError::Failed {
                source: Reported::new(code, text),
            }
        })
    }
}

/// Why [`Runner::prepared`] built no gate.
enum Unprepared {
    /// The plugin is a managed Python plugin and `sync` built no environment for its tree as it
    /// is now.
    EnvMissing,
    /// Any other failure: the sentence that says why, or `None` for the withheld sentence of the
    /// caller's code.
    Failed(Option<String>),
}

impl Unprepared {
    /// The text that a refusal under `code` shows for this reason.
    fn text(self, code: &'static str) -> String {
        match self {
            Self::EnvMissing | Self::Failed(None) => withheld(code),
            Self::Failed(Some(text)) => text,
        }
    }
}

/// The lock entry of the code plugin `id` in `lock`.
///
/// # Errors
/// As [`Runner::locked_code`], after the read.
fn locked_code_in(lock: &Lockfile, id: &str) -> Result<LockedPlugin, RunError> {
    match locked_kind(lock, id) {
        None => return Err(RunError::UnknownPlugin { id: line(id) }),
        Some(PluginKind::Data) => return Err(RunError::NotCode { id: line(id) }),
        Some(PluginKind::Code) => {}
    }
    let plugin_id = id
        .parse::<PluginId>()
        .map_err(|_| RunError::UnknownPlugin { id: line(id) })?;
    lock.get(&plugin_id)
        .cloned()
        .ok_or_else(|| RunError::UnknownPlugin { id: line(id) })
}

fn arg(id: &'static str, help: &CliText) -> Arg {
    Arg::new(id).help(render(help)).required(true)
}

fn registry() -> Arg {
    Arg::new("registry")
        .long("registry")
        .value_name("HOST")
        .default_value(DEFAULT_REGISTRY)
        .value_parser(|v: &str| {
            if crate::oci::valid_registry(v) {
                Ok(v.to_owned())
            } else {
                Err(render(&CliText::BadRegistry))
            }
        })
        .help(render(&CliText::ArgRegistry))
}

/// Whether `v` is a namespace `plugins pin` accepts: a lowercase letter, then up to 63
/// lowercase letters, digits or hyphens.
pub(crate) fn valid_namespace(v: &str) -> bool {
    let mut chars = v.chars();
    v.len() <= 64
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A namespace, as [`valid_namespace`].
fn namespace_arg() -> Arg {
    arg("namespace", &CliText::ArgNamespace).value_parser(|v: &str| {
        if valid_namespace(v) {
            Ok(v.to_owned())
        } else {
            Err(render(&CliText::BadNamespace))
        }
    })
}

/// A key fingerprint: 64 lowercase hex digits (threat-model.md, section 5.2).
fn fingerprint_arg(help: &CliText) -> Arg {
    arg("fingerprint", help).value_parser(|v: &str| {
        if v.len() == 64 && v.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            Ok(v.to_owned())
        } else {
            Err(render(&CliText::BadFingerprint))
        }
    })
}

/// A required `--<id> <FILE>` option.
fn file_option(id: &'static str, help: &CliText) -> Arg {
    Arg::new(id)
        .long(id)
        .value_name("FILE")
        .required(true)
        .value_parser(clap::value_parser!(PathBuf))
        .help(render(help))
}

fn path_arg() -> Arg {
    Arg::new("path")
        .value_name("PATH")
        .help(render(&CliText::ArgPath))
}

/// `--index`, of `add` and `search`: one configured index by name.
fn index_arg() -> Arg {
    Arg::new("index")
        .long("index")
        .value_name("NAME")
        .help(render(&CliText::ArgIndex))
}

/// The flag that accepts a lock entry below its provenance floor.
const ALLOW_PROVENANCE_DOWNGRADE: &str = "allow-provenance-downgrade";

/// `--allow-provenance-downgrade`, of `sync`, `trust` and `update` (plugins.md, section 7).
fn allow_provenance_downgrade() -> Arg {
    Arg::new(ALLOW_PROVENANCE_DOWNGRADE)
        .long(ALLOW_PROVENANCE_DOWNGRADE)
        .action(ArgAction::SetTrue)
        .help(render(&CliText::ArgAllowProvenanceDowngrade))
}

/// The `plugins` command group.
#[must_use]
pub fn command() -> Command {
    command_with(|cmd| cmd)
}

/// The `plugins` command group, with `json_args` applied to each subcommand of
/// [`JSON_COMMANDS`] in its place. The binary adds `--format` and its `--json` shorthand there,
/// with the helper that its other commands use.
#[must_use]
pub fn command_with(json_args: impl Fn(Command) -> Command) -> Command {
    let sub = |name: &'static str, about: &CliText| Command::new(name).about(render(about));
    Command::new("plugins")
        .about(render(&CliText::HelpAbout))
        .subcommand(json_args(sub("list", &CliText::HelpList)))
        .subcommand(json_args(
            sub("add", &CliText::HelpAdd)
                .arg(arg("id", &CliText::ArgId))
                .arg(
                    Arg::new("source")
                        .long("source")
                        .value_name("SOURCE")
                        .help(render(&CliText::ArgSource)),
                )
                .arg(
                    Arg::new("version")
                        .long("version")
                        .value_name("REQ")
                        .help(render(&CliText::ArgVersion)),
                )
                .arg(
                    Arg::new("namespace")
                        .long("namespace")
                        .value_name("NAMESPACE")
                        .conflicts_with("source")
                        .help(render(&CliText::ArgAddNamespace)),
                )
                .arg(index_arg().conflicts_with("source")),
        ))
        .subcommand(json_args(
            sub("search", &CliText::HelpSearch)
                .arg(arg("query", &CliText::ArgQuery))
                .arg(index_arg()),
        ))
        .subcommand(json_args(
            sub("sync", &CliText::HelpSync).arg(allow_provenance_downgrade()),
        ))
        .subcommand(sub("status", &CliText::HelpStatus))
        .subcommand(json_args(sub("outdated", &CliText::HelpOutdated)))
        .subcommand(json_args(
            sub("update", &CliText::HelpUpdate)
                .arg(
                    Arg::new("id")
                        .num_args(0..)
                        .action(ArgAction::Append)
                        .help(render(&CliText::ArgIds)),
                )
                .arg(allow_provenance_downgrade()),
        ))
        .subcommand(
            sub("trust", &CliText::HelpTrust)
                .arg(arg("id", &CliText::ArgId))
                .arg(allow_provenance_downgrade()),
        )
        .subcommand(sub("untrust", &CliText::HelpUntrust).arg(arg("id", &CliText::ArgId)))
        .subcommand(
            sub("pin", &CliText::HelpPin)
                .arg(namespace_arg())
                .arg(fingerprint_arg(&CliText::ArgFingerprint))
                .arg(file_option("key", &CliText::ArgKey))
                .arg(registry()),
        )
        .subcommand(
            sub("rotate", &CliText::HelpRotate)
                .arg(namespace_arg())
                .arg(fingerprint_arg(&CliText::ArgNewFingerprint))
                .arg(file_option("statement", &CliText::ArgStatement))
                .arg(file_option("old-signature", &CliText::ArgOldSignature))
                .arg(file_option("new-signature", &CliText::ArgNewSignature))
                .arg(registry()),
        )
        .subcommand(
            sub("new", &CliText::HelpNew)
                .arg(arg("name", &CliText::ArgName))
                .arg(
                    Arg::new("kind")
                        .long("kind")
                        .value_name("KIND")
                        // `code` parses so that `new` refuses it with its own code
                        // (plugins.md, section 8), but help offers only what `new` creates.
                        .value_parser([
                            clap::builder::PossibleValue::new("data"),
                            clap::builder::PossibleValue::new("code").hide(true),
                        ])
                        .default_value("data")
                        .help(render(&CliText::ArgKind)),
                )
                .arg(
                    Arg::new("dir")
                        .long("dir")
                        .value_name("PATH")
                        .value_parser(clap::value_parser!(std::path::PathBuf))
                        .help(render(&CliText::ArgDir)),
                ),
        )
        .subcommand(sub("validate", &CliText::HelpValidate).arg(path_arg()))
        .subcommand(sub("test", &CliText::HelpTest).arg(path_arg()))
        .subcommand(build_command())
        .subcommand(json_args(publish_command()))
}

/// `plugins publish PATH --to oci://HOST/NAMESPACE/NAME --signature FILE`.
fn publish_command() -> Command {
    Command::new("publish")
        .about(render(&CliText::HelpPublish))
        .arg(path_arg())
        .arg(
            Arg::new("to")
                .long("to")
                .value_name("oci://HOST/NAMESPACE/NAME")
                .required(true)
                .help(render(&CliText::ArgPublishTo)),
        )
        .arg(
            Arg::new("signature")
                .long("signature")
                .value_name("FILE")
                .required(true)
                .value_parser(clap::value_parser!(std::path::PathBuf))
                .help(render(&CliText::ArgSignature)),
        )
}

/// `plugins build PATH --to oci://HOST/NAMESPACE/NAME --key-id HEX`.
fn build_command() -> Command {
    Command::new("build")
        .about(render(&CliText::HelpBuild))
        .arg(path_arg())
        .arg(
            Arg::new("to")
                .long("to")
                .value_name("oci://HOST/NAMESPACE/NAME")
                .required(true)
                .help(render(&CliText::ArgTo)),
        )
        .arg(
            Arg::new("key-id")
                .long("key-id")
                .value_name("HEX")
                .required(true)
                .help(render(&CliText::ArgKeyId)),
        )
}

impl RunError {
    /// A failure to set up the group before a subcommand runs, such as a directory that cannot
    /// be resolved. `detail` is one sentence that names a variable or a role and never a value
    /// or a path. It reports `plugins-setup-failed`.
    #[must_use]
    pub fn setup_failed(detail: impl Into<String>) -> Self {
        let detail = line(&detail.into());
        Self::Setup {
            source: Redacted::new(detail.clone()),
            detail,
        }
    }

    /// A trust store or provenance record failure that has no `TrustError` to show. `detail` is
    /// one sentence that names a role and never a value or a path. It reports
    /// `plugins-store-failed`.
    #[must_use]
    pub fn store_failed(detail: impl Into<String>) -> Self {
        let detail = line(&detail.into());
        Self::Store {
            source: Redacted::new(detail.clone()),
            detail,
        }
    }

    /// A trust store failure while the group is set up, such as reading the pinned keys for
    /// the key policy. It reports the code of the failure, or `plugins-store-failed`, with
    /// every path shown as the commands of the group show it, under `project_root`.
    #[must_use]
    pub fn trust_store(project_root: &Path, e: &TrustError) -> Self {
        store_failed(project_root, e)
    }

    /// A refusal of the artifact check of `plugins publish`, reported as `plugins sync` reports
    /// the same refusal of a fetched artifact: a path under `project_root`, and text that can
    /// quote the cached revocation list or the unverified statement withheld behind its code.
    #[must_use]
    pub fn publish_refused(project_root: &Path, e: &VerifyError) -> Self {
        let source = match e {
            VerifyError::Refused(e) => cause::sync(project_root, e),
            // A fixed sentence that names no value.
            VerifyError::Destination => Reported::new(e.code(), e.to_string()),
        };
        Self::Failed { source }
    }

    /// A push failure of `plugins publish` that has no sentence of its own in the binary,
    /// redacted as `plugins sync` redacts a registry failure: its text can quote the Docker
    /// config, such as a helper name that the name check refused, or the registry's answer, so
    /// it is withheld behind `code`. A credential helper that slopvac refused to start keeps its
    /// own code and its text, which names a helper that passed the name check and shows its
    /// directory under the project root.
    #[must_use]
    pub fn push_failed(e: &PushError, code: &'static str) -> Self {
        let typed = match e {
            PushError::Oci(inner) => inner
                .code()
                .map(|own| Reported::new(own, inner.to_string())),
            _ => None,
        };
        Self::Failed {
            source: typed.unwrap_or_else(|| Reported::new(code, withheld(code))),
        }
    }

    /// The code that the failure reports: the code of its cause when it has one. It is the
    /// same code that a lookup through [`Catalog`] gives.
    #[must_use]
    pub fn code(&self) -> &'static str {
        <Self as Catalog>::code(self)
    }

    /// The exit status of a failed command. Every failure of the group is an incomplete run.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        2
    }
}

/// Checks that need no runner, for the binary to call before it reads any store: `pin` and
/// `rotate` of the reserved namespaces `slopvac` and `core` are refused here, so a damaged trust
/// store cannot hide `namespace-reserved`.
///
/// # Errors
/// [`RunError`] with the code `namespace-reserved`.
pub fn preflight(matches: &ArgMatches) -> Result<(), RunError> {
    if let Some(("pin" | "rotate", m)) = matches.subcommand() {
        let (scope, _) = pin_args(m);
        // The refusal names no path, so no project root is needed to show it.
        crate::trust::reject_reserved(&scope).map_err(|e| store_failed(Path::new(""), &e))?;
    }
    Ok(())
}

/// Run the subcommand that `matches` selects, writing its report to `out`. Returns the exit
/// status: 0 when the check passed, 2 when the report shows an incomplete state.
///
/// Without a subcommand it prints the help.
///
/// # Errors
/// A [`RunError`], which exits 2. A subcommand with no implementation in this build fails
/// with `plugins-command-unavailable`.
pub fn run(matches: &ArgMatches, runner: &Runner<'_>, out: &mut dyn Write) -> Result<u8, RunError> {
    let id_of = |m: &ArgMatches| m.get_one::<String>("id").cloned().unwrap_or_default();
    let text = |out| Sink::Text(out);
    match matches.subcommand() {
        Some(("list", _)) => run_list(runner, out),
        Some(("add", m)) => run_add(runner, m, &mut text(out)).map(|(code, _)| code),
        Some(("status", _)) => run_status(runner, out),
        Some(("sync", m)) => run_sync(runner, allow(m), &mut text(out)).map(|(code, _)| code),
        Some(("outdated", _)) => run_outdated(runner, &mut text(out)).map(|(code, _)| code),
        Some(("update", m)) => {
            run_update(runner, &update_ids(m), allow(m), &mut text(out)).map(|(code, _)| code)
        }
        Some(("trust", m)) => run_trust(runner, &id_of(m), allow(m), out),
        Some(("untrust", m)) => run_untrust(runner, &id_of(m), out),
        Some(("pin", m)) => run_pin(runner, m, out),
        Some(("search", m)) => run_search(runner, m, &mut text(out)).map(|(code, _)| code),
        Some(("rotate", m)) => run_rotate(runner, m, out),
        // `new`, `validate`, `test`, `build` and `publish` run in the binary, which loads a
        // plugin together with the core rules and reads the trust store for publish. This
        // library has no loader for plugin files, so here they stay unavailable.
        Some((name, _)) => Err(RunError::NotWired {
            command: render(&CliText::CommandPath {
                name: name.to_owned(),
            }),
        }),
        None => write(out, command().render_help().to_string().as_bytes()).map(|()| 0),
    }
}

/// Whether `m` passes `--allow-provenance-downgrade`.
fn allow(m: &ArgMatches) -> bool {
    m.get_flag(ALLOW_PROVENANCE_DOWNGRADE)
}

/// The ids that `plugins update` names, none for every locked plugin.
fn update_ids(m: &ArgMatches) -> Vec<String> {
    m.get_many::<String>("id")
        .into_iter()
        .flatten()
        .cloned()
        .collect()
}

/// The subcommands that take `--format json` and print the document of [`run_json`]
/// (plugins.md, section 8.1).
pub const JSON_COMMANDS: [&str; 7] = [
    "list", "sync", "add", "update", "outdated", "search", "publish",
];

/// [`run_with_notices`] with `--format json`, for a subcommand of [`JSON_COMMANDS`]: `out` gets
/// one JSON document, [`PluginsOutput`], and nothing else. The notices that the text report
/// prints as `notice[<code>]: <message>` lines, the credential helper notices included, go
/// into the document's `notices`, so no notice stream is needed. A run that fails still prints
/// the document, with the error and the notices raised so far, and returns the same error and
/// exit status as [`run`]. Its error message passes through `redact` first, as the binary's
/// error line does. Any other subcommand runs as [`run`], and so does `publish`, which the
/// binary runs and reports through [`write_publish_json`].
///
/// # Errors
/// As [`run`], and an output failure when the document cannot be written.
pub fn run_json(
    matches: &ArgMatches,
    runner: &Runner<'_>,
    out: &mut dyn Write,
    redact: fn(&str) -> String,
) -> Result<u8, RunError> {
    let Some((command, m)) = matches
        .subcommand()
        .and_then(|(name, m)| Some((CommandName::of(name)?, m)))
    else {
        return run(matches, runner, out);
    };
    let mut notices = Vec::new();
    let sink = &mut Sink::Json(&mut notices);
    let ran = match command {
        CommandName::Sync => {
            run_sync(runner, allow(m), sink).map(|(code, r)| (code, CommandResult::Sync(r)))
        }
        CommandName::Add => run_add(runner, m, sink).map(|(code, r)| (code, CommandResult::Add(r))),
        CommandName::Update => run_update(runner, &update_ids(m), allow(m), sink)
            .map(|(code, r)| (code, CommandResult::Update(r))),
        CommandName::Outdated => {
            run_outdated(runner, sink).map(|(code, r)| (code, CommandResult::Outdated(r)))
        }
        CommandName::Search => {
            run_search(runner, m, sink).map(|(code, r)| (code, CommandResult::Search(r)))
        }
        CommandName::List => run_list_result(runner).map(|r| (0, CommandResult::List(r))),
        CommandName::Publish => return run(matches, runner, out),
    };
    finish_json(command, ran, notices, runner.network, redact, out)
}

/// [`search_command`] with `--format json`: `out` gets the one document of [`run_json`], with
/// the index notices and the credential helper notices in its `notices`. The binary runs
/// `plugins search --format json` here, because it builds no [`Runner`] for it.
///
/// # Errors
/// As [`search_command`], and an output failure when the document cannot be written.
pub fn search_json(
    search: &IndexSearch<'_>,
    m: &ArgMatches,
    out: &mut dyn Write,
    redact: fn(&str) -> String,
) -> Result<u8, RunError> {
    let mut notices = Vec::new();
    let ran = search_reported(search, m, &mut Sink::Json(&mut notices))
        .map(|(code, r)| (code, CommandResult::Search(r)));
    finish_json(
        CommandName::Search,
        ran,
        notices,
        search.network,
        redact,
        out,
    )
}

/// The document of `plugins search --format json` with no index selected: no listing, no
/// notice, exit 0 (plugin-index.md, section 9).
///
/// # Errors
/// An output failure.
pub fn write_empty_search_json(out: &mut dyn Write) -> Result<u8, RunError> {
    write_document(
        out,
        CommandName::Search,
        Ok(CommandResult::Search(SearchResult::default())),
        Vec::new(),
        Network::Offline,
    )
    .map(|()| 0)
}

/// The document of a `plugins publish --format json` run that reached the push through
/// `client`: `ran` is the result, or the code and the message of the failure, already redacted
/// as the binary's error line is. Its notices are the credential helper notices of the push.
///
/// # Errors
/// An output failure.
pub fn write_publish_json(
    client: &Client,
    ran: Result<PublishResult, (KebabName, String)>,
    out: &mut dyn Write,
) -> Result<(), RunError> {
    let mut notices = Vec::new();
    push_helper_fallbacks(&mut notices, Network::Online(client));
    let document = match ran {
        Ok(result) => PluginsOutput::new(
            CommandName::Publish,
            Ok(CommandResult::Publish(result)),
            notices,
        ),
        Err((code, message)) => {
            PluginsOutput::failed(CommandName::Publish, code, message).with_notices(notices)
        }
    };
    write(out, document.to_json().as_bytes())
}

/// The document of a run of `command` that gave `ran` and raised `notices`, written to `out`,
/// with the error message passed through `redact`. Returns the status and the error of `ran`.
fn finish_json(
    command: CommandName,
    ran: Result<(u8, CommandResult), RunError>,
    notices: Vec<Notice>,
    network: Network<'_>,
    redact: fn(&str) -> String,
    out: &mut dyn Write,
) -> Result<u8, RunError> {
    let (status, outcome) = match ran {
        Ok((status, result)) => (Ok(status), Ok(result)),
        Err(e) => {
            let failure = (e.code(), redact(&e.to_string()));
            (Err(e), Err(failure))
        }
    };
    let written = write_document(out, command, outcome, notices, network);
    let status = status?;
    written.map(|()| status)
}

/// One `credential-helper-anonymous` notice onto `notices` for each registry that `network`
/// reached without a login.
fn push_helper_fallbacks(notices: &mut Vec<Notice>, network: Network<'_>) {
    for fallback in helper_fallbacks(network) {
        notices.push(output::notice(
            NoticeLevel::Warning,
            fallback.code(),
            fallback.to_string(),
        ));
    }
}

/// Write the document of `command`: `ran`, then `notices` followed by the credential helper
/// notices of `network`.
fn write_document(
    out: &mut dyn Write,
    command: CommandName,
    ran: Result<CommandResult, (&str, String)>,
    mut notices: Vec<Notice>,
    network: Network<'_>,
) -> Result<(), RunError> {
    push_helper_fallbacks(&mut notices, network);
    write(
        out,
        PluginsOutput::new(command, ran, notices)
            .to_json()
            .as_bytes(),
    )
}

/// Write the document of a run of the subcommand `name` that stopped before it ran, such as on
/// a config that the group cannot use, with the error `code` and `message`. Returns false, and
/// writes nothing, when `name` prints no document.
///
/// # Errors
/// An output failure.
pub fn write_failed_json(
    name: &str,
    code: KebabName,
    message: String,
    out: &mut dyn Write,
) -> Result<bool, RunError> {
    let Some(command) = CommandName::of(name) else {
        return Ok(false);
    };
    write(
        out,
        PluginsOutput::failed(command, code, message)
            .to_json()
            .as_bytes(),
    )
    .map(|()| true)
}

/// [`run`], then one notice line on `notices` for each registry that served a request without
/// a login because its credential helper was refused as untrusted. The notices go to their own
/// writer, so they do not mix with the command's report, and they print whether or not logging
/// is on. They are best-effort: a notice that cannot be written is logged as a `tracing` debug
/// event, and the command's own result and exit status stand.
///
/// # Errors
/// As [`run`].
pub fn run_with_notices(
    matches: &ArgMatches,
    runner: &Runner<'_>,
    out: &mut dyn Write,
    notices: &mut dyn Write,
) -> Result<u8, RunError> {
    let ran = run(matches, runner, out);
    helper_notices(runner.network, notices);
    ran
}

/// [`search_command`], then the credential helper notices of [`run_with_notices`] on
/// `notices`. The binary runs `plugins search` here, because it builds no [`Runner`] for it.
///
/// # Errors
/// As [`search_command`].
pub fn search_with_notices(
    search: &IndexSearch<'_>,
    m: &ArgMatches,
    out: &mut dyn Write,
    notices: &mut dyn Write,
) -> Result<u8, RunError> {
    let ran = search_command(search, m, out);
    helper_notices(search.network, notices);
    ran
}

/// One notice line on `notices` for each registry that `network` reached without a login
/// because its credential helper, found only in an untrusted directory, did not start.
fn helper_notices(network: Network<'_>, notices: &mut dyn Write) {
    for fallback in helper_fallbacks(network) {
        // The fallback text is escaped for one line already, as the refusal error is.
        let notice = CliText::NoticeLine {
            code: fallback.code().to_owned(),
            message: fallback.to_string(),
        };
        if let Err(e) = say(notices, &notice) {
            tracing::debug!(
                code = fallback.code(),
                error = %e,
                "credential helper notice not written"
            );
            break;
        }
    }
}

/// Each registry that `network` reached without a login after its credential helper was
/// refused as untrusted.
fn helper_fallbacks(network: Network<'_>) -> Vec<HelperFallback> {
    match network {
        Network::Online(client) => client.helper_fallbacks(),
        Network::Offline => Vec::new(),
    }
}

/// [`publish::push`](crate::publish::push), then the notices that [`run_with_notices`] writes:
/// one line on `notices` for each registry that served the push without a login because its
/// credential helper was refused as untrusted. The notices print whether the push succeeded
/// or not, and are best-effort in the same way.
///
/// # Errors
/// As [`publish::push`](crate::publish::push).
pub fn push_with_notices(
    client: &Client,
    verified: &Verified,
    notices: &mut dyn Write,
) -> Result<Pushed, PushError> {
    let pushed = crate::publish::push(client, verified);
    helper_notices(Network::Online(client), notices);
    pushed
}

fn write(out: &mut dyn Write, bytes: &[u8]) -> Result<(), RunError> {
    out.write_all(bytes).map_err(|e| RunError::Output {
        detail: e.kind().to_string(),
        source: std::io::Error::from(e.kind()),
    })
}

fn say(out: &mut dyn Write, text: &CliText) -> Result<(), RunError> {
    write(out, format!("{}\n", render(text)).as_bytes())
}

fn notices(out: &mut dyn Write, list: &[RevocationNotice]) -> Result<(), RunError> {
    Sink::Text(out).revocation_notices(list)
}

/// Where a command of [`JSON_COMMANDS`] reports: the text lines for a person, or the notices of
/// the JSON document, whose result the command returns (plugins.md, section 8.1).
enum Sink<'a> {
    Text(&'a mut dyn Write),
    Json(&'a mut Vec<Notice>),
}

impl Sink<'_> {
    /// One line of the text report. The document holds the same fact in its result.
    fn say(&mut self, text: &CliText) -> Result<(), RunError> {
        match self {
            Self::Text(out) => say(&mut **out, text),
            Self::Json(_) => Ok(()),
        }
    }

    /// A notice: a `notice[<code>]: <message>` line, or an entry of the document's notices.
    /// `message` is escaped for one line.
    fn notice(&mut self, level: NoticeLevel, code: &str, message: String) -> Result<(), RunError> {
        match self {
            Self::Text(out) => say(
                &mut **out,
                &CliText::NoticeLine {
                    code: code.to_owned(),
                    message,
                },
            ),
            Self::Json(list) => {
                list.push(output::notice(level, code, message));
                Ok(())
            }
        }
    }

    /// A hint that the text report prints as a plain line, and the document as an info notice
    /// under the code of that line.
    fn hint(&mut self, text: &CliText) -> Result<(), RunError> {
        self.plain_notice(text.code(), render(text))
    }

    /// A line `text` under `code` that the text report prints as it is, and the document as an
    /// info notice.
    fn plain_notice(&mut self, code: &str, text: String) -> Result<(), RunError> {
        match self {
            Self::Text(out) => write(&mut **out, format!("{text}\n").as_bytes()),
            Self::Json(list) => {
                list.push(output::notice(NoticeLevel::Info, code, text));
                Ok(())
            }
        }
    }

    /// One warning notice for each revocation notice in `list`.
    fn revocation_notices(&mut self, list: &[RevocationNotice]) -> Result<(), RunError> {
        for n in list {
            self.notice(NoticeLevel::Warning, n.code(), line(&n.to_string()))?;
        }
        Ok(())
    }

    /// The revocation notices of a run that failed after it collected them. The text report
    /// prints them only once the run completes; the document keeps every notice raised so far.
    fn revocation_notices_of_a_failure(&mut self, list: &[RevocationNotice]) {
        if let Self::Json(_) = self {
            // A notice of the document is a push onto a list, which cannot fail.
            let _ = self.revocation_notices(list);
        }
    }
}

fn read_lock(runner: &Runner<'_>, required: bool) -> Result<Lockfile, RunError> {
    read_project_lock(&runner.dirs.project_root, required).map_err(LockReadError::into_run_error)
}

fn kind_name(kind: PluginKind) -> String {
    kind.as_str().to_owned()
}

/// A provenance floor failure: a refused lock entry keeps `lock-provenance-downgrade`, and a
/// record that cannot be used reports `plugins-store-failed`, with the record named as
/// `<external>/provenance.json` and no text from the file.
fn provenance_failed(e: &ProvenanceError) -> RunError {
    let detail = line(&e.to_string());
    match e {
        ProvenanceError::Downgrade {
            id,
            origin,
            cause: DowngradeCause::InvalidReference,
            ..
        } => RunError::ProvenanceDowngrade {
            detail: line(&crate::messages::provenance::downgrade_invalid_reference(
                id.as_str(),
                origin,
            )),
        },
        ProvenanceError::Downgrade { .. } => RunError::ProvenanceDowngrade { detail },
        _ => RunError::store_failed(detail),
    }
}

/// [`provenance_failed`] for `plugins sync`, whose refusal of a dropped signature or an invalid
/// reference names no flag because the flag cannot accept either.
fn sync_provenance_failed(e: &ProvenanceError) -> RunError {
    match e {
        ProvenanceError::Downgrade { .. } => RunError::ProvenanceDowngrade {
            detail: line(&e.at_sync()),
        },
        _ => provenance_failed(e),
    }
}

/// Why the publication of a `plugins sync` stopped: an install, or a floor that could not be
/// recorded.
enum SyncPublish {
    Sync(SyncError),
    Floor(ProvenanceError),
}

impl From<SyncError> for SyncPublish {
    fn from(e: SyncError) -> Self {
        Self::Sync(e)
    }
}

/// A trust store failure, with every path shown under `root`, the project root. A failure with
/// a code keeps it.
fn store_failed(root: &Path, e: &TrustError) -> RunError {
    match cause::store(root, e) {
        Ok(source) => RunError::Failed { source },
        Err(detail) => RunError::Store {
            source: Redacted::new(detail.clone()),
            detail,
        },
    }
}

/// A revocation failure, with every path shown under the project root.
fn revocation_failed(e: &RevocationError) -> RunError {
    RunError::Failed {
        source: cause::revocation(e),
    }
}

/// Whether `list` names `plugin`: its signing key, or its lock digest unless `in_place` says that
/// its path source is a project directory read in place, the same rule as sync and the load.
fn revoked(plugin: &LockedPlugin, list: &crate::revoke::RevocationList, in_place: bool) -> bool {
    plugin
        .revocable_digest(in_place)
        .is_some_and(|digest| list.revokes_digest(digest.as_str()))
        || plugin
            .signature
            .as_ref()
            .is_some_and(|s| list.revokes_key(s.key_id.as_str()))
}

/// The codes of the messages that carry a withheld sentence in the status and trust commands.
const TRUST_UNKNOWN: &str = "plugins-part-trust-unknown";
const TRUST_INPUTS: &str = "plugins-trust-inputs-failed";

/// The trust state of the code plugin `plugin` for `plugins status`. A directory that the status
/// read in place is built from `inspected`, that read, and is not resolved again. Any other entry
/// is loaded: when that load reads a directory in place, which the inspection did not, the trust
/// state would describe another tree than the install and revocation states, so none is given.
fn trust_part(
    runner: &Runner<'_>,
    env: &[Digest],
    plugin: &LockedPlugin,
    inspected: Option<&InspectedDir>,
) -> Result<CliText, RunError> {
    let id = plugin.id.clone();
    let Some(loader) = runner.loader else {
        return Ok(CliText::PartTrustUnknown {
            why: render(&CliText::WhyNoLoader),
        });
    };
    let result = match inspected {
        Some(inspected) => loader.load_inspected(plugin, inspected),
        None => loader.load(plugin),
    };
    let result = match result {
        // An unreadable trust store is a store failure, never an unknown state.
        Err(LoadError::TrustStore { refusal }) => return Err(RunError::Failed { source: refusal }),
        other => other,
    };
    // A load that read a directory in place where the inspection read none describes another
    // tree. A load that failed may have failed on such a directory, so the path is looked at
    // again, read-only, and a directory there is the same change.
    if inspected.is_none() {
        let changed = match &result {
            Ok((vp, _)) => vp.in_place.is_some(),
            Err(_) => !source_unchanged(&runner.dirs.project_root, plugin, None)?,
        };
        if changed {
            return Ok(CliText::PartSourceChanged);
        }
    }
    let state = result
        .map_err(|_| withheld(TRUST_UNKNOWN))
        .and_then(|(vp, spec)| {
            runner
                .prepared(env, &vp, spec, TRUST_UNKNOWN)
                .map(|(gate, spec)| (gate, vp, spec))
        })
        .and_then(|(gate, vp, spec)| {
            gate.state(&vp, &spec).map(|(_, s)| s).map_err(|e| {
                let detail = store_failed(&runner.dirs.project_root, &e).to_string();
                // A failure of the plugin's own inputs keeps its code, as `trust` reports it.
                match cause::input_code(&e) {
                    Some(code) => render(&CliText::WhyCoded {
                        code: code.to_owned(),
                        detail,
                    }),
                    None => detail,
                }
            })
        });
    Ok(match state {
        Ok(TrustState::Trusted) => CliText::PartTrusted,
        Ok(TrustState::TrustedByEnv) => CliText::PartTrustedEnv,
        Ok(TrustState::Revoked) => CliText::PartTrustRevoked,
        Ok(TrustState::Untrusted { .. }) => CliText::PartUntrusted {
            id: id.as_str().to_owned(),
        },
        Err(why) => CliText::PartTrustUnknown { why },
    })
}

/// Whether the path source of `plugin` still names the tree that the status inspected: the walk
/// from the project root reaches the directory `inspected`, with the device and inode of the
/// handle that the inspection read, or, when the inspection read an archive, no directory. A
/// read-only look at the end of the entry, so a trust state is not given for a tree that another
/// took the place of meanwhile. A source that is not a path is not looked at.
///
/// # Errors
/// `sync-failed` for a source that the walk refuses, as the inspection refuses it.
fn source_unchanged(
    project_root: &Path,
    plugin: &LockedPlugin,
    inspected: Option<&InspectedDir>,
) -> Result<bool, RunError> {
    use cap_std::fs::MetadataExt as _;
    let SourceKind::Path(rel) = plugin.source.kind() else {
        return Ok(true);
    };
    let now = crate::sync::in_place_tree(project_root, &plugin.id, rel).map_err(|e| {
        RunError::Failed {
            source: cause::sync(project_root, &e),
        }
    })?;
    Ok(match (now, inspected) {
        (None, None) => true,
        (Some((_, now)), Some(inspected)) => {
            match (now.dir_metadata(), inspected.opened.dir().dir_metadata()) {
                (Ok(now), Ok(read)) => (now.dev(), now.ino()) == (read.dev(), read.ino()),
                _ => false,
            }
        }
        _ => false,
    })
}

fn state_part(s: &PluginStatus) -> CliText {
    match s.state {
        PluginState::Recorded(_) | PluginState::InPlace(_) => CliText::PartInstalled,
        PluginState::NotInstalled => CliText::PartNotInstalled,
        PluginState::Tampered(_) => CliText::PartChanged,
    }
}

fn statuses(runner: &Runner<'_>, lock: &Lockfile) -> Result<Vec<PluginStatus>, RunError> {
    let store = Store::new(&runner.dirs.data_dir);
    let root = &runner.dirs.project_root;
    match runner.envs {
        Some((envs, manifests)) => status_with_python(&store, envs, manifests, root, lock),
        None => status(&store, root, lock),
    }
    .map_err(|e| RunError::Failed {
        source: cause::sync(&runner.dirs.project_root, &e),
    })
}

fn join(parts: &[CliText]) -> String {
    parts
        .iter()
        .map(|p| render(p))
        .collect::<Vec<_>>()
        .join("; ")
}

fn run_status(runner: &Runner<'_>, out: &mut dyn Write) -> Result<u8, RunError> {
    let lock = read_lock(runner, false)?;
    // A trust state is reported for each plugin, so a bad `SLOPVAC_TRUST` stops the report
    // before the install is read and before it prints a line.
    let env: &[Digest] = if lock.plugins().is_empty() {
        &[]
    } else {
        runner.trusted_hashes()?
    };
    let current = runner
        .revocations
        .cached()
        .map_err(|e| revocation_failed(&e))?;
    let store = Store::new(&runner.dirs.data_dir);
    #[cfg(feature = "test-support")]
    let store = match &runner.status_observer {
        Some(observer) => store.with_read_observer(std::sync::Arc::clone(observer)),
        None => store,
    };
    let mut complete = true;
    let mut lines = Vec::new();
    // Each entry is read, judged and dropped before the next, so the report holds one directory
    // handle at a time. The lines are written once every entry is read, so a failure prints none.
    for read in status_each(&store, runner.envs, &runner.dirs.project_root, &lock) {
        let (s, inspected) = read.map_err(|e| RunError::Failed {
            source: cause::sync(&runner.dirs.project_root, &e),
        })?;
        let Some(plugin) = lock.get(&s.id) else {
            continue;
        };
        let (text, entry_complete) =
            status_line(runner, env, &current.list, plugin, &s, inspected.as_ref())?;
        complete &= entry_complete;
        lines.push(text);
    }
    for text in &lines {
        say(out, text)?;
    }
    notices(out, &current.notices)?;
    Ok(if complete { 0 } else { 2 })
}

/// The status line of the lock entry `plugin`, as `s` and `inspected` read it, and whether the entry
/// is complete: installed, not revoked, its trust read from the inspected tree, and its Python
/// environment present and intact. The tree that the status inspected decides the revocation
/// exemption and the trust state: a later look at the path could find a directory where the
/// inspection read an archive, or none where it read a directory.
fn status_line(
    runner: &Runner<'_>,
    env: &[Digest],
    list: &crate::revoke::RevocationList,
    plugin: &LockedPlugin,
    s: &PluginStatus,
    inspected: Option<&InspectedDir>,
) -> Result<(CliText, bool), RunError> {
    let mut parts = vec![state_part(s)];
    let is_revoked = revoked(plugin, list, inspected.is_some());
    if is_revoked {
        parts.push(CliText::PartRevoked);
    }
    let trust = match plugin.kind {
        PluginKind::Code => trust_part(runner, env, plugin, inspected)?,
        PluginKind::Data if is_revoked => CliText::PartTrustRevoked,
        PluginKind::Data => data_trust_part(runner, env, plugin, inspected),
    };
    // A trust state of a tree that is no longer at the path is stale: the line says the source
    // changed. The look ends every entry, archive or directory, and a source it refuses fails
    // the status. After a look that succeeds, an unknown state claims nothing and stays.
    let unchanged = source_unchanged(&runner.dirs.project_root, plugin, inspected)?;
    let trust = if unchanged
        || matches!(
            trust,
            CliText::PartTrustUnknown { .. } | CliText::PartSourceChanged
        ) {
        trust
    } else {
        CliText::PartSourceChanged
    };
    let source_changed = matches!(trust, CliText::PartSourceChanged);
    parts.push(trust);
    if let Some(hash) = inspected.and_then(|_| in_place_env_hash(plugin)) {
        parts.push(CliText::EnvHash {
            hash: hash.to_string(),
        });
    }
    match &s.python {
        PythonState::NotChecked | PythonState::ManifestUnusable(_) => {}
        PythonState::Verified(_) => parts.push(CliText::PartPythonVerified),
        PythonState::Missing => parts.push(CliText::PartPythonMissing),
        PythonState::Failed(why) => parts.push(CliText::PartPythonFailed { why: line(why) }),
    }
    let complete = s.is_recorded()
        && !is_revoked
        && !source_changed
        && !matches!(
            s.python,
            PythonState::Missing | PythonState::Failed(_) | PythonState::ManifestUnusable(_)
        );
    let mut parts = join(&parts);
    // The manifest's own message is the part: it names the manifest, not an environment.
    if let PythonState::ManifestUnusable(why) = &s.python {
        parts.push_str("; ");
        parts.push_str(&line(why));
    }
    let text = CliText::Line {
        id: line(s.id.as_str()),
        version: s.version.to_string(),
        kind: kind_name(plugin.kind),
        parts,
    };
    Ok((text, complete))
}

/// What `plugins search` needs, and nothing more: no plugin execution policy, so a bad
/// compiled plugins key refuses the default index and still shows the extra indexes
/// (plugin-index.md, section 5.1).
#[non_exhaustive]
pub struct IndexSearch<'a> {
    network: Network<'a>,
    revocations: Option<&'a Revocations>,
    key: Option<IndexKey>,
    indexes: Vec<IndexSpec>,
    index_cache: Option<IndexCache>,
    now: String,
}

impl<'a> IndexSearch<'a> {
    /// A search over `indexes`, in search order. `revocations` is the release-root-backed
    /// source, or `None` when it cannot be set up; `key` is the compiled plugins key, or `None`
    /// when it does not parse. Either `None` refuses the default index only. Without
    /// `index_cache`, the search keeps nothing.
    #[must_use]
    pub fn new(
        network: Network<'a>,
        revocations: Option<&'a Revocations>,
        key: Option<IndexKey>,
        indexes: Vec<IndexSpec>,
        index_cache: Option<IndexCache>,
        now: impl Into<String>,
    ) -> Self {
        Self {
            network,
            revocations,
            key,
            indexes,
            index_cache,
            now: now.into(),
        }
    }
}

/// `plugins search` from its parsed arguments `m`.
///
/// # Errors
/// As [`search_indexes`].
pub fn search_command(
    search: &IndexSearch<'_>,
    m: &ArgMatches,
    out: &mut dyn Write,
) -> Result<u8, RunError> {
    let query = m.get_one::<String>("query").map_or("", String::as_str);
    let index = m.get_one::<String>("index").map(String::as_str);
    search_indexes(search, query, index, out)
}

fn run_search(
    runner: &Runner<'_>,
    m: &ArgMatches,
    sink: &mut Sink<'_>,
) -> Result<(u8, SearchResult), RunError> {
    // The selection comes before the cache, so an unknown `--index` reports `index-unknown`
    // even when the cache is unavailable (plugin-index.md, section 9).
    select_indexes(
        &runner.indexes,
        m.get_one::<String>("index").map(String::as_str),
    )?;
    let search = IndexSearch::new(
        runner.network,
        Some(runner.revocations),
        runner.index_key(),
        runner.indexes.clone(),
        runner.index_cache()?,
        runner.now.clone(),
    );
    search_reported(&search, m, sink)
}

/// [`search_command`] into `sink`, with the listings it found.
fn search_reported(
    search: &IndexSearch<'_>,
    m: &ArgMatches,
    sink: &mut Sink<'_>,
) -> Result<(u8, SearchResult), RunError> {
    let query = m.get_one::<String>("query").map_or("", String::as_str);
    let index = m.get_one::<String>("index").map(String::as_str);
    search_into(search, query, index, sink)
}

/// The indexes a search reads: the one named by `index`, or all of `specs`.
///
/// # Errors
/// `index-unknown` for an `index` that no spec names.
pub fn select_indexes(
    specs: &[IndexSpec],
    index: Option<&str>,
) -> Result<Vec<IndexSpec>, RunError> {
    match index {
        Some(name) => specs
            .iter()
            .find(|s| s.name() == name)
            .cloned()
            .map(|s| vec![s])
            .ok_or_else(|| RunError::IndexUnknown { name: line(name) }),
        None => Ok(specs.to_vec()),
    }
}

/// `plugins search`: read the selected indexes, merge their results and print them, then one
/// notice for each index that could not be read fresh. Exit 2 when any selected index has a
/// notice, because the results cannot show that no plugin is missing (plugin-index.md,
/// section 9). A read's warning, such as `revocation-list-stale` offline, prints after the
/// notices and leaves the exit at 0 (threat-model.md, section 5.3). `index` selects one index
/// by name.
///
/// # Errors
/// `index-unknown` for an `index` that no spec names, `offline-network-needed` when offline
/// and no selected index has a cache, and output failures.
pub fn search_indexes(
    search: &IndexSearch<'_>,
    query: &str,
    index: Option<&str>,
    out: &mut dyn Write,
) -> Result<u8, RunError> {
    search_into(search, query, index, &mut Sink::Text(out)).map(|(code, _)| code)
}

/// [`search_indexes`] into `sink`, with the listings it found.
fn search_into(
    search: &IndexSearch<'_>,
    query: &str,
    index: Option<&str>,
    sink: &mut Sink<'_>,
) -> Result<(u8, SearchResult), RunError> {
    // The selection is checked first, so an unknown `--index` fails on its own error and a
    // search that reads no default index contacts no revocation service. The default index
    // verifies only against a verified revocation list, so a selection that holds it refreshes
    // the list first, as `plugins add` refreshes it. A failed refresh does not stop the
    // search: an unexpired verified list already cached stays in force, and without one the
    // default index gets the notice `index-revocations-unavailable` (plugin-index.md,
    // section 9).
    let selected = select_indexes(&search.indexes, index)?;
    if let Some(revocations) = search.revocations
        && selected.iter().any(IndexSpec::is_default)
        && let Err(e) = refresh_default_revocations(search.network, revocations)
    {
        tracing::warn!(
            code = e.code(),
            "revocation list not refreshed for the search"
        );
    }
    let reads = read_indexes(search, &selected, "plugins search")?;
    let mut result = SearchResult::default();
    for hit in merge_search(&indexes_of(&reads), query, usize::MAX) {
        // Text streams each hit; the document collects it.
        match sink {
            Sink::Text(out) => write(&mut **out, render_merged(&hit, &reads).as_bytes())?,
            Sink::Json(_) => result.listings.push(listing(&hit, &reads)),
        }
    }
    let incomplete = print_notices(sink, &reads)?;
    Ok((u8::from(incomplete) * 2, result))
}

/// A listed source as the document shows it: without user-info, query or fragment, which can
/// carry a credential, and with the commit pin of a Git source, escaped for one line.
fn shown_source(source: &str) -> String {
    let pinned = source.rsplit_once('@').filter(|(_, pin)| {
        source.starts_with("git+") && pin.len() == 40 && pin.bytes().all(|b| b.is_ascii_hexdigit())
    });
    let shown = match pinned {
        Some((url, pin)) => format!("{}@{pin}", crate::oci::redact_url(url)),
        None => crate::oci::redact_url(source),
    };
    line(&shown)
}

/// The listing of `hit` in the document, with each value escaped for one line as the text
/// report escapes it.
fn listing(hit: &MergedHit<'_>, reads: &[IndexRead]) -> SearchListing {
    let e = hit.entry;
    SearchListing {
        namespace: line(&e.namespace),
        id: line(&e.id),
        version: e.version.to_string(),
        kind: e.kind.as_str().to_owned(),
        slopvac_api: e.slopvac_api,
        name: line(&e.name),
        description: line(&e.description),
        source: shown_source(&e.source),
        publisher_key: ListedKey {
            key_id: line(&e.publisher_key.key_id),
            fingerprint: line(&e.publisher_key.fingerprint),
        },
        listed_by: hit
            .listed_by
            .iter()
            .map(|name| ListedBy {
                index: line(name),
                cached_at: reads
                    .iter()
                    .find(|r| r.name() == *name)
                    .and_then(IndexRead::cached_at)
                    .map(line),
            })
            .collect(),
        conflicting: hit.conflicting,
        not_in_default: hit.not_in_default,
    }
}

/// Read `selected`, the indexes of `search` that a command selected, each over its cache, or
/// over an empty scratch cache without a cache directory.
///
/// # Errors
/// `offline-network-needed`, naming `command`, when offline and no selected index has a cache.
fn read_indexes(
    search: &IndexSearch<'_>,
    selected: &[IndexSpec],
    command: &str,
) -> Result<Vec<IndexRead>, RunError> {
    // Only the release-root-backed source makes a verified list. A cache miss, a damaged
    // cache or a source with other roots gives none, and then no default index verifies
    // (plugin-index.md, 5.1). Only the default index checks a list, so a selection without it
    // reads none.
    let revocations = if selected.iter().any(IndexSpec::is_default) {
        search.revocations.and_then(Revocations::verified_cached)
    } else {
        None
    };
    let reads = if let Some(cache) = &search.index_cache {
        IndexReader::new(
            cache,
            search.key.as_ref(),
            revocations.as_ref(),
            &search.now,
        )
        .read_all(selected, &search.network)
    } else {
        // No cache directory: a cache in a fresh scratch directory holds nothing.
        let scratch = tempfile::tempdir().map_err(|e| RunError::Output {
            detail: e.kind().to_string(),
            source: std::io::Error::from(e.kind()),
        })?;
        let cache = IndexCache::new(scratch.path());
        IndexReader::new(
            &cache,
            search.key.as_ref(),
            revocations.as_ref(),
            &search.now,
        )
        .read_all(selected, &search.network)
    };
    // The aggregate refusal only when at least one index is selected and every one lacks a
    // cache; a refused cache prints its own notice. With no index configured, every selected
    // index is read and nothing matches (plugin-index.md, section 9).
    let offline = matches!(search.network, Network::Offline);
    if offline
        && !reads.is_empty()
        && reads
            .iter()
            .all(|r| r.notice() == Some(IndexNotice::OfflineNoCache))
    {
        return Err(RunError::Offline {
            source: UpdateMessage::OfflineNetworkNeeded {
                command: command.to_owned(),
            },
        });
    }
    Ok(reads)
}

/// The name and document of each read that has one, in search order.
fn indexes_of(reads: &[IndexRead]) -> Vec<(&str, &Index)> {
    reads
        .iter()
        .filter_map(|r| Some((r.name(), r.index()?)))
        .collect()
}

/// Print one notice for each read that could not be read fresh, then each read's warning.
/// Returns whether any read has a notice.
fn print_notices(sink: &mut Sink<'_>, reads: &[IndexRead]) -> Result<bool, RunError> {
    let mut incomplete = false;
    for read in reads {
        if let Some(notice) = read.notice() {
            incomplete = true;
            sink.notice(
                NoticeLevel::Warning,
                notice.code(),
                notice_text(notice, read.name()),
            )?;
        }
    }
    let warnings: Vec<RevocationNotice> =
        reads.iter().filter_map(|r| r.warning().cloned()).collect();
    sink.revocation_notices(&warnings)?;
    Ok(incomplete)
}

/// The text of the notice of index `name`. It names the index and never its source.
fn notice_text(notice: IndexNotice, name: &str) -> String {
    let name = name.to_owned();
    match notice {
        IndexNotice::SignatureInvalid => render(&SearchNotice::SignatureInvalid { name }),
        IndexNotice::RevocationsUnavailable => {
            render(&SearchNotice::RevocationsUnavailable { name })
        }
        IndexNotice::KeyRevoked => render(&SearchNotice::KeyRevoked { name }),
        IndexNotice::Rollback => render(&SearchNotice::Rollback { name }),
        IndexNotice::OfflineNoCache => render(&CliText::SearchOfflineIndex { name }),
        _ => render(&SearchNotice::FetchFailed { name }),
    }
}

/// One merged result: the lines of a single-index result, then the indexes that list it, each
/// cached one with the time of its fetch, and the conflict and first-party marks.
fn render_merged(hit: &MergedHit<'_>, reads: &[IndexRead]) -> String {
    let mut text = SearchHit {
        entry: hit.entry,
        score: hit.score,
    }
    .render();
    let names: Vec<String> = hit
        .listed_by
        .iter()
        .map(|name| {
            let cached = reads
                .iter()
                .find(|r| r.name() == *name)
                .and_then(IndexRead::cached_at);
            match cached {
                Some(time) => render(&CliText::SearchCachedName {
                    name: (*name).to_owned(),
                    time: time.to_owned(),
                }),
                None => (*name).to_owned(),
            }
        })
        .collect();
    let mut lines = vec![render(&CliText::SearchListedBy {
        names: names.join(", "),
    })];
    if hit.conflicting {
        lines.push(render(&CliText::SearchConflicting {
            namespace: line(&hit.entry.namespace),
            id: line(&hit.entry.id),
        }));
    }
    if hit.not_in_default {
        lines.push(render(&CliText::SearchNotInDefault {
            name: DEFAULT_INDEX_NAME.to_owned(),
        }));
    }
    for l in lines {
        text.push_str("  ");
        text.push_str(&l);
        text.push('\n');
    }
    text
}

/// The listing and the failure of one plugin: neither when no inventory is wired, the lists when
/// the loader produced them, the failure, with its reason on one line, when it could not.
fn split(
    listed: Option<Result<ListedProvides, ListedFailure>>,
) -> (Option<ListedProvides>, Option<ListedFailure>) {
    match listed {
        None => (None, None),
        Some(Ok(provides)) => (Some(provides), None),
        Some(Err(failure)) => (
            None,
            Some(ListedFailure {
                reason: line(&failure.reason),
                ..failure
            }),
        ),
    }
}

fn run_list_result(runner: &Runner<'_>) -> Result<ListResult, RunError> {
    let lock = read_lock(runner, false)?;
    let mut plugins = Vec::new();
    for s in statuses(runner, &lock)? {
        let Some(plugin) = lock.get(&s.id) else {
            continue;
        };
        let state = match s.state {
            PluginState::Recorded(_) | PluginState::InPlace(_) => ListedState::Installed,
            PluginState::NotInstalled => ListedState::NotInstalled,
            PluginState::Tampered(_) => ListedState::Changed,
        };
        let (provides, provides_failure) = match state {
            ListedState::Installed => split(runner.inventory.map(|i| i.provides(plugin))),
            ListedState::NotInstalled | ListedState::Changed => (None, None),
        };
        plugins.push(ListedPlugin {
            id: line(s.id.as_str()),
            version: s.version.to_string(),
            kind: kind_name(plugin.kind),
            env_hash: matches!(s.state, PluginState::InPlace(_))
                .then(|| in_place_env_hash(plugin))
                .flatten()
                .map(|hash| hash.to_string()),
            state,
            provides,
            provides_failure,
        });
    }
    let not_locked = runner
        .configured
        .iter()
        .filter(|plugin| lock.get(&plugin.id).is_none())
        .map(|plugin| line(plugin.id.as_str()))
        .collect();
    let (provides, provides_failure) = split(runner.inventory.map(Inventory::core));
    Ok(ListResult {
        core: Box::new(ListedCore {
            version: line(&runner.core_version),
            provides,
            provides_failure,
            compat_styles: runner.inventory.map_or_default(Inventory::compat_styles),
        }),
        plugins,
        not_locked,
    })
}

fn run_list(runner: &Runner<'_>, out: &mut dyn Write) -> Result<u8, RunError> {
    let lock = read_lock(runner, false)?;
    say(
        out,
        &CliText::ListCore {
            version: line(&runner.core_version),
        },
    )?;
    let compat = runner.inventory.map_or_default(Inventory::compat_styles);
    if !compat.is_empty() {
        say(
            out,
            &CliText::ListCoreCompat {
                styles: compat.join(", "),
            },
        )?;
    }
    for s in statuses(runner, &lock)? {
        let Some(plugin) = lock.get(&s.id) else {
            continue;
        };
        say(
            out,
            &CliText::Line {
                id: line(s.id.as_str()),
                version: s.version.to_string(),
                kind: kind_name(plugin.kind),
                parts: render(&state_part(&s)),
            },
        )?;
    }
    for plugin in &runner.configured {
        if lock.get(&plugin.id).is_none() {
            say(
                out,
                &CliText::ListNotLocked {
                    id: line(plugin.id.as_str()),
                },
            )?;
        }
    }
    Ok(0)
}

/// The code that the config reports for a value it refuses (config.md, section 1.3.1). `add`
/// refuses the same values with the same code.
const CONFIG_INVALID_VALUE: &str = "config-invalid-value";

/// The checked arguments of `plugins add` and the project config it edits.
struct AddRequest<'r> {
    id: PluginId,
    /// The id as output shows it.
    shown: String,
    source: String,
    /// `source` in the form a lock entry holds: a path is relative to the project root.
    locked_source: Source,
    version: Option<String>,
    range: Option<VersionReq>,
    file: ConfigFile<'r>,
    /// The publisher key of the listing that `source` came from, without `--source`. It is
    /// display-only: it reaches the text of a first-use refusal, never the verification.
    listed_key: Option<PublisherKey>,
}

/// The project config that `plugins add` edits, opened and read once it is known to be a
/// regular file.
struct ConfigFile<'r> {
    /// The file as output shows it.
    shown: String,
    /// The directory that holds it.
    handle: cap_std::fs::Dir,
    /// Its name in that directory.
    name: &'r Path,
    /// Its text.
    before: String,
}

/// The error of a config that `plugins add` cannot read or write, shown as `file`.
fn config_write_failed(file: &str, kind: std::io::ErrorKind) -> RunError {
    RunError::ConfigWrite {
        file: file.to_owned(),
        detail: kind.to_string(),
    }
}

/// Open and read `config`. A link or other non-regular config is refused before anything goes
/// over the network. The write refuses it too.
fn open_config<'r>(config: &'r ProjectConfig, root: &Path) -> Result<ConfigFile<'r>, RunError> {
    let shown = line(&config.display);
    let failed = |kind| config_write_failed(&shown, kind);
    let name = config
        .path
        .file_name()
        .map(Path::new)
        .ok_or_else(|| failed(std::io::ErrorKind::InvalidInput))?;
    let dir = config.path.parent().unwrap_or(root);
    let handle = cap_std::fs::Dir::open_ambient_dir(dir, cap_std::ambient_authority())
        .map_err(|e| failed(e.kind()))?;
    match handle.symlink_metadata(name) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Err(failed(std::io::ErrorKind::InvalidInput)),
        Err(e) => return Err(failed(e.kind())),
    }
    let before = handle.read_to_string(name).map_err(|e| failed(e.kind()))?;
    Ok(ConfigFile {
        shown,
        handle,
        name,
        before,
    })
}

/// The arguments of `plugins add`, checked as the config checks them (config.md, section 1.3.1),
/// against the project config that the entry goes in, which must be a readable regular file.
/// Without `--source`, the source comes from the indexes, after every local check
/// ([`resolve_source`]).
fn add_request<'r>(
    runner: &'r Runner<'_>,
    m: &ArgMatches,
    sink: &mut Sink<'_>,
) -> Result<AddRequest<'r>, RunError> {
    let arg = |name: &str| m.get_one::<String>(name).cloned();
    let invalid = |text: &CliText| RunError::Failed {
        source: Reported::new(CONFIG_INVALID_VALUE, render(text)),
    };
    let version = arg("version");
    let id: PluginId = arg("id")
        .unwrap_or_default()
        .parse()
        .map_err(|_| invalid(&CliText::AddIdInvalid))?;
    if id.as_str() == crate::sign::RESERVED_ID {
        return Err(invalid(&CliText::AddIdReserved));
    }
    let shown = line(id.as_str());
    let config = runner
        .project_config
        .as_ref()
        .ok_or(RunError::AddNoConfig)?;
    if let Some(from) = &config.plugins_from {
        return Err(RunError::AddInherited {
            file: line(from),
            project: line(&config.display),
        });
    }
    if runner.configured.iter().any(|p| p.id == id) {
        return Err(invalid(&CliText::AddIdRepeated { id: shown }));
    }
    let range = match &version {
        Some(text) => Some(
            crate::lock::parse_version_req(text)
                .map_err(|_| invalid(&CliText::AddRangeInvalid { id: shown.clone() }))?,
        ),
        None => None,
    };
    let root = &runner.dirs.project_root;
    let file = open_config(config, root)?;
    let (source, listed_key) = if let Some(source) = arg("source") {
        (source, None)
    } else {
        let (source, key) = resolve_source(runner, m, &id, &shown, sink)?;
        (source, Some(key))
    };
    let parsed = ConfiguredSource::parse(&source, root, config.path.parent().unwrap_or(root))
        .map_err(|_| invalid(&CliText::AddSourceInvalid { id: shown.clone() }))?;
    let ConfiguredSource::Named(locked_source) = parsed else {
        return Err(RunError::AddSourceUnsupported { id: shown });
    };
    if let SourceKind::Path(rel) = locked_source.kind()
        && holds_config_or_lock(root, &config.path, rel)
    {
        return Err(RunError::AddSourceUnsupported { id: shown });
    }
    Ok(AddRequest {
        id,
        shown,
        source,
        locked_source,
        version,
        range,
        file,
        listed_key,
    })
}

/// True when the path source `rel` under `root` holds the config file `config` or the lock
/// destination. Add writes both after it hashes the source, so a directory that holds either
/// would no longer have the tree hash that its lock entry pins. Links are resolved where the
/// paths exist.
fn holds_config_or_lock(root: &Path, config: &Path, rel: &str) -> bool {
    let resolved =
        |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| slopvac_fs::lexical_normalize(p));
    let dir = resolved(&root.join(rel));
    let lock = Path::new(crate::update::LOCK_PATH);
    let lock_dir = lock
        .parent()
        .map_or_else(|| resolved(root), |d| resolved(&root.join(d)));
    let lock = lock_dir.join(lock.file_name().unwrap_or_default());
    resolved(config).starts_with(&dir) || lock.starts_with(&dir)
}

/// The source of plugin `id` (shown as `shown`), with the publisher key that it lists, from the
/// one listing of it in the indexes that `--index` selects, in the namespace of `--namespace` when given (plugins.md, section 8). It
/// prints the notices of the read, the conflicting listings, and the one listing when it is a
/// first-party listing that the default index does not list. The document of `--format json`
/// leaves the listing lines out, and holds the first-party listing as the warning notice
/// `plugins-add-not-in-default`. Offline, or with no index selected, it reads no index.
///
/// # Errors
/// `offline-network-needed` offline, `index-unknown`, the setup failure when the directory of
/// the index cache is unknown, the revocation codes of `plugins update`
/// when the revocation list cannot be refreshed, `plugins-add-index-incomplete` when a
/// selected index has a notice, `plugins-add-not-listed`, `plugins-add-namespace-ambiguous`,
/// `plugins-add-listing-conflict`, and output failures.
fn resolve_source(
    runner: &Runner<'_>,
    m: &ArgMatches,
    id: &PluginId,
    shown: &str,
    sink: &mut Sink<'_>,
) -> Result<(String, PublisherKey), RunError> {
    const COMMAND: &str = "plugins add";
    if matches!(runner.network, Network::Offline) {
        return Err(RunError::Offline {
            source: UpdateMessage::OfflineNetworkNeeded {
                command: COMMAND.to_owned(),
            },
        });
    }
    let index = m.get_one::<String>("index").map(String::as_str);
    let selected = select_indexes(&runner.indexes, index)?;
    let not_listed = || {
        render(&CliText::AddNotListed {
            id: shown.to_owned(),
        })
    };
    // With no index selected, nothing can list the id: refuse before any refresh or read.
    if selected.is_empty() {
        return Err(RunError::AddNotListed {
            detail: not_listed(),
        });
    }
    let cache = runner.index_cache()?;
    // The default index verifies only against a verified revocation list, so the list is
    // refreshed first, as `plugins update` refreshes it, and a fresh machine needs no earlier
    // `plugins sync` (plugins.md, section 8).
    refresh_default_revocations(runner.network, runner.revocations)?;
    let search = IndexSearch::new(
        runner.network,
        Some(runner.revocations),
        runner.index_key(),
        runner.indexes.clone(),
        cache,
        runner.now.clone(),
    );
    let reads = read_indexes(&search, &selected, COMMAND)?;
    if print_notices(sink, &reads)? {
        return Err(RunError::AddIndexIncomplete {
            id: shown.to_owned(),
        });
    }
    let indexes = indexes_of(&reads);
    let listed = listings_for_id(&indexes, id.as_str());
    let quoted = |names: BTreeSet<&str>| {
        let names: Vec<String> = names
            .into_iter()
            .map(|n| format!("`{}`", line(n)))
            .collect();
        names.join(", ")
    };
    let all: BTreeSet<&str> = listed.iter().map(|h| h.entry.namespace.as_str()).collect();
    let namespace = m.get_one::<String>("namespace");
    let hits: Vec<&MergedHit<'_>> = listed
        .iter()
        .filter(|h| namespace.is_none_or(|ns| h.entry.namespace == *ns))
        .collect();
    let Some(hit) = hits.first() else {
        let detail = match namespace {
            Some(ns) if !all.is_empty() => render(&CliText::AddNotListedInNamespace {
                id: shown.to_owned(),
                namespace: line(ns),
                namespaces: quoted(all),
            }),
            _ => not_listed(),
        };
        return Err(RunError::AddNotListed { detail });
    };
    if all.len() > 1 && namespace.is_none() {
        return Err(RunError::AddNamespaceAmbiguous {
            id: shown.to_owned(),
            namespaces: quoted(all),
        });
    }
    if hits.len() > 1 {
        if let Sink::Text(out) = sink {
            for hit in &hits {
                write(&mut **out, render_merged(hit, &reads).as_bytes())?;
            }
        }
        return Err(RunError::AddListingConflict {
            namespace: line(&hit.entry.namespace),
            id: shown.to_owned(),
        });
    }
    if hit.not_in_default {
        match sink {
            Sink::Text(out) => write(&mut **out, render_merged(hit, &reads).as_bytes())?,
            Sink::Json(_) => {
                let notice = AddNotice::NotInDefault {
                    namespace: line(&hit.entry.namespace),
                    id: shown.to_owned(),
                    name: DEFAULT_INDEX_NAME.to_owned(),
                };
                sink.notice(NoticeLevel::Warning, notice.code(), render(&notice))?;
            }
        }
    }
    Ok((hit.entry.source.clone(), hit.entry.publisher_key.clone()))
}

/// Online, fetch, verify and cache the revocation list for the commands that read the default
/// index (`plugins search` and `plugins add`); offline it does nothing. The list is public and signed like the index, so the login goes first, and
/// only a 401 or 403 answer to a token request that carried the login earns one anonymous retry. If the retry
/// fails too, the original failure is reported.
///
/// # Errors
/// A refresh failure, under the code that `plugins update` reports for it.
fn refresh_default_revocations(
    network: Network<'_>,
    revocations: &Revocations,
) -> Result<(), RunError> {
    let Network::Online(client) = network else {
        return Ok(());
    };
    match revocations.refresh(client) {
        Ok(_) => Ok(()),
        Err(first @ RevocationError::Fetch(OciError::LoginDenied(_))) => revocations
            .refresh(&client.without_login())
            .map(drop)
            .map_err(|_| revocation_failed(&first)),
        Err(e) => Err(revocation_failed(&e)),
    }
}

/// `plugins add`: append one `[[plugins]]` entry to the project config, lock the newest version
/// that it allows, and install it. The rest of the config file stays as it was. The version is
/// resolved and verified as `update` does it, and installed as `sync` installs it. It records
/// no trust.
fn run_add(
    runner: &Runner<'_>,
    m: &ArgMatches,
    sink: &mut Sink<'_>,
) -> Result<(u8, AddResult), RunError> {
    let AddRequest {
        id,
        shown,
        source,
        locked_source,
        version,
        range,
        file:
            ConfigFile {
                shown: file,
                handle,
                name,
                before,
            },
        listed_key,
    } = add_request(runner, m, sink)?;
    let root = &runner.dirs.project_root;
    let failed = |kind| config_write_failed(&file, kind);
    let append = |req: Option<&str>| {
        let entry = crate::add::NewEntry {
            id: id.as_str(),
            source: &source,
            version: req,
        };
        crate::add::append_entry(&before, entry).map_err(|e| match e {
            crate::add::AppendError::NotAList => RunError::Failed {
                source: Reported::new(
                    CONFIG_INVALID_VALUE,
                    render(&CliText::AddNotAList { file: file.clone() }),
                ),
            },
            crate::add::AppendError::NotToml => failed(std::io::ErrorKind::InvalidData),
        })
    };
    // Refuse a file that cannot take the entry before anything goes over the network.
    append(version.as_deref())?;

    let store = Store::new(&runner.dirs.data_dir);
    #[cfg(feature = "test-support")]
    let store = match &runner.add_store {
        Some(hook) => hook(store),
        None => store,
    };
    let mut written: Option<(String, String)> = None;
    let provenance = runner.provenance_store();
    let mut raised = Vec::new();
    let added = updater(runner, &store, &provenance, false).add(
        root,
        &id,
        &locked_source,
        range.as_ref(),
        &syncer(runner, &store),
        &mut raised,
        |entry| {
            let req = version
                .clone()
                .unwrap_or_else(|| format!("^{}", entry.version));
            let after = append(Some(&req))?;
            replace_config(&handle, name, &before, &after).map_err(failed)?;
            written = Some((after, req));
            Ok(())
        },
    );
    let added = match added {
        Ok(added) => added,
        Err(e) => {
            sink.revocation_notices_of_a_failure(&raised);
            // When the config and the lock are both written, they stay together and the failure
            // is reported: a later `plugins sync` installs the entry and completes its floor.
            // Otherwise the lock write failed after the config was written: put the config back,
            // so the project is as it was. A file changed since then is left alone.
            if !matches!(e, AddError::Committed(_))
                && let Some((after, _)) = &written
            {
                let _ = replace_config(&handle, name, after, &before);
            }
            return Err(add_failed(
                root,
                e,
                shown,
                runner.policy,
                listed_key.as_ref(),
            ));
        }
    };
    let req = written.map_or_default(|(_, req)| req);
    let version = added.entry.version.to_string();
    sink.say(&CliText::AddAdded {
        id: shown.clone(),
        file: file.clone(),
        req: line(&req),
        version: version.clone(),
    })?;
    sink.revocation_notices(&raised)?;
    let (status, installed) = add_install(runner, &store, added, &raised, &shown, sink)?;
    Ok((
        status,
        AddResult {
            id: shown,
            file,
            version_requirement: line(&req),
            version,
            plugins: installed.plugins,
        },
    ))
}

/// The error of a `plugins add` that locked nothing, or whose cleanup after the lock write
/// failed, for plugin `shown`, verified against `policy`, whose source came from a listing of
/// `listed_key` when one is given. `add` takes no flag that accepts a downgrade, so its floor
/// refusal names none.
fn add_failed(
    root: &Path,
    e: AddError<RunError>,
    shown: String,
    policy: &KeyPolicy,
    listed_key: Option<&PublisherKey>,
) -> RunError {
    match e {
        AddError::Commit(e) => e,
        AddError::Run(UpdateError::Provenance(ProvenanceError::Downgrade {
            id,
            origin,
            cause: DowngradeCause::Changed | DowngradeCause::SignatureDropped,
            ..
        })) => RunError::ProvenanceDowngrade {
            detail: line(&crate::messages::provenance::add_downgrade(
                id.as_str(),
                &origin,
            )),
        },
        AddError::Run(UpdateError::Provenance(p))
        | AddError::Committed(UpdateError::Provenance(p)) => provenance_failed(&p),
        AddError::Run(e) | AddError::Committed(e) => RunError::Failed {
            source: cause::update(root, &e),
        },
        AddError::Refused(e) => RunError::Failed {
            source: cause::add_refusal(root, &e, policy, listed_key),
        },
        AddError::NoVersion => RunError::AddNoVersion { id: shown },
    }
}

/// Installs the entry that `add` locked, alone, as `sync` installs a lock, from the git tree
/// that add fetched or the archive tree that its check staged, when it holds one. The sync's revocation notices that `said` holds were
/// already reported and are not repeated. A failure leaves the config and the lock written,
/// and `plugins sync` finishes the install.
fn add_install(
    runner: &Runner<'_>,
    store: &Store,
    added: Added,
    said: &[RevocationNotice],
    shown: &str,
    sink: &mut Sink<'_>,
) -> Result<(u8, SyncResult), RunError> {
    let Added { entry, fetched } = added;
    let kind = entry.kind;
    let lock = Lockfile::new(vec![entry]).map_err(|e| RunError::Failed {
        source: Reported::new("sync-failed", e.to_string()),
    })?;
    let unsaid = |list: &mut Vec<RevocationNotice>| list.retain(|n| !said.contains(n));
    let mut raised = Vec::new();
    let mut report = syncer(runner, store)
        .sync_noting(&lock, &mut raised, fetched)
        .map_err(|e| {
            unsaid(&mut raised);
            sink.revocation_notices_of_a_failure(&raised);
            RunError::Failed {
                source: cause::sync_first_use(&runner.dirs.project_root, &e, runner.policy),
            }
        })?;
    unsaid(&mut report.notices);
    let installed = say_sync(sink, &report)?;
    if kind == PluginKind::Code {
        sink.hint(&CliText::AddTrustNeeded {
            id: shown.to_owned(),
        })?;
    }
    Ok((0, installed))
}

/// Replaces the config `name` in `dir` with `after`, only while it still holds `before`, so an
/// edit made in between is never lost.
fn replace_config(
    dir: &cap_std::fs::Dir,
    name: &Path,
    before: &str,
    after: &str,
) -> Result<(), std::io::ErrorKind> {
    let unchanged =
        |d: &cap_std::fs::Dir, n: &std::ffi::OsStr| d.read_to_string(n).map(|now| now == before);
    slopvac_fs::write_atomic_if(
        dir,
        name,
        after.as_bytes(),
        slopvac_fs::WriteOptions::new(),
        unchanged,
    )
    .map_err(|e| {
        std::error::Error::source(&e)
            .and_then(|s| s.downcast_ref::<std::io::Error>())
            .map_or(std::io::ErrorKind::Other, std::io::Error::kind)
    })
}

/// The updater that `update` and `add` resolve with, checking and recording the provenance
/// floors in `provenance` (plugins.md, section 7).
fn updater<'r>(
    runner: &'r Runner<'_>,
    store: &'r Store,
    provenance: &'r ProvenanceStore,
    allow_downgrade: bool,
) -> Updater<'r> {
    let updater = Updater::new(store, runner.network, runner.policy, runner.revocations)
        .with_provenance_floor(provenance, allow_downgrade);
    #[cfg(feature = "test-support")]
    let updater = match runner.host_api {
        Some(api) => updater.with_host_api(api),
        None => updater,
    };
    #[cfg(feature = "test-support")]
    let updater = if runner.lock_write_fault {
        updater.with_lock_write_fault()
    } else {
        updater
    };
    updater
}

/// The syncer that `sync` and `add` install with.
fn syncer<'r>(runner: &'r Runner<'_>, store: &'r Store) -> Syncer<'r> {
    let syncer = Syncer::new(
        store,
        runner.network,
        runner.policy,
        &runner.dirs.project_root,
        runner.revocations,
    );
    let syncer = match runner.python {
        Some(python) => syncer.with_python(python),
        None => syncer,
    };
    #[cfg(feature = "test-support")]
    let syncer = match &runner.git {
        Some((launcher, from, to)) => syncer
            .with_launcher(crate::launch::Launcher::Program(launcher.clone()))
            .with_git_rewrite_for_tests(from, to),
        None => syncer,
    };
    syncer
}

/// One line per installed plugin, then the revocation notices. Returns the same facts.
fn say_sync(sink: &mut Sink<'_>, report: &SyncReport) -> Result<SyncResult, RunError> {
    let mut result = SyncResult::default();
    for p in &report.plugins {
        let (text, change) = match p.change {
            Change::Installed => (CliText::ChangeInstalled, SyncChange::Installed),
            Change::Unchanged => (CliText::ChangeUnchanged, SyncChange::Unchanged),
            Change::Reinstalled => (CliText::ChangeReinstalled, SyncChange::Reinstalled),
            Change::InPlace => (CliText::ChangeInPlace, SyncChange::InPlace),
        };
        let id = line(p.id.as_str());
        let version = p.version.to_string();
        sink.say(&CliText::SyncLine {
            id: id.clone(),
            version: version.clone(),
            change: render(&text),
        })?;
        if p.repaired {
            sink.say(&CliText::SyncRepaired { id: id.clone() })?;
        }
        result.plugins.push(SyncedPlugin {
            id,
            version,
            change,
            repaired: p.repaired,
        });
    }
    sink.revocation_notices(&report.notices)?;
    Ok(result)
}

/// Call `f` with the key of the data plugin `plugin`'s trust hash: a project directory that its
/// path source names, found by the walk from `root`, and the lock's digest for any other source.
/// The lock's digest of a directory is never read (plugins.md, section 7).
fn with_data_key<T>(
    root: &Path,
    plugin: &LockedPlugin,
    f: impl FnOnce(&DataKey<'_>) -> T,
) -> Result<T, SyncError> {
    if let SourceKind::Path(rel) = plugin.source.kind()
        && let Some((dir, opened)) = crate::sync::in_place_tree(root, &plugin.id, rel)?
    {
        return Ok(f(&DataKey::InPlace {
            rel,
            dir: &dir,
            opened: &opened,
        }));
    }
    Ok(f(&DataKey::Locked(plugin.digest.as_str())))
}

/// One notice for each data plugin of `lock` whose content hash has no trust record, so the
/// user learns at sync, not at the first lint, that `plugins trust` is the next step. A store
/// or a `SLOPVAC_TRUST` that cannot answer adds no notice: `plugins status` reports it.
fn say_untrusted_data(
    runner: &Runner<'_>,
    lock: &Lockfile,
    sink: &mut Sink<'_>,
) -> Result<(), RunError> {
    let env = runner.trusted_hashes().unwrap_or_default();
    let store = runner.trust_store();
    for plugin in lock.plugins().iter().filter(|p| p.kind == PluginKind::Data) {
        let state = with_data_key(&runner.dirs.project_root, plugin, |key| {
            crate::trust::data_state(&store, env, plugin.id.as_str(), key)
        });
        if let Ok(Ok((_, TrustState::Untrusted { .. }))) = state {
            let text = CliText::SyncUntrusted {
                id: line(plugin.id.as_str()),
            };
            sink.plain_notice(Catalog::code(&text), render(&text))?;
        }
    }
    Ok(())
}

/// A notice for each plugin that `report` used in place and whose entry in `lock` still holds a
/// content digest from an earlier lock. The digest is ignored, and the next `plugins add` of the
/// entry drops it. It reads the report, not the path: what sync did is what it says.
fn say_ignored_path_digests(
    report: &SyncReport,
    lock: &Lockfile,
    sink: &mut Sink<'_>,
) -> Result<(), RunError> {
    for p in report
        .plugins
        .iter()
        .filter(|p| p.change == Change::InPlace)
    {
        if lock
            .plugins()
            .iter()
            .any(|plugin| plugin.id == p.id && !plugin.pins_path_only())
        {
            let text = CliText::SyncPathDigestIgnored {
                id: line(p.id.as_str()),
            };
            sink.notice(NoticeLevel::Warning, Catalog::code(&text), render(&text))?;
        }
    }
    Ok(())
}

fn run_sync(
    runner: &Runner<'_>,
    allow_downgrade: bool,
    sink: &mut Sink<'_>,
) -> Result<(u8, SyncResult), RunError> {
    let lock = read_lock(runner, runner.locked)?;
    if runner.locked {
        // CI runs from the lock, so a lock that the config has outgrown is a failure
        // (policies.md, 1.4): a configured id with no lock entry, a lock entry that nothing
        // configured needs, a configured source that names another source, or a locked
        // version outside the configured requirement. It reads the config and the lock only,
        // before any fetch; the digests are checked by the sync that follows.
        let configured: Vec<PluginId> = runner.configured.iter().map(|p| p.id.clone()).collect();
        let mut drift = config_drift(&lock, &configured);
        let entries = entry_drift(&lock, &runner.configured);
        drift.source_differs = entries.source_differs;
        drift.out_of_range = entries.out_of_range;
        if !drift.is_empty() {
            return Err(RunError::Failed {
                source: cause::config_lock_drift(drift),
            });
        }
    }
    let root = &runner.dirs.project_root;
    // The guard is held from the check through the install to the record, so a concurrent
    // sync, trust or update cannot move the floor in between. Before any fetch: an entry below
    // its floor installs nothing, and a record that cannot be used stops the sync even when the
    // flag waives the floor.
    let mut held = runner
        .provenance_store()
        .hold()
        .map_err(|e| sync_provenance_failed(&e))?;
    held.check(root, lock.plugins(), allow_downgrade)
        .map_err(|e| sync_provenance_failed(&e))?;
    let store = Store::new(&runner.dirs.data_dir);
    // The revocation notices, once the sync has collected them, for a failure after that.
    let mut raised = Vec::new();
    let syncer = syncer(runner, &store);
    let failed = |sink: &mut Sink<'_>, raised: &[RevocationNotice], e: &SyncError| {
        sink.revocation_notices_of_a_failure(raised);
        RunError::Failed {
            source: cause::sync_first_use(&runner.dirs.project_root, e, runner.policy),
        }
    };
    let prepared = syncer
        .prepare(&lock, &mut raised, None)
        .map_err(|e| failed(sink, &raised, &e))?;
    // A rotation that returned after the policy snapshot takes effect before anything is
    // recorded or published, and none can return until the trees are (threat model 5.3).
    let pins = runner.hold_live_pins(lock.plugins()).inspect_err(|_| {
        sink.revocation_notices_of_a_failure(&raised);
    })?;
    // The preparation verified the signature of every OCI entry, so each one sets its floor.
    // Entry by entry, an id with no floor gets it once the install's checks of the entry pass
    // and before the install publishes its tree, so no install is visible without a floor
    // (threat model K15) and an entry that the install refuses leaves no floor. The floor that
    // an id has moves only once its new entry is installed: until then the previous floor
    // refuses a moved entry at load, and a sync that fails or stops first leaves the floor as it
    // was.
    let published = prepared.publish(|plugin, step| {
        match step {
            PublishStep::Installing => held.establish(root, plugin),
            PublishStep::Installed => held.record(root, [plugin], allow_downgrade, false),
        }
        .map_err(SyncPublish::Floor)
    });
    let report = published.map_err(|e| match e {
        SyncPublish::Sync(e) => failed(sink, &raised, &e),
        SyncPublish::Floor(e) => {
            sink.revocation_notices_of_a_failure(&raised);
            sync_provenance_failed(&e)
        }
    })?;
    drop(pins);
    drop(held);
    let result = say_sync(sink, &report)?;
    say_ignored_path_digests(&report, &lock, sink)?;
    say_untrusted_data(runner, &lock, sink)?;
    Ok((0, result))
}

fn run_outdated(
    runner: &Runner<'_>,
    sink: &mut Sink<'_>,
) -> Result<(u8, OutdatedResult), RunError> {
    let Network::Online(client) = runner.network else {
        return Err(RunError::Offline {
            source: UpdateMessage::OfflineNetworkNeeded {
                command: "plugins outdated".to_owned(),
            },
        });
    };
    let lock = read_lock(runner, false)?;
    let ranges = runner.ranges();
    let listed = list_candidates(client, &lock, &ranges, |_| true, LISTING_BUDGET_BYTES);
    let outdated = lock_outdated(&lock, &ranges, &listed.available);
    // The newest stable version that the range of `o` does not allow. The text report keeps
    // its own lines, which name any newest stable version other than the update.
    let outside = |o: &OutdatedLockedPlugin| {
        o.newest.clone().filter(|v| {
            Some(v) != o.update.as_ref() && !ranges.get(&o.id).is_some_and(|r| r.matches(v))
        })
    };
    match sink {
        Sink::Text(_) => {
            for (code, text) in coded_update_notices(&lock, &ranges, &listed.available) {
                sink.plain_notice(code, text)?;
            }
        }
        Sink::Json(_) => {
            for o in &outdated {
                for (code, text) in plugin_notices(o, outside(o).as_ref()) {
                    sink.plain_notice(code, text)?;
                }
            }
        }
    }
    let mut result = OutdatedResult::default();
    for (id, e) in &listed.results {
        let reported = cause::sync(&runner.dirs.project_root, e);
        let (id, reason) = (line(id.as_str()), reported.to_string());
        sink.say(&CliText::OutdatedFailed {
            id: id.clone(),
            reason: reason.clone(),
        })?;
        result.failed.push(OutdatedFailure {
            id,
            code: output::code(reported.code()),
            reason,
        });
    }
    result.plugins = outdated
        .iter()
        .map(|o| OutdatedPlugin {
            id: line(o.id.as_str()),
            outside_range: outside(o).map(|v| v.to_string()),
            update: o.update.as_ref().map(ToString::to_string),
            locked: o.locked.to_string(),
        })
        .collect();
    Ok((u8::from(!listed.results.is_empty()) * 2, result))
}

fn run_update(
    runner: &Runner<'_>,
    only: &[String],
    allow_downgrade: bool,
    sink: &mut Sink<'_>,
) -> Result<(u8, UpdateResult), RunError> {
    let mut ids = Vec::with_capacity(only.len());
    for text in only {
        ids.push(
            text.parse::<PluginId>()
                .map_err(|_| RunError::UnknownPlugin { id: line(text) })?,
        );
    }
    let ranges = runner.ranges();
    let store = Store::new(&runner.dirs.data_dir);
    let provenance = runner.provenance_store();
    let mut result = UpdateResult::default();
    // The revocation notices, once the update has collected them, for a failure after that.
    let mut collected = Vec::new();
    // The trust store's lock, held from the pin check before the lock write until the update
    // returns, so no rotation lands in between.
    let mut pins = None;
    let ran = updater(runner, &store, &provenance, allow_downgrade).update_then(
        &runner.dirs.project_root,
        &ranges,
        &ids,
        |report| {
            collected.clone_from(&report.notices);
            pins = runner.hold_live_pins(&report.moved)?;
            result.declaration_changes = say_declaration_changes(runner, report, sink)?;
            Ok(())
        },
    );
    drop(pins);
    let report = match ran {
        Ok(report) => report,
        Err(e) => {
            sink.revocation_notices_of_a_failure(&collected);
            return Err(match e {
                UpdateFailure::BeforeWrite(e) => e,
                UpdateFailure::Run(UpdateError::Provenance(p)) => provenance_failed(&p),
                UpdateFailure::Run(e) => RunError::Failed {
                    source: cause::update(&runner.dirs.project_root, &e),
                },
            });
        }
    };
    for p in &report.plugins {
        let entry = say_update(sink, &runner.dirs.project_root, p)?;
        result.updates.push(entry);
    }
    sink.revocation_notices(&report.notices)?;
    Ok((report.exit_code(), result))
}

/// The lines of one plugin that `update` considered. Returns the same facts.
fn say_update(
    sink: &mut Sink<'_>,
    project_root: &Path,
    p: &crate::update::PluginUpdate,
) -> Result<UpdatedPlugin, RunError> {
    let id = line(p.id.as_str());
    let locked = p.locked.to_string();
    let mut entry = UpdatedPlugin {
        id: id.clone(),
        locked: locked.clone(),
        outcome: UpdateOutcome::Unchanged,
        to: None,
        refused: None,
        api_change: None,
        requires_added: Vec::new(),
        requires_removed: Vec::new(),
        outside_range: None,
    };
    let text = match &p.outcome {
        Outcome::Updated { to } => {
            entry.outcome = UpdateOutcome::Updated;
            entry.to = Some(to.to_string());
            CliText::UpdateUpdated {
                id: id.clone(),
                from: locked,
                to: to.to_string(),
            }
        }
        Outcome::Unchanged => CliText::UpdateUnchanged {
            id: id.clone(),
            version: locked,
        },
        Outcome::Refused(e) => {
            entry.outcome = UpdateOutcome::Refused;
            entry.refused = Some(e.code().to_owned());
            // A refusal keeps its stable code. The catalog text follows it when the typed cause
            // names no path, so a field-named mismatch keeps its field.
            let code = e.code().to_owned();
            match cause::update_refusal_detail(project_root, e) {
                Some(detail) => CliText::UpdateRefusedDetail {
                    id: id.clone(),
                    code,
                    detail,
                },
                None => CliText::UpdateRefused {
                    id: id.clone(),
                    code,
                },
            }
        }
    };
    sink.say(&text)?;
    if let Some((from, to)) = p.api_change {
        entry.api_change = Some(output::ApiChange { from, to });
        sink.say(&CliText::UpdateApiChanged {
            id: id.clone(),
            from,
            to,
        })?;
    }
    if let Some(change) = &p.requires_change {
        let shown =
            |ids: &[PluginId]| -> Vec<String> { ids.iter().map(|id| line(id.as_str())).collect() };
        entry.requires_added = shown(&change.added);
        entry.requires_removed = shown(&change.removed);
        let list = |ids: &[String]| {
            let ids: Vec<String> = ids.iter().map(|id| format!("`{id}`")).collect();
            ids.join(", ")
        };
        let (added, removed) = (&entry.requires_added, &entry.requires_removed);
        let text = match (added.is_empty(), removed.is_empty()) {
            (false, true) => CliText::UpdateRequiresAdded {
                id: id.clone(),
                added: list(added),
            },
            (true, false) => CliText::UpdateRequiresDropped {
                id: id.clone(),
                removed: list(removed),
            },
            _ => CliText::UpdateRequiresChanged {
                id: id.clone(),
                added: list(added),
                removed: list(removed),
            },
        };
        sink.say(&text)?;
    }
    if let Some(v) = &p.outside_range {
        entry.outside_range = Some(v.to_string());
        sink.say(&CliText::UpdateOutsideRange {
            id,
            version: v.to_string(),
        })?;
    }
    Ok(entry)
}

/// For each code plugin that `report` moves, one line per difference of its new declaration
/// from the most recent trusted record of its id, in the trust gate's wording
/// ([`TrustStore::declaration_changes`]). A plugin with no trusted record has no lines. Update
/// runs this before it writes the lock, so a store that slopvac cannot read stops the run and
/// leaves the lock as it was. Returns the same differences.
fn say_declaration_changes(
    runner: &Runner<'_>,
    report: &UpdateReport,
    sink: &mut Sink<'_>,
) -> Result<Vec<DeclarationChange>, RunError> {
    let store = runner.trust_store();
    let mut said = Vec::new();
    for p in &report.plugins {
        let (Outcome::Updated { to }, Some(declaration)) = (&p.outcome, &p.declaration) else {
            continue;
        };
        let changes = store
            .declaration_changes(p.id.as_str(), declaration)
            .map_err(|e| store_failed(&runner.dirs.project_root, &e))?;
        for change in changes.unwrap_or_default() {
            let (id, version) = (line(p.id.as_str()), to.to_string());
            sink.say(&CliText::UpdateDeclarationChanged {
                id: id.clone(),
                version: version.clone(),
                change: change.clone(),
            })?;
            said.push(DeclarationChange {
                id,
                version,
                change,
            });
        }
    }
    Ok(said)
}

/// The locked kind of `id`, or `None` when the lock does not hold it.
fn locked_kind(lock: &Lockfile, id: &str) -> Option<PluginKind> {
    lock.plugins()
        .iter()
        .find(|p| p.id.as_str() == id)
        .map(|p| p.kind)
}

fn run_trust(
    runner: &Runner<'_>,
    id: &str,
    allow_downgrade: bool,
    out: &mut dyn Write,
) -> Result<u8, RunError> {
    let lock = read_lock(runner, false)?;
    if locked_kind(&lock, id) == Some(PluginKind::Data) {
        run_trust_data(runner, &lock, id, allow_downgrade, out)
    } else {
        run_trust_code(runner, &lock, id, allow_downgrade, out)
    }
}

/// The refusal that `plugins trust` reports for a load that did not give a plugin.
fn load_refusal(id: &str, e: LoadError) -> RunError {
    match e {
        // The sentence names the plugin from the locked entry that was loaded, never an id that
        // the loader supplies.
        LoadError::StoreUnreadable { .. } => RunError::Failed {
            source: Reported::new(
                "plugin-store-unreadable",
                render(&CliText::LoadStoreUnreadable { id: line(id) }),
            ),
        },
        LoadError::TrustStore { refusal } => RunError::Failed { source: refusal },
        LoadError::ManifestMismatch { field, .. } => RunError::Failed {
            source: Reported::new(
                "plugin-manifest-mismatch",
                render(&CliText::LoadManifestMismatch {
                    id: line(id),
                    field: field.to_owned(),
                }),
            ),
        },
        _ => RunError::TrustInputs {
            id: line(id),
            detail: line(&withheld(TRUST_INPUTS)),
        },
    }
}

/// The refusal of a project directory read in place: the withheld detail of
/// [`load_refusal`] becomes the `plugins validate` command for the path of the lock entry, run
/// from the project root, which names no path outside the project and reports what the load
/// refused. The path is escaped for a terminal first and then quoted as one shell word after
/// `--`, so the quoting survives display and a pasted command reads back any path without a
/// control character: one with a space, an apostrophe or a leading `-` included.
fn in_place_refusal(id: &str, plugin: &LockedPlugin, refusal: RunError) -> RunError {
    match (refusal, plugin.source.kind()) {
        // A path that display rewrites (`##[`) would paste as another path: name no command.
        (RunError::TrustInputs { .. }, SourceKind::Path(rel)) if line(rel) == *rel => {
            RunError::TrustInputs {
                id: line(id),
                detail: render(&CliText::WhyInPlaceRefused {
                    path: pasted_word(rel),
                }),
            }
        }
        (refusal, _) => refusal,
    }
}

/// `word` quoted as one shell word with no backslash for an apostrophe: the escaping of
/// stderr in a GitHub workflow doubles each backslash, which would break `'\''`.
fn pasted_word(word: &str) -> String {
    if word.contains('\'') {
        format!("'{}'", word.replace('\'', "'\"'\"'"))
    } else {
        slopvac_sanitize::shell_word(word)
    }
}

/// `plugins trust` for the code plugin `id` of `lock`.
fn run_trust_code(
    runner: &Runner<'_>,
    lock: &Lockfile,
    id: &str,
    allow_downgrade: bool,
    out: &mut dyn Write,
) -> Result<u8, RunError> {
    // One snapshot: this entry is checked against the revocation list and the signature, it is
    // what the loader loads, and its source is what the output reports.
    // The guard is held until trust is recorded, so no other command moves the floor of this
    // entry in between.
    let (plugin, _floor) = runner.locked_code_above_floor(lock, id, allow_downgrade)?;
    let plugin = &plugin;
    let env = runner.trusted_hashes()?;
    let refused = |detail: String| RunError::TrustInputs {
        id: line(id),
        detail: line(&detail),
    };
    let loader = runner
        .loader
        .ok_or_else(|| refused(render(&CliText::WhyNoLoader)))?;
    // The locked digest and signing key come first: a path or git source has no manifest
    // digest or key id in the loader's plugin, so the list can name it only through the lock.
    let current = runner
        .revocations
        .cached()
        .map_err(|e| revocation_failed(&e))?;
    notices(out, &current.notices)?;
    // The signing key, and the digest of a source that is never read in place, come first. A
    // path source's digest is matched once the load shows which tree it read.
    if revoked(plugin, &current.list, true) {
        return Err(RunError::Revoked { id: line(id) });
    }
    // The cache is not trusted (threat model E8), so the signature is checked again, from the
    // cached files only, before a person's trust is recorded for what they hold.
    let store = Store::new(&runner.dirs.data_dir);
    let verify_cached = |policy: &KeyPolicy| {
        Syncer::new(
            &store,
            Network::Offline,
            policy,
            &runner.dirs.project_root,
            runner.revocations,
        )
        .verify_cached_signature(plugin)
        .map_err(|e| {
            // A statement or signature file that is gone is a missing signature, as at load.
            let e = crate::sync::missing_signature_file(e);
            let reported = cause::sync(&runner.dirs.project_root, &e);
            match e {
                // A cached file that is not what its name says is an input that `trust` cannot
                // use: the command reports it under its own code, as for a tree that differs.
                SyncError::DigestMismatch { .. } => refused(reported.to_string()),
                _ => RunError::Failed { source: reported },
            }
        })
    };
    // A signature refusal of the load is reported as the load gives it, with its code and its
    // next step. A cached file that is not what its name says is reported first, as for a key
    // with a pin, because the cache is not trusted.
    let load = match loader.load(plugin) {
        Err(LoadError::KeyRefused { refusal }) => {
            if let Err(e @ RunError::TrustInputs { .. }) = verify_cached(runner.policy) {
                return Err(e);
            }
            return Err(RunError::Failed { source: refusal });
        }
        load => load,
    };
    // A project directory, whose entry pins its path alone, is diagnosed by `plugins validate`
    // as a data plugin's is; any other tree keeps the withheld detail.
    let (vp, spec) = load.map_err(|e| match load_refusal(id, e) {
        refusal if plugin.pins_path_only() => in_place_refusal(id, plugin, refusal),
        refusal => refusal,
    })?;
    // Only the directory that this load read in place is exempt; an archive it read is not.
    if revoked(plugin, &current.list, vp.in_place.is_some()) {
        return Err(RunError::Revoked { id: line(id) });
    }
    // Checked first against the run's policy, so this refusal comes before one of the inputs
    // below; the check that decides is the one under the store's lock.
    verify_cached(runner.policy)?;
    let (gate, spec) = runner
        .prepared(env, &vp, spec, TRUST_INPUTS)
        .map_err(refused)?;
    let (_, state) = gate
        .state(&vp, &spec)
        .map_err(|e| store_failed(&runner.dirs.project_root, &e))?;
    if state == TrustState::Revoked {
        return Err(RunError::Revoked { id: line(id) });
    }
    // The signature is checked again against the pins as they are now, under the store's lock,
    // which is held through the record. So a rotation that returned after the check above
    // refuses the trust here, and one that starts now waits until the record is written: no
    // approval is left for a signature that the new pin does not verify (threat model E8).
    let pins = runner
        .trust_store()
        .hold_pins()
        .map_err(|e| store_failed(&runner.dirs.project_root, &e))?;
    let live = KeyPolicy {
        pinned: pins.pinned().clone(),
        ..runner.policy.clone()
    };
    let signer = verify_cached(&live)?;
    #[cfg(feature = "test-support")]
    if let Some(hook) = &runner.trust_hooks.checked {
        hook();
    }
    let record = gate
        .record_trust_held(&pins, &vp, &spec, &runner.now)
        .map_err(|e| store_failed(&runner.dirs.project_root, &e))?;
    drop(pins);
    say_trusted_code(out, runner, plugin, id, record.hash, signer)
}

/// The success output of `plugins trust` for the code plugin `id` of `plugin`: its trust hash
/// `hash`, where its bytes came from and the key id `signer` of its signature, if any.
fn say_trusted_code(
    out: &mut dyn Write,
    runner: &Runner<'_>,
    plugin: &LockedPlugin,
    id: &str,
    hash: String,
    signer: Option<String>,
) -> Result<u8, RunError> {
    say(out, &CliText::Trusted { id: line(id), hash })?;
    let (kind, source) = provenance(&runner.dirs.project_root, plugin);
    say(
        out,
        &match signer {
            Some(key_id) => CliText::TrustedSigned {
                kind,
                origin: source,
                key_id: line(&key_id),
            },
            None => CliText::TrustedUnsigned {
                kind,
                origin: source,
            },
        },
    )?;
    say(out, &CliText::TrustNotContainment)?;
    Ok(0)
}

/// `plugins trust` for the data plugin `id`: record its trust hash, which covers the digest the
/// lock pins, or for a project directory its location (plugins.md, section 8). It records once
/// the installed tree still matches the lock, the provenance floor holds and the revocation list
/// does not name it (plugins.md, section 7). A data plugin runs no code, so no launch is loaded
/// or hashed.
fn run_trust_data(
    runner: &Runner<'_>,
    lock: &Lockfile,
    id: &str,
    allow_downgrade: bool,
    out: &mut dyn Write,
) -> Result<u8, RunError> {
    let plugin = lock
        .plugins()
        .iter()
        .find(|p| p.id.as_str() == id)
        .cloned()
        .ok_or_else(|| RunError::UnknownPlugin { id: line(id) })?;
    // The guard is held until trust is recorded, so no other command moves the floor.
    let held = runner
        .provenance_store()
        .hold()
        .map_err(|e| provenance_failed(&e))?;
    held.check(&runner.dirs.project_root, [&plugin], allow_downgrade)
        .map_err(|e| provenance_failed(&e))?;
    let current = runner
        .revocations
        .cached()
        .map_err(|e| revocation_failed(&e))?;
    notices(out, &current.notices)?;
    // A path source's digest is matched once the tree below shows whether it is read in place.
    if revoked(&plugin, &current.list, true) {
        return Err(RunError::Revoked { id: line(id) });
    }
    // Only this plugin is checked, and against the lock: the tree a load reads must hash to what
    // the lock pins, from the cached archive or the project directory, never from a store
    // record (threat model E8). Trust that a load cannot verify is not recorded.
    let tree = verify_data_tree(runner, &plugin)?;
    // Only a directory opened in place is exempt; a path source read from an archive is not.
    if revoked(&plugin, &current.list, tree.opened.is_some()) {
        return Err(RunError::Revoked { id: line(id) });
    }
    // A project directory read in place pins no content, so what the store would record is a
    // location whatever the tree holds: the tree is checked as a load checks it first, so no
    // trust is recorded for a manifest the load refuses (cli.md, `plugins trust`).
    if tree.hash.is_none() {
        let loader = runner.loader.ok_or_else(|| RunError::TrustInputs {
            id: line(id),
            detail: render(&CliText::WhyNoLoader),
        })?;
        loader
            .check_data(&plugin, &tree)
            .map_err(|e| in_place_refusal(id, &plugin, load_refusal(id, e)))?;
    }
    // The signature is checked as a load checks it, from the cached files and the pins as they
    // are now, so an entry that no pinned key verifies gets no approval (threat model E8). The
    // store's lock is held from that check to the record, so a rotation that returns in
    // between cannot leave an approval that its new pin does not verify. A directory read in
    // place, the only tree checked above, has no signature, so the order of the two checks
    // decides no refusal.
    let pins = runner
        .trust_store()
        .hold_pins()
        .map_err(|e| store_failed(&runner.dirs.project_root, &e))?;
    verify_data_signature(runner, &plugin, &pins)?;
    #[cfg(feature = "test-support")]
    if let Some(hook) = &runner.trust_hooks.checked {
        hook();
    }
    let (kind, source) = provenance(&runner.dirs.project_root, &plugin);
    let record = pins
        .record_data(
            plugin.id.as_str(),
            &plugin.version.to_string(),
            &format!("{kind}:{source}"),
            &DataKey::of(&plugin, &tree),
            &runner.now,
        )
        .map_err(|e| store_failed(&runner.dirs.project_root, &e))?;
    drop(pins);
    drop(held);
    say(
        out,
        &CliText::Trusted {
            id: line(id),
            hash: record.hash,
        },
    )?;
    if let Some(hash) = DataKey::of(&plugin, &tree).portable_env_hash(plugin.id.as_str()) {
        say(
            out,
            &CliText::EnvHash {
                hash: hash.to_string(),
            },
        )?;
    }
    say(
        out,
        &match &plugin.signature {
            Some(signature) => CliText::TrustedSigned {
                kind,
                origin: source,
                key_id: line(signature.key_id.as_str()),
            },
            None => CliText::TrustedUnsigned {
                kind,
                origin: source,
            },
        },
    )?;
    Ok(0)
}

/// Check the signature of the data plugin `plugin` as a load checks it
/// ([`crate::sync::verified_signer`]), against the pins that `pins` read under the store's lock:
/// an OCI entry needs a signature that a key pinned for its pair, or the compiled key of the
/// first-party namespace, verifies from the cached files. Any other source has no signature to
/// check.
///
/// # Errors
/// The load's signature refusal with its own code, such as `signature-invalid` or
/// `sync-unsigned`. `plugins-trust-inputs` when a cached file is not what its name says, and
/// the sync failure when the store cannot be read.
fn verify_data_signature(
    runner: &Runner<'_>,
    plugin: &LockedPlugin,
    pins: &crate::trust::HeldPins,
) -> Result<(), RunError> {
    let store = Store::new(&runner.dirs.data_dir);
    let live = KeyPolicy {
        pinned: pins.pinned().clone(),
        ..runner.policy.clone()
    };
    match crate::sync::verified_signer(plugin, &store, &live) {
        Ok(_) => Ok(()),
        Err(
            e @ (SyncError::Unsigned { .. }
            | SyncError::Sign { .. }
            | SyncError::SignatureDiffersFromLock { .. }),
        ) => Err(RunError::Failed {
            source: cause::load_signature(&e),
        }),
        Err(e @ SyncError::DigestMismatch { .. }) => Err(RunError::TrustInputs {
            id: line(plugin.id.as_str()),
            detail: line(&cause::sync(&runner.dirs.project_root, &e).to_string()),
        }),
        Err(e) => Err(RunError::Failed {
            source: cause::sync(&runner.dirs.project_root, &e),
        }),
    }
}

/// The namespace of the OCI source of `plugin`, or an empty one for a source that is not OCI or
/// does not parse.
fn namespace_of(plugin: &LockedPlugin) -> String {
    let SourceKind::Oci(text) = plugin.source.kind() else {
        return String::new();
    };
    crate::oci::Reference::parse(text.strip_prefix("oci://").unwrap_or(text)).map_or_else(
        |_| String::new(),
        |r| {
            r.repository
                .split('/')
                .next()
                .unwrap_or_default()
                .to_owned()
        },
    )
}

/// Check that the installed tree of the data plugin `plugin` is the one the lock pins, as a load
/// checks it: [`Store::installed_tree`] resolves the tree and its hash from the lock and the
/// cached archive, and the tree must hash to it.
///
/// # Errors
/// `plugins-trust-inputs` when the tree or its archive is missing or hashes to something else;
/// the sync failure when the store cannot be read.
fn verify_data_tree(
    runner: &Runner<'_>,
    plugin: &LockedPlugin,
) -> Result<crate::sync::VerifiedTree, RunError> {
    let root = &runner.dirs.project_root;
    let not_installed = || RunError::TrustInputs {
        id: line(plugin.id.as_str()),
        detail: render(&CliText::WhyNotInstalled),
    };
    let failed = |e: &SyncError| RunError::Failed {
        source: cause::sync(root, e),
    };
    let store = Store::new(&runner.dirs.data_dir);
    let tree = match store.installed_tree(root, plugin, crate::extract::Limits::default()) {
        Ok(Some(tree)) => tree,
        Ok(None) | Err(SyncError::DigestMismatch { .. }) => return Err(not_installed()),
        Err(e) => return Err(failed(&e)),
    };
    // A directory read in place has no hash to match: the loader's check reads it once, under
    // the load's cap.
    if tree.hash.is_none() {
        return Ok(tree);
    }
    match tree.hash_capturing(crate::pyenv::MANIFEST_FILE) {
        Ok((hash, _)) if tree.holds(&hash) => Ok(tree),
        Ok(_) => Err(not_installed()),
        Err(source) => Err(failed(&SyncError::Extract {
            id: plugin.id.clone(),
            source,
        })),
    }
}

/// The portable `SLOPVAC_TRUST` hash of the data plugin `plugin` from a path source, for a caller
/// that found its project directory read in place (policies.md, section 1.6). `None` for a code
/// plugin or any other source, whose `SLOPVAC_TRUST` value is the hash `plugins trust` records.
fn in_place_env_hash(plugin: &LockedPlugin) -> Option<Digest> {
    match (plugin.kind, plugin.source.kind()) {
        (PluginKind::Data, SourceKind::Path(rel)) => Some(crate::trust::data_env_hash_in_place(
            plugin.id.as_str(),
            rel,
        )),
        _ => None,
    }
}

/// The trust state of the data plugin `plugin`, for `plugins status`: its trust hash named in `env`
/// or recorded in the store. The key comes from the tree that the status read: a directory read in
/// place, `inspected`, is keyed on its location through the handle the inspection opened, and the
/// path is not resolved again.
fn data_trust_part(
    runner: &Runner<'_>,
    env: &[Digest],
    plugin: &LockedPlugin,
    inspected: Option<&InspectedDir>,
) -> CliText {
    let store = runner.trust_store();
    let key = match (inspected, plugin.source.kind()) {
        (Some(inspected), SourceKind::Path(rel)) => DataKey::InPlace {
            rel,
            dir: &inspected.dir,
            opened: inspected.opened.dir(),
        },
        _ => DataKey::Locked(plugin.digest.as_str()),
    };
    match crate::trust::data_state(&store, env, plugin.id.as_str(), &key) {
        Ok((_, TrustState::Trusted)) => CliText::PartTrusted,
        Ok((_, TrustState::TrustedByEnv)) => CliText::PartTrustedEnv,
        Ok((_, TrustState::Revoked)) => CliText::PartTrustRevoked,
        Ok((_, TrustState::Untrusted { .. })) => CliText::PartUntrusted {
            id: plugin.id.as_str().to_owned(),
        },
        Err(e) => CliText::PartTrustUnknown {
            why: store_failed(&runner.dirs.project_root, &e).to_string(),
        },
    }
}

/// The kind and the redacted source of a lock entry (policies, section 1.7): no user-info, no
/// query or fragment, and a project path shown relative to the project root.
fn provenance(project_root: &Path, plugin: &LockedPlugin) -> (String, String) {
    let kind = plugin.source.kind();
    let source = match kind {
        SourceKind::Oci(text) | SourceKind::Archive(text) => crate::oci::redact_url(text),
        SourceKind::Git { url, commit } => format!("{}@{commit}", crate::oci::redact_url(url)),
        SourceKind::Path(rel) => display_under_root(&project_root.join(rel), project_root),
    };
    (kind.name().to_owned(), line(&source))
}

/// The pair of registry host and namespace, and the fingerprint, that `pin` or `rotate` names.
/// The argument parser has checked each one.
fn pin_args(m: &ArgMatches) -> (PinScope, String) {
    let text = |id: &str| m.get_one::<String>(id).cloned().unwrap_or_default();
    (
        PinScope::new(&text("registry"), &text("namespace")),
        text("fingerprint"),
    )
}

fn path_of<'m>(m: &'m ArgMatches, id: &str) -> &'m Path {
    m.get_one::<PathBuf>(id)
        .map_or(Path::new(""), PathBuf::as_path)
}

/// `plugins pin`: pin the key in `--key` for one registry host and namespace. Reads local
/// files only.
fn run_pin(runner: &Runner<'_>, m: &ArgMatches, out: &mut dyn Write) -> Result<u8, RunError> {
    let (scope, fingerprint) = pin_args(m);
    let key = path_of(m, "key");
    let shown = display_under_root(key, &runner.dirs.project_root);
    let pin = runner
        .trust_store()
        .pin_key_file(&scope, &fingerprint, key, &shown, &runner.now)
        .map_err(|e| store_failed(&runner.dirs.project_root, &e))?;
    say(
        out,
        &CliText::Pinned {
            fingerprint: pin.fingerprint,
            namespace: line(scope.namespace()),
            registry: line(scope.registry()),
        },
    )?;
    Ok(0)
}

/// `plugins rotate`: replace a pin with the new key of a rotation statement that the pinned
/// key and the new key both sign. Reads local files and the cached revocation list only.
fn run_rotate(runner: &Runner<'_>, m: &ArgMatches, out: &mut dyn Write) -> Result<u8, RunError> {
    let (scope, fingerprint) = pin_args(m);
    let root = &runner.dirs.project_root;
    let (statement, old_signature, new_signature) = (
        path_of(m, "statement"),
        path_of(m, "old-signature"),
        path_of(m, "new-signature"),
    );
    let shown = [statement, old_signature, new_signature].map(|p| display_under_root(p, root));
    let files = RotationFiles {
        statement: NamedFile {
            path: statement,
            shown: &shown[0],
        },
        old_signature: NamedFile {
            path: old_signature,
            shown: &shown[1],
        },
        new_signature: NamedFile {
            path: new_signature,
            shown: &shown[2],
        },
    };
    let rotated = runner
        .trust_store()
        .rotate_key_files(
            &scope,
            &fingerprint,
            &files,
            runner.revocations,
            &runner.now,
        )
        .map_err(|e| store_failed(&runner.dirs.project_root, &e))?;
    notices(out, &rotated.notices)?;
    say(
        out,
        &CliText::Rotated {
            namespace: line(scope.namespace()),
            registry: line(scope.registry()),
            old: rotated.old_fingerprint,
            new: rotated.pin.fingerprint,
        },
    )?;
    Ok(0)
}

fn run_untrust(runner: &Runner<'_>, id: &str, out: &mut dyn Write) -> Result<u8, RunError> {
    let store = runner.trust_store();
    let hashes: Vec<String> = store
        .records()
        .map_err(|e| store_failed(&runner.dirs.project_root, &e))?
        .into_iter()
        .filter(|r| r.name == id)
        .map(|r| r.hash)
        .collect();
    if hashes.is_empty() {
        return Err(RunError::NotTrusted { id: line(id) });
    }
    for hash in hashes {
        // The parser's text quotes the hash from the file, so the refusal keeps a fixed reason.
        let digest = Digest::parse(&hash).map_err(|_| {
            store_failed(
                &runner.dirs.project_root,
                &TrustError::Corrupt {
                    path: runner.dirs.state_dir.join("trust.json").into(),
                    why: TrustPhrase::StoreRecordHash.as_static().into(),
                    not_json: false,
                },
            )
        })?;
        store
            .forget(&digest)
            .map_err(|e| store_failed(&runner.dirs.project_root, &e))?;
    }
    say(out, &CliText::Untrusted { id: line(id) })?;
    Ok(0)
}
