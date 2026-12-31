//! Load the plugins that the config lists from the lock and the store.
//!
//! The config decides which plugins load (threat model X6). The lock pins each one. The load
//! derives the trusted tree hash from the lock and the cached archive (`Store::verified_tree`),
//! hashes the installed tree again and compares the two before the loader reads a file.
//! A code plugin loads only when the caller's [`TrustQuery`] trusts that installation. The
//! trust check runs before any parsing past the manifest, compiling, registering or budget
//! charge, but not before the integrity pass reads the files from disk.
//! A plugin the lock lacks, a tree that is absent or differs from its digest, an extension API
//! this build does not implement, a code plugin without trust and a `requires` loop each stop
//! the run. So does a plugin that the cached revocation list names, and a cached list that
//! cannot be used.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use semver::Version;
use slopvac_model::{ApiVersion, PluginId};
use slopvac_plugins::extract::{ExecSource, ExtractError, Limits as ExtractLimits, TreeHash};
#[cfg(feature = "test-support")]
use slopvac_plugins::extract::{
    tree_hash_capturing_files_observed, tree_hash_keeping_small_observed,
};
use slopvac_plugins::lock::{
    LockedPlugin, Lockfile, PluginId as LockPluginId, PluginKind as LockKind,
};
use slopvac_plugins::provenance::{ProvenanceError, ProvenanceStore};
use slopvac_plugins::revoke::Revocations;
use slopvac_plugins::sign::{KeyPolicy, PinScope, PublicKey, RESERVED_ID};
#[cfg(feature = "test-support")]
use slopvac_plugins::sync::OpenedDir;
use slopvac_plugins::sync::{Store, SyncError, VerifiedTree};
use slopvac_plugins::{PluginError, Reported, RunError};
use slopvac_rules::RuleSet;

use crate::messages::PackMessage;
use crate::plugin::LoadFor;
use crate::source::MemorySource;
use crate::source_cause::SourceCause;
use crate::{
    Budget, Limits, LoadedPlugin, Manifest, PluginKind, PluginLoadError, Plugins, Source,
    to_lock_id,
};

/// What a test hangs on the hash pass of a load: called for each file right after it is read.
#[cfg(feature = "test-support")]
type HashObserver<'a> = &'a mut dyn FnMut(&str, &Path);

/// The callback behind a [`HashObserver`], whatever the borrow that reaches it.
#[cfg(feature = "test-support")]
type Observer<'a> = dyn FnMut(&str, &Path) + 'a;

/// Most bytes of the tree of one data plugin a load keeps in memory (policies.md, section 1.9).
const PLUGIN_TREE_CAP: u64 = 32 << 20;

/// The largest file of a code plugin a load keeps in memory: the largest cap of any file the
/// loader reads, the rule-file cap. A larger file, such as the plugin's program, is hashed as a
/// stream and only its name is kept.
const CODE_FILE_CAP: u64 = slopvac_rules::MAX_RULE_FILE_BYTES;

/// Why the synced plugins did not load. Every text comes from the message catalog.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SyncedError {
    /// A plugin's files break the contract, or a budget is crossed.
    #[error(transparent)]
    Plugin(#[from] PluginLoadError),
    /// The config or a `requires` list names a plugin that the lock does not pin (X6).
    #[error("{}", PackMessage::NotLocked { id: String::from(.id) })]
    NotLocked {
        /// The plugin id.
        id: String,
    },
    /// The lock pins the plugin but the store has no tree for it.
    #[error("{}", PackMessage::NotInstalled { id: String::from(.id) })]
    NotInstalled {
        /// The plugin id.
        id: String,
    },
    /// The OCI source of a signed entry does not parse. Sync parses the source before it
    /// fetches anything, so it installed nothing: the text and the code are those of
    /// [`Self::NotInstalled`], and the source keeps the kind of the parse failure only.
    #[error("{}", PackMessage::NotInstalled { id: String::from(.id) })]
    SourceUnparsed {
        /// The plugin id.
        id: String,
        /// The kind of the parse failure.
        #[source]
        cause: SourceCause,
    },
    /// The stored tree differs from the lock digest. The run exits 2.
    #[error("{}", PackMessage::Tampered { id: String::from(.id) })]
    Tampered {
        /// The plugin id.
        id: String,
    },
    /// The stored tree is over the number of bytes a load keeps in memory. The tree is not
    /// known to be damaged.
    #[error("{}", PackMessage::TooLarge { id: String::from(.id), part: String::from(.part.phrase()), cap: *.cap })]
    TooLarge {
        /// The plugin id.
        id: String,
        /// The part of the plugin that is over its cap.
        part: crate::messages::TooLargePart,
        /// The limit, in bytes.
        cap: u64,
    },
    /// The store could not be read.
    #[error("{}", PackMessage::StoreUnreadable { id: String::from(.id) })]
    StoreUnreadable {
        /// The plugin id.
        id: String,
        /// The store failure.
        #[source]
        source: Box<SyncError>,
    },
    /// The plugin targets an extension API this build does not implement.
    #[error("{}", PackMessage::ApiUnsupported { id: String::from(.id), api: *.api, supported: crate::messages::supported_apis() })]
    ApiUnsupported {
        /// The plugin id.
        id: String,
        /// The API the plugin targets.
        api: u64,
    },
    /// The installed manifest disagrees with the lock entry.
    #[error("{}", PackMessage::ManifestMismatch { id: String::from(.id), field: String::from(*.field) })]
    ManifestMismatch {
        /// The plugin id.
        id: String,
        /// The field that differs: `id`, `version` or `kind`.
        field: &'static str,
    },
    /// The policy holds no pin for the key that signed the lock entry, on the entry's registry
    /// host and namespace. The text names the next step: pin a key, or update after a rotation.
    #[error("{0}")]
    Signature(#[source] Box<SyncError>),
    /// Plugins require each other in a loop.
    #[error("{}", PackMessage::RequiresCycle { cycle: crate::messages::join_cycle(.cycle) })]
    RequiresCycle {
        /// The plugin ids on the loop, the first repeated at the end.
        cycle: Vec<String>,
    },
    /// A required plugin is not loaded at a version that satisfies the requirement.
    #[error("{}", PackMessage::RequirementUnmet { id: String::from(.id), needs: String::from(.needs), requirement: String::from(.requirement) })]
    RequirementUnmet {
        /// The plugin that requires.
        id: String,
        /// The required plugin.
        needs: String,
        /// The version requirement.
        requirement: String,
    },
    /// A code plugin has no recorded trust, so none of its files load. The run exits 2. The
    /// refusal names the trust command only for a plugin that the config lists.
    #[error("{}", untrusted(.id, .configured.as_ref()))]
    Untrusted {
        /// The plugin id.
        id: String,
        /// The id as the config lists it, or `None` for a plugin that only a listed plugin
        /// requires.
        configured: Option<LockPluginId>,
    },
    /// A code plugin whose launch no trust can cover ([`Trust::NoTrustableLaunch`]), so none of
    /// its files load. A run reports it with the text and the code of [`Self::Untrusted`], and
    /// exits 2; only the cause differs, because `plugins trust` cannot clear it.
    #[error("{}", untrusted(.id, None))]
    NoTrustableLaunch {
        /// The plugin id.
        id: String,
    },
    /// The trust store could not answer for a code plugin, or could not give the pins that the
    /// signature check of a signed entry reads at the load, so none of its files load. A store
    /// failure is not a missing approval. The run exits 2.
    #[error("{}", PackMessage::TrustUnchecked { id: String::from(.id) })]
    TrustUnchecked {
        /// The plugin id.
        id: String,
        /// Why the store could not answer.
        #[source]
        source: TrustQueryError,
    },
    /// The cached revocation list names the plugin's locked artifact or the key that signed it
    /// (`plugin-revoked`), or the cached list does not verify or cannot be read
    /// (`revocation-cache-invalid`). None of its files load, for data and code plugins alike,
    /// and the run exits 2. The text names no path.
    #[error(transparent)]
    Revoked(Reported),
    /// The lock entry no longer meets the provenance floor that a verified signature recorded
    /// for its id in this project (`lock-provenance-downgrade`), or the provenance record cannot
    /// be used (`plugins-store-failed`). The check reads the record only, before any file of
    /// the plugin, and nothing waives it at load. The run exits 2.
    #[error("{refusal}")]
    Provenance {
        /// The catalog refusal that the run reports, whose code is the error's code.
        refusal: Box<RunError>,
        /// Why the check refused.
        #[source]
        source: ProvenanceError,
    },
}

/// The trust state of a plugin's installed tree, as the caller's trust store records it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Trust {
    /// Trust is recorded for this plugin at this tree hash.
    Trusted,
    /// No trust is recorded for this plugin.
    Untrusted,
    /// No trust can be recorded for this plugin: its launch cannot be hashed, such as when its
    /// program is missing or breaks the code plugin contract. `plugins trust` refuses it too, so
    /// unlike [`Self::Untrusted`] no approval clears it.
    NoTrustableLaunch,
    /// The revocation list names this plugin, so its trust records are inert. The refusal comes
    /// from the read that found the match, and the load reports it as it is, with no second
    /// read of the list.
    Revoked(Reported),
}

