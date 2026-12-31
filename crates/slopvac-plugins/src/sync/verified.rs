//! The tree hash that a loader may trust.
//!
//! The store keeps a record from each locked digest to a tree hash, but the cache is not
//! trusted (threat model E8): whoever can write it can write a tree and a record that points at
//! it. A loader that grants trust or loads a plugin therefore derives the hash from the lock:
//! the locked digest for a git plugin, and for an archive the hash of the files that the cached
//! archive holds, after the archive is checked against the digest the lock pins. Nothing the
//! store records enters the result.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest as _, Sha256};

use super::cache::{Store, StoreLock};
use super::error::{CacheCause, SyncError};
use super::{Confined, Syncer, confined, payload_layer};
use crate::extract::{
    ExecSource, ExtractError, KeptFiles, Limits, Scanned, TreeHash, scan_targz,
    tree_hash_capturing_as, tree_hash_capturing_files_as, tree_hash_capturing_files_in,
    tree_hash_capturing_in, tree_hash_keeping_small_as, tree_hash_keeping_small_in,
};
use crate::lock::{LockedPlugin, SourceKind};
use crate::messages::sync as messages;
use crate::oci::{Digest, MAX_MANIFEST_BYTES, Manifest};

/// A tree directory and the hash that the lock and the cached archive give it.
///
/// The directory may not hold those files: a caller hashes it and compares the result with
/// `hash` before it reads anything from it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct VerifiedTree {
    /// Where the store keeps the tree of `hash`.
    pub dir: PathBuf,
    /// The hash derived from the lock, or `None` for a project directory read in place, whose
    /// lock pins no content: its hash is the one the caller's own pass computes
    /// ([`VerifiedTree::holds`]).
    pub hash: Option<TreeHash>,
    /// Where the tree takes its execute bits from, as the source of the plugin decides.
    pub exec: ExecSource,
    /// The handle of a project directory that a load reads in place, resolved from the project
    /// root without following a link. A hash of the tree starts from it, not from `dir`, so an
    /// ancestor swapped after the check cannot point the walk out of the project.
    pub opened: Option<OpenedDir>,
}

/// An open directory handle that clones share. Two values are equal when they share the handle.
#[derive(Debug, Clone)]
pub struct OpenedDir(Arc<cap_std::fs::Dir>);

impl OpenedDir {
    /// A handle that clones share.
    pub(super) fn new(dir: cap_std::fs::Dir) -> Self {
        Self(Arc::new(dir))
    }

    /// The open directory.
    #[must_use]
    pub fn dir(&self) -> &cap_std::fs::Dir {
        &self.0
    }
}

impl PartialEq for OpenedDir {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for OpenedDir {}

impl VerifiedTree {
    /// Whether `computed`, the hash of a pass over the tree, is the one the tree must have: the
    /// hash derived from the lock, or any hash for a directory read in place.
    #[must_use]
    pub fn holds(&self, computed: &TreeHash) -> bool {
        self.hash
            .as_ref()
            .is_none_or(|expected| expected == computed)
    }
    /// The tree hash and the bytes of the file `name` at its root, from one pass, as
    /// [`tree_hash_capturing_as`] reads them. The pass starts from [`VerifiedTree::opened`] when
    /// it is set.
    ///
    /// # Errors
    /// As [`tree_hash_capturing_as`].
    pub fn hash_capturing(&self, name: &str) -> Result<(TreeHash, Option<Vec<u8>>), ExtractError> {
        match &self.opened {
            Some(opened) => tree_hash_capturing_in(opened.dir(), &self.dir, name, self.exec),
            None => tree_hash_capturing_as(&self.dir, name, self.exec),
        }
    }

    /// The tree hash and every file of the tree, from one pass, as
    /// [`tree_hash_capturing_files_as`] reads them. The pass starts from
    /// [`VerifiedTree::opened`] when it is set, and only then lists every entry it walked.
    ///
    /// # Errors
    /// As [`tree_hash_capturing_files_as`].
    pub fn hash_capturing_files(&self, cap: u64) -> Result<(TreeHash, KeptFiles), ExtractError> {
        match &self.opened {
            Some(opened) => tree_hash_capturing_files_in(opened.dir(), &self.dir, cap, self.exec),
            None => tree_hash_capturing_files_as(&self.dir, cap, self.exec),
        }
    }

