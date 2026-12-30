//! `slopvac plugins update`: move the lock to the newest versions the config
//! ranges allow (contract: `docs/contract/plugins.md` section 7; threat model
//! sections 5 and 6.5; policies.md exit codes).
//!
//! This module is a library. The CLI (`slopvac-8l4.12`) reads the config
//! ranges, builds an [`Updater`] and prints the [`UpdateReport`].
//!
//! # What update does
//!
//! Update needs the network. Offline it fails with [`UpdateError::Offline`]
//! (exit 2) before it reads anything, because it has nothing to resolve from.
//! It never prompts and never touches the trust store: a new version is
//! content the user has not reviewed, so `plugins trust` stays a separate step
//! (a plugin that needs re-trust is refused at spawn, not here). For each code plugin that it
//! moves, it reads the declaration from the verified manifest of the new version
//! ([`PluginUpdate::declaration`]), and `plugins update` prints how it differs from the trusted
//! declaration before update writes the lock.
//!
//! Online, it gets the revocation list ([`Revocations::refresh`]), then for each
//! OCI entry in scope:
//!
//! 1. lists the repository's semver tags (tags that fail the OCI tag grammar are skipped; one listing per repository) and picks the
//!    highest version the config range allows ([`outdated`]);
//! 2. fetches that version's manifest and takes its digest from the bytes;
//! 3. verifies the signed statement under the [`KeyPolicy`], with the lock's
//!    version and `notBefore` as the rollback floor (threat model K1-K3), so a
//!    statement older than the lock is refused. An entry that has no signature
//!    yet has no floor, which lets `update` sign it after the user pins a key;
//! 4. refuses an artifact digest or a signing key on the revocation list (K5).
//!
//! A refusal is per plugin: the other plugins still update and the report names the
//! reason ([`Outcome::Refused`]), and the exit code is 2. Entries that are not
//! OCI sources, or have no range, are left as they are. A newer version the
//! range excludes is never taken; the report names it
//! ([`PluginUpdate::outside_range`]).
//!
//! The new lock is written in canonical form through a temporary file and a
//! rename, only when it differs from the file, so a second run changes nothing.
//! The lock is `.slopvac/plugins.lock` under the project root. Update reaches it
//! through a directory handle that never follows a link, reads at most 1 MiB,
//! and holds an exclusive lock on a guard file ([`GUARD_PATH`]) from read to
//! write.
//! Update does not extract anything; `plugins sync` installs the new lock. It caches the
//! verified plugin layer, as sync does, and reads its manifest from that copy.
//!
//! `plugins add` locks one new OCI entry through the same listing, checks, guard and lock
//! write. With no lock entry to replace, it has no rollback floor, and it creates a missing
//! `.slopvac` directory and lock file.
//!
//! The kind is the one that the verified artifact type names, so a new version may change it.
//! `slopvac_api` and the `requires` ids come from the manifest of the new version, after its id,
//! version and kind are checked against what was verified ([`SyncError::ManifestMismatch`]).
//! A version whose `slopvac_api` this build does not implement is refused
//! ([`SyncError::ApiUnsupported`]), and the old entry stays. The report names each change of
//! `slopvac_api` or `requires` ([`PluginUpdate::api_change`], [`PluginUpdate::requires_change`]).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};
use slopvac_model::ApiVersion;
use thiserror::Error;

use crate::apply::ApplyError;
use crate::apply::fs::{self, Current, Expect, nonblocking};

use crate::extract::{Limits, manifest_of_targz};
use crate::lock::{
    LockError, LockedPlugin, Lockfile, MAX_LOCK_BYTES, PluginId, PluginKind, Signature, Source,
    SourceKind, Version, VersionReq, outdated,
};
use crate::manifest_head::ManifestHead;
use crate::messages::sync::{self as messages, SyncPhrase};
use crate::oci::{Client, Descriptor, MEDIA_MANIFEST, Reference, Target, valid_tag};
use crate::provenance::{HeldRecord, ProvenanceError, ProvenanceStore};
use crate::revoke::{RevocationError, RevocationList, RevocationNotice, Revocations};
use crate::sign::{Expectation, KeyPolicy, fetch_and_verify};
use crate::sync::{
    ARTIFACT_TYPE_CODE, ARTIFACT_TYPE_DATA, Content, Fetched, Network, Store, SyncError, Syncer,
    payload_layer, refuse_listed_artifact, update_layer, verified_kind,
};
use crate::trust::DeclSummary;

/// The lock file, relative to the project root.
pub const LOCK_PATH: &str = ".slopvac/plugins.lock";
/// How long update waits for the guard lock before it gives up.
pub const GUARD_TIMEOUT: Duration = Duration::from_secs(30);
/// The guard file next to the lock. An exclusive lock on it serialises updates.
/// It stays after the run; keep it out of version control.
pub const GUARD_PATH: &str = ".slopvac/plugins.lock.guard";
const LOCK_DIR: &str = ".slopvac";
const LOCK_NAME: &str = "plugins.lock";
const GUARD_NAME: &str = "plugins.lock.guard";

/// Why update could not run at all. Every variant makes the command exit 2.
/// A refusal of one plugin is not an error; see [`Outcome::Refused`].
#[derive(Debug, Error)]
pub enum UpdateError {
    /// Offline mode. Update has no cache to resolve from.
    #[error("{}", crate::messages::offline_network_needed("plugins update"))]
    Offline,
    /// Another update holds the guard lock and did not release it in time.
    #[error("{}", messages::update_busy(path, timeout.as_secs_f32()))]
    Busy {
        /// The guard file.
        path: String,
        /// How long update waited.
        timeout: Duration,
    },
    /// Windows: the replacement primitive resolves paths in a way a junction
    /// swap can redirect, so lock writes are refused (as in [`crate::apply`]).
    #[error("{}", messages::unsupported_on_windows(.0))]
    UnsupportedOnWindows(String),
    /// A named plugin is not in the lock.
    #[error("{}", messages::update_unknown_plugin(.0))]
    UnknownPlugin(PluginId),
    /// The lock file is unreadable, too large or invalid.
    #[error("{}", messages::update_lock_file(path, message))]
    Lock {
        /// The file.
        path: String,
        /// What is wrong.
        message: String,
    },
    /// The revocation list could not be fetched or verified.
    #[error(transparent)]
    Revocation(#[from] RevocationError),
    /// The new lock could not be written.
    #[error("{}", messages::update_write(path, source))]
    Write {
        /// The file.
        path: String,
        /// The cause.
        #[source]
        source: std::io::Error,
    },
    /// The lock has an access ACL that a replacement would lose, so it is not replaced.
    #[error("{}", crate::messages::transport::apply_acl_present(.0))]
    LockAcl(String),
    /// A lock entry is below the provenance floor of its id, or the provenance record cannot be
    /// used (plugins.md, section 7).
    #[error(transparent)]
    Provenance(#[from] ProvenanceError),
}

impl UpdateError {
    /// The exit code. Slopvac uses no other failing code for an incomplete run.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        2
    }

    /// The stable error code of the contract (policies.md, section 1.3), where
    /// one exists.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Offline => "offline-network-needed",
            Self::UnknownPlugin(_) => "update-plugin-unknown",
            Self::Busy { .. } => "update-lock-busy",
            Self::UnsupportedOnWindows(_) => "unsupported-on-windows",
            Self::Revocation(e) => e.code(),
            Self::Provenance(ProvenanceError::Downgrade { .. }) => "lock-provenance-downgrade",
            Self::Provenance(_) => "plugins-store-failed",
            _ => "update-failed",
        }
    }
}

