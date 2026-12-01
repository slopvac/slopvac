//! The per-index cache (`docs/contract/plugin-index.md`, section 8).
//!
//! Each index has one file, `<name>.json`, in the directory that [`IndexCache::new`] names,
//! inside the per-user cache directory. The file holds the document that the last fetch
//! accepted, the index source, the time of that fetch and, for the default index, the floor of
//! the verified statement. A file whose source is not the configured one is discarded. A file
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
use thiserror::Error;

use crate::messages::pyenv::{self as messages, PyenvPhrase, PyenvText};
use crate::revoke::create_private_dir;

use super::model::{Index, IndexError, MAX_INDEX_BYTES};
use super::signed::IndexFloor;

/// The schema version of a cache file.
const CACHE_SCHEMA: u32 = 1;
/// The lock file that orders cache writes.
const LOCK_FILE: &str = ".lock";
/// The largest cache file read back: the document, escaped as a JSON string, and its metadata.
const MAX_CACHE_BYTES: u64 = 2 * MAX_INDEX_BYTES as u64 + (64 << 10);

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

/// An accepted index read back from its cache file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedIndex {
    index: Index,
    fetched_at: String,
    floor: Option<IndexFloor>,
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
        self.floor.as_ref()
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
    /// the default index, whose file must carry a floor. A missing or unreadable file, and one
    /// that does not parse as a record or whose document, time or floor is malformed, gives
    /// `None`. The read does not check that the document is the one a fetch verified.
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
        // A change of source discards the cache. A failed removal still shows nothing.
        if let Err(e) = std::fs::remove_file(path) {
            tracing::debug!(kind = %e.kind(), "plugin index cache: stale file not removed");
        }
        None
    }

    /// Replace the cache file of `name` with `document`, the bytes of the index that was
    /// fetched from `source` at `now` and accepted. The cache checks that they read as an index
    /// and keeps them as given, so what it stores is what a read accepts; it does not check them
    /// against a signed digest. `floor` is the floor of a verified default index and `None` for
    /// an extra index. A file for another source is not removed first: the replace discards it.
    ///
    /// # Errors
    /// [`IndexCacheError::Record`] when `now` or `floor` is malformed,
    /// [`IndexCacheError::Document`] when `document` does not read as an index,
    /// [`IndexCacheError::BelowFloor`] when the cache already holds a default index with a
    /// higher floor, [`IndexCacheError::TooLarge`] when the record is over the size that a
    /// read accepts, and the I/O failures of the lock and the write. The file and its floor are
    /// unchanged on any error.
    pub fn write(
        &self,
        name: &str,
        source: &str,
        now: &str,
        document: &[u8],
        floor: Option<&IndexFloor>,
    ) -> Result<(), IndexCacheError> {
        if self.file(name).is_none() {
            return Err(IndexCacheError::Name);
        }
        // A record that a read would refuse is never written.
        if crate::sign::utc_seconds(now).is_none() || floor.is_some_and(|f| !f.is_well_formed()) {
            return Err(IndexCacheError::Record);
        }
        // A document that reads as an index is JSON, so UTF-8.
        let text = std::str::from_utf8(document).unwrap_or_default();
        Index::parse(text.as_bytes()).map_err(IndexCacheError::Document)?;
        let _lock = self.lock()?;
        if let Some(new) = floor
            && let Some(cached) = self.peek(name, source)
            && let Some(old) = cached.floor()
            && new.is_below(old)
        {
            return Err(IndexCacheError::BelowFloor);
        }
        let doc = CacheDoc {
            schema_version: CACHE_SCHEMA,
            source: source.to_owned(),
            fetched_at: now.to_owned(),
            floor: floor.map(|f| FloorDoc {
                version: f.version().to_owned(),
                not_before: f.not_before().to_owned(),
            }),
            document: text.to_owned(),
        };
        let bytes = serde_json::to_vec(&doc).map_err(|e| IndexCacheError::Io {
            what: PyenvPhrase::IndexCacheEncode.as_static(),
            source: io::Error::other(e),
        })?;
        // A record that a read would refuse is never written: it would read back as no cache
        // and take the floor with it.
        if bytes.len() as u64 > self.cap {
            return Err(IndexCacheError::TooLarge {
                size: bytes.len(),
                limit: usize::try_from(self.cap).unwrap_or(usize::MAX),
            });
        }
        let dir = Dir::open_ambient_dir(&self.dir, ambient_authority()).map_err(|source| {
            IndexCacheError::Io {
                what: PyenvPhrase::IndexCacheDir.as_static(),
                source,
            }
        })?;
        write_atomic(
            &dir,
            Path::new(&format!("{name}.json")),
            &bytes,
            WriteOptions::new().forced_mode(0o600),
        )
        .map_err(IndexCacheError::Write)
    }

    fn lock(&self) -> Result<File, IndexCacheError> {
        let fail = |what: PyenvPhrase| {
            move |source| IndexCacheError::Io {
                what: what.as_static(),
                source,
            }
        };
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

/// The default index `name` cached for `source`, read without removing anything. The caller
/// holds the lock.
impl IndexCache {
    fn peek(&self, name: &str, source: &str) -> Option<CachedIndex> {
        let doc = parse_doc(&read_raw(&self.file(name)?, self.cap)?)?;
        if doc.source == source {
            accepted(doc, true)
        } else {
            None
        }
    }
}

/// `doc` as a cached index, when its document, fetch time and floor are well formed. `signed`
/// says whether it must carry a floor.
fn accepted(doc: CacheDoc, signed: bool) -> Option<CachedIndex> {
    let floor = doc.floor.map(|f| IndexFloor::new(f.version, f.not_before));
    let floor_ok = match &floor {
        Some(f) => signed && f.is_well_formed(),
        None => !signed,
    };
    if !floor_ok || crate::sign::utc_seconds(&doc.fetched_at).is_none() {
        tracing::debug!("plugin index cache: file holds no accepted index");
        return None;
    }
    let index = Index::parse(doc.document.as_bytes()).ok()?;
    Some(CachedIndex {
        index,
        fetched_at: doc.fetched_at,
        floor,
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
