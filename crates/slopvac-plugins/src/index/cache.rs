//! The per-index cache (`docs/contract/plugin-index.md`, section 8).
//!
//! Each index has one file, `<name>.json`, in the directory that [`IndexCache::new`] names,
//! inside the per-user cache directory. The file holds the document that the last fetch
//! accepted, the index source, the time of that fetch and, for the default index, its signed
//! evidence: the manifest, statement and `.minisig` as fetched, and the floor the statement
//! sets. A read takes the floor from the stored statement, never from the unsigned copy beside
//! it. The cache does not verify; the reader verifies the evidence again on every read. A file
//! whose source is not the configured one is discarded. A file
//! that does not read back as an accepted document counts as no cache.
//!
//! A write replaces the file atomically under an exclusive lock. For the default index the
//! write re-reads the cached floor under that lock and refuses a document below it, so two
//! searches that run at once cannot lower the floor.
//!
//! Every read, removal and replace goes through one handle on the cache directory, opened
//! without following a link. The directory must belong to the user and be closed to group and
//! others, or nothing in it is read or written (threat model E9, CWE-59 and CWE-732). A write
//! creates a missing directory with mode 0700 and changes the mode of none. The lock file is
//! opened through the same handle, without following a link or blocking, and must be a regular
//! file.

use std::fs::File;
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, DirBuilder, DirBuilderExt, MetadataExt, OpenOptions, OpenOptionsExt};
use rustix::fs::OFlags;
use serde::{Deserialize, Serialize};
use slopvac_fs::{
    InputKind, Op, ReadOptions, WriteOptions, read_capped_regular_in_with, write_atomic_if,
};
use slopvac_messages::Catalog as _;
use thiserror::Error;

use crate::messages::pyenv::{self as messages, PyenvPhrase, PyenvText};
use crate::oci::Manifest;

use super::model::{Index, IndexError, MAX_INDEX_BYTES};
use super::signed::{IndexEvidence, IndexFloor, statement_floor};

/// The schema version of a cache file.
const CACHE_SCHEMA: u32 = 2;
/// The lock file that orders cache writes.
const LOCK_FILE: &str = ".lock";
/// The largest cache file read back: the document, escaped as a JSON string, and its metadata
/// and evidence.
const MAX_CACHE_BYTES: u64 = 2 * MAX_INDEX_BYTES as u64 + (1 << 20);

/// A cache write that failed. A failed write leaves the previous file in place.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum IndexCacheError {
    /// The index name cannot name a cache file.
    #[error("{}", PyenvPhrase::IndexCacheName.as_static())]
    Name,
    /// The cache directory, its lock or the encoding failed. A cache directory that is a link,
    /// belongs to another user or is open to group or others is refused at the directory step,
    /// and a lock file that is a link or not a regular file at the lock step.
    #[error("{}", messages::index_cache_io(.what, &.source.to_string()))]
    Io {
        /// The step that failed.
        what: &'static str,
        /// The stable code of the step.
        code: &'static str,
        /// The cause.
        #[source]
        source: io::Error,
    },
    /// The atomic replace failed before the replace, so the old file stands.
    #[error("{}", messages::index_cache_io(PyenvPhrase::IndexCacheWrite.as_static(), &.0.to_string()))]
    Write(#[source] slopvac_fs::Error),
    /// The cache already holds a default index with a higher floor.
    #[error("{}", PyenvPhrase::IndexCacheFloor.as_static())]
    BelowFloor,
    /// The fetch time or the floor given to the cache is malformed, so the record would read
    /// back as no cache. Nothing is written.
    #[error("{}", PyenvPhrase::IndexCacheRecord.as_static())]
    Record,
    /// The document given to the cache does not read as an index.
    #[error("{0}")]
    Document(#[source] IndexError),
    /// The record would be over the size that a read accepts, so it would read back as no
    /// cache. It is not written, and the old file and its floor stay.
    #[error("{}", PyenvText::IndexTooBig { size: *.size, limit: *.limit })]
    TooLarge {
        /// The size of the record, in bytes.
        size: usize,
        /// The largest record a read accepts, in bytes.
        limit: usize,
    },
}

impl IndexCacheError {
    /// The stable code of the failure.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Name => PyenvPhrase::IndexCacheName.code(),
            Self::Io { code, .. } => code,
            Self::Write(_) => PyenvPhrase::IndexCacheWrite.code(),
            Self::BelowFloor => PyenvPhrase::IndexCacheFloor.code(),
            Self::Record => PyenvPhrase::IndexCacheRecord.code(),
            Self::Document(_) => PyenvText::IndexErrorLine {
                pointer: String::new(),
                message: String::new(),
            }
            .code(),
            Self::TooLarge { size, limit } => PyenvText::IndexTooBig {
                size: *size,
                limit: *limit,
            }
            .code(),
        }
    }
}