/// What update did with one plugin.
#[derive(Debug)]
pub enum Outcome {
    /// The lock entry moved to a newer version.
    Updated {
        /// The new version.
        to: Version,
    },
    /// Nothing newer in range (or the entry is not in scope).
    Unchanged,
    /// A newer in-range version exists but failed a check. The old entry stays.
    Refused(SyncError),
}

/// The result for one plugin.
#[derive(Debug)]
pub struct PluginUpdate {
    /// Plugin id.
    pub id: PluginId,
    /// The version the lock held before.
    pub locked: Version,
    /// What happened.
    pub outcome: Outcome,
    /// The newest stable version above the lock that the range excludes, when
    /// it is newer than what update chose. Changing the range is up to the user.
    pub outside_range: Option<Version>,
    /// The `slopvac_api` of the old entry and of the new one, when the update changed it.
    pub api_change: Option<(u64, u64)>,
    /// What the update changed in `requires`, when it changed anything.
    pub requires_change: Option<RequiresChange>,
    /// The declaration of the new version of a code plugin, read from its verified manifest,
    /// when update moved the plugin and its manifest declares one (`ManifestHead::declaration`).
    /// `plugins update` prints how it differs from the declaration that the user trusted.
    pub declaration: Option<DeclSummary>,
}

/// The ids that the new version of a plugin requires and the old one did not, and the reverse.
/// Each list is sorted, and at least one is not empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequiresChange {
    /// Ids that only the new version requires.
    pub added: Vec<PluginId>,
    /// Ids that the installed version requires and the new one does not.
    pub removed: Vec<PluginId>,
}

impl RequiresChange {
    /// The change from `old` to `new`, or `None` when both hold the same ids.
    fn between(old: &[PluginId], new: &[PluginId]) -> Option<Self> {
        let old: BTreeSet<&PluginId> = old.iter().collect();
        let new: BTreeSet<&PluginId> = new.iter().collect();
        let added: Vec<PluginId> = new.difference(&old).map(|id| (*id).clone()).collect();
        let removed: Vec<PluginId> = old.difference(&new).map(|id| (*id).clone()).collect();
        (!added.is_empty() || !removed.is_empty()).then_some(Self { added, removed })
    }
}

/// What update did, sorted by plugin id.
#[derive(Debug, Default)]
pub struct UpdateReport {
    /// One entry per plugin in scope.
    pub plugins: Vec<PluginUpdate>,
    /// Revocation-list notices. They do not fail the run.
    pub notices: Vec<RevocationNotice>,
    /// Whether the lock file was rewritten.
    pub wrote_lock: bool,
    /// The new lock entry of each plugin that update moved, whose signature it verified, in
    /// the order of [`Self::plugins`]. `plugins update` records their provenance floors.
    pub moved: Vec<LockedPlugin>,
}

impl UpdateReport {
    /// 2 when any plugin was refused, otherwise 0.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        if self
            .plugins
            .iter()
            .any(|p| matches!(p.outcome, Outcome::Refused(_)))
        {
            2
        } else {
            0
        }
    }
}

type GuardWaitHook = Arc<dyn Fn() + Send + Sync>;

/// Replace the lock in `dir`, shown as `shown`, with `canonical`, only while it still holds
/// `text`, the bytes that update read.
fn write_lock(dir: &Dir, shown: &str, text: &str, canonical: &str) -> Result<(), UpdateError> {
    fs::replace_bounded(
        dir,
        OsStr::new(LOCK_NAME),
        shown,
        &Expect::Bytes(text.as_bytes()),
        canonical.as_bytes(),
        &mut |_| {},
    )
    .map_err(|e| lock_write_error(shown, &e))
    .map(|_| ())
}
/// The error of a failed lock write: the ACL refusal keeps its own variant.
fn lock_write_error(shown: &str, e: &ApplyError) -> UpdateError {
    match e {
        ApplyError::AclPresent(_) => UpdateError::LockAcl(shown.to_owned()),
        _ => UpdateError::Write {
            path: shown.to_owned(),
            source: std::io::Error::other(e.to_string()),
        },
    }
}

/// Refuse a lock with an access ACL before anything is written, so no config is written and no
/// provenance successor is recorded for a lock that is not replaced. The lock write checks again.
fn refuse_lock_acl(dir: &Dir, shown: &str) -> Result<(), UpdateError> {
    fs::refuse_acl(dir, OsStr::new(LOCK_NAME), shown, MAX_LOCK_BYTES as u64)
        .map_err(|e| lock_write_error(shown, &e))
}
/// The provenance record that update holds from its check to its lock write.
struct HeldFloor {
    held: HeldRecord,
    /// `--allow-provenance-downgrade`: the floor comparison is waived.
    allow: bool,
    /// Each entry below a floor that marks a pending successor, and that successor's digest.
    deferred: Vec<(LockedPlugin, String)>,
}

impl HeldFloor {
    /// Refuse each deferred entry that `moved` does not move to exactly its pending successor.
    fn confirm(&self, project_root: &Path, moved: &[LockedPlugin]) -> Result<(), ProvenanceError> {
        for (locked, digest) in &self.deferred {
            let to = moved.iter().find(|m| m.id == locked.id);
            self.held.confirm(project_root, locked, to, digest)?;
        }
        Ok(())
    }
}