/// Why a trust store gave no answer. It carries no path, because the store's own errors can
/// name one outside the project.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TrustQueryError {
    /// The trust store could not be read.
    #[error("{}", PackMessage::TrustStoreUnreadable)]
    StoreUnreadable,
    /// The pins of the trust store could not be read again at the load, so no signature check
    /// of a signed entry could run. It is a trust store failure like [`Self::StoreUnreadable`],
    /// kept apart so that no other cause, such as a bad `SLOPVAC_TRUST`, is reported for it.
    #[error("{}", PackMessage::TrustStoreUnreadable)]
    PinsUnreadable,
    /// The cached revocation list stopped verifying, or became unreadable, after the load's own
    /// check. The load refuses the plugin under the code of that failure.
    #[error(transparent)]
    RevocationInvalid(Reported),
}

/// The installation that a trust answer is about. A load fills it after it has verified the
/// tree against the lock, from what it holds, so the answer needs no second read of the tree.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct TrustSubject<'a> {
    /// The lock entry of the plugin.
    pub locked: &'a LockedPlugin,
    /// The installed root: the extracted tree directory that the load read.
    pub root: &'a Path,
    /// The tree hash that the load verified the root against.
    pub tree: &'a TreeHash,
    /// Where the tree takes its execute bits from, as the source of the plugin decides.
    pub exec: ExecSource,
    /// The bytes of `slopvac-plugin.toml` that the integrity pass captured under that hash.
    pub manifest_bytes: &'a [u8],
    /// The manifest, parsed from `manifest_bytes`.
    pub manifest: &'a Manifest,
    /// The key that the load's pin check verified the entry's signature with, or `None` for an
    /// entry that is not signed. Trust binds it, as `plugins trust` records it.
    pub signer: Option<&'a PublicKey>,
    /// The handle of the project directory that the load read in place, or `None` for a tree
    /// from the store. A data plugin read in place is trusted by its location, never by the
    /// lock's digest (plugins.md, section 5).
    pub in_place: Option<&'a slopvac_plugins::sync::OpenedDir>,
}

impl<'a> TrustSubject<'a> {
    /// The installation of `locked` at `root`, verified against `tree`, with the captured
    /// `manifest_bytes`, the `manifest` parsed from them, and the key `signer` that the pin
    /// check verified it with.
    #[must_use]
    pub const fn new(
        locked: &'a LockedPlugin,
        root: &'a Path,
        tree: &'a TreeHash,
        manifest_bytes: &'a [u8],
        manifest: &'a Manifest,
        signer: Option<&'a PublicKey>,
    ) -> Self {
        Self {
            locked,
            root,
            tree,
            exec: ExecSource::Listed,
            manifest_bytes,
            manifest,
            signer,
            in_place: None,
        }
    }

    /// The same installation, whose tree takes its execute bits from `exec`.
    #[must_use]
    pub const fn with_exec(mut self, exec: ExecSource) -> Self {
        self.exec = exec;
        self
    }

    /// The same installation, read in place from the project directory of the handle `opened`.
    #[must_use]
    pub const fn with_in_place(
        mut self,
        opened: Option<&'a slopvac_plugins::sync::OpenedDir>,
    ) -> Self {
        self.in_place = opened;
        self
    }
}

/// Answers the trust state of each plugin that a load reaches and reads files of: every data
/// plugin, and each code plugin that provides data files.
///
/// The subject holds what the load verified: the lock entry, the root, the tree hash and the
/// manifest bytes, from which an implementation can rebuild the plugin's launch spec without
/// opening the tree again. The launch context that a trust hash also covers, such as the
/// child environment, `PATH` and the publisher fingerprint, belongs to the implementation. It
/// must come from the same context that recorded trust, or a trusted plugin reads as untrusted.
pub trait TrustQuery {
    /// The trust state of the installation `subject`.
    ///
    /// # Errors
    /// [`TrustQueryError`] when the store cannot answer. The load then refuses the plugin.
    fn trust(&self, subject: &TrustSubject<'_>) -> Result<Trust, TrustQueryError>;

    /// The trust store whose pins the load reads again for each signed OCI entry, at the
    /// entry's pin check, so a rotation committed before that check decides it. `None` keeps the
    /// pins of the load's policy, for a caller that has no trust store.
    fn live_pins(&self) -> Option<&dyn LivePins> {
        None
    }
}

/// The pins of a trust store as they stand when a load asks.
pub trait LivePins {
    /// The keys pinned now, by pair of registry host and namespace.
    ///
    /// # Errors
    /// [`TrustQueryError::PinsUnreadable`] when the pins cannot be read.
    fn pinned(&self) -> Result<BTreeMap<PinScope, Vec<PublicKey>>, TrustQueryError>;
}

impl LivePins for slopvac_plugins::trust::TrustStore {
    fn pinned(&self) -> Result<BTreeMap<PinScope, Vec<PublicKey>>, TrustQueryError> {
        self.pinned_map()
            .map_err(|_| TrustQueryError::PinsUnreadable)
    }
}

impl SyncedError {
    /// The budget this refusal crossed and its limit, as [`PluginLoadError::budget`] reports them for
    /// a wrapped plugin error. `None` for any other error.
    #[must_use]
    pub const fn budget(&self) -> Option<(slopvac_rules::PluginBudget, u64)> {
        match self {
            Self::Plugin(e) => e.budget(),
            _ => None,
        }
    }