/// An accepted index read back from its cache file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedIndex {
    index: Index,
    fetched_at: String,
    evidence: Option<IndexEvidence>,
}

impl CachedIndex {
    /// The cached document.
    #[must_use]
    pub fn index(&self) -> &Index {
        &self.index
    }

    /// The time of the fetch that accepted it, as `YYYY-MM-DDTHH:MM:SSZ`.
    #[must_use]
    pub fn fetched_at(&self) -> &str {
        &self.fetched_at
    }

    /// The floor of the default index: the one its stored statement sets. Extra indexes have
    /// none.
    #[must_use]
    pub fn floor(&self) -> Option<&IndexFloor> {
        self.evidence.as_ref().map(IndexEvidence::floor)
    }

    /// The signed evidence of the default index, to verify again. Extra indexes have none.
    #[must_use]
    pub fn evidence(&self) -> Option<&IndexEvidence> {
        self.evidence.as_ref()
    }

    /// The cached document, taken by value.
    #[must_use]
    pub fn into_index(self) -> Index {
        self.index
    }
}

/// The cache file: a typed model, written with serde.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CacheDoc {
    schema_version: u32,
    source: String,
    fetched_at: String,
    floor: Option<FloorDoc>,
    manifest: Option<Manifest>,
    statement: Option<String>,
    minisig: Option<String>,
    document: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FloorDoc {
    version: String,
    not_before: String,
}

/// The directory that holds one cache file per index.
#[derive(Debug, Clone)]
pub struct IndexCache {
    dir: PathBuf,
    /// The largest cache file that a read accepts and a write produces.
    cap: u64,
    /// A test hook that runs right before a read takes the lock to discard a stale file.
    #[cfg(feature = "test-support")]
    before_lock: Option<Hook>,
    /// A test hook that runs right before a write replaces the file, after the record is staged.
    #[cfg(feature = "test-support")]
    before_replace: Option<Hook>,
}

/// A test hook, shared between clones of a cache.
#[cfg(feature = "test-support")]
#[derive(Clone)]
struct Hook(std::sync::Arc<dyn Fn() + Send + Sync>);

#[cfg(feature = "test-support")]
impl std::fmt::Debug for Hook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hook")
    }
}

