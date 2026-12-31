//! The lock provenance floor (plugins.md, section 7; threat model, section 5.3).
//!
//! A signature binds an artifact to a registry host and namespace, not to a plugin id. A lock
//! edit could therefore point an id that was locked from a signed OCI source at an unsigned git,
//! archive or path source, and `plugins trust` would record the hash of a tree that no publisher
//! signed. The floor closes that path on this machine: once `plugins sync` has verified the
//! signature of an id in a project, or `plugins update` has moved it to a version whose
//! signature it verified, the per-user record keeps the id's source kind, registry host,
//! namespace and signing key. `plugins sync` and `plugins trust` then refuse a lock entry for
//! that id that records no signature, has a source of another kind, or names another registry
//! host or namespace, unless the user passes `--allow-provenance-downgrade`.
//!
//! The record is one private file in the per-user state directory, next to the trust store,
//! keyed by the canonical project root and the plugin id. It records no trust. A machine or a
//! clone that never synced the id has no floor, and a process of the same user can edit the
//! record (threat model, R6).

use std::fs::{DirBuilder, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
use slopvac_fs::{InputKind, WriteOptions};
use thiserror::Error;

use crate::lock::{LockedPlugin, PluginId, SourceKind};
use crate::messages::provenance::{self as messages, ProvenancePhrase};
use crate::oci::Reference;
use crate::sign::PinScope;

/// The file name of the record in the state directory.
pub const FILE_NAME: &str = "provenance.json";
/// The guard lock beside the record.
const LOCK_NAME: &str = "provenance.lock";
/// The largest record the reader accepts.
const MAX_BYTES: u64 = 1 << 20;
/// The version this build reads and writes.
const SCHEMA_VERSION: u32 = 1;
/// The source kind that a floor records. Only an OCI source carries a signature.
const OCI: &str = "oci";

/// Errors of the provenance floor.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ProvenanceError {
    /// A lock entry no longer meets the floor that a verified signature set for its id.
    #[error("{}", messages::downgrade(.id.as_str(), .origin, .change))]
    Downgrade {
        /// The plugin id.
        id: PluginId,
        /// The registry host and namespace of the floor, as `<registry>/<namespace>`.
        origin: String,
        /// How the lock entry changed, as a sentence from the catalog.
        change: String,
        /// Why the entry fails, which decides the remedy that `lint` and `doctor` print.
        cause: DowngradeCause,
    },
    /// The record is unreadable or invalid. It is never treated as empty. The text names the
    /// file as `<external>/<file name>`, because the record is outside every project.
    #[error("{}", messages::damaged(&slopvac_fs::display_external(.path), .why))]
    Damaged {
        /// The file.
        path: PathBuf,
        /// What is wrong, as a fixed phrase that quotes nothing from the file.
        why: &'static str,
    },
    /// A file system operation failed.
    #[error("{}", messages::io(.what, &.source.to_string()))]
    Io {
        /// The operation, as a fixed phrase.
        what: &'static str,
        /// The cause, whose text names no path.
        #[source]
        source: io::Error,
    },
}

/// The cause of a [`ProvenanceError::Downgrade`]. Only [`Self::Changed`] is a downgrade that
/// `plugins sync --allow-provenance-downgrade` accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DowngradeCause {
    /// The entry has another source kind, or names another registry host or namespace.
    Changed,
    /// A signed-source OCI entry records no signature any more. `plugins sync` refuses an
    /// unsigned OCI entry, flag or not.
    SignatureDropped,
    /// A signed-source OCI entry keeps its signature, but its source is not a valid reference
    /// with a tag or digest. `plugins sync` rejects the same reference, flag or not.
    InvalidReference,
}