    /// The directory of the plugin tree whose load crossed a budget, as [`PluginLoadError::tree`]
    /// reports it for a wrapped plugin error. Every budget refusal of a synced plugin's load
    /// names it. `None` for any other error. Redact it before it leaves the process.
    #[must_use]
    pub fn budget_tree(&self) -> Option<&Path> {
        match self {
            Self::Plugin(e) => e.tree(),
            _ => None,
        }
    }

    /// The stable code of this error, read from the message catalog. A wrapped [`PluginLoadError`]
    /// reports its own code, and `None` when it has none.
    #[must_use]
    pub fn code(&self) -> Option<&'static str> {
        use crate::messages::code_of;
        Some(match self {
            Self::Plugin(e) => return e.code(),
            Self::Signature(e) => return Some(e.code()),
            Self::NotLocked { .. } => code_of!(NotLocked { id }),
            Self::NotInstalled { .. } | Self::SourceUnparsed { .. } => {
                code_of!(NotInstalled { id })
            }
            Self::Tampered { .. } => code_of!(Tampered { id }),
            Self::TooLarge { .. } => code_of!(TooLarge { id, part, cap }),
            Self::StoreUnreadable { .. } => code_of!(StoreUnreadable { id }),
            Self::ApiUnsupported { .. } => code_of!(ApiUnsupported { id, api, supported }),
            Self::ManifestMismatch { .. } => code_of!(ManifestMismatch { id, field }),
            Self::RequiresCycle { .. } => code_of!(RequiresCycle { cycle }),
            Self::RequirementUnmet { .. } => {
                code_of!(RequirementUnmet {
                    id,
                    needs,
                    requirement
                })
            }
            Self::Untrusted { id, .. } | Self::NoTrustableLaunch { id } => {
                return host_code(&PluginError::Untrusted(id.as_str().into()));
            }
            // A store that cannot answer reports the code of a trust store failure.
            Self::TrustUnchecked { .. } => RunError::store_failed(String::new()).code(),
            Self::Revoked(refusal) => slopvac_messages::Catalog::code(refusal),
            Self::Provenance { refusal, .. } => refusal.code(),
        })
    }
}

/// The code of a plugin host refusal, read from the host's message catalog, so the trust
/// refusals of a load report the same code as the host's and no code is written twice.
// Follow-up: switch to a typed accessor once `slopvac-plugins` publishes one for these codes.
fn host_code(refusal: &PluginError) -> Option<&'static str> {
    let code = refusal.slopvac_code();
    slopvac_plugins::message_entries()
        .iter()
        .map(|entry| entry.code)
        .find(|known| *known == code)
}

fn lock_id(id: &PluginId) -> Result<LockPluginId, SyncedError> {
    to_lock_id(id).map_err(|_| SyncedError::NotLocked { id: id.to_string() })
}

/// The refusal text of the untrusted plugin `id`, with the trust command for `configured`.
fn untrusted(id: &str, configured: Option<&LockPluginId>) -> PluginError {
    let target = slopvac_plugins::TrustTarget::new(id);
    PluginError::Untrusted(match configured {
        Some(listed) => target.with_command(listed.clone()),
        None => target,
    })
}

/// The id of `locked` as `requested`, the plugins that the config lists, names it, or `None` for
/// a plugin that only a listed plugin requires.
fn configured_id(requested: &[PluginId], locked: &LockedPlugin) -> Option<LockPluginId> {
    requested
        .iter()
        .find(|r| r.as_str() == locked.id.as_str())
        .and_then(|r| to_lock_id(r).ok())
}

/// What the load of `locked` reads when the whole load is for `load_for`: a run's load of a
/// plugin that `requested` does not name, one that a listed plugin requires, skips its terms.
fn plugin_load_for(requested: &[PluginId], locked: &LockedPlugin, load_for: LoadFor) -> LoadFor {
    let listed = requested.iter().any(|r| r.as_str() == locked.id.as_str());
    if load_for == LoadFor::Run && !listed {
        LoadFor::RunDependency
    } else {
        load_for
    }
}

/// The requested plugins and everything they require, dependencies first. A plugin comes
/// after each plugin it requires, and the order is otherwise that of the request.
fn dependency_order(
    requested: &[PluginId],
    lock: &Lockfile,
) -> Result<Vec<LockedPlugin>, SyncedError> {
    fn visit(
        id: &LockPluginId,
        lock: &Lockfile,
        stack: &mut Vec<String>,
        done: &mut HashSet<String>,
        out: &mut Vec<LockedPlugin>,
    ) -> Result<(), SyncedError> {
        if id.as_str() == RESERVED_ID || done.contains(id.as_str()) {
            return Ok(());
        }
        if let Some(at) = stack.iter().position(|s| s == id.as_str()) {
            let mut cycle = stack[at..].to_vec();
            cycle.push(id.to_string());
            return Err(SyncedError::RequiresCycle { cycle });
        }
        let locked = lock
            .get(id)
            .ok_or_else(|| SyncedError::NotLocked { id: id.to_string() })?;
        stack.push(id.to_string());
        for required in &locked.requires {
            visit(required, lock, stack, done, out)?;
        }
        stack.pop();
        done.insert(id.to_string());
        out.push(locked.clone());
        Ok(())
    }
    let mut out = Vec::new();
    let mut done = HashSet::new();
    for id in requested {
        visit(&lock_id(id)?, lock, &mut Vec::new(), &mut done, &mut out)?;
    }
    Ok(out)
}