impl IndexCache {
    /// A cache in `dir`, a directory inside the per-user cache directory.
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            cap: MAX_CACHE_BYTES,
            #[cfg(feature = "test-support")]
            before_lock: None,
            #[cfg(feature = "test-support")]
            before_replace: None,
        }
    }

    /// Test seam: a cache whose files may be at most `cap` bytes, to test the cap without a
    /// record of 65 MiB.
    #[doc(hidden)]
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn with_cap_for_tests(dir: impl Into<PathBuf>, cap: u64) -> Self {
        Self {
            cap,
            ..Self::new(dir)
        }
    }

    /// Test seam: run `hook` right before a read takes the lock to discard a file for another
    /// source, after it has read that file.
    #[doc(hidden)]
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn with_before_lock_for_tests(mut self, hook: impl Fn() + Send + Sync + 'static) -> Self {
        self.before_lock = Some(Hook(std::sync::Arc::new(hook)));
        self
    }

    /// Test seam: run `hook` right before a write replaces the cache file, once the record is
    /// staged and verified, so a test can make the directory sync after the replace fail.
    #[doc(hidden)]
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn with_before_replace_for_tests(
        mut self,
        hook: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        self.before_replace = Some(Hook(std::sync::Arc::new(hook)));
        self
    }

    /// The cache file of the index `name`, or `None` when `name` is not a slug.
    #[must_use]
    pub fn file(&self, name: &str) -> Option<PathBuf> {
        record_name(name).map(|rel| self.dir.join(rel))
    }

    /// The cached index `name` when its file was written for `source`. A file for another
    /// source is removed, so the old document never shows. `signed` says whether the index is
    /// the default index, whose file must carry its signed evidence. A missing or unreadable
    /// file, and one that does not parse as a record or whose document, time or evidence is
    /// malformed, gives `None`, as does a cache directory that is refused. The cache does not
    /// verify the evidence; the reader does.
    #[must_use]
    pub fn read(&self, name: &str, source: &str, signed: bool) -> Option<CachedIndex> {
        let rel = record_name(name)?;
        let dir = match self.open_dir(false) {
            Ok(dir) => dir,
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    tracing::debug!(kind = %e.kind(), "plugin index cache: directory not used");
                }
                return None;
            }
        };
        let raw = read_raw(&dir, &rel, self.cap)?;
        let doc = parse_doc(&raw)?;
        if doc.source == source {
            return accepted(doc, signed);
        }
        self.discard_stale(&dir, &rel, &raw, source, signed)
    }

    /// Remove the file `rel` in `dir` that was read as `observed` and is for another source.
    /// The file is read again under the lock, and only the record it observed is removed: a
    /// search with the new source may have just written its own file, which is then read.
    fn discard_stale(
        &self,
        dir: &Dir,
        rel: &Path,
        observed: &[u8],
        source: &str,
        signed: bool,
    ) -> Option<CachedIndex> {
        #[cfg(feature = "test-support")]
        if let Some(hook) = &self.before_lock {
            (hook.0)();
        }
        let Ok(_lock) = lock(dir) else {
            tracing::debug!("plugin index cache: stale file kept, no lock");
            return None;
        };
        let raw = read_raw(dir, rel, self.cap)?;
        if raw != observed {
            let doc = parse_doc(&raw)?;
            return if doc.source == source {
                accepted(doc, signed)
            } else {
                None
            };
        }
        // A change of source discards the cache. A failed removal still shows nothing.
        remove_stale(dir, rel);
        None
    }

    /// [`IndexCache::read`] under the cache lock, so the result is the file as it is now and
    /// not one that a concurrent write is replacing. A file for another source is removed at
    /// once: under the lock, what is read is the file as it is. A missing cache directory is
    /// no cache.
    ///
    /// # Errors
    /// A refused cache directory and the failures of the lock. The file is then not read: a
    /// read without the lock could be the file that a concurrent write replaces.
    pub fn read_latest(
        &self,
        name: &str,
        source: &str,
        signed: bool,
    ) -> Result<Option<CachedIndex>, IndexCacheError> {
        let rel = record_name(name).ok_or(IndexCacheError::Name)?;
        let dir = match self.open_dir(false) {
            Ok(dir) => dir,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_error(PyenvPhrase::IndexCacheDir)(e)),
        };
        let _lock = lock(&dir)?;
        let Some(doc) = read_raw(&dir, &rel, self.cap).and_then(|raw| parse_doc(&raw)) else {
            return Ok(None);
        };
        if doc.source == source {
            return Ok(accepted(doc, signed));
        }
        remove_stale(&dir, &rel);
        Ok(None)
    }

    /// Replace the cache file of the extra index `name` with `index`, fetched from `source` at
    /// `now`. A file for another source is not removed first: the replace discards it.
    ///
    /// # Errors
    /// [`IndexCacheError::Record`] when `now` is malformed, [`IndexCacheError::TooLarge`] when
    /// the record is over the size that a read accepts, and the I/O failures of the lock and
    /// the write. The file is unchanged on any error. A write whose replace happened but whose
    /// directory sync after it failed is done: it returns `Ok` and logs a warning.
    pub fn write(
        &self,
        name: &str,
        source: &str,
        now: &str,
        index: &Index,
    ) -> Result<(), IndexCacheError> {
        self.replace(name, source, now, Err(index))
    }

    /// Replace the cache file of the default index `name` with the verified index that
    /// `evidence` holds, fetched from `source` at `now`. The cache checks that the document
    /// reads as an index and keeps it as given, so what it stores is what a read accepts; it
    /// does not verify the evidence. A file for another source is not removed first: the
    /// replace discards it.
    ///
    /// # Errors
    /// [`IndexCacheError::Record`] when `now` or the floor is malformed,
    /// [`IndexCacheError::Document`] when the document does not read as an index,
    /// [`IndexCacheError::BelowFloor`] when the cache already holds a default index with a
    /// higher floor, [`IndexCacheError::TooLarge`] when the record is over the size that a
    /// read accepts, and the I/O failures of the lock and the write. The file and its floor are
    /// unchanged on any error. A write whose replace happened but whose directory sync after it
    /// failed is done: it returns `Ok` and logs a warning, because the new record is the cache.
    pub fn write_default(
        &self,
        name: &str,
        source: &str,
        now: &str,
        evidence: &IndexEvidence,
    ) -> Result<(), IndexCacheError> {
        self.replace(name, source, now, Ok(evidence))
    }

    fn replace(
        &self,
        name: &str,
        source: &str,
        now: &str,
        entry: Result<&IndexEvidence, &Index>,
    ) -> Result<(), IndexCacheError> {
        let Some(rel) = record_name(name) else {
            return Err(IndexCacheError::Name);
        };
        // A record that a read would refuse is never written.
        if crate::sign::utc_seconds(now).is_none()
            || entry.is_ok_and(|e| !e.floor().is_well_formed())
        {
            return Err(IndexCacheError::Record);
        }
        let document = match entry {
            Ok(e) => {
                Index::parse(e.document.as_bytes()).map_err(IndexCacheError::Document)?;
                e.document.clone()
            }
            Err(index) => index.to_json(),
        };
        let dir = self
            .open_dir(true)
            .map_err(io_error(PyenvPhrase::IndexCacheDir))?;
        let _lock = lock(&dir)?;
        if let Ok(new) = entry
            && let Some(cached) = self.peek(&dir, &rel, source)
            && let Some(old) = cached.floor()
            && new.floor().is_below(old)
        {
            return Err(IndexCacheError::BelowFloor);
        }
        let evidence = entry.ok();
        let doc = CacheDoc {
            schema_version: CACHE_SCHEMA,
            source: source.to_owned(),
            fetched_at: now.to_owned(),
            floor: evidence.map(|e| FloorDoc {
                version: e.floor().version().to_owned(),
                not_before: e.floor().not_before().to_owned(),
            }),
            manifest: evidence.map(|e| e.manifest.clone()),
            statement: evidence.map(|e| e.statement.clone()),
            minisig: evidence.map(|e| e.minisig.clone()),
            document,
        };
        let bytes = serde_json::to_vec(&doc)
            .map_err(|e| io_error(PyenvPhrase::IndexCacheEncode)(io::Error::other(e)))?;
        // A record that a read would refuse is never written: it would read back as no cache
        // and take the floor with it.
        if bytes.len() as u64 > self.cap {
            return Err(IndexCacheError::TooLarge {
                size: bytes.len(),
                limit: usize::try_from(self.cap).unwrap_or(usize::MAX),
            });
        }
        let written = write_atomic_if(
            &dir,
            &rel,
            &bytes,
            WriteOptions::new().forced_mode(0o600),
            |_, _| {
                #[cfg(feature = "test-support")]
                if let Some(hook) = &self.before_replace {
                    (hook.0)();
                }
                Ok(true)
            },
        );
        match written {
            // The rename replaced the record, and only the directory sync after it failed. The new
            // record and its floor are the cache now, so the write is done, and reporting it
            // as failed would claim the old floor still stands.
            Err(
                e @ slopvac_fs::Error::Io {
                    op: Op::SyncDirectory,
                    ..
                },
            ) => {
                tracing::warn!(error = %e, "plugin index cache: file replaced, directory not synced");
                Ok(())
            }
            written => written.map_err(IndexCacheError::Write),
        }
    }

    /// Open the cache directory without following a link, after creating it with mode 0700
    /// (less the umask) when `create` is set and it is absent. The directories above it are
    /// created the same way. The directory must belong to the user and give group and others no
    /// access. Its mode is never changed. A refused directory is `PermissionDenied`.
    fn open_dir(&self, create: bool) -> io::Result<Dir> {
        let Some(own) = self.dir.file_name() else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let above = match self.dir.parent() {
            Some(above) if !above.as_os_str().is_empty() => above,
            _ => Path::new("."),
        };
        if create {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(above)?;
        }
        let above = Dir::open_ambient_dir(above, ambient_authority())?;
        if create {
            match above.create_dir_with(own, DirBuilder::new().mode(0o700)) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
        }
        let dir = above.open_dir_nofollow(own)?;
        let meta = dir.dir_metadata()?;
        if meta.uid() != rustix::process::getuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(dir)
    }

    /// The default index in the file `rel` of `dir`, cached for `source`, read without
    /// removing anything. The caller holds the lock.
    fn peek(&self, dir: &Dir, rel: &Path, source: &str) -> Option<CachedIndex> {
        let doc = parse_doc(&read_raw(dir, rel, self.cap)?)?;
        if doc.source == source {
            accepted(doc, true)
        } else {
            None
        }
    }
}

