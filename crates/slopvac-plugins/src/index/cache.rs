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
}

impl IndexCache {
    /// A cache in `dir`, a directory inside the per-user cache directory.
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The cache file of the index `name`, or `None` when `name` is not a slug.
    #[must_use]
    pub fn file(&self, name: &str) -> Option<PathBuf> {
        slopvac_model::is_slug(name).then(|| self.dir.join(format!("{name}.json")))
    }

    /// The cached index `name` when its file was written for `source`. A file for another
    /// source is removed, so the old document never shows. `signed` says whether the index is
    /// the default index, whose file must carry a floor. A missing, damaged or unreadable file
    /// gives `None`.
    #[must_use]
    pub fn read(&self, name: &str, source: &str, signed: bool) -> Option<CachedIndex> {
        self.read_held(name, source, signed, false)
    }

    /// [`IndexCache::read`]; `locked` says whether the caller holds the cache lock. A file for
    /// another source is removed only under the lock, after it is read again: a search with the
    /// new source may have just written its own file.
    fn read_held(
        &self,
        name: &str,
        source: &str,
        signed: bool,
        locked: bool,
    ) -> Option<CachedIndex> {
        let path = self.file(name)?;
        let mut doc = read_doc(&path)?;
        if doc.source != source {
            let _lock = if locked {
                None
            } else {
                let Ok(lock) = self.lock() else {
                    tracing::debug!("plugin index cache: stale file kept, no lock");
                    return None;
                };
                doc = read_doc(&path)?;
                Some(lock)
            };
            if doc.source != source {
                // A change of source discards the cache. A failed removal still shows nothing.
                if let Err(e) = std::fs::remove_file(&path) {
                    tracing::debug!(kind = %e.kind(), "plugin index cache: stale file not removed");
                }
                return None;
            }
        }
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

    /// Replace the cache file of `name` with `document`, the exact bytes of the index that was
    /// fetched from `source` at `now` and accepted. The cache keeps those bytes, so what it
    /// stores is what a read accepts. `floor` is the floor of a verified default index and
    /// `None` for an extra index.
    ///
    /// # Errors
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
        // A document that reads as an index is JSON, so UTF-8.
        let text = std::str::from_utf8(document).unwrap_or_default();
        Index::parse(text.as_bytes()).map_err(IndexCacheError::Document)?;
        let _lock = self.lock()?;
        if let Some(new) = floor
            && let Some(cached) = self.read_held(name, source, true, true)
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
        if bytes.len() as u64 > MAX_CACHE_BYTES {
            return Err(IndexCacheError::TooLarge {
                size: bytes.len(),
                limit: usize::try_from(MAX_CACHE_BYTES).unwrap_or(usize::MAX),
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

fn read_doc(path: &Path) -> Option<CacheDoc> {
    match read_capped_regular(path, MAX_CACHE_BYTES, ReadOptions::new()) {
        Ok(raw) => serde_json::from_slice::<CacheDoc>(&raw)
            .ok()
            .filter(|d| d.schema_version == CACHE_SCHEMA),
        Err(e) => {
            if e.input_kind() != Some(InputKind::NotFound) {
                tracing::debug!(error = %e, "plugin index cache: file not read");
            }
            None
        }
    }
}