/// Check the installed manifest against the lock entry and the API this build implements.
fn check_manifest(locked: &LockedPlugin, manifest: &Manifest) -> Result<(), SyncedError> {
    let id = locked.id.to_string();
    let kind = match manifest.kind {
        PluginKind::Data => LockKind::Data,
        PluginKind::Code => LockKind::Code,
    };
    let differs = |field| SyncedError::ManifestMismatch {
        id: id.clone(),
        field,
    };
    if manifest.id.as_str() != locked.id.as_str() {
        return Err(differs("id"));
    }
    if manifest.version != locked.version {
        return Err(differs("version"));
    }
    if kind != locked.kind {
        return Err(differs("kind"));
    }
    let api = u64::from(manifest.slopvac_api.get());
    check_api(manifest)?;
    if api != locked.slopvac_api {
        return Err(differs("slopvac_api"));
    }
    if !same_requires(locked, manifest) {
        return Err(differs("requires"));
    }
    Ok(())
}

/// Whether the manifest requires the plugins whose ids the lock entry lists, compared as sets of
/// ids: the lock keeps the ids only.
pub(crate) fn same_requires(locked: &LockedPlugin, manifest: &Manifest) -> bool {
    let declared: BTreeSet<&str> = manifest.requires.iter().map(|r| r.id.as_str()).collect();
    let pinned: BTreeSet<&str> = locked.requires.iter().map(LockPluginId::as_str).collect();
    declared == pinned
}

/// Refuse a plugin unless `trust` trusts the installation `subject`. A data plugin needs the
/// answer for its content hash, because its rules, taggers, genres and styles change lint
/// results (plugins.md, section 5). A code plugin that provides no file this load reads, such
/// as one with only hooks or `prime` snippets, needs no answer: the load uses nothing of it,
/// and its hooks are checked for trust before they start (plugin-protocol.md, section 1). The
/// prime command's load ([`LoadFor::Prime`]) reads the `prime` snippets too, so there a code
/// plugin whose `prime` list is not empty needs the answer as well (plugins.md, section 8).
/// Run after [`check_manifest`], so the manifest kind agrees with the lock kind.
fn check_trust(
    subject: &TrustSubject<'_>,
    configured: Option<LockPluginId>,
    trust: &dyn TrustQuery,
    load_for: LoadFor,
) -> Result<(), SyncedError> {
    let provides = &subject.manifest.provides;
    let reads_files =
        provides.needs_data_trust() || (load_for == LoadFor::Prime && !provides.prime.is_empty());
    if subject.locked.kind != LockKind::Data && !reads_files {
        return Ok(());
    }
    let id = subject.locked.id.to_string();
    match trust.trust(subject) {
        Ok(Trust::Trusted) => Ok(()),
        Ok(Trust::Untrusted) => Err(SyncedError::Untrusted { id, configured }),
        Ok(Trust::NoTrustableLaunch) => Err(SyncedError::NoTrustableLaunch { id }),
        // The store confirmed the match and carries its refusal. The cache is not read again,
        // so a cache that changes afterwards cannot turn the refusal into another code (threat
        // model TM-26).
        Ok(Trust::Revoked(refusal)) | Err(TrustQueryError::RevocationInvalid(refusal)) => {
            Err(SyncedError::Revoked(refusal))
        }
        Err(source) => Err(SyncedError::TrustUnchecked { id, source }),
    }
}

/// Refuse a manifest whose `slopvac_api` is above the highest that this build implements.
pub(crate) fn check_api(manifest: &Manifest) -> Result<(), SyncedError> {
    let api = u64::from(manifest.slopvac_api.get());
    if api > u64::from(ApiVersion::highest_supported().get()) {
        return Err(SyncedError::ApiUnsupported {
            id: manifest.id.to_string(),
            api,
        });
    }
    Ok(())
}

/// Refuse `locked` when the cached revocation list names its artifact or signing key, or when
/// the cached list cannot be used. The check reads the cache only and never fetches, so with
/// no list cached the plugin loads (threat model R3).
fn refuse_revoked(
    locked: &LockedPlugin,
    in_place: bool,
    revocations: &Revocations,
) -> Result<(), SyncedError> {
    slopvac_plugins::sync::refuse_revoked(locked, in_place, revocations)
        .map_err(SyncedError::Revoked)
}

/// Check that each plugin the manifest requires is loaded already, at a satisfying version.
fn check_requirements(plugin: &LoadedPlugin, loaded: &[LoadedPlugin]) -> Result<(), SyncedError> {
    let manifest = plugin.manifest();
    for requirement in &manifest.requires {
        check_requirement(manifest, requirement, loaded)?;
    }
    Ok(())
}

/// Check the requirements of `plugin` on `core` against the version of this build. A plugin
/// checked on its own, with no lock, has no other plugin to meet its other requirements.
pub(crate) fn check_core_requirements(plugin: &LoadedPlugin) -> Result<(), SyncedError> {
    let manifest = plugin.manifest();
    for requirement in manifest
        .requires
        .iter()
        .filter(|r| r.id.as_str() == RESERVED_ID)
    {
        check_requirement(manifest, requirement, &[])?;
    }
    Ok(())
}

/// Check that the plugin that `requirement` names is in `loaded`, or is `core`, at a version
/// that meets it.
fn check_requirement(
    manifest: &Manifest,
    requirement: &crate::Requirement,
    loaded: &[LoadedPlugin],
) -> Result<(), SyncedError> {
    let version: Option<Version> = if requirement.id.as_str() == RESERVED_ID {
        Version::parse(env!("CARGO_PKG_VERSION")).ok()
    } else {
        loaded
            .iter()
            .map(LoadedPlugin::manifest)
            .find(|m| m.id == requirement.id)
            .map(|m| m.version.clone())
    };
    if !version.is_some_and(|v| requirement.version.matches(&v)) {
        return Err(SyncedError::RequirementUnmet {
            id: manifest.id.to_string(),
            needs: requirement.id.to_string(),
            requirement: requirement.version.to_string(),
        });
    }
    Ok(())
}

/// Load the plugins in `requested`, and the plugins they require, from `lock` and `store`. A
/// path source that names a directory under `project_root` loads from that directory, which
/// sync used in place.
///
/// The result is in dependency order. The built-in core is not part of it: put it first with
/// [`Plugins::with_synced`].
///
/// A signed entry loads only while `policy` pins its signing key for the registry host and
/// namespace of its source. A plugin whose locked artifact or signing key the list cached in
/// `revocations` names does not load. The load reads that cache only and never fetches. An
/// entry that no longer meets the provenance floor that `floors`, the user's provenance record,
/// holds for its id in the project at `project_root` does not load either. The load reads the
/// record only: it takes no write guard and creates nothing, and a missing record holds no
/// floor. The load checks each plugin before it reads a file of the plugin: revocation first,
/// then the floor, then the pin of the signing key.
///
/// # Errors
/// [`SyncedError`]: a plugin the cached revocation list names, or a cached list that does not
/// verify or cannot be read ([`SyncedError::Revoked`]), an entry below its provenance floor or
/// a record that cannot be used ([`SyncedError::Provenance`]), a plugin the lock does not pin
/// ([`SyncedError::NotLocked`]), a signing key
/// with no pin in `policy` for the entry ([`SyncedError::Signature`]), a tree that is
/// absent or differs from its digest, an unsupported extension API, a manifest that disagrees
/// with the lock, a code plugin that `trust` does not trust ([`SyncedError::Untrusted`]) or that
/// `trust` cannot answer for ([`SyncedError::TrustUnchecked`]), an unmet requirement, a
/// `requires` cycle, or a file that does not load.
#[expect(
    clippy::too_many_arguments,
    reason = "a load takes its lock, root, store, trust, keys, revocations and floors apart"
)]
pub fn load_synced(
    requested: &[PluginId],
    lock: &Lockfile,
    project_root: &Path,
    store: &Store,
    trust: &dyn TrustQuery,
    policy: &KeyPolicy,
    revocations: &Revocations,
    floors: &ProvenanceStore,
) -> Result<Vec<LoadedPlugin>, SyncedError> {
    load_synced_within(
        requested,
        lock,
        project_root,
        store,
        trust,
        policy,
        revocations,
        floors,
        &mut Budget::default(),
    )
}