    /// The tree hash, every file of at most `per_file` bytes and the names of the larger ones,
    /// from one pass, as [`tree_hash_keeping_small_as`] reads them. The pass starts from
    /// [`VerifiedTree::opened`] when it is set, and only then lists every entry it walked.
    ///
    /// # Errors
    /// As [`tree_hash_keeping_small_as`].
    pub fn hash_keeping_small(&self, per_file: u64) -> Result<(TreeHash, KeptFiles), ExtractError> {
        match &self.opened {
            Some(opened) => {
                tree_hash_keeping_small_in(opened.dir(), &self.dir, per_file, self.exec)
            }
            None => tree_hash_keeping_small_as(&self.dir, per_file, self.exec),
        }
    }
}

/// Where the execute bits of the tree of a plugin with source `kind` come from. `in_place` says
/// that a path source is a project directory that a load reads in place. A git or directory
/// plugin keeps the modes of its source, which its digest covers (plugins.md, section 2); an
/// archive or OCI plugin gets the bit on its manifest's `command` only.
#[must_use]
pub fn exec_source_of(kind: &SourceKind, in_place: bool) -> ExecSource {
    match kind {
        SourceKind::Git { .. } => ExecSource::Modes,
        SourceKind::Path(_) if in_place => ExecSource::Modes,
        SourceKind::Path(_) | SourceKind::Archive(_) | SourceKind::Oci(_) => ExecSource::Listed,
    }
}

/// A plugin that a load reads in place from a project directory: the project root and the path
/// source of the plugin. A later read of the tree, such as the snapshot a spawn takes, resolves the
/// source again from the root through directory handles and walks the tree from the last one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InPlace {
    /// The project root that the path source is relative to.
    pub project_root: PathBuf,
    /// The id of the plugin.
    pub id: crate::lock::PluginId,
    /// The path source, relative to the project root.
    pub rel: String,
}

impl InPlace {
    /// The path and the handle of the directory, resolved from the project root one segment at a
    /// time without following a link, as sync resolves it. The path is the one the walk took, so
    /// a caller can check that it names the tree it hashes.
    ///
    /// # Errors
    /// Why the source was refused, as the text of [`SyncError::Source`] or
    /// [`SyncError::PathLink`]: a segment that cannot
    /// be read, is a link or leaves the root, or a source that is no longer a directory.
    pub(crate) fn open(&self) -> Result<(PathBuf, cap_std::fs::Dir), String> {
        let why = |e: SyncError| match e {
            SyncError::Source { why, .. } => why,
            SyncError::PathLink { rel, .. } => messages::path_link(&rel),
            other => other.to_string(),
        };
        match confined(&self.project_root, &self.id, &self.rel).map_err(why)? {
            Confined::Dir(path, dir) => Ok((path, dir)),
            Confined::Other { .. } => Err(messages::path_io(
                &self.rel,
                &io::Error::from(io::ErrorKind::NotADirectory),
            )),
        }
    }
}

/// The project directory that the path source `rel` of plugin `id` names, which a load reads in
/// place: `rel` under `project_root`, when it is a directory. A path that does not exist, or
/// that names something other than a directory, gives `None`: the plugin is not used in place.
///
/// # Errors
/// [`SyncError::PathLink`] when the path has a link, and [`SyncError::Source`] when it cannot be
/// read or leaves the root, naming it relative to the root.
pub fn in_place_dir(
    project_root: &Path,
    id: &crate::lock::PluginId,
    rel: &str,
) -> Result<Option<PathBuf>, SyncError> {
    in_place_tree(project_root, id, rel).map(|found| found.map(|(path, _)| path))
}

