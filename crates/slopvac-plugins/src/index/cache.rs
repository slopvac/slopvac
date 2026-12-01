//! The per-index cache (`docs/contract/plugin-index.md`, section 8).
//!
//! Each index has one file, `<name>.json`, in the directory that [`IndexCache::new`] names,
//! inside the per-user cache directory. The file holds the document that the last fetch
//! accepted, the index source, the time of that fetch and, for the default index, its signed
//! evidence: the manifest, statement and `.minisig` as fetched, and the floor they give. The
//! cache does not verify; the reader verifies the evidence again on every read. A file whose source is not the configured one is discarded. A file
//! that does not read back as an accepted document counts as no cache.
//!
//! A write replaces the file atomically under an exclusive lock. For the default index the
//! write re-reads the cached floor under that lock and refuses a document below it, so two
//! searches that run at once cannot lower the floor.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
use slopvac_fs::{InputKind, ReadOptions, WriteOptions, read_capped_regular, write_atomic};
use slopvac_messages::Catalog as _;
use thiserror::Error;

use crate::messages::pyenv::{self as messages, PyenvPhrase, PyenvText};
use crate::revoke::create_private_dir;

use super::model::{Index, MAX_INDEX_BYTES};
use super::signed::{IndexEvidence, IndexFloor};
use crate::oci::Manifest;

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
    /// The cache directory, its lock or the encoding failed.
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
    /// The atomic replace failed.
    #[error("{}", messages::index_cache_io(PyenvPhrase::IndexCacheWrite.as_static(), &.0.to_string()))]
    Write(#[source] slopvac_fs::Error),
    /// The cache already holds a default index with a higher floor.
    #[error("{}", PyenvPhrase::IndexCacheFloor.as_static())]
    BelowFloor,
    /// The fetch time or the floor given to the cache is malformed, so the record would read
    /// back as no cache. Nothing is written.
    #[error("{}", PyenvPhrase::IndexCacheRecord.as_static())]
    Record,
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

    /// The floor of the default index. Extra indexes have none.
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

    /// The cache file of the index `name`, or `None` when `name` is not a slug.
    #[must_use]
    pub fn file(&self, name: &str) -> Option<PathBuf> {
        slopvac_model::is_slug(name).then(|| self.dir.join(format!("{name}.json")))
    }

    /// The cached index `name` when its file was written for `source`. A file for another
    /// source is removed, so the old document never shows. `signed` says whether the index is
    /// the default index, whose file must carry its signed evidence. A missing or unreadable
    /// file, and one that does not parse as a record or whose document, time or floor is
    /// malformed, gives `None`. The cache does not verify the evidence; the reader does.
    #[must_use]
    pub fn read(&self, name: &str, source: &str, signed: bool) -> Option<CachedIndex> {
        let path = self.file(name)?;
        let raw = read_raw(&path, self.cap)?;
        let doc = parse_doc(&raw)?;
        if doc.source == source {
            return accepted(doc, signed);
        }
        self.discard_stale(&path, &raw, source, signed)
    }

    /// Remove the file at `path` that was read as `observed` and is for another source. The
    /// file is read again under the lock, and only the very record observed is removed: a
    /// search with the new source may have just written its own file, which is then read.
    fn discard_stale(
        &self,
        path: &Path,
        observed: &[u8],
        source: &str,
        signed: bool,
    ) -> Option<CachedIndex> {
        #[cfg(feature = "test-support")]
        if let Some(hook) = &self.before_lock {
            (hook.0)();
        }
        let Ok(_lock) = self.lock() else {
            tracing::debug!("plugin index cache: stale file kept, no lock");
            return None;
        };
        let raw = read_raw(path, self.cap)?;
        if raw != observed {
            let doc = parse_doc(&raw)?;
            return if doc.source == source {
                accepted(doc, signed)
            } else {
                None
            };
        }
        remove_stale(path);
        None
    }

    /// [`IndexCache::read`] for a caller that holds the lock: what it reads is the file as it
    /// is, so a file for another source is removed at once.
    fn read_locked(&self, name: &str, source: &str, signed: bool) -> Option<CachedIndex> {
        let path = self.file(name)?;
        let doc = parse_doc(&read_raw(&path, self.cap)?)?;
        if doc.source == source {
            return accepted(doc, signed);
        }
        remove_stale(&path);
        None
    }

    /// The default index `name` cached for `source`, read without removing anything. The
    /// caller holds the lock.
    fn peek(&self, name: &str, source: &str) -> Option<CachedIndex> {
        let doc = parse_doc(&read_raw(&self.file(name)?, self.cap)?)?;
        if doc.source == source {
            accepted(doc, true)
        } else {
            None
        }
    }

    /// [`IndexCache::read`] under the cache lock, so the result is the file as it is now and
    /// not one that a concurrent write is replacing.
    ///
    /// # Errors
    /// The failures of the lock. The file is then not read: a read without the lock could be
    /// the file that a concurrent write replaces.
    pub fn read_latest(
        &self,
        name: &str,
        source: &str,
        signed: bool,
    ) -> Result<Option<CachedIndex>, IndexCacheError> {
        let _lock = self.lock()?;
        Ok(self.read_locked(name, source, signed))
    }

    /// Replace the cache file of the extra index `name` with `index`, fetched from `source` at
    /// `now`.
    ///
    /// # Errors
    /// [`IndexCacheError::Record`] when `now` is malformed, [`IndexCacheError::TooLarge`] for a
    /// record over the read cap, and the I/O failures of the lock and the write. The file is
    /// unchanged on any error.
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
    /// `evidence` holds, fetched from `source` at `now`.
    ///
    /// # Errors
    /// [`IndexCacheError::Record`] when `now` or the floor is malformed,
    /// [`IndexCacheError::BelowFloor`] when the cache already holds a default index with a
    /// higher floor, [`IndexCacheError::TooLarge`] for a record over the read cap, and the I/O
    /// failures of the lock and the write. The file and its floor are unchanged on any error;
    /// a file for another source is discarded only by the replace.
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
        if self.file(name).is_none() {
            return Err(IndexCacheError::Name);
        }
        // A record that a read would refuse is never written.
        if crate::sign::utc_seconds(now).is_none()
            || entry.is_ok_and(|e| !e.floor().is_well_formed())
        {
            return Err(IndexCacheError::Record);
        }
        let _lock = self.lock()?;
        if let Ok(new) = entry
            && let Some(cached) = self.peek(name, source)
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
            document: match entry {
                Ok(e) => e.document.clone(),
                Err(index) => index.to_json(),
            },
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
        let dir = Dir::open_ambient_dir(&self.dir, ambient_authority())
            .map_err(io_error(PyenvPhrase::IndexCacheDir))?;
        write_atomic(
            &dir,
            Path::new(&format!("{name}.json")),
            &bytes,
            WriteOptions::new().forced_mode(0o600),
        )
        .map_err(IndexCacheError::Write)
    }

    fn lock(&self) -> Result<File, IndexCacheError> {
        let fail = io_error;
        create_private_dir(&self.dir).map_err(fail(PyenvPhrase::IndexCacheDir))?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join(LOCK_FILE))
            .map_err(fail(PyenvPhrase::IndexCacheLock))?;
        file.lock().map_err(fail(PyenvPhrase::IndexCacheLock))?;
        Ok(file)
    }
}