/// Like [`load_synced`], and charges `budget` as each plugin loads: file bytes as they are read,
/// rules before they are compiled, and pattern bytes after. The load stops at the first plugin
/// that crosses a budget, so no later plugin is read. A caller that loaded the core plugin through
/// the same `budget` makes the budget cover the whole run.
///
/// A load keeps the files of a data plugin's tree in memory while it hashes them, up to 32 MiB in
/// all. A larger tree is refused with [`SyncedError::TooLarge`], which says the tree is too big
/// for a load and nothing about its integrity. A code plugin's tree has no such cap: the load
/// keeps each file of at most 2 MiB, the rule-file cap, and hashes a larger one, such as the
/// plugin's program, as a stream without keeping it. A provided file over that size is refused
/// as too large for its kind.
///
/// # Errors
/// As [`load_synced`], [`SyncedError::TooLarge`] for a data plugin's tree over that limit, and
/// [`PluginLoadError::Budget`] (wrapped in [`SyncedError::Plugin`]) when a budget is crossed.
#[expect(
    clippy::too_many_arguments,
    reason = "a load takes its lock, root, store, trust, keys, revocations, floors and budget apart"
)]
pub fn load_synced_within(
    requested: &[PluginId],
    lock: &Lockfile,
    project_root: &Path,
    store: &Store,
    trust: &dyn TrustQuery,
    policy: &KeyPolicy,
    revocations: &Revocations,
    floors: &ProvenanceStore,
    budget: &mut Budget,
) -> Result<Vec<LoadedPlugin>, SyncedError> {
    load_inner(
        requested,
        lock,
        project_root,
        store,
        trust,
        policy,
        revocations,
        floors,
        budget,
        LoadFor::Run,
        #[cfg(feature = "test-support")]
        None,
    )
}

/// Test seam: [`load_synced_within`], and `after_hash` runs for each file of a plugin tree right
/// after the pass that hashes it has read that file. A test changes the file on disk there, at
/// the one moment a second read would see other bytes.
///
/// # Errors
/// As [`load_synced_within`].
#[cfg(feature = "test-support")]
#[doc(hidden)]
#[expect(
    clippy::too_many_arguments,
    reason = "a load takes its lock, root, store, trust, keys, revocations, floors and budget apart"
)]
pub fn load_synced_observed(
    requested: &[PluginId],
    lock: &Lockfile,
    project_root: &Path,
    store: &Store,
    trust: &dyn TrustQuery,
    policy: &KeyPolicy,
    revocations: &Revocations,
    floors: &ProvenanceStore,
    budget: &mut Budget,
    after_hash: &mut dyn FnMut(&str, &Path),
) -> Result<Vec<LoadedPlugin>, SyncedError> {
    load_inner(
        requested,
        lock,
        project_root,
        store,
        trust,
        policy,
        revocations,
        floors,
        budget,
        LoadFor::Run,
        Some(after_hash),
    )
}

/// Refuse `locked` when it no longer meets the provenance floor of its id in the project at
/// `project_root`: it records no signature, has a source other than OCI, or names another
/// registry host or namespace than its floor. The check reads the record in `floors` only. It
/// takes no write guard and creates nothing, a missing record holds no floor, and nothing
/// waives the comparison at load. A record that cannot be used refuses every entry.
fn meets_floor(
    locked: &LockedPlugin,
    project_root: &Path,
    floors: &ProvenanceStore,
) -> Result<(), SyncedError> {
    floors
        .check(project_root, [locked], false)
        .map_err(|source| {
            let refusal = match source {
                ProvenanceError::Downgrade { .. } => RunError::ProvenanceDowngrade {
                    detail: slopvac_sanitize::line(&source.at_load()),
                },
                _ => RunError::store_failed(source.to_string()),
            };
            SyncedError::Provenance {
                refusal: Box::new(refusal),
                source,
            }
        })
}

/// The key that the pin check of `locked` verified, or the refusal that says why the entry has
/// no verified signer. The check reads the lock and the store only, no file of the plugin.
///
/// For a signed OCI entry the pins come from `live`, read at this check, when the caller has a
/// trust store: the read is the decision point, so a rotation committed before it refuses the
/// entry that the old key signed. Every other entry is decided by `policy` and reads no store.
/// Each load of a synced plugin, for `lint`, the language server and the `plugins` commands,
/// checks its entries here.
///
/// # Errors
/// [`SyncedError::TrustUnchecked`] with [`TrustQueryError::PinsUnreadable`] when `live` cannot
/// read the pins, and the refusals of the signature check: [`SyncedError::SourceUnparsed`],
/// [`SyncedError::NotInstalled`], [`SyncedError::Signature`], [`SyncedError::Tampered`] and
/// [`SyncedError::StoreUnreadable`].
pub fn checked_signer(
    locked: &LockedPlugin,
    store: &Store,
    policy: &KeyPolicy,
    live: Option<&dyn LivePins>,
) -> Result<Option<PublicKey>, SyncedError> {
    let id = locked.id.to_string();
    let signed_oci = matches!(
        locked.source.kind(),
        slopvac_plugins::lock::SourceKind::Oci(_)
    ) && locked.signature.is_some();
    let refreshed = match live {
        Some(live) if signed_oci => Some(KeyPolicy {
            pinned: live
                .pinned()
                .map_err(|source| SyncedError::TrustUnchecked {
                    id: id.clone(),
                    source,
                })?,
            ..policy.clone()
        }),
        _ => None,
    };
    let policy = refreshed.as_ref().unwrap_or(policy);
    match slopvac_plugins::sync::verified_signer(locked, store, policy) {
        Ok(signer) => Ok(signer.cloned()),
        // Sync parses the source before it fetches anything, so it installed nothing.
        Err(SyncError::Fetch { source, .. }) => Err(SyncedError::SourceUnparsed {
            id,
            cause: SourceCause::of(&source),
        }),
        // A cached manifest that is absent: sync installed nothing.
        Err(SyncError::OfflinePluginMissing { .. }) => Err(SyncedError::NotInstalled { id }),
        Err(
            e @ (SyncError::Unsigned { .. }
            | SyncError::Sign { .. }
            | SyncError::SignatureDiffersFromLock { .. }),
        ) => Err(SyncedError::Signature(Box::new(e))),
        // A cached file that hashes to something other than its name.
        Err(SyncError::DigestMismatch { .. }) => Err(SyncedError::Tampered { id }),
        Err(source) => Err(SyncedError::StoreUnreadable {
            id,
            source: Box::new(source),
        }),
    }
}