/// [`in_place_dir`], with the handle of the directory, opened from the project root without
/// following a link. The source is classified by that walk alone: a segment that is missing gives
/// `None`, and a link on the way is refused even when what it leads to is missing.
///
/// # Errors
/// As [`in_place_dir`].
pub fn in_place_tree(
    project_root: &Path,
    id: &crate::lock::PluginId,
    rel: &str,
) -> Result<Option<(PathBuf, cap_std::fs::Dir)>, SyncError> {
    match confined(project_root, id, rel) {
        Ok(Confined::Dir(path, dir)) => Ok(Some((path, dir))),
        Ok(Confined::Other { .. }) => Ok(None),
        Err(SyncError::Source { cause: Some(e), .. }) if e.kind() == io::ErrorKind::NotFound => {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// A reader that hashes what passes through it, so a file is hashed and used in one read, and
/// counts the bytes that it passed.
struct Hashing<R> {
    inner: R,
    hasher: Sha256,
    read: u64,
}

impl<R: Read> Read for Hashing<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hasher.update(&buf[..n]);
        self.read += n as u64;
        Ok(n)
    }
}

/// What the cache holds for a small blob.
pub(super) enum Cached {
    /// No file of that name: only `NotFound` means this.
    Absent,
    /// The bytes, which hash to the digest they are named by.
    Bytes(Vec<u8>),
    /// A file whose bytes hash to something else.
    Mismatch(Digest),
}

/// The cause for a failed open or read of a cached file.
pub(super) fn cause_of(e: &io::Error) -> CacheCause {
    if e.kind() == io::ErrorKind::InvalidInput {
        CacheCause::NotRegular
    } else {
        CacheCause::io(e)
    }
}

impl Store {
    /// The tree a load reads for `plugin` and the hash it must have. A path source that names a
    /// directory under `project_root` is the tree sync used in place, with no hash: the lock pins
    /// the path and not the content, so the hash is the one that the caller's single bounded pass
    /// over the handle gives, and nothing reads the tree here. Every other source is the store
    /// tree of [`Store::verified_tree`]. A path that does not exist, or that names something other
    /// than a directory, goes to the store. Any other failure to read the path is a refusal,
    /// never a missing install.
    ///
    /// Returns `None` when the store has no tree for the plugin.
    ///
    /// # Errors
    /// [`SyncError::PathLink`] when the path has a link (a load reports it as
    /// `plugin-store-unreadable`, the refusal that sync gave earlier); [`SyncError::Source`] when
    /// the path cannot be read or leaves the root, naming it relative to the root; and the errors
    /// of [`Store::verified_tree`].
    pub fn installed_tree(
        &self,
        project_root: &Path,
        plugin: &LockedPlugin,
        limits: Limits,
    ) -> Result<Option<VerifiedTree>, SyncError> {
        if let SourceKind::Path(rel) = plugin.source.kind()
            && let Some((dir, opened)) = in_place_tree(project_root, &plugin.id, rel)?
        {
            // The caller's pass reads the tree once, under the cap of what it keeps (a data
            // plugin's 32 MiB at load), and the hash it computes is the tree's.
            return Ok(Some(VerifiedTree {
                dir,
                hash: None,
                exec: ExecSource::Modes,
                opened: Some(OpenedDir::new(opened)),
            }));
        }
        self.verified_tree(plugin, limits)
    }

    /// The tree that the lock pins for `plugin`, with the hash derived from the lock alone.
    ///
    /// - A git plugin's digest is its tree hash.
    /// - An archive (an `https://` URL or a file in the project) and an OCI plugin have a cached
    ///   archive. It is read once, checked against the digest the lock pins (for OCI, through
    ///   the manifest the lock pins), and hashed with the rules and limits of extraction, so the
    ///   result is what extraction would give. Nothing is written and no network is used.
    ///
    /// The store's records are not read. The executable set, which the hash covers, derives from
    /// the manifest in the archive, and that manifest is parsed only after the archive matched
    /// the digest that the lock pins.
    ///
    /// Returns `None` when the cache lacks the archive or the tree. A project directory has no
    /// tree in the store, so it gives `None` as well; its digest is the hash, and the caller
    /// reads it from the lock.
    ///
    /// # Errors
    /// [`SyncError::Extract`] when the archive breaks an extraction rule, or the lock digest of a
    /// git plugin is not a tree hash; [`SyncError::Layout`] for a manifest that is not a plugin.
    pub fn verified_tree(
        &self,
        plugin: &LockedPlugin,
        limits: Limits,
    ) -> Result<Option<VerifiedTree>, SyncError> {
        let extract = |source| SyncError::Extract {
            id: plugin.id.clone(),
            source,
        };
        let hash = match plugin.source.kind() {
            SourceKind::Git { .. } => TreeHash::parse(plugin.digest.as_str()).map_err(extract)?,
            SourceKind::Path(_) | SourceKind::Archive(_) => {
                let digest = Syncer::locked_digest(plugin)?;
                let Some(hash) = self.hash_cached_archive(plugin, &digest, limits)? else {
                    return Ok(None);
                };
                hash
            }
            SourceKind::Oci(_) => {
                let Some(layer) = self.cached_layer(plugin, limits)? else {
                    return Ok(None);
                };
                let Some(hash) = self.hash_cached_archive(plugin, &layer, limits)? else {
                    return Ok(None);
                };
                hash
            }
        };
        let dir = self.tree_dir(&hash);
        match fs::symlink_metadata(&dir) {
            Ok(_) => Ok(Some(VerifiedTree {
                dir,
                hash: Some(hash),
                exec: exec_source_of(plugin.source.kind(), false),
                opened: None,
            })),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Store::unreadable_at(&plugin.id, &dir, CacheCause::io(&e))),
        }
    }

    /// The digest of the plugin layer of the cached manifest that the lock pins. The manifest is
    /// read once and checked in memory, so what is parsed is what the lock digest names.
    fn cached_layer(
        &self,
        plugin: &LockedPlugin,
        limits: Limits,
    ) -> Result<Option<Digest>, SyncError> {
        let locked = Syncer::locked_digest(plugin)?;
        let bytes = match self
            .read_cached(None, &locked, MAX_MANIFEST_BYTES as u64)
            .map_err(|cause| self.unreadable(&plugin.id, &locked, cause))?
        {
            Cached::Bytes(bytes) => bytes,
            Cached::Absent => return Ok(None),
            Cached::Mismatch(actual) => {
                return Err(SyncError::DigestMismatch {
                    id: plugin.id.clone(),
                    expected: locked.to_string(),
                    actual: actual.to_string(),
                    relock: None,
                });
            }
        };
        let layout = |why: &str| SyncError::Layout {
            id: plugin.id.clone(),
            why: why.to_owned(),
        };
        let manifest: Manifest =
            serde_json::from_slice(&bytes).map_err(|e| layout(&messages::manifest_parse(&e)))?;
        let layer = payload_layer(&manifest, &limits).map_err(layout)?;
        Ok(Some(layer.digest.clone()))
    }

    /// The bytes of a cached small blob, read once and checked against `digest`. Nothing is
    /// written or removed: sync, which repairs the cache, removes a [`Cached::Mismatch`].
    ///
    /// # Errors
    /// The cause when the file exists and cannot be read, is not a regular file or is over `max`.
    /// Under `lock` it reads from the locked root.
    pub(super) fn read_cached(
        &self,
        lock: Option<&StoreLock>,
        digest: &Digest,
        max: u64,
    ) -> Result<Cached, CacheCause> {
        let file = match self.open_blob(lock, digest) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Cached::Absent),
            Err(e) => return Err(cause_of(&e)),
        };
        let mut bytes = Vec::new();
        file.take(max.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|e| CacheCause::io(&e))?;
        if bytes.len() as u64 > max {
            return Err(CacheCause::TooLarge { cap: max });
        }
        let actual = Digest::of(&bytes);
        if actual != *digest {
            return Ok(Cached::Mismatch(actual));
        }
        #[cfg(feature = "test-support")]
        self.observe(&self.blob_path(digest));
        Ok(Cached::Bytes(bytes))
    }

    /// Hash the cached archive `digest` as extraction would, in one read that also checks the
    /// archive against its name. The read is bounded by the compressed size limit plus one byte,
    /// the drain included, and nothing is removed: sync repairs the cache. The executable set is
    /// derived, and the manifest parsed, only once the bytes match `digest`.
    fn hash_cached_archive(
        &self,
        plugin: &LockedPlugin,
        digest: &Digest,
        limits: Limits,
    ) -> Result<Option<TreeHash>, SyncError> {
        let unreadable = |cause| self.unreadable(&plugin.id, digest, cause);
        let file = match self.open_blob(None, digest) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(unreadable(cause_of(&e))),
        };
        let cap = limits.compressed_bytes;
        let mut reader = Hashing {
            inner: file.take(cap.saturating_add(1)),
            hasher: Sha256::new(),
            read: 0,
        };
        let scanned = scan_targz(&mut reader, limits);
        // The archive must be read to its end, so a trailing swap cannot go unhashed, but never
        // past the limit plus one byte.
        io::copy(&mut reader, &mut io::sink()).map_err(|e| unreadable(CacheCause::io(&e)))?;
        #[cfg(feature = "test-support")]
        self.count_archive_bytes(reader.read);
        if reader.read > cap {
            return Err(unreadable(CacheCause::TooLarge { cap }));
        }
        match Digest::parse_raw(&format!("sha256:{:x}", reader.hasher.finalize())) {
            Ok(actual) if actual == *digest => {}
            Ok(actual) => {
                return Err(SyncError::DigestMismatch {
                    id: plugin.id.clone(),
                    expected: digest.to_string(),
                    actual: actual.to_string(),
                    relock: None,
                });
            }
            Err(_) => {
                return Err(unreadable(CacheCause::Io {
                    kind: io::ErrorKind::InvalidData,
                    os_code: None,
                }));
            }
        }
        scanned
            .and_then(Scanned::finish)
            .map(|done| Some(done.hash))
            .map_err(|source| SyncError::Extract {
                id: plugin.id.clone(),
                source,
            })
    }
}