impl ProvenanceError {
    /// The text of this error when `plugins sync` reports it. A dropped signature and an
    /// invalid reference are not downgrades that the flag accepts, because sync refuses both
    /// either way, so their text names no flag. Every other error reads as its own text.
    #[must_use]
    pub(crate) fn at_sync(&self) -> String {
        match self {
            Self::Downgrade {
                id,
                origin,
                cause: DowngradeCause::SignatureDropped,
                ..
            } => messages::downgrade_at_sync_unsigned(id.as_str(), origin),
            Self::Downgrade {
                id,
                origin,
                cause: DowngradeCause::InvalidReference,
                ..
            } => messages::downgrade_invalid_reference(id.as_str(), origin),
            other => other.to_string(),
        }
    }

    /// The text of this error when the synced-plugin load, which `lint` and `doctor` run,
    /// reports it. Those commands take no flag, so a downgrade names the command that accepts
    /// it. Every other error reads as its own text.
    #[must_use]
    pub fn at_load(&self) -> String {
        match self {
            Self::Downgrade {
                id,
                origin,
                cause: DowngradeCause::SignatureDropped,
                ..
            } => messages::downgrade_at_load_unsigned(id.as_str(), origin),
            Self::Downgrade {
                id,
                origin,
                cause: DowngradeCause::InvalidReference,
                ..
            } => messages::downgrade_at_load_invalid_reference(id.as_str(), origin),
            Self::Downgrade {
                id, origin, change, ..
            } => messages::downgrade_at_load(id.as_str(), origin, change),
            other => other.to_string(),
        }
    }
}

/// The floor of one plugin id in one project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Floor {
    /// The canonical path of the project root.
    pub project: String,
    /// The plugin id.
    pub id: String,
    /// The source kind of the verified entry: always `oci`.
    pub source_kind: String,
    /// The registry host of the verified entry.
    pub registry: String,
    /// The namespace of the verified entry.
    pub namespace: String,
    /// The key id of the signature that verified.
    pub key_id: String,
    /// The digest of the successor that `plugins update` verified and recorded this floor for
    /// before it wrote the lock. A later update whose resolution lands on exactly that entry
    /// completes and clears it; every other entry is checked against the floor as usual.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<String>,
}

impl Floor {
    /// The registry host and namespace, as the refusal shows them.
    fn origin(&self) -> String {
        format!("{}/{}", self.registry, self.namespace)
    }
}

/// The file as it is stored.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordFile {
    schema_version: u32,
    /// Required: a record without it is incomplete, not empty. Only an absent file is empty.
    floors: Vec<Floor>,
}

impl Default for RecordFile {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            floors: Vec::new(),
        }
    }
}

/// The registry host and namespace of an OCI source.
fn oci_origin(text: &str) -> Result<(String, String), crate::oci::OciError> {
    let reference = Reference::parse(text.strip_prefix("oci://").unwrap_or(text))?;
    let namespace = reference.repository.split('/').next().unwrap_or_default();
    Ok((reference.registry.clone(), namespace.to_owned()))
}

/// The change of `plugin` that breaks `floor` and its cause, or `None` when the entry meets it.
fn change(floor: &Floor, plugin: &LockedPlugin) -> Option<(String, DowngradeCause)> {
    let kind = plugin.source.kind();
    let SourceKind::Oci(text) = kind else {
        return Some((messages::kind_changed(kind.name()), DowngradeCause::Changed));
    };
    if plugin.signature.is_none() {
        return Some((
            ProvenancePhrase::SignatureDropped.as_static().to_owned(),
            DowngradeCause::SignatureDropped,
        ));
    }
    match oci_origin(text) {
        // The host is compared as a pin scope compares it: case and the HTTPS port 443 name the
        // same origin, any other port another one.
        Ok((registry, namespace))
            if PinScope::new(&registry, &namespace)
                == PinScope::new(&floor.registry, &floor.namespace) =>
        {
            None
        }
        Ok((registry, namespace)) => Some((
            messages::origin_changed(&format!("{registry}/{namespace}")),
            DowngradeCause::Changed,
        )),
        // A source that does not parse cannot be shown to meet the floor, so it fails closed.
        Err(_) => Some((
            ProvenancePhrase::InvalidReference.as_static().to_owned(),
            DowngradeCause::InvalidReference,
        )),
    }
}