/// The name of the cache file of the index `name`, or `None` when `name` is not a slug.
fn record_name(name: &str) -> Option<PathBuf> {
    slopvac_model::is_slug(name).then(|| PathBuf::from(format!("{name}.json")))
}

/// Take the cache lock in `dir`, creating its file with mode 0600 if it is absent. The file is
/// opened for writing, which an exclusive lock on a network file system needs, without
/// following a link and without blocking on a FIFO, and it must be a regular file. Waits until
/// the lock is free.
fn lock(dir: &Dir) -> Result<File, IndexCacheError> {
    let fail = io_error(PyenvPhrase::IndexCacheLock);
    let mut opts = OpenOptions::new();
    opts.read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .follow(FollowSymlinks::No);
    opts.custom_flags(i32::try_from(OFlags::NONBLOCK.bits()).unwrap_or_default());
    let file = dir.open_with(LOCK_FILE, &opts).map_err(&fail)?.into_std();
    if !file.metadata().map_err(&fail)?.is_file() {
        return Err(fail(io::ErrorKind::InvalidInput.into()));
    }
    file.lock().map_err(&fail)?;
    Ok(file)
}

/// An [`IndexCacheError::Io`] for the step `what`.
fn io_error(what: PyenvPhrase) -> impl Fn(io::Error) -> IndexCacheError {
    move |source| IndexCacheError::Io {
        what: what.as_static(),
        code: what.code(),
        source,
    }
}