/// Resolves newer plugin versions and rewrites the lock.
pub struct Updater<'a> {
    store: &'a Store,
    network: Network<'a>,
    policy: &'a KeyPolicy,
    revocations: &'a Revocations,
    guard_timeout: Duration,
    listing_budget: u64,
    guard_wait_hook: Option<GuardWaitHook>,
    host_api: u64,
    provenance: Option<(&'a ProvenanceStore, bool)>,
    lock_write_fault: bool,
}

impl<'a> Updater<'a> {
    /// `store` is the plugin store, where update caches the verified plugin layer of each new
    /// version. `policy` carries the keys; `revocations` says where the revocation list comes
    /// from and is cached.
    #[must_use]
    pub fn new(
        store: &'a Store,
        network: Network<'a>,
        policy: &'a KeyPolicy,
        revocations: &'a Revocations,
    ) -> Self {
        Self {
            store,
            network,
            policy,
            revocations,
            guard_timeout: GUARD_TIMEOUT,
            listing_budget: LISTING_BUDGET_BYTES,
            guard_wait_hook: None,
            host_api: u64::from(ApiVersion::highest_supported().get()),
            provenance: None,
            lock_write_fault: false,
        }
    }

    /// Check the lock against the provenance floors in `store` before anything is fetched, and
    /// record the floor of each entry that update moves before the lock is written, all under
    /// the record's write guard (plugins.md, section 7). `allow_downgrade` waives the check only;
    /// the record is still read and must be valid.
    #[must_use]
    pub fn with_provenance_floor(
        mut self,
        store: &'a ProvenanceStore,
        allow_downgrade: bool,
    ) -> Self {
        self.provenance = Some((store, allow_downgrade));
        self
    }