/// The floor that `plugin` sets in `project`: a signed OCI entry whose source parses. Sync and
/// update verified the signature of every entry they pass here, so its source parsed there.
fn floor_of(project: &str, plugin: &LockedPlugin) -> Option<Floor> {
    let signature = plugin.signature.as_ref()?;
    let SourceKind::Oci(text) = plugin.source.kind() else {
        return None;
    };
    let Ok((registry, namespace)) = oci_origin(text) else {
        return None;
    };
    Some(Floor {
        project: project.to_owned(),
        id: plugin.id.as_str().to_owned(),
        source_kind: OCI.to_owned(),
        registry,
        namespace,
        key_id: signature.key_id.as_str().to_owned(),
        pending: None,
    })
}

/// The canonical project root, as the record keys it. A root that does not resolve, or is not
/// UTF-8, fails closed.
fn project_key(project_root: &Path) -> Result<String, ProvenanceError> {
    canonical_root(project_root)?
        .into_os_string()
        .into_string()
        .map_err(|_| project_io(io::Error::from(io::ErrorKind::InvalidData)))
}

/// The canonical path of the project root. A root that does not resolve fails closed.
fn canonical_root(project_root: &Path) -> Result<PathBuf, ProvenanceError> {
    std::fs::canonicalize(project_root).map_err(project_io)
}

/// The failure to resolve the project root.
fn project_io(source: io::Error) -> ProvenanceError {
    ProvenanceError::Io {
        what: ProvenancePhrase::Project.as_static(),
        source,
    }
}

/// Test seams at the record's write guard. Not part of the supported API.
#[doc(hidden)]
#[derive(Clone, Default)]
pub struct ProvenanceHooks {
    /// Runs after a check under the guard passes, while the guard is held.
    pub checked: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Runs when another command holds the guard, before this one waits for it.
    pub waiting: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Runs before a pending successor mark is cleared, while the guard is held.
    pub clearing: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Runs after each write of the record, while the guard is held.
    pub written: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl std::fmt::Debug for ProvenanceHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProvenanceHooks").finish_non_exhaustive()
    }
}

/// The per-user provenance record.
#[derive(Debug, Clone)]
pub struct ProvenanceStore {
    dir: PathBuf,
    hooks: ProvenanceHooks,
}