/// Remove the file `rel` in `dir`, whose source is not the configured one. A failed removal
/// still shows nothing.
fn remove_stale(dir: &Dir, rel: &Path) {
    if let Err(e) = dir.remove_file(rel) {
        tracing::debug!(kind = %e.kind(), "plugin index cache: stale file not removed");
    }
}

/// `doc` as a cached index, when its document, fetch time and evidence are well formed.
/// `signed` says whether it must carry the evidence of the default index. Its floor is the one
/// that its statement sets: the copy beside the statement is not signed, so it is not used.
fn accepted(doc: CacheDoc, signed: bool) -> Option<CachedIndex> {
    let evidence = match (doc.floor, doc.manifest, doc.statement, doc.minisig) {
        (Some(stored), Some(manifest), Some(statement), Some(minisig)) if signed => {
            let Some(floor) = statement_floor(&statement) else {
                tracing::debug!("plugin index cache: file holds no accepted index");
                return None;
            };
            if (stored.version.as_str(), stored.not_before.as_str())
                != (floor.version(), floor.not_before())
            {
                tracing::debug!("plugin index cache: stored floor differs from its statement");
            }
            Some(IndexEvidence {
                floor,
                manifest,
                statement,
                minisig,
                document: doc.document.clone(),
            })
        }
        (None, None, None, None) if !signed => None,
        _ => {
            tracing::debug!("plugin index cache: file holds no accepted index");
            return None;
        }
    };
    if crate::sign::utc_seconds(&doc.fetched_at).is_none() {
        tracing::debug!("plugin index cache: file holds no accepted index");
        return None;
    }
    let index = Index::parse(doc.document.as_bytes()).ok()?;
    Some(CachedIndex {
        index,
        fetched_at: doc.fetched_at,
        evidence,
    })
}

fn parse_doc(raw: &[u8]) -> Option<CacheDoc> {
    serde_json::from_slice::<CacheDoc>(raw)
        .ok()
        .filter(|d| d.schema_version == CACHE_SCHEMA)
}

/// The file `rel` in `dir`, read without following a link or blocking, within `cap`.
fn read_raw(dir: &Dir, rel: &Path, cap: u64) -> Option<Vec<u8>> {
    match read_capped_regular_in_with(dir, rel, cap, ReadOptions::new()) {
        Ok(raw) => Some(raw),
        Err(e) => {
            if e.input_kind() != Some(InputKind::NotFound) {
                tracing::debug!(error = %e, "plugin index cache: file not read");
            }
            None
        }
    }
}