    /// Test seam: the lock write fails, as a full disk would make it, after everything before it
    /// has run. Not part of the supported API.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_lock_write_fault(mut self) -> Self {
        self.lock_write_fault = true;
        self
    }

    /// Test seam: take `api` as the highest extension API this build implements, so a test can
    /// update to a version that raises `slopvac_api`. Not part of the supported API.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_host_api(mut self, api: u64) -> Self {
        self.host_api = api;
        self
    }

    /// Test seam: `hook` runs each time update finds the guard held and is
    /// about to wait. Not part of the supported API.
    #[doc(hidden)]
    #[must_use]
    pub fn with_guard_wait_hook(mut self, hook: impl Fn() + Send + Sync + 'static) -> Self {
        self.guard_wait_hook = Some(Arc::new(hook));
        self
    }

    /// Reads at most `bytes` of tag lists per run (default
    /// [`LISTING_BUDGET_BYTES`]).
    #[must_use]
    pub fn with_listing_budget(mut self, bytes: u64) -> Self {
        self.listing_budget = bytes;
        self
    }

    /// Waits at most `timeout` for the guard lock (default [`GUARD_TIMEOUT`]).
    #[must_use]
    pub fn with_guard_timeout(mut self, timeout: Duration) -> Self {
        self.guard_timeout = timeout;
        self
    }

    /// Updates `.slopvac/plugins.lock` under `project_root`.
    ///
    /// All lock I/O goes through a directory handle for the project root and
    /// never follows a link: a `.slopvac` directory or lock file that is a
    /// link, or a lock that is not a regular file, is refused. The lock is read
    /// with a 1 MiB cap. An exclusive lock on [`GUARD_PATH`] is held from the
    /// read to the write, so two updates cannot lose each other's changes; the
    /// write also checks that the lock still holds the bytes that were read.
    ///
    /// `ranges` are the config version requirements by plugin id; a plugin with no
    /// range stays as it is. `only` limits the run to the named plugins; an empty
    /// slice means every plugin.
    ///
    /// # Errors
    /// An [`UpdateError`] when the run cannot start or finish; a plugin that
    /// fails a check is reported in the [`UpdateReport`] instead.
    pub fn update(
        &self,
        project_root: &Path,
        ranges: &BTreeMap<PluginId, VersionReq>,
        only: &[PluginId],
    ) -> Result<UpdateReport, UpdateError> {
        self.update_on(project_root, ranges, only, cfg!(windows), |_| Ok(()))
            .map_err(UpdateFailure::into_run)
    }

    /// [`Updater::update`], with `before_write` run once on the complete report, under the
    /// guard, after every check and before update writes the lock. `plugins update` prints the
    /// declaration differences there, so they are on screen before the lock changes. When
    /// `before_write` fails, the lock and the provenance record stay as they were.
    pub(crate) fn update_then<E>(
        &self,
        project_root: &Path,
        ranges: &BTreeMap<PluginId, VersionReq>,
        only: &[PluginId],
        before_write: impl FnOnce(&UpdateReport) -> Result<(), E>,
    ) -> Result<UpdateReport, UpdateFailure<E>> {
        self.update_on(project_root, ranges, only, cfg!(windows), before_write)
    }

    /// Test seam for [`Updater::update`]: pretend to run on `windows` (or
    /// not). Not part of the supported API.
    #[doc(hidden)]
    pub fn update_seam(
        &self,
        project_root: &Path,
        ranges: &BTreeMap<PluginId, VersionReq>,
        only: &[PluginId],
        windows: bool,
    ) -> Result<UpdateReport, UpdateError> {
        self.update_on(project_root, ranges, only, windows, |_| Ok(()))
            .map_err(UpdateFailure::into_run)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one pass from the read to the lock write; the ACL preflight adds one line"
    )]
    fn update_on<E>(
        &self,
        project_root: &Path,
        ranges: &BTreeMap<PluginId, VersionReq>,
        only: &[PluginId],
        windows: bool,
        before_write: impl FnOnce(&UpdateReport) -> Result<(), E>,
    ) -> Result<UpdateReport, UpdateFailure<E>> {
        let Network::Online(client) = self.network else {
            return Err(UpdateError::Offline.into());
        };
        let shown = project_root.join(LOCK_PATH).display().to_string();
        let lock_error = |message: String| UpdateError::Lock {
            path: shown.clone(),
            message,
        };
        let dir = open_lock_dir(project_root).map_err(|e| lock_error(e.to_string()))?;
        let (_guard, text) = self.guard_and_read(project_root, &dir, &shown)?;
        let text = text.ok_or_else(|| {
            lock_error(ApplyError::Io(messages::update_lock_missing(LOCK_PATH)).to_string())
        })?;
        let lock = Lockfile::parse(&text).map_err(|e: LockError| lock_error(e.to_string()))?;
        if let Some(missing) = only.iter().find(|id| lock.get(id).is_none()) {
            return Err(UpdateError::UnknownPlugin(missing.clone()).into());
        }
        let in_scope = |plugin: &&LockedPlugin| only.is_empty() || only.contains(&plugin.id);
        // The repository of each entry comes from the lock, so an entry that a lock edit moved
        // to another origin is refused before anything is fetched, under the write guard that
        // stays held until the new floors are recorded.
        let mut held = self.hold_floor(project_root, lock.plugins().iter().filter(in_scope))?;
        let current = self
            .revocations
            .refresh(client)
            .map_err(UpdateError::from)?;

        let Listed {
            mut results,
            repos,
            available,
        } = list_candidates(client, &lock, ranges, in_scope, self.listing_budget);
        let newer = outdated(&lock, ranges, &available);

        let mut report = UpdateReport {
            notices: current.notices,
            ..UpdateReport::default()
        };
        let mut next: Vec<LockedPlugin> = lock.plugins().to_vec();
        for plugin in lock.plugins().iter().filter(in_scope) {
            let found = newer.iter().find(|o| o.id == plugin.id);
            let target = found.and_then(|o| o.update.clone());
            let outside_range = found.and_then(|o| {
                o.newest
                    .clone()
                    .filter(|n| *n > o.update.clone().unwrap_or_else(|| plugin.version.clone()))
            });
            let mut api_change = None;
            let mut requires_change = None;
            let mut declaration = None;
            let outcome = if let Some(e) = results.remove(&plugin.id) {
                Outcome::Refused(e)
            } else if let (Some(version), Some(repo)) = (target, repos.get(&plugin.id)) {
                match self.resolve(
                    client,
                    &current.list,
                    &plugin.id,
                    Some(plugin),
                    repo,
                    &version,
                ) {
                    Ok((entry, declared)) => {
                        api_change = (entry.slopvac_api != plugin.slopvac_api)
                            .then_some((plugin.slopvac_api, entry.slopvac_api));
                        requires_change =
                            RequiresChange::between(&plugin.requires, &entry.requires);
                        declaration = declared;
                        report.moved.push(entry.clone());
                        if let Some(slot) = next.iter_mut().find(|p| p.id == plugin.id) {
                            *slot = entry;
                        }
                        Outcome::Updated { to: version }
                    }
                    Err(e) => Outcome::Refused(e),
                }
            } else {
                Outcome::Unchanged
            };
            report.plugins.push(PluginUpdate {
                id: plugin.id.clone(),
                locked: plugin.version.clone(),
                outcome,
                outside_range,
                api_change,
                requires_change,
                declaration,
            });
        }

        let updated = Lockfile::new(next).map_err(|e| lock_error(e.to_string()))?;
        // An entry below a floor that marks a pending successor passes only when this run
        // moved it to exactly that successor.
        if let Some(floor) = &held {
            floor
                .confirm(project_root, &report.moved)
                .map_err(UpdateError::from)?;
        }
        let canonical = updated.to_toml();
        let changed = canonical != text;
        if changed && windows {
            return Err(UpdateError::UnsupportedOnWindows(shown).into());
        }
        before_write(&report).map_err(UpdateFailure::BeforeWrite)?;
        if changed {
            refuse_lock_acl(&dir, &shown)?;
            Self::record_around(held.as_mut(), project_root, &report.moved, || {
                if self.lock_write_fault {
                    return Err(UpdateError::Write {
                        path: shown.clone(),
                        source: std::io::Error::other("injected lock write fault"),
                    });
                }
                write_lock(&dir, &shown, &text, &canonical)
            })?;
            report.wrote_lock = true;
        }
        Ok(report)
    }

    /// Run `write`, the lock write, between recording the floors of `moved` in `held` and
    /// completing them. The floors go first, each marking its entry as the pending successor: a
    /// lock write that fails after it leaves a floor that a retry landing on that entry
    /// completes, never a moved lock with no floor.
    fn record_around(
        mut held: Option<&mut HeldFloor>,
        project_root: &Path,
        moved: &[LockedPlugin],
        write: impl FnOnce() -> Result<(), UpdateError>,
    ) -> Result<(), UpdateError> {
        if let Some(floor) = held.as_deref_mut() {
            floor.held.record(project_root, moved, floor.allow, true)?;
        }
        write()?;
        if let Some(floor) = held {
            floor.held.clear_pending(project_root, moved)?;
        }
        Ok(())
    }

    /// The provenance record under its write guard, checked against `plugins`; `None` when this
    /// updater keeps no floors.
    fn hold_floor<'p>(
        &self,
        project_root: &Path,
        plugins: impl IntoIterator<Item = &'p LockedPlugin>,
    ) -> Result<Option<HeldFloor>, UpdateError> {
        let Some((store, allow)) = self.provenance else {
            return Ok(None);
        };
        let held = store.hold()?;
        let deferred = held
            .check_update(project_root, plugins, allow)?
            .into_iter()
            .map(|(plugin, digest)| (plugin.clone(), digest))
            .collect();
        Ok(Some(HeldFloor {
            held,
            allow,
            deferred,
        }))
    }

    /// `plugins add`: locks `source` for plugin `id` and caches its content. An `oci://`
    /// repository is locked at the highest version that `range` allows, or the highest stable
    /// version when there is no range, resolved and verified as [`Updater::update`] does it.
    /// A path, an `https://` archive or a git commit is read once through `syncer`, as sync
    /// reads it, and locked at the version its manifest declares ([`Updater::content_entry`]).
    /// Only a path needs no network. The entry joins the lock, in place of an entry with the
    /// same id. That entry's signature is the rollback floor. A missing `.slopvac` directory or
    /// lock file is created.
    ///
    /// With a provenance store, the verified entry is checked against the floor of its id under
    /// the record's write guard, as update checks an entry, before `commit` runs; its floor is
    /// recorded as the pending successor before the lock write and completed after it, all under
    /// that guard (plugins.md, section 7).
    ///
    /// `commit` runs once the entry is verified, under the guard and before the lock is written.
    /// When it fails, the lock stays as it was. The revocation notices go into `raised` as soon
    /// as add reads the list, so a caller still has them when add fails after that.
    #[expect(
        clippy::too_many_arguments,
        reason = "`raised` keeps the notices of a failed add, as `Syncer::sync_noting` does"
    )]
    pub(crate) fn add<E>(
        &self,
        project_root: &Path,
        id: &PluginId,
        source: &Source,
        range: Option<&VersionReq>,
        syncer: &Syncer<'_>,
        raised: &mut Vec<RevocationNotice>,
        commit: impl FnOnce(&LockedPlugin) -> Result<(), E>,
    ) -> Result<Added, AddError<E>> {
        if matches!(self.network, Network::Offline) && !matches!(source.kind(), SourceKind::Path(_))
        {
            return Err(UpdateError::Offline.into());
        }
        let shown = project_root.join(LOCK_PATH).display().to_string();
        let lock_error = |message: String| UpdateError::Lock {
            path: shown.clone(),
            message,
        };
        let dir = open_lock_dir_creating(project_root).map_err(|e| lock_error(e.to_string()))?;
        let (_guard, text) = self.guard_and_read(project_root, &dir, &shown)?;
        let lock = match &text {
            Some(text) => Lockfile::parse(text),
            None => Lockfile::new(Vec::new()),
        }
        .map_err(|e: LockError| lock_error(e.to_string()))?;
        let (entry, content) = self.entry_for(id, source, range, lock.get(id), syncer, raised)?;
        let mut next: Vec<LockedPlugin> = lock
            .plugins()
            .iter()
            .filter(|p| p.id != *id)
            .cloned()
            .collect();
        next.push(entry.clone());
        let canonical = Lockfile::new(next)
            .map_err(|e| lock_error(e.to_string()))?
            .to_toml();
        if cfg!(windows) {
            return Err(UpdateError::UnsupportedOnWindows(shown).into());
        }
        // A lock with an access ACL refuses the lock write below. Refuse it here, before
        // `commit` writes the config, so that no config needs putting back; the lock write
        // checks again.
        if text.as_deref() != Some(canonical.as_str()) {
            refuse_lock_acl(&dir, &shown)?;
        }
        // The entry is checked against its id's floor before the config or the lock changes, and
        // the record's guard stays held until the new floor is recorded.
        let held = match self.provenance {
            Some((store, allow)) => {
                let held = store.hold().map_err(UpdateError::from)?;
                held.check(project_root, [&entry], allow)
                    .map_err(UpdateError::from)?;
                Some((held, allow))
            }
            None => None,
        };
        // What the read fetched joins the store only once the entry passed every check above.
        let fetched = match content {
            Some(content) => syncer.keep(content)?,
            None => None,
        };
        commit(&entry).map_err(AddError::Commit)?;
        // The floor goes first, marking the entry as the pending successor, as update does: a
        // lock write that fails after it never leaves a signed lock entry with no floor. A lock
        // write that returns an error puts the record back, so no floor is left for a plugin
        // that was never locked; only an interruption leaves the pending mark.
        let moved = std::slice::from_ref(&entry);
        let mut held = held.map(|(held, allow)| (held.snapshot(), held, allow));
        if let Some((_, held, allow)) = held.as_mut() {
            held.record(project_root, moved, *allow, true)
                .map_err(UpdateError::from)?;
        }
        let expect = match &text {
            Some(text) => Expect::Bytes(text.as_bytes()),
            None => Expect::Absent,
        };
        let written = fs::replace_bounded(
            &dir,
            OsStr::new(LOCK_NAME),
            &shown,
            &expect,
            canonical.as_bytes(),
            &mut |_| {},
        );
        if let Err(e) = written {
            if let Some((before, held, _)) = held.as_mut() {
                // A record that cannot be put back keeps the pending mark, as an interruption
                // would; the lock write error is the one to report.
                let _ = held.restore(std::mem::replace(before, held.snapshot()));
            }
            return Err(lock_write_error(&shown, &e).into());
        }
        // The config and the lock are written: a failure from here on undoes neither.
        if let Some((_, held, _)) = held.as_mut() {
            held.clear_pending(project_root, moved)
                .map_err(|e| AddError::Committed(UpdateError::from(e)))?;
        }
        Ok(Added { entry, fetched })
    }

    /// The lock entry that `add` makes for plugin `id` from `source`, as [`Updater::add`] says,
    /// checked against the revocation list: online the list is refreshed, offline the cached one
    /// is read, as sync reads it, and its notices go into `raised`. `prior` is the lock entry
    /// that the new one replaces. With what the read fetched, still private, for the caller to
    /// keep ([`Syncer::keep`]) once the entry passes every check of the lock.
    fn entry_for<E>(
        &self,
        id: &PluginId,
        source: &Source,
        range: Option<&VersionReq>,
        prior: Option<&LockedPlugin>,
        syncer: &Syncer<'_>,
        raised: &mut Vec<RevocationNotice>,
    ) -> Result<(LockedPlugin, Option<Content>), AddError<E>> {
        let online = || match self.network {
            Network::Online(client) => Ok(client),
            Network::Offline => Err(UpdateError::Offline),
        };
        let current = match self.network {
            Network::Online(client) => self.revocations.refresh(client),
            Network::Offline => self.revocations.cached(),
        }
        .map_err(UpdateError::from)?;
        raised.clone_from(&current.notices);
        let revoked = &current.list;
        let content = |content: Content| -> Result<_, AddError<E>> {
            let entry = self.content_entry(id, source, range, prior, &content, revoked)?;
            Ok((entry, Some(content)))
        };
        Ok(match source.kind() {
            SourceKind::Oci(text) => {
                let client = online()?;
                let (reference, version) = self
                    .newest(client, id, text, range)?
                    .ok_or(AddError::NoVersion)?;
                let entry = self
                    .resolve(client, revoked, id, prior, &reference, &version)?
                    .0;
                (entry, None)
            }
            SourceKind::Path(rel) => content(syncer.path_content(id, rel)?)?,
            SourceKind::Archive(url) => content(syncer.release_content(online()?, id, url)?)?,
            SourceKind::Git { url, commit } => content(syncer.git_content(id, url, commit)?)?,
        })
    }

    /// The lock entry of plugin `id` from `source`, a path, an `https://` archive or a git
    /// commit, whose `content` sync read. The manifest must declare `id`, and it gives the
    /// version, the kind, `slopvac_api` and the `requires` ids, checked as for a version that
    /// update locks. The entry records no signature. `prior` is the entry that it replaces.
    ///
    /// # Errors
    /// [`AddError::NoVersion`] when `range` does not allow the version, and
    /// [`AddError::Refused`] for a manifest that a lock entry cannot follow, an extension API
    /// this slopvac does not implement, or a digest that `revoked` names. A project directory used
    /// in place has no digest that the list can name.
    fn content_entry<E>(
        &self,
        id: &PluginId,
        source: &Source,
        range: Option<&VersionReq>,
        prior: Option<&LockedPlugin>,
        content: &Content,
        revoked: &RevocationList,
    ) -> Result<LockedPlugin, AddError<E>> {
        let mismatch = |field| SyncError::ManifestMismatch {
            id: id.clone(),
            field,
        };
        let head = ManifestHead::parse(id, content.manifest.as_deref())?;
        let version: Version = head
            .version()
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| mismatch("version"))?;
        let kind: PluginKind = head.kind().parse().map_err(|_| mismatch("kind"))?;
        if let Some(api) = head.api_above_cap() {
            return Err(SyncError::ApiUnsupported {
                id: id.clone(),
                version,
                api,
                locked: prior.map(|p| p.slopvac_api),
            }
            .into());
        }
        let (slopvac_api, requires) = head.check_verified(id, &version, kind)?;
        if slopvac_api > self.host_api {
            return Err(SyncError::ApiUnsupported {
                id: id.clone(),
                version,
                api: slopvac_api,
                locked: prior.map(|p| p.slopvac_api),
            }
            .into());
        }
        if range.is_some_and(|r| !r.matches(&version)) {
            return Err(AddError::NoVersion);
        }
        let entry = LockedPlugin {
            id: id.clone(),
            kind,
            version,
            slopvac_api,
            source: source.clone(),
            digest: content.digest.clone(),
            signature: None,
            requires,
        };
        // A directory is exempt by the classification of the read that opened it, as in sync and
        // the load; an archive stays revocable by its digest.
        refuse_listed_artifact(&entry, revoked, content.in_place())?;
        Ok(entry)
    }

    /// Takes the guard lock in `dir`, the `.slopvac` directory under `project_root`, and reads
    /// the lock text, which is `None` when there is no lock file.
    fn guard_and_read(
        &self,
        project_root: &Path,
        dir: &Dir,
        shown: &str,
    ) -> Result<(std::fs::File, Option<String>), UpdateError> {
        let lock_error = |e: ApplyError| UpdateError::Lock {
            path: shown.to_owned(),
            message: e.to_string(),
        };
        let guard =
            take_guard(dir, self.guard_timeout, self.guard_wait_hook.as_deref()).map_err(|e| {
                match e {
                    GuardError::Busy => UpdateError::Busy {
                        path: project_root.join(GUARD_PATH).display().to_string(),
                        timeout: self.guard_timeout,
                    },
                    GuardError::Refused(e) => lock_error(e),
                }
            })?;
        let text = read_lock_if_any(dir, shown).map_err(lock_error)?;
        Ok((guard, text))
    }

    /// The repository that the `oci://` `source` names, pointed at its highest version that
    /// `range` allows, or at its highest stable version with no range. `None` when no tag is
    /// such a version. The config names a repository and the lock pins the version resolved
    /// here, so a tag or digest in `source` is not used: the drift check ignores it too.
    fn newest(
        &self,
        client: &Client,
        id: &PluginId,
        source: &str,
        range: Option<&VersionReq>,
    ) -> Result<Option<(Reference, Version)>, SyncError> {
        let fetch = |source| SyncError::Fetch {
            id: id.clone(),
            source,
        };
        let (registry, repository, _) =
            Reference::parse_parts(source.strip_prefix("oci://").unwrap_or(source))
                .map_err(fetch)?;
        let listing = Reference {
            registry,
            repository,
            target: Target::Tag(String::new()),
        };
        let tags = client
            .list_tags_within(&listing, &AtomicU64::new(self.listing_budget))
            .map_err(fetch)?;
        let version = versions_of(&tags)
            .into_iter()
            .filter(|v| range.map_or(v.pre.is_empty(), |r| r.matches(v)))
            .max();
        Ok(version.map(|v| (listing.with_target(Target::Tag(v.to_string())), v)))
    }
}