impl ProvenanceStore {
    /// The record in `dir`, the user's state directory. Nothing is created until a write.
    #[must_use]
    pub fn open(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            hooks: ProvenanceHooks::default(),
        }
    }

    /// Test seam: run `hooks` at the write guard. Not part of the supported API.
    #[doc(hidden)]
    #[must_use]
    pub fn with_hooks(mut self, hooks: ProvenanceHooks) -> Self {
        self.hooks = hooks;
        self
    }

    fn path(&self) -> PathBuf {
        self.dir.join(FILE_NAME)
    }

    fn damaged(&self, why: ProvenancePhrase) -> ProvenanceError {
        ProvenanceError::Damaged {
            path: self.path(),
            why: why.as_static(),
        }
    }

    /// Parse the bytes of the record.
    fn parse(&self, raw: &[u8]) -> Result<RecordFile, ProvenanceError> {
        let file: RecordFile =
            serde_json::from_slice(raw).map_err(|_| self.damaged(ProvenancePhrase::Invalid))?;
        if file.schema_version != SCHEMA_VERSION {
            return Err(self.damaged(ProvenancePhrase::Schema));
        }
        Ok(file)
    }

    /// The outcome of a read: the bytes, `None` for a missing file, or the failure.
    fn classify(
        &self,
        read: slopvac_fs::Result<Vec<u8>>,
    ) -> Result<Option<Vec<u8>>, ProvenanceError> {
        match read {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) => match e.input_kind() {
                Some(InputKind::NotFound) => Ok(None),
                Some(InputKind::TooLarge) => Err(self.damaged(ProvenancePhrase::OverCap)),
                Some(InputKind::Symlink | InputKind::NotRegular | InputKind::MultiplyLinked) => {
                    Err(self.damaged(ProvenancePhrase::NotRegular))
                }
                _ => Err(ProvenanceError::Io {
                    what: ProvenancePhrase::Read.as_static(),
                    source: io::Error::other(e.to_string()),
                }),
            },
        }
    }

    /// The record, or an empty one when no file exists. Creates nothing and takes no lock.
    fn read(&self) -> Result<RecordFile, ProvenanceError> {
        let opts = slopvac_fs::ReadOptions::new().reject_multiply_linked(true);
        let read = slopvac_fs::read_capped_regular(&self.path(), MAX_BYTES, opts);
        match self.classify(read)? {
            Some(bytes) => self.parse(&bytes),
            None => Ok(RecordFile::default()),
        }
    }

    /// Every floor of every project, in the order the record holds them.
    ///
    /// # Errors
    /// [`ProvenanceError::Damaged`] for a damaged record, and [`ProvenanceError::Io`] when it
    /// cannot be read.
    pub fn floors(&self) -> Result<Vec<Floor>, ProvenanceError> {
        Ok(self.read()?.floors)
    }

    /// Check each of `plugins`, the entries of the lock of the project at `project_root`, against
    /// the floors of that project. Reads the record only: it creates and writes nothing. The
    /// record is read and checked even with `allow_downgrade`, which waives only the comparison.
    /// The canonical project root is compared with each stored key as a path, so a root that is
    /// not UTF-8 matches no floor, since no floor can be recorded for it.
    ///
    /// # Errors
    /// [`ProvenanceError::Downgrade`] for the first entry, in the order of `plugins`, that records
    /// no signature, has a source other than OCI, or names another registry host or namespace
    /// than its floor, unless `allow_downgrade`. [`ProvenanceError::Damaged`] or
    /// [`ProvenanceError::Io`] when the record cannot be used, and [`ProvenanceError::Io`] when
    /// the record holds a floor and the project root does not resolve.
    pub fn check<'p>(
        &self,
        project_root: &Path,
        plugins: impl IntoIterator<Item = &'p LockedPlugin>,
        allow_downgrade: bool,
    ) -> Result<(), ProvenanceError> {
        let file = self.read()?;
        if allow_downgrade || file.floors.is_empty() {
            return Ok(());
        }
        let root = canonical_root(project_root)?;
        compare(&file, |project| Path::new(project) == root, plugins)
    }

    /// Take the exclusive write guard and read the record under it, so a caller can check the
    /// lock against the floors and record new ones with no other writer in between. The guard
    /// is released when the returned value drops. Creates the state directory.
    ///
    /// # Errors
    /// [`ProvenanceError::Damaged`] for a damaged record, and [`ProvenanceError::Io`] when the
    /// record cannot be locked or read.
    pub fn hold(&self) -> Result<HeldRecord, ProvenanceError> {
        let (dir, guard) = self.lock()?;
        let seen = self.classify(slopvac_fs::read_capped_regular_in(
            &dir,
            Path::new(FILE_NAME),
            MAX_BYTES,
        ))?;
        let file = match &seen {
            Some(bytes) => self.parse(bytes)?,
            None => RecordFile::default(),
        };
        Ok(HeldRecord {
            store: self.clone(),
            dir,
            _guard: guard,
            exists: seen.is_some(),
            file,
        })
    }

    /// Record the floor that each signed OCI entry of `plugins` sets in the project at
    /// `project_root`, under the write guard: [`HeldRecord::record`].
    ///
    /// # Errors
    /// Those of [`Self::hold`] and [`HeldRecord::record`].
    pub fn record<'p>(
        &self,
        project_root: &Path,
        plugins: impl IntoIterator<Item = &'p LockedPlugin>,
        accept_downgrade: bool,
    ) -> Result<(), ProvenanceError> {
        self.hold()?
            .record(project_root, plugins, accept_downgrade, false)
    }

    /// Create the state directory, open it and take the exclusive guard lock, which is released
    /// when the returned file drops.
    fn lock(&self) -> Result<(Dir, File), ProvenanceError> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .map_err(|source| ProvenanceError::Io {
                what: ProvenancePhrase::CreateDir.as_static(),
                source,
            })?;
        let lock_failed = |source| ProvenanceError::Io {
            what: ProvenancePhrase::Lock.as_static(),
            source,
        };
        let guard = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.dir.join(LOCK_NAME))
            .map_err(lock_failed)?;
        match guard.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                if let Some(hook) = &self.hooks.waiting {
                    hook();
                }
                guard.lock().map_err(lock_failed)?;
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(lock_failed(e)),
        }
        let dir =
            Dir::open_ambient_dir(&self.dir, cap_std::ambient_authority()).map_err(|source| {
                ProvenanceError::Io {
                    what: ProvenancePhrase::CreateDir.as_static(),
                    source,
                }
            })?;
        Ok((dir, guard))
    }
}