/// The files that the `provides` table of the installed plugin `locked` names once the loader
/// has expanded its globs ([`crate::expanded_provides`]), for a listing. The tree must hash to
/// the lock first, as for a load. The listing checks no signature, revocation or trust and
/// runs no code, because it reads names and loads no rule.
///
/// # Errors
/// [`SyncedError::NotInstalled`] for a tree that sync did not install, [`SyncedError::Tampered`]
/// for one that hashes to something else than the lock pins, [`SyncedError::TooLarge`] and
/// [`SyncedError::StoreUnreadable`] for a tree that cannot be read in full, and
/// [`SyncedError::Plugin`] for a manifest or a glob that the loader refuses, or for a project
/// directory read in place with more entries or levels than its listing allows.
pub fn installed_provides(
    locked: &LockedPlugin,
    project_root: &Path,
    store: &Store,
) -> Result<crate::Provides, SyncedError> {
    let id = locked.id.to_string();
    let tree = match store.installed_tree(project_root, locked, ExtractLimits::default()) {
        Ok(Some(tree)) => tree,
        Ok(None) => return Err(SyncedError::NotInstalled { id }),
        Err(SyncError::DigestMismatch { .. }) => return Err(SyncedError::Tampered { id }),
        Err(source) => {
            return Err(SyncedError::StoreUnreadable {
                id,
                source: Box::new(source),
            });
        }
    };
    let (_, source) = hash_and_keep(
        locked,
        &tree,
        #[cfg(feature = "test-support")]
        None,
    )?;
    let origin = match locked.kind {
        LockKind::Data => Source::Data,
        LockKind::Code => Source::Plugin,
    };
    Ok(crate::expanded_provides(&source, origin)?)
}

/// Check the installed data plugin `locked`, read as `tree`, as a load checks it, short of the
/// revocation, provenance, signature and trust checks that `plugins trust` makes itself: one
/// pass reads the tree under the load's cap of 32 MiB, the manifest is parsed and compared with the
/// lock entry, and the plugin's files are parsed and compiled from the bytes that pass kept.
/// Nothing is run and no other plugin is loaded, so the requirements of the manifest on other
/// plugins are not checked.
///
/// The caller resolves `tree` once ([`Store::installed_tree`]) and derives what it records from
/// that same value. This check takes no path, so it opens no directory of its own: the tree it
/// checks is the one the caller holds, and a directory read in place is read through its handle.
///
/// # Errors
/// The refusals of a load of the tree: [`SyncedError::Tampered`], [`SyncedError::TooLarge`],
/// [`SyncedError::StoreUnreadable`], [`SyncedError::ManifestMismatch`] and
/// [`SyncedError::Plugin`], which includes the entry limits of a project directory read in
/// place.
pub fn check_installed_data(locked: &LockedPlugin, tree: &VerifiedTree) -> Result<(), SyncedError> {
    let (_, source) = hash_and_keep(
        locked,
        tree,
        #[cfg(feature = "test-support")]
        None,
    )?;
    LoadedPlugin::load_checked(
        &source,
        Source::Data,
        &mut Budget::default(),
        LoadFor::Run,
        |m| check_manifest(locked, m),
    )?;
    Ok(())
}

/// The tree a load of `locked` reads, as [`Store::installed_tree`] resolves it, with each failure
/// as the load reports it.
fn installed(
    locked: &LockedPlugin,
    project_root: &Path,
    store: &Store,
) -> Result<VerifiedTree, SyncedError> {
    let id = locked.id.to_string();
    match store.installed_tree(project_root, locked, ExtractLimits::default()) {
        Ok(Some(tree)) => Ok(tree),
        Ok(None) => Err(SyncedError::NotInstalled { id }),
        // The cached archive hashes to something other than the lock pins: a hash was
        // computed and does not match.
        Err(SyncError::DigestMismatch { .. }) => Err(SyncedError::Tampered { id }),
        // The archive pass keeps only the manifest, under its 1 MiB cap.
        Err(SyncError::Extract {
            source: ExtractError::CaptureLimit { path, cap },
            ..
        }) => Err(SyncedError::TooLarge {
            id,
            part: too_large_part(true, &path),
            cap,
        }),
        Err(source) => Err(SyncedError::StoreUnreadable {
            id,
            source: Box::new(source),
        }),
    }
}

/// Hash `tree` in one pass that keeps the files a load of `locked` can read, so the plugin is read
/// from the bytes the hash covers and no file is opened a second time. A data plugin keeps every
/// file, up to [`PLUGIN_TREE_CAP`] in all. A code plugin keeps each file of at most
/// [`CODE_FILE_CAP`] and hashes a larger one as a stream without keeping it, so its program
/// may be as large as the tree budget allows: policies.md, section 1.9, caps only its manifest,
/// at 1 MiB. A file that grows past its cap while it is read is listed as over, so its own read
/// reports it. A project directory read in place is refused with
/// [`SourceError::TooManyEntries`](crate::SourceError::TooManyEntries) when the entries this pass
/// walked are past the limits of the listing of `plugins validate`, so the load, `plugins trust`
/// and the inventory agree with validate on the tree whose bytes they read.
fn hash_and_keep(
    locked: &LockedPlugin,
    tree: &VerifiedTree,
    #[cfg(feature = "test-support")] observer: Option<&mut Observer<'_>>,
) -> Result<(TreeHash, MemorySource), SyncedError> {
    let id = locked.id.to_string();
    #[cfg(feature = "test-support")]
    let opened = tree.opened.as_ref().map(OpenedDir::dir);
    let hashed = match locked.kind {
        LockKind::Data => {
            #[cfg(feature = "test-support")]
            let hashed = match observer {
                Some(observer) => tree_hash_capturing_files_observed(
                    &tree.dir,
                    opened,
                    PLUGIN_TREE_CAP,
                    tree.exec,
                    observer,
                ),
                None => tree.hash_capturing_files(PLUGIN_TREE_CAP),
            };
            #[cfg(not(feature = "test-support"))]
            let hashed = tree.hash_capturing_files(PLUGIN_TREE_CAP);
            hashed
        }
        LockKind::Code => {
            #[cfg(feature = "test-support")]
            let hashed = match observer {
                Some(observer) => tree_hash_keeping_small_observed(
                    &tree.dir,
                    opened,
                    CODE_FILE_CAP,
                    tree.exec,
                    observer,
                ),
                None => tree.hash_keeping_small(CODE_FILE_CAP),
            };
            #[cfg(not(feature = "test-support"))]
            let hashed = tree.hash_keeping_small(CODE_FILE_CAP);
            hashed
        }
    };
    match hashed {
        // A tree read in place has no locked hash: the hash this pass computed is the tree's.
        // It is a project directory, which `plugins validate` lists, so the entries this pass
        // walked are held to the limits of that listing, whether or not a glob lists them.
        Ok((hash, kept)) if tree.holds(&hash) => {
            if tree.opened.is_some() {
                crate::source::check_listed_entries(kept.entries.iter().map(String::as_str))
                    .map_err(|e| SyncedError::Plugin(e.into()))?;
            }
            Ok((hash, MemorySource::with_over(kept.files, kept.over)))
        }
        // Only a hash that was computed and differs is tampering.
        Ok(_) => Err(SyncedError::Tampered { id }),
        // A code plugin keeps its manifest under its own cap and lists any other file over its
        // cap, so only its manifest stops the pass. A data plugin's cap is its whole tree, so
        // whichever file crosses it, the manifest included, the tree is over.
        Err(ExtractError::CaptureLimit { path, cap }) => Err(SyncedError::TooLarge {
            id,
            part: too_large_part(locked.kind == LockKind::Code, &path),
            cap,
        }),
        // A failed read, a link or another file that is not regular: the walk did not finish,
        // so nothing was compared.
        Err(source) => Err(SyncedError::StoreUnreadable {
            id,
            source: Box::new(SyncError::Extract {
                id: locked.id.clone(),
                source,
            }),
        }),
    }
}