/// Why [`Updater::update_then`] wrote no lock, or stopped after it.
#[derive(Debug)]
pub(crate) enum UpdateFailure<E> {
    /// The run could not start or finish, as for [`Updater::update`].
    Run(UpdateError),
    /// The step that runs before the lock write failed. The lock stays as it was.
    BeforeWrite(E),
}

impl UpdateFailure<std::convert::Infallible> {
    /// The run error: no step before the write can fail.
    fn into_run(self) -> UpdateError {
        match self {
            Self::Run(e) => e,
            Self::BeforeWrite(never) => match never {},
        }
    }
}

impl<E> From<UpdateError> for UpdateFailure<E> {
    fn from(e: UpdateError) -> Self {
        Self::Run(e)
    }
}

/// What `plugins add` locked.
#[derive(Debug)]
pub(crate) struct Added {
    /// The new lock entry.
    pub(crate) entry: LockedPlugin,
    /// The git tree that add fetched, or the archive tree that it staged, to lock the entry, for
    /// the install to use.
    pub(crate) fetched: Option<Fetched>,
}

/// Why `plugins add` locked nothing.
#[derive(Debug)]
pub(crate) enum AddError<E> {
    /// The run could not start or finish, as for `update`.
    Run(UpdateError),
    /// The version failed a check, as a refusal of `update` does.
    Refused(SyncError),
    /// No tag of the repository is a version that the range allows.
    NoVersion,
    /// The step that runs before the lock write failed.
    Commit(E),
    /// The config and the lock are written, and a later step failed: the provenance record
    /// still marks the new entry as the pending successor. Neither file is undone.
    Committed(UpdateError),
}