/// The floor of `plugin`'s id in `project`, when the record holds one.
fn floor_for<'f>(file: &'f RecordFile, project: &str, plugin: &LockedPlugin) -> Option<&'f Floor> {
    floor_where(file, |key| key == project, plugin)
}

/// The floor of `plugin`'s id in the project whose stored key `is_project` accepts.
fn floor_where<'f>(
    file: &'f RecordFile,
    is_project: impl Fn(&str) -> bool,
    plugin: &LockedPlugin,
) -> Option<&'f Floor> {
    file.floors
        .iter()
        .find(|f| is_project(&f.project) && f.id == plugin.id.as_str())
}

/// The refusal of `plugin` for breaking `floor`, or `None` when the entry meets it.
fn downgrade(floor: &Floor, plugin: &LockedPlugin) -> Option<ProvenanceError> {
    change(floor, plugin).map(|(change, cause)| ProvenanceError::Downgrade {
        id: plugin.id.clone(),
        origin: floor.origin(),
        change,
        cause,
    })
}

/// The first of `plugins` below its floor in the project whose stored key `is_project` accepts.
fn compare<'p>(
    file: &RecordFile,
    is_project: impl Fn(&str) -> bool,
    plugins: impl IntoIterator<Item = &'p LockedPlugin>,
) -> Result<(), ProvenanceError> {
    for plugin in plugins {
        if let Some(e) =
            floor_where(file, &is_project, plugin).and_then(|floor| downgrade(floor, plugin))
        {
            return Err(e);
        }
    }
    Ok(())
}

/// The record as a [`HeldRecord`] held it at one point, which [`HeldRecord::restore`] puts back.
#[derive(Debug)]
pub(crate) struct Snapshot {
    floors: Vec<Floor>,
    exists: bool,
}

/// The record read under the exclusive write guard of [`ProvenanceStore::hold`]. The guard is
/// released when this value drops.
#[derive(Debug)]
pub struct HeldRecord {
    store: ProvenanceStore,
    dir: Dir,
    _guard: File,
    exists: bool,
    file: RecordFile,
}

impl HeldRecord {
    fn checked(&self) {
        if let Some(hook) = &self.store.hooks.checked {
            hook();
        }
    }