/// The part of a plugin that a capture limit on the file `path` names. A pass that caps the
/// manifest on its own (`manifest_capped`: the archive pass, and the tree pass of a code plugin)
/// names the manifest when it crossed that cap. A data plugin's tree pass counts every file
/// against one tree budget, so a limit there is the tree's even when the manifest is the file
/// that crossed it.
fn too_large_part(manifest_capped: bool, path: &str) -> crate::messages::TooLargePart {
    if manifest_capped && path == crate::MANIFEST_FILE {
        crate::messages::TooLargePart::Manifest
    } else {
        crate::messages::TooLargePart::Tree
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "a load takes its lock, root, store, trust, keys, revocations, floors, budget and purpose apart"
)]
fn load_inner(
    requested: &[PluginId],
    lock: &Lockfile,
    project_root: &Path,
    store: &Store,
    trust: &dyn TrustQuery,
    policy: &KeyPolicy,
    revocations: &Revocations,
    floors: &ProvenanceStore,
    budget: &mut Budget,
    load_for: LoadFor,
    #[cfg(feature = "test-support")] mut after_hash: Option<HashObserver<'_>>,
) -> Result<Vec<LoadedPlugin>, SyncedError> {
    let mut loaded: Vec<LoadedPlugin> = Vec::new();
    for locked in dependency_order(requested, lock)? {
        // The cached list decides from the lock entry alone, so the check runs before any other
        // and reads no file of the plugin. A revoked plugin's trust records are inert, so it is
        // refused whatever its trust. A path source's digest is matched below, once the tree
        // shows whether a directory is read in place.
        refuse_revoked(&locked, true, revocations)?;
        // The provenance floor decides from the lock entry and the record alone, so it runs
        // before the pin check: an entry that drops its signature is a downgrade, not an
        // unsigned entry.
        meets_floor(&locked, project_root, floors)?;
        let id = locked.id.to_string();
        if locked.slopvac_api > u64::from(ApiVersion::highest_supported().get()) {
            return Err(SyncedError::ApiUnsupported {
                id,
                api: locked.slopvac_api,
            });
        }
        // The pin of the signing key decides whether the entry loads. The check runs before the
        // load reads a file.
        let signer = checked_signer(&locked, store, policy, trust.live_pins())?;
        // The hash comes from the lock and the cached archive, never from a store record, and
        // the tree must hash to it before any file is read (threat model E8). A directory that
        // sync used in place pins no content: the one pass below gives its hash.
        let tree = installed(&locked, project_root, store)?;
        // Only a directory opened in place is exempt: a path source that names no directory is
        // read from the cached archive of its digest, which the list can name. The archive was
        // only hashed to find its tree, and no file of the tree has been read.
        if matches!(
            locked.source.kind(),
            slopvac_plugins::lock::SourceKind::Path(_)
        ) && tree.opened.is_none()
        {
            refuse_revoked(&locked, false, revocations)?;
        }
        let (tree_hash, source) = hash_and_keep(
            &locked,
            &tree,
            #[cfg(feature = "test-support")]
            after_hash.as_deref_mut(),
        )?;
        let origin = match locked.kind {
            LockKind::Data => Source::Data,
            LockKind::Code => Source::Plugin,
        };
        // The integrity pass above has read every file once. From the captured bytes,
        // `check_manifest` compares the manifest with the lock, and then `check_trust` runs. The
        // trust check runs before any parsing past the manifest, compiling, registering or
        // budget charge, but not before the integrity pass reads the files from disk. An
        // unreadable file in an untrusted plugin reports `SyncedError::StoreUnreadable`,
        // because the install is damaged whatever its trust state.
        // `load_checked` reads the manifest before it calls the check, so the captured bytes
        // are there whenever the check runs.
        let manifest_bytes = source.bytes(crate::MANIFEST_FILE).unwrap_or_default();
        // A run applies only the terms of the plugins the config lists, so a plugin that it
        // loads only as a dependency is loaded without its terms files.
        let plugin_for = plugin_load_for(requested, &locked, load_for);
        let plugin = LoadedPlugin::load_checked(&source, origin, budget, plugin_for, |m| {
            check_manifest(&locked, m)?;
            check_trust(
                &TrustSubject::new(
                    &locked,
                    &tree.dir,
                    &tree_hash,
                    manifest_bytes,
                    m,
                    signer.as_ref(),
                )
                .with_exec(tree.exec)
                .with_in_place(tree.opened.as_ref()),
                configured_id(requested, &locked),
                trust,
                load_for,
            )
        })
        // Every budget refusal of this load, the manifest charge included, names the plugin
        // and the tree the load read for it.
        .map_err(|e| match e {
            SyncedError::Plugin(e) => SyncedError::Plugin(e.in_tree(&id, &tree.dir)),
            other => other,
        })?;
        check_requirements(&plugin, &loaded)?;
        loaded.push(plugin);
    }
    Ok(loaded)
}