impl<E> From<UpdateError> for AddError<E> {
    fn from(e: UpdateError) -> Self {
        Self::Run(e)
    }
}

impl<E> From<SyncError> for AddError<E> {
    fn from(e: SyncError) -> Self {
        Self::Refused(e)
    }
}

/// What listing the registries found, by plugin id.
pub(crate) struct Listed {
    /// Plugins whose listing failed.
    pub(crate) results: BTreeMap<PluginId, SyncError>,
    pub(crate) repos: BTreeMap<PluginId, Reference>,
    pub(crate) available: BTreeMap<PluginId, Vec<Version>>,
}

/// Most tag bytes update reads from registries in one run.
pub const LISTING_BUDGET_BYTES: u64 = 64 << 20;

/// Lists each distinct repository once and keeps at most two versions per plugin:
/// the highest in range and the highest stable one. The full tag list is
/// dropped as soon as the plugins of its repository are reduced.
///
/// Tags that fail the OCI tag grammar (including its 128-byte limit) are
/// skipped before they reach semver parsing. The tag bytes read across all
/// repositories count against `budget`; past it, the remaining plugins are
/// refused.
pub(crate) fn list_candidates(
    client: &Client,
    lock: &Lockfile,
    ranges: &BTreeMap<PluginId, VersionReq>,
    in_scope: impl Fn(&&LockedPlugin) -> bool,
    budget: u64,
) -> Listed {
    let mut listed = Listed {
        results: BTreeMap::new(),
        repos: BTreeMap::new(),
        available: BTreeMap::new(),
    };
    let mut groups: BTreeMap<(String, String), Vec<(&LockedPlugin, Reference)>> = BTreeMap::new();
    for plugin in lock.plugins().iter().filter(in_scope) {
        let SourceKind::Oci(text) = plugin.source.kind() else {
            continue;
        };
        if !ranges.contains_key(&plugin.id) {
            continue;
        }
        match reference_of(plugin, text) {
            Ok(r) => groups
                .entry((r.registry.clone(), r.repository.clone()))
                .or_default()
                .push((plugin, r)),
            Err(e) => {
                listed.results.insert(plugin.id.clone(), e);
            }
        }
    }
    let allowance = AtomicU64::new(budget);
    for plugins in groups.into_values() {
        let fail = |plugin: &LockedPlugin, why: SyncErrorKind| match why {
            SyncErrorKind::Fetch(source) => SyncError::Fetch {
                id: plugin.id.clone(),
                source,
            },
            SyncErrorKind::Budget => {
                SyncError::source_text(plugin.id.clone(), messages::update_budget(budget))
            }
        };
        let tags = client
            .list_tags_within(&plugins[0].1, &allowance)
            .map_err(|e| {
                if allowance.load(Ordering::Relaxed) == 0 {
                    SyncErrorKind::Budget
                } else {
                    SyncErrorKind::Fetch(e)
                }
            });
        let tags = match tags {
            Ok(tags) => tags,
            Err(why) => {
                for (plugin, _) in &plugins {
                    listed
                        .results
                        .insert(plugin.id.clone(), fail(plugin, why.clone()));
                }
                continue;
            }
        };
        let versions = versions_of(&tags);
        drop(tags);
        for (plugin, reference) in plugins {
            let Some(req) = ranges.get(&plugin.id) else {
                continue;
            };
            let newer = || versions.iter().filter(|v| **v > plugin.version);
            let best = newer().filter(|v| req.matches(v)).max().cloned();
            let newest = newer().filter(|v| v.pre.is_empty()).max().cloned();
            let mut kept: Vec<Version> = best.into_iter().chain(newest).collect();
            kept.sort();
            kept.dedup();
            listed.repos.insert(plugin.id.clone(), reference);
            listed.available.insert(plugin.id.clone(), kept);
        }
    }
    listed
}