    /// [`ProvenanceStore::check`] against the record that the guard read.
    ///
    /// # Errors
    /// [`ProvenanceError::Downgrade`] as for [`ProvenanceStore::check`], and
    /// [`ProvenanceError::Io`] when the project root does not resolve.
    pub fn check<'p>(
        &self,
        project_root: &Path,
        plugins: impl IntoIterator<Item = &'p LockedPlugin>,
        allow_downgrade: bool,
    ) -> Result<(), ProvenanceError> {
        if !allow_downgrade && !self.file.floors.is_empty() {
            let project = project_key(project_root)?;
            compare(&self.file, |key| key == project, plugins)?;
        }
        self.checked();
        Ok(())
    }

    /// The check of `plugins update`: as [`Self::check`], except that an entry below a floor
    /// that marks a pending successor is not refused yet. Each such entry is returned with that
    /// successor's digest, for [`Self::confirm`] once update has resolved it.
    ///
    /// # Errors
    /// As for [`Self::check`].
    pub fn check_update<'p>(
        &self,
        project_root: &Path,
        plugins: impl IntoIterator<Item = &'p LockedPlugin>,
        allow_downgrade: bool,
    ) -> Result<Vec<(&'p LockedPlugin, String)>, ProvenanceError> {
        let mut deferred = Vec::new();
        if !allow_downgrade && !self.file.floors.is_empty() {
            let project = project_key(project_root)?;
            for plugin in plugins {
                let Some(floor) = floor_for(&self.file, &project, plugin) else {
                    continue;
                };
                match (downgrade(floor, plugin), &floor.pending) {
                    (None, _) => {}
                    (Some(_), Some(digest)) => deferred.push((plugin, digest.clone())),
                    (Some(e), None) => return Err(e),
                }
            }
        }
        self.checked();
        Ok(deferred)
    }

    /// Accept `locked`, an entry that [`Self::check_update`] deferred, only when update moved it
    /// to `moved` and `moved` is exactly the pending successor `digest` and meets the floor.
    ///
    /// # Errors
    /// [`ProvenanceError::Downgrade`] for `locked` otherwise, and [`ProvenanceError::Io`] when
    /// the project root does not resolve.
    pub fn confirm(
        &self,
        project_root: &Path,
        locked: &LockedPlugin,
        moved: Option<&LockedPlugin>,
        digest: &str,
    ) -> Result<(), ProvenanceError> {
        let project = project_key(project_root)?;
        let Some(floor) = floor_for(&self.file, &project, locked) else {
            return Ok(());
        };
        match moved {
            Some(m) if m.digest.to_string() == digest && downgrade(floor, m).is_none() => Ok(()),
            _ => downgrade(floor, locked).map_or(Ok(()), Err),
        }
    }

    /// Record the floor that each signed OCI entry of `plugins` sets in the project at
    /// `project_root`, replacing the id's earlier floor, and write the record. A caller passes
    /// only entries whose signature it verified. With `accept_downgrade`, the floor of an id
    /// whose entry is not a signed OCI entry is removed. With `pending`, each new floor marks
    /// its entry as the pending successor, which update does before it writes the lock. Nothing
    /// is written when nothing changes.
    ///
    /// # Errors
    /// [`ProvenanceError::Io`] when the project root does not resolve or the record cannot be
    /// written, and [`ProvenanceError::Damaged`] when the new record would pass the size cap.
    pub fn record<'p>(
        &mut self,
        project_root: &Path,
        plugins: impl IntoIterator<Item = &'p LockedPlugin>,
        accept_downgrade: bool,
        pending: bool,
    ) -> Result<(), ProvenanceError> {
        let project = project_key(project_root)?;
        let mut set = Vec::new();
        let mut cleared = Vec::new();
        for plugin in plugins {
            match floor_of(&project, plugin) {
                Some(mut floor) => {
                    floor.pending = pending.then(|| plugin.digest.to_string());
                    set.push(floor);
                }
                None if accept_downgrade => cleared.push(plugin.id.as_str().to_owned()),
                None => {}
            }
        }
        if set.is_empty() && cleared.is_empty() {
            return Ok(());
        }
        let before = self.file.floors.clone();
        self.file.floors.retain(|f| {
            f.project != project || !(cleared.contains(&f.id) || set.iter().any(|s| s.id == f.id))
        });
        self.file.floors.extend(set);
        self.file
            .floors
            .sort_by(|a, b| (&a.project, &a.id).cmp(&(&b.project, &b.id)));
        // An unchanged record is not rewritten, and an absent one is not created empty.
        if self.file.floors == before && (self.exists || before.is_empty()) {
            return Ok(());
        }
        self.write()
    }

    /// Record the floor that `plugin` sets in the project at `project_root` when its id has no
    /// floor there, and write the record, so a sync can install the entry with its floor in
    /// place. A caller passes only an entry whose signature it verified. An id that has a floor
    /// keeps it: [`Self::record`] replaces or removes it once the entry is installed, so a sync
    /// that fails or stops before then leaves the floor as it was.
    ///
    /// # Errors
    /// As for [`Self::record`].
    pub(crate) fn establish(
        &mut self,
        project_root: &Path,
        plugin: &LockedPlugin,
    ) -> Result<(), ProvenanceError> {
        let project = project_key(project_root)?;
        if floor_for(&self.file, &project, plugin).is_some() {
            return Ok(());
        }
        self.record(project_root, [plugin], false, false)
    }

    /// Clear the pending successor of each floor of `plugins` in the project at `project_root`,
    /// once the lock holds those entries.
    ///
    /// # Errors
    /// As for [`Self::record`].
    pub fn clear_pending<'p>(
        &mut self,
        project_root: &Path,
        plugins: impl IntoIterator<Item = &'p LockedPlugin>,
    ) -> Result<(), ProvenanceError> {
        if let Some(hook) = &self.store.hooks.clearing {
            hook();
        }
        let project = project_key(project_root)?;
        let mut changed = false;
        for plugin in plugins {
            if let Some(floor) = self
                .file
                .floors
                .iter_mut()
                .find(|f| f.project == project && f.id == plugin.id.as_str())
                && floor.pending.take().is_some()
            {
                changed = true;
            }
        }
        if changed { self.write() } else { Ok(()) }
    }

    /// The record as this guard holds it now, for [`Self::restore`].
    pub(crate) fn snapshot(&self) -> Snapshot {
        Snapshot {
            floors: self.file.floors.clone(),
            exists: self.exists,
        }
    }

    /// Put back the record that `snapshot` took under this same guard, after a write that the
    /// caller must undo because the step it guarded failed. A record that did not exist is
    /// removed again.
    ///
    /// # Errors
    /// As for [`Self::record`].
    pub(crate) fn restore(&mut self, snapshot: Snapshot) -> Result<(), ProvenanceError> {
        if self.file.floors == snapshot.floors && self.exists == snapshot.exists {
            return Ok(());
        }
        self.file.floors = snapshot.floors;
        if snapshot.exists {
            return self.write();
        }
        match self.dir.remove_file(FILE_NAME) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(ProvenanceError::Io {
                    what: ProvenancePhrase::Write.as_static(),
                    source,
                });
            }
        }
        self.exists = false;
        Ok(())
    }

    fn write(&mut self) -> Result<(), ProvenanceError> {
        let write = |source| ProvenanceError::Io {
            what: ProvenancePhrase::Write.as_static(),
            source,
        };
        let mut bytes =
            serde_json::to_vec_pretty(&self.file).map_err(|e| write(io::Error::other(e)))?;
        bytes.push(b'\n');
        if bytes.len() as u64 > MAX_BYTES {
            return Err(self.store.damaged(ProvenancePhrase::OverCap));
        }
        slopvac_fs::write_atomic(
            &self.dir,
            Path::new(FILE_NAME),
            &bytes,
            WriteOptions::new().forced_mode(0o600),
        )
        .map_err(|e| write(io::Error::other(e.to_string())))?;
        self.exists = true;
        if let Some(hook) = &self.store.hooks.written {
            hook();
        }
        Ok(())
    }
}

#[cfg(test)]
mod at_sync_tests {
    use super::*;

    fn downgrade(cause: DowngradeCause) -> ProvenanceError {
        ProvenanceError::Downgrade {
            id: "fake".parse().expect("valid id"),
            origin: "ghcr.io/slopvac".to_owned(),
            change: "the lock entry changed".to_owned(),
            cause,
        }
    }

    #[test]
    fn sync_text_names_no_flag_for_causes_the_flag_cannot_accept() {
        let dropped = downgrade(DowngradeCause::SignatureDropped).at_sync();
        assert!(dropped.contains("cannot accept"), "{dropped}");
        let invalid = downgrade(DowngradeCause::InvalidReference).at_sync();
        assert!(
            !invalid.contains("--allow-provenance-downgrade"),
            "{invalid}"
        );
        assert!(invalid.contains("correct or restore"), "{invalid}");
    }
}