/// An [`IndexCacheError::Io`] for the step `what`.
fn io_error(what: PyenvPhrase) -> impl Fn(io::Error) -> IndexCacheError {
    move |source| IndexCacheError::Io {
        what: what.as_static(),
        code: what.code(),
        source,
    }
}

/// A change of source discards the cache. A failed removal still shows nothing.
fn remove_stale(path: &Path) {
    if let Err(e) = std::fs::remove_file(path) {
        tracing::debug!(kind = %e.kind(), "plugin index cache: stale file not removed");
    }
}

/// `doc` as a cached index, when its document, fetch time and evidence are well formed.
/// `signed` says whether it must carry the evidence of the default index.
fn accepted(doc: CacheDoc, signed: bool) -> Option<CachedIndex> {
    let floor = doc.floor.map(|f| IndexFloor::new(f.version, f.not_before));
    let evidence = match (floor, doc.manifest, doc.statement, doc.minisig) {
        (Some(floor), Some(manifest), Some(statement), Some(minisig))
            if signed && floor.is_well_formed() =>
        {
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

fn read_raw(path: &Path, cap: u64) -> Option<Vec<u8>> {
    match read_capped_regular(path, cap, ReadOptions::new()) {
        Ok(raw) => Some(raw),
        Err(e) => {
            if e.input_kind() != Some(InputKind::NotFound) {
                tracing::debug!(error = %e, "plugin index cache: file not read");
            }
            None
        }
    }
}