#[derive(Clone)]
enum SyncErrorKind {
    Fetch(crate::oci::OciError),
    Budget,
}

/// Opens `.slopvac` under the project root without following links.
fn open_lock_dir(project_root: &Path) -> Result<Dir, ApplyError> {
    let root = Dir::open_ambient_dir(project_root, ambient_authority())
        .map_err(|e| ApplyError::io(project_root.display(), &e))?;
    root.open_dir_nofollow(LOCK_DIR)
        .map_err(|e| ApplyError::PathRefused(messages::update_lock_dir(LOCK_DIR, &e)))
}

/// As [`open_lock_dir`], but creates `.slopvac` when it is missing.
fn open_lock_dir_creating(project_root: &Path) -> Result<Dir, ApplyError> {
    let root = Dir::open_ambient_dir(project_root, ambient_authority())
        .map_err(|e| ApplyError::io(project_root.display(), &e))?;
    match root.create_dir(LOCK_DIR) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(ApplyError::io(LOCK_DIR, &e)),
    }
    root.open_dir_nofollow(LOCK_DIR)
        .map_err(|e| ApplyError::PathRefused(messages::update_lock_dir(LOCK_DIR, &e)))
}

enum GuardError {
    Busy,
    Refused(ApplyError),
}

impl From<ApplyError> for GuardError {
    fn from(e: ApplyError) -> Self {
        Self::Refused(e)
    }
}

/// Takes the exclusive guard lock, waiting at most `timeout`; it is released
/// when the file is dropped.
///
/// The file is created private (0600). An existing one must be a plain file
/// that the current user owns and that grants nothing to group or others,
/// checked on the open handle: another user who could open it could also lock
/// it and stall every update.
fn take_guard(
    dir: &Dir,
    timeout: Duration,
    on_wait: Option<&(dyn Fn() + Send + Sync)>,
) -> Result<std::fs::File, GuardError> {
    let name = OsStr::new(GUARD_NAME);
    match dir.symlink_metadata(name) {
        Ok(m) if !m.is_file() => return Err(ApplyError::NotRegularFile(GUARD_PATH.into()).into()),
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(ApplyError::io(GUARD_PATH, &e).into()),
    }
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    nonblocking(&mut opts)?;
    let file = dir
        .open_with(name, &opts)
        .map_err(|e| ApplyError::io(GUARD_PATH, &e))?;
    let meta = file
        .metadata()
        .map_err(|e| ApplyError::io(GUARD_PATH, &e))?;
    if !meta.is_file() {
        return Err(ApplyError::NotRegularFile(GUARD_PATH.into()).into());
    }
    #[cfg(unix)]
    {
        use cap_std::fs::MetadataExt;
        let me = rustix::process::getuid().as_raw();
        if meta.uid() != me || meta.mode() & 0o077 != 0 {
            return Err(ApplyError::PathRefused(messages::update_guard_private(GUARD_PATH)).into());
        }
    }
    let file = file.into_std();
    let deadline = Instant::now() + timeout;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                if let Some(hook) = on_wait {
                    hook();
                }
                if Instant::now() >= deadline {
                    return Err(GuardError::Busy);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(ApplyError::io(GUARD_PATH, &e).into());
            }
        }
    }
}

/// The lock text, or `None` when there is no lock file.
fn read_lock_if_any(dir: &Dir, shown: &str) -> Result<Option<String>, ApplyError> {
    let max = MAX_LOCK_BYTES as u64;
    let bytes = match fs::read_current_limited(dir, OsStr::new(LOCK_NAME), shown, max)? {
        Current::File(bytes) => bytes,
        Current::Absent => return Ok(None),
    };
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| ApplyError::Io(messages::update_lock_not_utf8(LOCK_PATH)))
}

fn reference_of(plugin: &LockedPlugin, text: &str) -> Result<Reference, SyncError> {
    Reference::parse(text.strip_prefix("oci://").unwrap_or(text)).map_err(|source| {
        SyncError::Fetch {
            id: plugin.id.clone(),
            source,
        }
    })
}