impl Plugins {
    /// The core plugin followed by the synced plugins that `requested` names, in dependency
    /// order. File kinds and harnesses are not part of a plugin, so no data plugin can add one.
    ///
    /// # Errors
    /// [`SyncedError`] as for [`load_synced`], and for the registries of [`Plugins::new`]. That
    /// includes [`PluginLoadError::TaggerCollision`] (`plugin-tagger-collision`) for a plugin tagger
    /// that emits a tag in `reserved`, the context tags the project's config declares, arriving
    /// as `SyncedError::Plugin(PluginLoadError::TaggerCollision { .. })`. A caller with no such contexts
    /// passes `&[]`.
    #[expect(
        clippy::too_many_arguments,
        reason = "a load takes its lock, root, store, trust, keys, revocations, floors and reserved tags apart"
    )]
    pub fn with_synced(
        requested: &[PluginId],
        lock: &Lockfile,
        project_root: &Path,
        store: &Store,
        trust: &dyn TrustQuery,
        policy: &KeyPolicy,
        revocations: &Revocations,
        floors: &ProvenanceStore,
        reserved: &[String],
    ) -> Result<Self, SyncedError> {
        Self::with_synced_within(
            requested,
            lock,
            project_root,
            store,
            trust,
            policy,
            revocations,
            floors,
            Limits::default(),
            reserved,
            &[],
        )
    }

    /// Like [`Plugins::with_synced`], under `limits` for the run. The core plugin counts toward the
    /// same budget as the synced plugins. The rules of `built_in`, the sets the caller ships
    /// beside the core plugin such as the term-casing rules, count as the core's: their ids join
    /// the core's before any plugin rule is checked, so a clash with either is one class, and
    /// the refusal names the lowest qualified id of that class before any duplicate id.
    ///
    /// # Errors
    /// As [`Plugins::with_synced`].
    #[expect(
        clippy::too_many_arguments,
        reason = "a load takes its lock, root, store, trust, keys, revocations, floors, budget and built-in rules apart"
    )]
    pub fn with_synced_within(
        requested: &[PluginId],
        lock: &Lockfile,
        project_root: &Path,
        store: &Store,
        trust: &dyn TrustQuery,
        policy: &KeyPolicy,
        revocations: &Revocations,
        floors: &ProvenanceStore,
        limits: Limits,
        reserved: &[String],
        built_in: &[&RuleSet],
    ) -> Result<Self, SyncedError> {
        Self::with_synced_charging(
            requested,
            lock,
            project_root,
            store,
            trust,
            policy,
            revocations,
            floors,
            &mut Budget::new(limits),
            reserved,
            built_in,
        )
    }

    /// Like [`Plugins::with_synced_within`], charging `budget`, which a run shares between the
    /// loads of its configs. Each load charges `budget` for each plugin it reads and compiles,
    /// before it compiles that plugin, so the run's limits count every plugin of every load. A
    /// plugin pattern whose JIT code no longer fits the run's JIT allowance compiles for the
    /// interpreter. The embedded core is charged once, by the first load that charges `budget`.
    ///
    /// # Errors
    /// As [`Plugins::with_synced`], and a run budget that a load would cross.
    #[expect(
        clippy::too_many_arguments,
        reason = "a load takes its lock, root, store, trust, keys, revocations, floors, budget and built-in rules apart"
    )]
    pub fn with_synced_charging(
        requested: &[PluginId],
        lock: &Lockfile,
        project_root: &Path,
        store: &Store,
        trust: &dyn TrustQuery,
        policy: &KeyPolicy,
        revocations: &Revocations,
        floors: &ProvenanceStore,
        budget: &mut Budget,
        reserved: &[String],
        built_in: &[&RuleSet],
    ) -> Result<Self, SyncedError> {
        Self::assemble(
            requested,
            lock,
            project_root,
            store,
            trust,
            policy,
            revocations,
            floors,
            budget,
            reserved,
            built_in,
            LoadFor::Run,
        )
    }

    /// Like [`Plugins::with_synced`], for the prime command: the load also reads each plugin's
    /// `prime` snippets, which [`Plugins::prime_snippets`] then returns. It expands the `prime`
    /// globs and counts the snippets toward the file and byte caps and budgets, as every other
    /// file the load reads counts. A code plugin whose `prime` list is not empty needs trust like
    /// one that provides data files (plugins.md, section 8). Everything else that
    /// [`Plugins::with_synced`] refuses is refused too.
    ///
    /// # Errors
    /// As [`Plugins::with_synced`]: a glob in `prime` that is too complex or does not parse, a
    /// snippet that cannot be read or is not UTF-8, a plugin over a cap or budget once its
    /// snippets count, and [`SyncedError::Untrusted`] for an untrusted code plugin with
    /// snippets.
    #[expect(
        clippy::too_many_arguments,
        reason = "a load takes its lock, root, store, trust, keys, revocations, floors and reserved tags apart"
    )]
    pub fn with_synced_for_prime(
        requested: &[PluginId],
        lock: &Lockfile,
        project_root: &Path,
        store: &Store,
        trust: &dyn TrustQuery,
        policy: &KeyPolicy,
        revocations: &Revocations,
        floors: &ProvenanceStore,
        reserved: &[String],
    ) -> Result<Self, SyncedError> {
        Self::assemble(
            requested,
            lock,
            project_root,
            store,
            trust,
            policy,
            revocations,
            floors,
            // The prime command matches no text, so its patterns need no JIT code.
            &mut Budget::new(Limits {
                run_jit_bytes: 0,
                ..Limits::default()
            }),
            reserved,
            &[],
            LoadFor::Prime,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "a load takes its lock, root, store, trust, keys, revocations, floors, budget, built-in rules and purpose apart"
    )]
    fn assemble(
        requested: &[PluginId],
        lock: &Lockfile,
        project_root: &Path,
        store: &Store,
        trust: &dyn TrustQuery,
        policy: &KeyPolicy,
        revocations: &Revocations,
        floors: &ProvenanceStore,
        budget: &mut Budget,
        reserved: &[String],
        built_in: &[&RuleSet],
        load_for: LoadFor,
    ) -> Result<Self, SyncedError> {
        let limits = *budget.limits();
        // A later load of the run takes the core under a budget of its own, so the run budget
        // counts the core once. Either load takes the process's shared core, or compiles a fresh
        // one where the budget requires it (`LoadedPlugin::embedded_core_within`).
        let core = if budget.charge_core_once() {
            LoadedPlugin::embedded_core_within(&mut Budget::new(limits))?
        } else {
            LoadedPlugin::embedded_core_within(budget)?
        };
        let mut plugins = vec![core];
        plugins.extend(load_inner(
            requested,
            lock,
            project_root,
            store,
            trust,
            policy,
            revocations,
            floors,
            budget,
            load_for,
            #[cfg(feature = "test-support")]
            None,
        )?);
        Ok(Self::new_checked(plugins, limits, reserved, built_in)?)
    }
}