/// The versions that a tag list names: tags that pass the OCI tag grammar and parse as semver
/// with no build metadata.
fn versions_of(tags: &[String]) -> Vec<Version> {
    tags.iter()
        .filter(|t| valid_tag(t))
        .filter_map(|t| Version::parse(t).ok())
        .filter(|v| v.build.is_empty())
        .collect()
}

impl Updater<'_> {
    /// Fetches, verifies and checks `version` of plugin `id`. Returns the new entry and the
    /// declaration of a code plugin's manifest. `prior` is the lock entry that the new one
    /// replaces: its signature sets the rollback floor.
    fn resolve(
        &self,
        client: &Client,
        revoked: &RevocationList,
        id: &PluginId,
        prior: Option<&LockedPlugin>,
        repository: &Reference,
        version: &Version,
    ) -> Result<(LockedPlugin, Option<DeclSummary>), SyncError> {
        let layout = |why: &str| SyncError::Layout {
            id: id.clone(),
            why: why.to_owned(),
        };
        let fetch = |source| SyncError::Fetch {
            id: id.clone(),
            source,
        };
        let tag = version.to_string();
        let fetched = client
            .fetch_manifest(&repository.with_target(Target::Tag(tag.clone())))
            .map_err(fetch)?;
        if fetched.media_type != MEDIA_MANIFEST {
            return Err(layout(SyncPhrase::ManifestNotImage.as_static()));
        }
        if revoked.revokes_digest(fetched.digest.as_str()) {
            return Err(SyncError::Revoked {
                id: id.clone(),
                what: messages::revoked_artifact(&fetched.digest),
            });
        }
        let manifest = fetched
            .manifest()
            .map_err(|e| layout(&messages::manifest_parse(&e)))?;
        let layer = payload_layer(&manifest, &Limits::default()).map_err(layout)?;

        let namespace = repository.repository.split('/').next().unwrap_or_default();
        let by_digest = repository.with_target(Target::Digest(fetched.digest.clone()));
        let locked_version = prior.map(|p| p.version.to_string());
        let expect = Expectation {
            id: id.as_str(),
            registry: &repository.registry,
            namespace,
            version: &tag,
            // A new version may change kind: the lock records the kind that the signed type names.
            artifact_types: &[ARTIFACT_TYPE_DATA, ARTIFACT_TYPE_CODE],
            floor: prior
                .zip(locked_version.as_deref())
                .and_then(|(p, v)| p.signature.as_ref().map(|s| (v, s.not_before.as_str()))),
            allow_downgrade: false,
        };
        let verified = fetch_and_verify(client, &by_digest, &manifest, self.policy, &expect)
            .map_err(|source| SyncError::Sign {
                id: id.clone(),
                source,
            })?;
        let kind = verified_kind(id, &verified.statement().artifact_type)?;
        let key_id = verified.key().key_id();
        if revoked.revokes_key(&key_id) {
            return Err(SyncError::Revoked {
                id: id.clone(),
                what: messages::revoked_key(&key_id),
            });
        }

        let (slopvac_api, requires, declaration) = self.manifest_fields(
            client,
            &by_digest,
            layer,
            id,
            prior.map(|p| p.slopvac_api),
            version,
            kind,
        )?;

        let source_text = match &repository.target {
            Target::Digest(_) => format!(
                "oci://{}/{}@{}",
                repository.registry, repository.repository, fetched.digest
            ),
            Target::Tag(_) => format!(
                "oci://{}/{}:{tag}",
                repository.registry, repository.repository
            ),
        };
        let invalid = |why: String| SyncError::source_text(id.clone(), why);
        let entry = LockedPlugin {
            id: id.clone(),
            kind,
            version: version.clone(),
            slopvac_api,
            source: Source::from_str(&source_text).map_err(|e| invalid(e.to_string()))?,
            digest: fetched
                .digest
                .as_str()
                .parse()
                .map_err(|e: crate::lock::ValueError| invalid(e.to_string()))?,
            signature: Some(Signature {
                key_id: key_id
                    .parse()
                    .map_err(|e: crate::lock::ValueError| invalid(e.to_string()))?,
                not_before: verified
                    .statement()
                    .not_before
                    .parse()
                    .map_err(|e: crate::lock::ValueError| invalid(e.to_string()))?,
            }),
            requires,
        };
        Ok((entry, declaration))
    }

    /// `slopvac_api`, the `requires` ids and the declaration of `version` of plugin `id`, from
    /// the manifest in its plugin layer `layer`. The declaration is that of a code plugin
    /// ([`ManifestHead::declaration`]), read from the same parse of the same bytes as the other
    /// fields. `locked` is the `slopvac_api` of the entry that the new one replaces.
    /// The caller has verified the manifest that names `layer` and checked it
    /// against the revocation list. The layer comes from [`update_layer`] under the store lock,
    /// which removes nothing from the store, and the manifest is read from the private copy,
    /// under every extraction rule and limit. Its id, version and kind must be those that update
    /// verified.
    #[expect(
        clippy::too_many_arguments,
        reason = "one argument per checked field of the verified manifest"
    )]
    fn manifest_fields(
        &self,
        client: &Client,
        by_digest: &Reference,
        layer: &Descriptor,
        id: &PluginId,
        locked: Option<u64>,
        version: &Version,
        kind: PluginKind,
    ) -> Result<(u64, Vec<PluginId>, Option<DeclSummary>), SyncError> {
        let staged = {
            let store_lock = self.store.lock()?;
            update_layer(self.store, &store_lock, id, by_digest, layer, client)?
        };
        let file = staged.open()?;
        let bytes =
            manifest_of_targz(&file, Limits::default()).map_err(|source| SyncError::Extract {
                id: id.clone(),
                source,
            })?;
        drop(file);
        drop(staged);
        let head = ManifestHead::parse(id, bytes.as_deref())?;
        if let Some(api) = head.api_above_cap() {
            return Err(SyncError::ApiUnsupported {
                id: id.clone(),
                version: version.clone(),
                api,
                locked,
            });
        }
        let (slopvac_api, requires) = head.check_verified(id, version, kind)?;
        if slopvac_api > self.host_api {
            return Err(SyncError::ApiUnsupported {
                id: id.clone(),
                version: version.clone(),
                api: slopvac_api,
                locked,
            });
        }
        Ok((
            slopvac_api,
            requires,
            head.declaration().as_ref().map(DeclSummary::of),
        ))
    }
}
