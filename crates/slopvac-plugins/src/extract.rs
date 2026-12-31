//! Safe extraction of `.tar.gz` artifacts into a content-addressed store
//! (threat model section 6.5, E1 to E9).
//!
//! The extractor never calls `Archive::unpack`. It walks entries itself and
//! accepts only regular files and directories. It ignores modes and owners,
//! refuses any path that is not a plain relative name, stops at hard limits
//! while streaming, writes into a private staging directory with exclusive
//! creation, hashes the tree, and renames it atomically into the store.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use flate2::read::MultiGzDecoder;
use sha2::{Digest as _, Sha256};
use slopvac_sanitize::line as esc;

use crate::hooks::check_relative_path;
use crate::manifest_head::entry_point;
use crate::messages::transport::{TransportPhrase, TransportText};
use crate::pyenv::MANIFEST_FILE;
use crate::redacted::ExternalPath;

mod handle;

pub(crate) use handle::TreeWriter;
use handle::{
    EvictedAt, Identity, StagingRun, create_file_at, create_private_dir_at,
    ensure_private_child_at, evict_at, evict_run_at, identity_of, reopen_at, seal_at,
    set_executable_at,
};

/// Limits from the threat model, section 5.5.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Compressed layer size.
    pub compressed_bytes: u64,
    /// Expanded size of one artifact. Values above the verification ceiling of 256 MiB are
    /// clamped to it, so every extracted tree also verifies.
    pub expanded_bytes: u64,
    /// Largest expanded-to-compressed ratio, checked once 1 MiB has expanded.
    pub max_ratio: u64,
    /// Entries in one archive.
    pub entries: usize,
    /// Files, directories (implicit parents included) and the executable list in
    /// one tree. Values above the verification ceiling of 20 000 are clamped to
    /// it, so every extracted tree also verifies.
    pub nodes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            compressed_bytes: 64 << 20,
            expanded_bytes: 256 << 20,
            max_ratio: 100,
            entries: 10_000,
            nodes: MAX_TREE_NODES,
        }
    }
}

impl Limits {
    /// The expanded size an artifact may reach: [`Limits::expanded_bytes`], clamped to the bytes
    /// a stored tree may hold, so a tree over the ceiling is refused as too large while it is
    /// read instead of failing verification once it is staged.
    pub(crate) fn expanded_limit(&self) -> u64 {
        self.expanded_bytes.min(MAX_TREE_BYTES)
    }
}

/// Name of the sidecar that records which files are executable. It sits at the
/// tree root and is hashed like any other file, so the executable set is part of
/// the tree hash on every platform instead of depending on file system modes.
const EXEC_SIDECAR: &str = ".slopvac-exec";
/// Largest GNU long name or PAX header block the extractor reads into memory.
const MAX_META_BYTES: u64 = 64 * 1024;
/// Ceiling on nodes (files, directories and the sidecar) in a stored tree.
/// Extraction and verification charge the same [`NodeBudget`], and extraction
/// clamps its limit to this ceiling, so a tree that extracts also verifies.
pub(crate) const MAX_TREE_NODES: usize = 20_000;
/// Deepest directory nesting verification accepts (path segments).
pub(crate) const MAX_TREE_DEPTH: usize = 32;
/// Most bytes tree verification hashes.
const MAX_TREE_BYTES: u64 = 256 << 20;
/// Longest sidecar line: a path of at most 1024 bytes plus its newline.
const MAX_SIDECAR_LINE: u64 = 1025;

/// Counts the nodes a tree occupies on disk: every file, every directory that
/// holds something (including implicit parents of nested files) and the sidecar.
#[derive(Debug)]
struct NodeBudget {
    used: usize,
    limit: usize,
}

impl NodeBudget {
    fn new(limit: usize) -> Self {
        Self {
            used: 0,
            limit: limit.min(MAX_TREE_NODES),
        }
    }

    fn charge(&mut self, n: usize) -> Result<(), ExtractError> {
        self.used = self.used.saturating_add(n);
        if self.used > self.limit {
            return Err(refused(
                TransportText::ExtractNodes { limit: self.limit }.to_string(),
            ));
        }
        Ok(())
    }
}

/// The ancestors of `rel` (`a`, `a/b`, ...) that are not in `dirs` yet.
fn new_parents(dirs: &HashSet<String>, rel: &str) -> Vec<String> {
    rel.match_indices('/')
        .map(|(i, _)| &rel[..i])
        .filter(|d| !dirs.contains(*d))
        .map(str::to_owned)
        .collect()
}

/// Why an artifact was refused. Any error leaves the store unchanged.
///
/// The variants hold raw text. `Display` escapes it with `slopvac-sanitize`;
/// [`ExtractError::unescaped`] gives the text before that, for a caller that
/// builds a larger message and escapes it once.
#[derive(Debug)]
pub enum ExtractError {
    /// The archive breaks a rule.
    Refused(String),
    /// The archive is not valid gzip or tar.
    Malformed(String),
    /// A cached tree differs from its recorded hash.
    Tampered {
        /// The tree. `Debug` shows only its shape.
        path: ExternalPath,
    },
    /// A file the caller asked to keep in memory is over the limit the caller set. Nothing is
    /// wrong with the tree; the caller cannot hold it.
    CaptureLimit {
        /// The file, relative to the tree root.
        path: String,
        /// The limit it went over, in bytes.
        cap: u64,
    },
    /// A file system operation failed.
    Io {
        /// The operation.
        what: String,
        /// The cause.
        source: io::Error,
    },
}

impl ExtractError {
    /// The message as built, before escaping. Do not print it.
    #[must_use]
    pub fn unescaped(&self) -> String {
        match self {
            Self::Refused(m) => TransportText::ExtractRefused { detail: m.clone() }.to_string(),
            Self::Malformed(m) => TransportText::ExtractMalformed { detail: m.clone() }.to_string(),
            Self::Tampered { path } => TransportText::ExtractTampered {
                path: slopvac_fs::display_external(path),
            }
            .to_string(),
            Self::CaptureLimit { path, cap } => TransportText::ExtractCaptureLimit {
                path: path.clone(),
                cap: *cap,
            }
            .to_string(),
            Self::Io { what, source } => TransportText::ExtractIo {
                what: what.clone(),
                detail: source.to_string(),
            }
            .to_string(),
        }
    }
}

impl std::fmt::Display for ExtractError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&esc(&self.unescaped()))
    }
}

impl std::error::Error for ExtractError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

fn refused(msg: impl Into<String>) -> ExtractError {
    ExtractError::Refused(msg.into())
}

fn io_err(what: impl Into<String>) -> impl FnOnce(io::Error) -> ExtractError {
    let what = what.into();
    move |source| ExtractError::Io { what, source }
}

/// `sha256:<hex>` over the file records of a tree.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TreeHash(String);

impl TreeHash {
    /// Parse a `sha256:<64 lowercase hex>` string, for example from a lockfile.
    ///
    /// # Errors
    /// [`ExtractError::Refused`] when the string has another form.
    pub fn parse(s: &str) -> Result<Self, ExtractError> {
        let ok = s.strip_prefix("sha256:").is_some_and(|h| {
            h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
        if ok {
            Ok(Self(s.to_owned()))
        } else {
            Err(refused(
                TransportText::ExtractTreeHash { hash: s.to_owned() }.to_string(),
            ))
        }
    }

    /// The `sha256:...` string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Only the hex part.
    #[must_use]
    pub fn hex(&self) -> &str {
        &self.0[7..]
    }

    /// The SHA-256 of `bytes`, for a record that names a file by its content.
    #[must_use]
    pub fn of_bytes(bytes: &[u8]) -> Self {
        Self(format!("sha256:{}", hex(&Sha256::digest(bytes))))
    }

    /// Parse the 64 lowercase hex digits of a hash, for example read back from a record.
    #[must_use]
    pub fn from_hex(hex: &str) -> Option<Self> {
        (hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .then(|| Self(format!("sha256:{hex}")))
    }
}

impl std::fmt::Display for TreeHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Lowercase hex of `bytes`.
pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(char::from(b"0123456789abcdef"[usize::from(b >> 4)]));
        s.push(char::from(b"0123456789abcdef"[usize::from(b & 15)]));
    }
    s
}

/// One extracted file: relative path, executable flag, content digest and size.
struct FileRecord {
    path: String,
    executable: bool,
    sha: [u8; 32],
    len: u64,
}

fn tree_hash_of(mut files: Vec<FileRecord>) -> TreeHash {
    files.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    let mut h = Sha256::new();
    for f in files {
        h.update(b"F\0");
        h.update(f.path.as_bytes());
        h.update(b"\0");
        h.update([u8::from(f.executable)]);
        h.update(f.len.to_be_bytes());
        h.update(f.sha);
    }
    TreeHash(format!("sha256:{}", hex(&h.finalize())))
}

/// The result of a successful extraction.
#[derive(Debug, Clone)]
pub struct Extracted {
    /// Final directory inside the store.
    pub root: PathBuf,
    /// Hash of the tree.
    pub hash: TreeHash,
    /// Files written.
    pub files: usize,
    /// Expanded bytes.
    pub bytes: u64,
    /// Where a cached tree that failed verification and was too large to delete
    /// was moved. It still occupies storage until the operator removes it.
    pub quarantined: Option<PathBuf>,
    /// The content of `slopvac-plugin.toml` at the root, as the pass that produced `hash` read
    /// it, or `None` when the tree has none. What is parsed from these bytes is what the hash
    /// covers.
    pub manifest: Option<Vec<u8>>,
}

/// What [`evict`] did with a tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Evicted {
    /// The tree is gone.
    Removed,
    /// The tree was past the walk bounds and was renamed, whole, to this path.
    /// It keeps using storage until [`QUARANTINE_RETENTION`] has passed and, for a tree in the
    /// plugin store, an install or [`clean_staging`] deletes it. A sweep of the pyenv store is
    /// not part of this.
    Quarantined(PathBuf),
}

/// What [`clean_staging`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StagingReport {
    /// Stale staging directories deleted.
    pub removed: usize,
    /// Stale staging directories renamed aside instead of deleted, with their
    /// new paths, for callers to report as retained storage.
    pub quarantined: Vec<PathBuf>,
    /// Quarantined trees, in the store or in `.staging`, that were older than the cutoff and
    /// deleted.
    pub swept: usize,
}

struct Counting<R> {
    inner: R,
    seen: Arc<AtomicU64>,
    limit: u64,
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        let total = self.seen.fetch_add(n as u64, Ordering::SeqCst) + n as u64;
        if total > self.limit {
            return Err(io::Error::other(
                TransportText::ExtractCompressedSize { limit: self.limit }.to_string(),
            ));
        }
        Ok(n)
    }
}

/// Guards the expanded size and ratio while the tar reader pulls bytes.
struct Guarded<R> {
    inner: R,
    expanded: u64,
    compressed: Arc<AtomicU64>,
    limits: Limits,
}

impl<R: Read> Read for Guarded<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.expanded += n as u64;
        let limit = self.limits.expanded_limit();
        if self.expanded > limit {
            return Err(io::Error::other(
                TransportText::ExtractExpandedSize { limit }.to_string(),
            ));
        }
        let comp = self.compressed.load(Ordering::SeqCst).max(1);
        if self.expanded > (1 << 20) && self.expanded / comp > self.limits.max_ratio {
            return Err(io::Error::other(
                TransportText::ExtractRatio {
                    limit: self.limits.max_ratio,
                }
                .to_string(),
            ));
        }
        Ok(n)
    }
}

/// Claim the tar entry named `raw` in `names`, and give its plugin-relative path when it is a
/// file to write. A directory is claimed and gives `None`. The entry `./` or `.` that
/// `tar -czf out.tar.gz ./` writes for the root directory names the root of the tree, which
/// extraction creates, so it claims nothing.
fn claim_entry(
    names: &mut HashMap<String, (String, bool)>,
    raw: &[u8],
    is_dir: bool,
) -> Result<Option<String>, ExtractError> {
    if is_dir && matches!(raw, b"./" | b".") {
        return Ok(None);
    }
    let rel = normalise_entry_path(raw)?;
    claim_with_parents(names, &rel, is_dir)?;
    Ok((!is_dir).then_some(rel))
}

fn normalise_entry_path(raw: &[u8]) -> Result<String, ExtractError> {
    let s = std::str::from_utf8(raw)
        .map_err(|_| refused(TransportPhrase::ExtractPathUtf8.as_static()))?;
    let s = s.strip_prefix("./").unwrap_or(s);
    let s = s.strip_suffix('/').unwrap_or(s);
    check_name(s).map_err(|e| {
        refused(
            TransportText::ExtractEntryPath {
                path: s.to_owned(),
                detail: e,
            }
            .to_string(),
        )
    })?;
    Ok(s.to_owned())
}

/// `dir` without a trailing separator or `.` component. Either spelling would
/// make `lstat` follow a root symlink; `components()` drops both. Every public
/// function that inspects a caller-supplied root uses this once, then works on
/// the result only.
fn normalised(dir: &Path) -> PathBuf {
    dir.components().collect()
}

/// The one name rule for extraction and verification. A colon would open an NTFS
/// alternate data stream that directory listing hides.
fn check_name(s: &str) -> Result<(), String> {
    check_relative_path(s)?;
    if s.contains(':') {
        return Err(TransportPhrase::ExtractPathColon.as_static().into());
    }
    Ok(())
}

/// Claim `path` in the namespace. A directory may repeat with the same spelling;
/// anything else that folds to the same key is a collision.
fn claim(
    names: &mut HashMap<String, (String, bool)>,
    path: &str,
    is_dir: bool,
) -> Result<(), ExtractError> {
    let keys = collision_keys(path);
    for key in &keys {
        match names.get(key) {
            None => {}
            Some((orig, true)) if is_dir && orig == path => {}
            Some((orig, _)) => {
                return Err(refused(
                    TransportText::ExtractCollision {
                        path: path.to_owned(),
                        existing: orig.clone(),
                    }
                    .to_string(),
                ));
            }
        }
    }
    for key in keys {
        names
            .entry(key)
            .or_insert_with(|| (path.to_owned(), is_dir));
    }
    Ok(())
}

/// Every parent is a directory; a path may be claimed once, by one spelling.
fn claim_with_parents(
    names: &mut HashMap<String, (String, bool)>,
    rel: &str,
    is_dir: bool,
) -> Result<(), ExtractError> {
    let parts: Vec<&str> = rel.split('/').collect();
    let mut parent = String::new();
    for seg in &parts[..parts.len() - 1] {
        if !parent.is_empty() {
            parent.push('/');
        }
        parent.push_str(seg);
        claim(names, &parent, true)?;
    }
    claim(names, rel, is_dir)
}

pub use slopvac_plugin::hooks::collision_keys;

#[cfg(unix)]
pub(crate) fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
pub(crate) fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_readonly(mode & 0o222 == 0);
    fs::set_permissions(path, perms)
}

/// Create one directory of a tree under construction. On Unix it gets mode 0700 whatever the
/// umask: `create_dir` alone gives `0777 & !umask`, and a umask such as 0177 leaves no owner
/// search bit, so nothing could be created inside it.
pub(crate) fn create_private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir(path)?;
    #[cfg(unix)]
    set_mode(path, 0o700)?;
    Ok(())
}

/// Create the store and restrict it to the owner. The caller chose this path, so
/// a link at the store root itself is followed.
///
/// A missing directory above the store keeps the mode `create_dir_all` gives it under the
/// umask; it is never chmodded, because a chmod by path could be redirected by a shared
/// ancestor. A umask that leaves such a directory unusable fails the next create with a
/// located error. The store itself is created and set to 0700,
/// and a path that is not a directory is refused before any mode changes.
///
/// On Unix this sets mode 0700. On Windows it only clears the read-only
/// attribute: no ACL is written, because that needs either `unsafe` Win32 calls
/// or a new dependency. The directory therefore keeps the ACL it inherits from
/// its parent, and the store must live under a per-user location such as
/// `%LOCALAPPDATA%`. This is a documented residual risk (CWE-732).
pub(crate) fn ensure_private_dir(path: &Path) -> Result<(), ExtractError> {
    let creating = || {
        io_err(
            TransportText::ExtractCreating {
                path: path.display().to_string(),
            }
            .to_string(),
        )
    };
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(creating())?;
    }
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(creating()(e)),
    }
    // `metadata` follows a link, so a link to a directory works and a file does not.
    let is_dir = fs::metadata(path).map_err(creating())?.is_dir();
    if !is_dir {
        return Err(refused(
            TransportText::ExtractDirectory {
                path: path.display().to_string(),
            }
            .to_string(),
        ));
    }
    set_mode(path, 0o700).map_err(io_err(
        TransportText::ExtractSecuring {
            path: path.display().to_string(),
        }
        .to_string(),
    ))
}

/// Create or reuse a directory the store owns (`.staging`) and restrict it to the
/// owner. A link, a non-directory, or on Unix a directory owned by someone else
/// is refused before any permission change, so a planted link cannot redirect
/// the chmod (CWE-59).
pub(crate) fn ensure_private_child(path: &Path) -> Result<(), ExtractError> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => {
            return Err(io_err(
                TransportText::ExtractCreating {
                    path: path.display().to_string(),
                }
                .to_string(),
            )(e));
        }
    }
    let meta = inspect_private_child(path)?.ok_or_else(|| {
        refused(
            TransportText::ExtractVanished {
                path: path.display().to_string(),
            }
            .to_string(),
        )
    })?;
    secure_checked(path, &meta)
}

#[cfg(unix)]
fn check_owner(path: &Path, meta: &fs::Metadata) -> Result<(), ExtractError> {
    use std::os::unix::fs::MetadataExt;
    if meta.uid() != rustix::process::getuid().as_raw() {
        return Err(refused(
            TransportText::ExtractOwner {
                path: path.display().to_string(),
            }
            .to_string(),
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
fn check_owner(_: &Path, _: &fs::Metadata) -> Result<(), ExtractError> {
    Ok(())
}

/// Inspect a directory the store owns without following links or changing it:
/// `None` when absent, a refusal for a link, a non-directory, or (Unix) a
/// directory owned by someone else.
fn inspect_private_child(path: &Path) -> Result<Option<fs::Metadata>, ExtractError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(io_err(
                TransportText::ExtractInspecting {
                    path: path.display().to_string(),
                }
                .to_string(),
            )(e));
        }
    };
    if !meta.is_dir() {
        return Err(refused(
            TransportText::ExtractDirectory {
                path: path.display().to_string(),
            }
            .to_string(),
        ));
    }
    check_owner(path, &meta)?;
    Ok(Some(meta))
}

#[cfg(unix)]
fn secure_checked(path: &Path, meta: &fs::Metadata) -> Result<(), ExtractError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    check_owner(path, meta)?;
    // chmod through a handle, and make sure the handle is the directory that was
    // inspected, so a swap between the check and the open changes nothing.
    let dir = File::open(path).map_err(io_err(
        TransportText::ExtractOpening {
            path: path.display().to_string(),
        }
        .to_string(),
    ))?;
    let opened = dir.metadata().map_err(io_err(
        TransportText::ExtractInspecting {
            path: path.display().to_string(),
        }
        .to_string(),
    ))?;
    if (opened.dev(), opened.ino()) != (meta.dev(), meta.ino()) {
        return Err(refused(
            TransportText::ExtractChanged {
                path: path.display().to_string(),
            }
            .to_string(),
        ));
    }
    dir.set_permissions(fs::Permissions::from_mode(0o700))
        .map_err(io_err(
            TransportText::ExtractSecuring {
                path: path.display().to_string(),
            }
            .to_string(),
        ))
}

#[cfg(not(unix))]
fn secure_checked(path: &Path, _: &fs::Metadata) -> Result<(), ExtractError> {
    set_mode(path, 0o700).map_err(io_err(
        TransportText::ExtractSecuring {
            path: path.display().to_string(),
        }
        .to_string(),
    ))
}

/// Extract a `.tar.gz` stream into `store` and return the final tree.
///
/// Archive modes and owners are ignored. Every file is installed 0444, except the `command` of a
/// native code plugin that the archive's own `slopvac-plugin.toml` names, which is installed
/// 0555 when it is a file of the archive. The executable set is worked out after the whole
/// stream is read, so no file is executable while the stream is staged. On success the tree is
/// read-only and sits at `store/tree-<hex>`. On any error nothing is left in
/// the store except possibly an unreferenced staging directory, which
/// [`clean_staging`] removes.
///
/// # Errors
/// [`ExtractError::Refused`] for a rule violation, [`ExtractError::Malformed`]
/// for bad gzip or tar, [`ExtractError::Io`] for file system failures.
pub fn extract_targz(
    archive: impl Read,
    store: &Path,
    limits: Limits,
) -> Result<Extracted, ExtractError> {
    let dir = open_store(store)?;
    extract_targz_accepting(archive, &dir, store, limits, |_| {
        Ok::<(), std::convert::Infallible>(())
    })?
    .map_err(|never| match never {})
}

/// Create the store at `store`, a path the caller chose, restrict it to the owner as
/// [`ensure_private_dir`] does, and open it once. Everything after that works from the handle.
fn open_store(store: &Path) -> Result<cap_std::fs::Dir, ExtractError> {
    ensure_private_dir(store)?;
    cap_std::fs::Dir::open_ambient_dir(store, cap_std::ambient_authority()).map_err(io_err(
        TransportText::ExtractOpening {
            path: store.display().to_string(),
        }
        .to_string(),
    ))
}

/// As [`extract_targz`] into the store `trees`, a handle on a private directory that the caller
/// has verified, whose path is `trees_path`. Every file and directory is created, sealed,
/// renamed and removed through `trees` and handles opened from it without following a link,
/// so a directory put in place of `trees_path` after the handle was opened receives nothing.
/// `trees_path` only names the trees in the result and in errors.
///
/// `accept` is asked about the manifest at the root of the archive, as the extraction pass read
/// it, before the tree reaches the store. When `accept` refuses, the staged tree is removed,
/// nothing is published, and its error is returned in the inner `Result`. The expired
/// quarantines of the store are then swept through `trees`.
///
/// # Errors
/// As [`extract_targz`].
pub(crate) fn extract_targz_accepting<E>(
    archive: impl Read,
    trees: &cap_std::fs::Dir,
    trees_path: &Path,
    limits: Limits,
    accept: impl FnOnce(Option<&[u8]>) -> Result<(), E>,
) -> Result<Result<Extracted, E>, ExtractError> {
    let staging = open_tree_staging(trees, trees_path)?;
    let staged = stage_targz(archive, trees, trees_path, staging, limits)?;
    if let Err(refusal) = accept(staged.manifest()) {
        staged.discard(trees)?;
        return Ok(Err(refusal));
    }
    staged.install(trees, trees_path).map(Ok)
}

/// An archive extracted into a private staging directory and hashed, not yet in the store.
/// [`StagedExtraction::install`] publishes it under the hash of that pass, so what a caller checked
/// through [`StagedExtraction::manifest`] is what the store receives. Dropping the value removes the
/// staging directory.
///
/// The staged tree holds no descriptor of its own while it waits: its staging directory and tree
/// are opened again from the handle on `.staging` by name, and only while they are still the
/// directories that the extraction made.
#[derive(Debug)]
pub(crate) struct StagedExtraction {
    run: StagingRun,
    /// The device and inode of the tree directory.
    tree_id: Identity,
    done: Finished,
}

/// The extraction pass of [`extract_targz`] into a new staging directory in `staging`, the
/// staging area of the store `trees` from [`open_tree_staging`], up to the point where the tree is
/// hashed, without publishing it. The expired quarantines of the store are swept through `trees`
/// as in [`extract_targz_accepting`].
///
/// # Errors
/// As [`extract_targz`].
pub(crate) fn stage_targz(
    archive: impl Read,
    trees: &cap_std::fs::Dir,
    trees_path: &Path,
    staging: Arc<cap_std::fs::Dir>,
    limits: Limits,
) -> Result<StagedExtraction, ExtractError> {
    let mut run = StagingRun::create(staging, &trees_path.join(STAGING_DIR))?;
    let scanned = create_private_dir_at(run.dir()?, STAGED_TREE_DIR)
        .map_err(io_err(TransportPhrase::ExtractCreateTree.as_static()))
        .and_then(|tree| scan_into(archive, &tree, limits));
    match scanned {
        Ok((tree_id, done)) => {
            run.park();
            Ok(StagedExtraction { run, tree_id, done })
        }
        Err(e) => {
            // The scan error is the one to report.
            drop(run.close());
            sweep_quarantines(trees, QUARANTINE_RETENTION, SystemTime::now());
            Err(e)
        }
    }
}

/// Extract and hash `archive` into the new, empty directory `tree`, and return its device and
/// inode with the finished pass.
fn scan_into(
    archive: impl Read,
    tree: &cap_std::fs::Dir,
    limits: Limits,
) -> Result<(Identity, Finished), ExtractError> {
    let tree_id =
        identity_of(tree).map_err(io_err(TransportPhrase::ExtractCreateTree.as_static()))?;
    let writer = TreeWriter::new(
        tree.try_clone()
            .map_err(io_err(TransportPhrase::ExtractCreateTree.as_static()))?,
    );
    let done = scan_archive(archive, Some(writer), limits)?.finish()?;
    // The install seals only the snapshot that it copies, and never changes the staged tree,
    // which a caller can hold across lock acquisitions. The execute bits that the walk of that
    // copy checks are set here, through the handle of the tree, on the files this pass wrote.
    for path in &done.exec_paths {
        set_executable_at(tree, path)
            .map_err(io_err(TransportPhrase::ExtractSealFile.as_static()))?;
    }
    Ok((tree_id, done))
}

impl StagedExtraction {
    /// The manifest at the root of the archive, as the extraction pass read it.
    pub(crate) fn manifest(&self) -> Option<&[u8]> {
        self.done.manifest.as_deref()
    }

    /// Remove the staged tree, publishing nothing, and sweep the expired quarantines of the store
    /// `trees`.
    ///
    /// # Errors
    /// [`ExtractError::Io`] when the staging directory cannot be removed.
    pub(crate) fn discard(self, trees: &cap_std::fs::Dir) -> Result<(), ExtractError> {
        let closed = self.run.close();
        sweep_quarantines(trees, QUARANTINE_RETENTION, SystemTime::now());
        closed
    }

    /// Copy the staged tree into a snapshot, seal the snapshot and move it into the store `trees`,
    /// whose path is `trees_path`, under its hash. The tree is hashed again as it is copied, and
    /// one that no longer has the hash of the pass is refused with [`ExtractError::Tampered`].
    /// The install never changes the staged tree.
    ///
    /// # Errors
    /// As [`extract_targz`].
    pub(crate) fn install(
        self,
        trees: &cap_std::fs::Dir,
        trees_path: &Path,
    ) -> Result<Extracted, ExtractError> {
        let Self {
            mut run,
            tree_id,
            done,
        } = self;
        let exec_set: HashSet<&str> = done.exec_paths.iter().map(String::as_str).collect();
        let store = Target {
            dir: trees,
            path: trees_path,
        };
        let root = run.path().join(STAGED_TREE_DIR);
        let result = run
            .dir()
            .and_then(|dir| reopen_at(dir, STAGED_TREE_DIR, tree_id, &root))
            .and_then(|tree| {
                install(
                    &mut run,
                    &tree,
                    &store,
                    &done.hash,
                    &exec_set,
                    ExecSource::Listed,
                )
            });
        // The staged tree is removed here, whether or not its snapshot was published. Discarded
        // copies (a duplicate of a stored tree, or a failed install) can be sealed, which the
        // closing removal unseals.
        let closed = run.close();
        // After the install's own work, so a sweep never delays it.
        sweep_quarantines(trees, QUARANTINE_RETENTION, SystemTime::now());
        let (final_dir, quarantined) = result?;
        closed?;
        Ok(Extracted {
            quarantined,
            root: final_dir,
            hash: done.hash,
            files: done.files,
            bytes: done.bytes,
            manifest: done.manifest,
        })
    }
}

/// The name of the staging area in the `trees` directory of a store.
const STAGING_DIR: &str = ".staging";

/// The staging area `.staging` of the store `trees`, whose path is `trees_path`, created if
/// needed and restricted to the owner through its handle. The staged trees of one store lock
/// share the handle, so a tree that waits for its install holds no descriptor for it.
///
/// # Errors
/// As [`ensure_private_child`].
pub(crate) fn open_tree_staging(
    trees: &cap_std::fs::Dir,
    trees_path: &Path,
) -> Result<Arc<cap_std::fs::Dir>, ExtractError> {
    ensure_private_child_at(trees, STAGING_DIR, &trees_path.join(STAGING_DIR)).map(Arc::new)
}

/// The store a tree is published into: the handle on its `trees` directory and the path that
/// names it.
#[derive(Clone, Copy)]
struct Target<'a> {
    dir: &'a cap_std::fs::Dir,
    path: &'a Path,
}

/// A tree built file by file in a private staging directory, for sources that
/// are not a `.tar.gz` (a pinned git commit). Nothing reaches the store until the
/// caller installs it under a hash it has accepted, so the caller can hash the
/// tree, compare it with the lock and drop it without a trace. Dropping the value
/// removes the staging directory.
///
/// Files are created exclusively with a plain name, so a second spelling of one
/// name or a path through a link fails instead of replacing anything. The
/// executable set is part of the tree. An archive or OCI tree carries its own
/// `.slopvac-exec` list, and [`tree_hash_as`] refuses a tree whose file modes
/// disagree with it. A git or directory tree keeps the modes of its source, and
/// its `.slopvac-exec` sidecar is optional.
///
/// The staging directory is created, written, hashed and removed through handles opened from
/// the store's handle, never by path. A tree that waits for its install holds no descriptor of
/// its own once parked; its handles are opened again by name, and only while they still lead
/// to the directories it made.
#[derive(Debug)]
pub struct StagedTree {
    run: StagingRun,
    /// The writer on the tree, `None` while the tree is parked.
    tree: Option<TreeWriter>,
    /// The device and inode of the tree directory.
    tree_id: Identity,
    root: PathBuf,
    executable: HashSet<String>,
    files: usize,
    bytes: u64,
    names: HashMap<String, (String, bool)>,
    dirs: HashSet<String>,
    budget: NodeBudget,
}

impl StagedTree {
    /// An empty staged tree under `store`, which is created if needed. The tree
    /// may hold at most `limits.nodes` files and directories.
    ///
    /// # Errors
    /// [`ExtractError::Io`] when the staging directory cannot be made, or
    /// [`ExtractError::Refused`] when `store` is not a private directory.
    pub fn new(store: &Path, limits: Limits) -> Result<Self, ExtractError> {
        let trees = open_store(store)?;
        let staging = open_tree_staging(&trees, store)?;
        Self::new_at(&trees, store, staging, limits)
    }

    /// [`StagedTree::new`] in the store `trees`, a handle on a private directory that the caller
    /// has verified, whose path is `trees_path`, with `staging` the handle on its staging area
    /// from [`open_tree_staging`]. The expired quarantines of the store are swept through
    /// `trees`.
    pub(crate) fn new_at(
        trees: &cap_std::fs::Dir,
        trees_path: &Path,
        staging: Arc<cap_std::fs::Dir>,
        limits: Limits,
    ) -> Result<Self, ExtractError> {
        sweep_quarantines(trees, QUARANTINE_RETENTION, SystemTime::now());
        let mut run = StagingRun::create(staging, &trees_path.join(STAGING_DIR))?;
        let tree = create_private_dir_at(run.dir()?, STAGED_TREE_DIR)
            .map_err(io_err(TransportPhrase::ExtractCreateTree.as_static()))?;
        let tree_id =
            identity_of(&tree).map_err(io_err(TransportPhrase::ExtractCreateTree.as_static()))?;
        let root = run.path().join(STAGED_TREE_DIR);
        Ok(Self {
            run,
            tree: Some(TreeWriter::new(tree)),
            tree_id,
            root,
            executable: HashSet::new(),
            files: 0,
            bytes: 0,
            names: HashMap::new(),
            dirs: HashSet::new(),
            budget: NodeBudget::new(limits.nodes),
        })
    }

    /// Write one regular file from `content`, which the caller has already
    /// bounded in size.
    ///
    /// # Errors
    /// [`ExtractError::Refused`] for a name the extractor would refuse or a name
    /// that is taken or collides with another, or when the tree has too many
    /// nodes; [`ExtractError::Io`] for a failed write.
    pub fn write_file(
        &mut self,
        path: &str,
        content: &mut dyn Read,
        executable: bool,
    ) -> Result<(), ExtractError> {
        let rel = normalise_entry_path(path.as_bytes())?;
        // Everything that can refuse the name is checked before anything is
        // created: case and Unicode collisions, then the node budget.
        claim_with_parents(&mut self.names, &rel, false)?;
        let parents = new_parents(&self.dirs, &rel);
        self.budget.charge(parents.len() + 1)?;
        self.dirs.extend(parents);
        let mut out = self.writer()?.create(&rel, executable, || {
            TransportText::ExtractCreatingFile { path: rel.clone() }.to_string()
        })?;
        let (_, len) = hash_stream(content, Some(&mut out), &rel, None)?;
        self.bytes += len;
        self.files += 1;
        if executable {
            self.executable.insert(rel);
        }
        Ok(())
    }

    /// The staging directory of the tree, for inspection.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Close the handles of the tree while it waits for its install. A later write, hash or
    /// install opens them again from the shared handle on the staging area.
    pub(crate) fn park(&mut self) {
        self.tree = None;
        self.run.park();
    }

    /// The writer on the tree, opened again first when the tree was parked.
    fn writer(&mut self) -> Result<&mut TreeWriter, ExtractError> {
        if self.tree.is_none() {
            let dir = reopen_at(self.run.dir()?, STAGED_TREE_DIR, self.tree_id, &self.root)?;
            self.tree = Some(TreeWriter::new(dir));
        }
        self.tree.as_mut().ok_or_else(|| {
            io_err(TransportPhrase::ExtractCreateTree.as_static())(io::Error::from(
                io::ErrorKind::NotFound,
            ))
        })
    }

    /// The tree hash of what was written.
    ///
    /// # Errors
    /// As [`tree_hash_as`].
    pub fn hash(&self) -> Result<TreeHash, ExtractError> {
        self.hash_capturing().map(|(hash, _)| hash)
    }

    /// [`Self::hash`], and the content of the manifest at the root as the same pass read it, or
    /// `None` when the tree has none.
    ///
    /// # Errors
    /// As [`tree_hash_as`], and [`ExtractError::CaptureLimit`] when the manifest is over 1 MiB.
    pub fn hash_capturing(&self) -> Result<(TreeHash, Option<Vec<u8>>), ExtractError> {
        let reopened;
        let dir = if let Some(tree) = &self.tree {
            tree.root()
        } else {
            // A parked tree is opened for this pass only, and stays parked.
            let run = self.run.reopen()?;
            reopened = reopen_at(&run, STAGED_TREE_DIR, self.tree_id, &self.root)?;
            &reopened
        };
        tree_hash_capturing_in(dir, &self.root, MANIFEST_FILE, ExecSource::Modes)
    }

    /// Seal a tree that a pass has accepted under `accepted`, and move it into the store `trees`,
    /// whose path is `trees_path`, under that hash. The tree is hashed again to seal it, and a
    /// hash that differs from `accepted` is refused with [`ExtractError::Tampered`] before
    /// anything is moved, so no tree is published under a hash nobody compared. The caller keeps
    /// the manifest of the accepting pass; the one in the returned [`Extracted`] is that of the
    /// second pass, and equal to it whenever the hashes agree.
    ///
    /// The only caller is the git source of `sync`.
    ///
    /// # Errors
    /// As [`tree_hash_as`], [`ExtractError::CaptureLimit`] when the manifest at the root is over
    /// 1 MiB, [`ExtractError::Tampered`] when the tree no longer hashes to `accepted` (the path
    /// in it is redacted, as the staging directory is private), and [`ExtractError::Io`] when
    /// the move fails.
    pub(crate) fn install(
        mut self,
        trees: &cap_std::fs::Dir,
        trees_path: &Path,
        accepted: &TreeHash,
    ) -> Result<Extracted, ExtractError> {
        self.writer()?;
        let (hash, manifest) = self.hash_capturing()?;
        if hash != *accepted {
            return Err(ExtractError::Tampered {
                // The staging directory is private to this run; only its shape is shown.
                path: PathBuf::from(slopvac_fs::display_under_root(&self.root, Path::new(".")))
                    .into(),
            });
        }
        let Self {
            mut run,
            tree,
            executable,
            files,
            bytes,
            ..
        } = self;
        let exec: HashSet<&str> = executable.iter().map(String::as_str).collect();
        let store = Target {
            dir: trees,
            path: trees_path,
        };
        let result = match &tree {
            Some(tree) => install(
                &mut run,
                tree.root(),
                &store,
                &hash,
                &exec,
                ExecSource::Modes,
            ),
            None => Err(io_err(TransportPhrase::ExtractCreateTree.as_static())(
                io::Error::from(io::ErrorKind::NotFound),
            )),
        };
        drop(tree);
        let closed = run.close();
        let (root, quarantined) = result?;
        closed?;
        Ok(Extracted {
            root,
            hash,
            files,
            bytes,
            quarantined,
            manifest,
        })
    }
}

fn scan_archive(
    archive: impl Read,
    mut root: Option<TreeWriter>,
    limits: Limits,
) -> Result<Scanned, ExtractError> {
    let seen = Arc::new(AtomicU64::new(0));
    let counted = Counting {
        inner: archive,
        seen: Arc::clone(&seen),
        limit: limits.compressed_bytes,
    };
    // Every gzip member passes through the same guards.
    let guarded = Guarded {
        inner: MultiGzDecoder::new(counted),
        expanded: 0,
        compressed: Arc::clone(&seen),
        limits,
    };
    let mut tar = tar::Archive::new(guarded);
    let malformed = |e: io::Error| ExtractError::Malformed(e.to_string());

    let mut files: Vec<FileRecord> = Vec::new();
    let mut names: HashMap<String, (String, bool)> = HashMap::new();
    claim(&mut names, EXEC_SIDECAR, false)?;
    let mut count = 0usize;
    let mut budget = NodeBudget::new(limits.nodes);
    let mut dirs: HashSet<String> = HashSet::new();
    let mut bytes = 0u64;
    let mut pending_name: Option<Vec<u8>> = None;
    let mut manifest: Option<Vec<u8>> = None;

    // Raw entries: the tar crate's own preprocessing allocates sparse
    // descriptors before any type check, so long names and PAX records are
    // handled here with a size bound.
    for entry in tar.entries().map_err(malformed)?.raw(true) {
        let mut entry = entry.map_err(malformed)?;
        count += 1;
        if count > limits.entries {
            return Err(refused(
                TransportText::ExtractEntries {
                    limit: limits.entries,
                }
                .to_string(),
            ));
        }
        let kind = entry.header().entry_type();
        if kind.is_gnu_sparse() {
            return Err(refused(TransportPhrase::ExtractSparse.as_static()));
        }
        if kind.is_gnu_longname() {
            let mut name = read_meta(&mut entry)?;
            if let Some(nul) = name.iter().position(|&b| b == 0) {
                name.truncate(nul);
            }
            set_pending(&mut pending_name, name)?;
            continue;
        }
        if kind.is_pax_local_extensions() {
            for path in pax_paths(&read_meta(&mut entry)?)? {
                set_pending(&mut pending_name, path)?;
            }
            continue;
        }
        let is_dir = kind.is_dir();
        if !(kind.is_file() || is_dir) {
            return Err(refused(
                TransportText::ExtractEntryType {
                    kind: format!("{kind:?}"),
                }
                .to_string(),
            ));
        }
        let raw_name = pending_name
            .take()
            .unwrap_or_else(|| entry.path_bytes().into_owned());
        let Some(rel) = claim_entry(&mut names, &raw_name, is_dir)? else {
            continue;
        };
        let parents = new_parents(&dirs, &rel);
        budget.charge(parents.len() + 1)?;
        dirs.extend(parents);
        let is_manifest = rel == MANIFEST_FILE;
        // Every file is written as not executable: the set is known only once the stream ends.
        let (rec, kept) = write_entry(&mut entry, root.as_mut(), rel, is_manifest)?;
        if is_manifest {
            manifest = kept;
        }
        bytes += rec.len;
        files.push(rec);
    }
    if pending_name.is_some() {
        return Err(ExtractError::Malformed(
            TransportPhrase::ExtractLongName.as_static().into(),
        ));
    }
    // Drain what follows the tar end marker so trailing data counts against the limits.
    let mut rest = tar.into_inner();
    io::copy(&mut rest, &mut io::sink()).map_err(malformed)?;

    Ok(Scanned {
        root,
        files,
        budget,
        bytes,
        manifest,
    })
}

/// What the stream stage of one pass over an archive found. No file is executable yet:
/// [`Scanned::finish`] derives the executable set from the manifest that the stream captured,
/// and only then is the tree hash known.
pub(crate) struct Scanned {
    /// The staged tree that the stream wrote, or `None` for a pass that only hashes.
    root: Option<TreeWriter>,
    files: Vec<FileRecord>,
    budget: NodeBudget,
    bytes: u64,
    manifest: Option<Vec<u8>>,
}

/// A finished pass over an archive.
#[derive(Debug)]
pub(crate) struct Finished {
    /// The tree hash, which covers the executable set.
    pub(crate) hash: TreeHash,
    exec_paths: Vec<String>,
    manifest: Option<Vec<u8>>,
    files: usize,
    bytes: u64,
}

impl Scanned {
    /// Derive the executable set from the captured manifest, write the executable list into the
    /// staged tree when there is one, and hash the tree. A loader calls this only after the
    /// archive matched the digest that the lock pins, so the manifest it parses is covered by
    /// that digest.
    ///
    /// # Errors
    /// [`ExtractError::Refused`] when the executable list takes the tree past its node limit,
    /// and [`ExtractError::Io`] when the list cannot be written.
    pub(crate) fn finish(mut self) -> Result<Finished, ExtractError> {
        let file_count = self.files.len();
        let files = &self.files;
        let mut exec_paths: Vec<String> = entry_point(self.manifest.as_deref(), |path| {
            files.iter().any(|f| f.path == path)
        })
        .into_iter()
        .collect();
        for rec in &mut self.files {
            if exec_paths.contains(&rec.path) {
                rec.executable = true;
            }
        }
        if !exec_paths.is_empty() {
            self.budget.charge(1)?;
        }
        if let Some(rec) = write_sidecar(self.root.as_mut(), &mut exec_paths)? {
            self.files.push(rec);
        }
        Ok(Finished {
            hash: tree_hash_of(self.files),
            exec_paths,
            manifest: self.manifest,
            files: file_count,
            bytes: self.bytes,
        })
    }
}

/// The stream stage of extracting `archive`, with the rules and limits of [`extract_targz`] and
/// nothing written to disk. [`Scanned::finish`] then gives the tree hash that extraction gives.
///
/// This is how a loader derives the hash of a cached artifact without trusting the tree that
/// the store holds for it.
///
/// # Errors
/// As [`extract_targz`], except for failures of the file system.
pub(crate) fn scan_targz(archive: impl Read, limits: Limits) -> Result<Scanned, ExtractError> {
    scan_archive(archive, None, limits)
}

/// How many archive manifests this thread has parsed to derive an executable set. A test reads
/// it to check that a loader parses the manifest only after the archive matched its digest.
#[cfg(feature = "test-support")]
#[must_use]
pub fn manifest_reads() -> usize {
    crate::manifest_head::entry_point_reads()
}

/// The manifest at the root of `archive`, or `None` when it has none, read under every rule and
/// limit of [`extract_targz`], the executable list included, with nothing written to disk. An
/// archive that extraction would refuse is refused here too. `plugins update` reads a new
/// version's manifest this way.
///
/// # Errors
/// As [`extract_targz`], except for failures of the file system.
pub(crate) fn manifest_of_targz(
    archive: impl Read,
    limits: Limits,
) -> Result<Option<Vec<u8>>, ExtractError> {
    scan_archive(archive, None, limits)
        .and_then(Scanned::finish)
        .map(|done| done.manifest)
}

/// Write the executable list into the staged tree and return its record.
fn write_sidecar(
    root: Option<&mut TreeWriter>,
    exec_paths: &mut [String],
) -> Result<Option<FileRecord>, ExtractError> {
    if exec_paths.is_empty() {
        return Ok(None);
    }
    exec_paths.sort();
    let sidecar = sidecar_bytes(exec_paths);
    if let Some(root) = root {
        let mut out = root.create(EXEC_SIDECAR, false, || {
            TransportPhrase::ExtractCreateExecutableList
                .as_static()
                .to_owned()
        })?;
        out.write_all(&sidecar).map_err(io_err(
            TransportPhrase::ExtractWriteExecutableList.as_static(),
        ))?;
    }
    Ok(Some(FileRecord {
        path: EXEC_SIDECAR.to_owned(),
        executable: false,
        sha: Sha256::digest(&sidecar).into(),
        len: sidecar.len() as u64,
    }))
}

/// The `path` records of a PAX block. Records that change sizes or sparse
/// layout are refused, since the extractor reads entries raw.
fn pax_paths(block: &[u8]) -> Result<Vec<Vec<u8>>, ExtractError> {
    let mut paths = Vec::new();
    for ext in tar::PaxExtensions::new(block) {
        let ext = ext.map_err(|e| ExtractError::Malformed(e.to_string()))?;
        let key = ext
            .key()
            .map_err(|_| refused(TransportPhrase::ExtractPaxUtf8.as_static()))?;
        if key == "path" {
            paths.push(ext.value_bytes().to_vec());
        } else if key == "size" || key.starts_with("GNU.sparse") {
            return Err(refused(
                TransportText::ExtractPaxRecord {
                    key: key.to_owned(),
                }
                .to_string(),
            ));
        }
    }
    Ok(paths)
}

/// Write one regular file into the staged tree and record its digest.
fn write_entry(
    entry: &mut tar::Entry<'_, impl Read>,
    root: Option<&mut TreeWriter>,
    rel: String,
    keep: bool,
) -> Result<(FileRecord, Option<Vec<u8>>), ExtractError> {
    // With no root the entry is only hashed.
    let mut out = None;
    if let Some(root) = root {
        out = Some(root.create(&rel, false, || {
            TransportText::ExtractCreatingFile { path: rel.clone() }.to_string()
        })?);
    }
    let declared = entry
        .header()
        .size()
        .map_err(|e| ExtractError::Malformed(e.to_string()))?;
    let cap = if keep { MAX_CAPTURE_BYTES } else { 0 };
    // `cap` is 0 or `MAX_CAPTURE_BYTES` (1 MiB), a constant that fits every `usize`, so the
    // fallback is unreachable and no fallible path is added.
    let mut tee = Capture::new(&mut *entry, cap, usize::try_from(cap).unwrap_or(usize::MAX));
    let hashed = hash_stream(&mut tee, out.as_mut(), &rel, None);
    if keep && tee.over {
        return Err(ExtractError::CaptureLimit {
            path: rel,
            cap: MAX_CAPTURE_BYTES,
        });
    }
    let (sha, len) = hashed?;
    let kept = keep.then_some(tee.kept);
    if len != declared {
        return Err(ExtractError::Malformed(
            TransportText::ExtractShortEntry { path: rel.clone() }.to_string(),
        ));
    }
    Ok((
        FileRecord {
            path: rel,
            executable: false,
            sha,
            len,
        },
        kept,
    ))
}

fn sidecar_bytes(sorted: &[String]) -> Vec<u8> {
    let mut out = String::new();
    for p in sorted {
        out.push_str(p);
        out.push('\n');
    }
    out.into_bytes()
}

fn set_pending(slot: &mut Option<Vec<u8>>, name: Vec<u8>) -> Result<(), ExtractError> {
    if slot.replace(name).is_some() {
        return Err(refused(TransportPhrase::ExtractTwoNames.as_static()));
    }
    Ok(())
}

/// Read a long-name or PAX block, refusing one over [`MAX_META_BYTES`].
fn read_meta(entry: &mut impl Read) -> Result<Vec<u8>, ExtractError> {
    let mut buf = Vec::new();
    entry
        .take(MAX_META_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| ExtractError::Malformed(e.to_string()))?;
    if buf.len() as u64 > MAX_META_BYTES {
        return Err(refused(
            TransportText::ExtractExtensionSize {
                limit: MAX_META_BYTES,
            }
            .to_string(),
        ));
    }
    Ok(buf)
}

/// Publish a sealed snapshot of the staged tree `tree`, in the staging directory `run`, at its
/// content-addressed place in `store`. Returns the final directory and, if a corrupt cached tree
/// had to be set aside, where.
fn install(
    run: &mut StagingRun,
    tree: &cap_std::fs::Dir,
    store: &Target<'_>,
    hash: &TreeHash,
    exec: &HashSet<&str>,
    source: ExecSource,
) -> Result<(PathBuf, Option<PathBuf>), ExtractError> {
    publish_snapshot(run, tree, store, hash, exec, source, &mut |_, _| Ok(()))
}

/// A point in [`publish_snapshot`] at which its observer runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The tree that is published has been hashed and accepted, and nothing is sealed or moved
    /// yet. The path is the staged tree.
    Accepted,
    /// The tree is in its place in the store and sealed. The path is the published tree.
    Published,
    /// A file of the published tree passed its checks in the second hash and is about to be
    /// opened. The path is that file. An `Err` from the observer is the result of the open, so
    /// a test makes the open fail here without relying on permission bits, which a user with
    /// `CAP_DAC_OVERRIDE` ignores.
    Reading,
}

/// The outcome of the second hash of the tree `name` that [`publish_snapshot`] moved into
/// `store`, whose device and inode are `id` and whose path is `final_dir`.
///
/// The hash read the tree this install moved, through its handle. The name must still lead to
/// that tree: a tree put in its place is not the one checked, so the install fails and leaves
/// it as it is. A tree that no longer has its hash is removed and refused.
///
/// # Errors
/// [`ExtractError::Refused`] when the name leads to another tree, [`ExtractError::Tampered`]
/// for a changed tree, and the error of the hash or of the removal otherwise.
fn confirm_published(
    store: &Target<'_>,
    name: &str,
    id: Identity,
    final_dir: &Path,
    checked: Result<Option<Vec<u8>>, ExtractError>,
) -> Result<(), ExtractError> {
    use cap_std::fs::MetadataExt as _;
    let named = store
        .dir
        .symlink_metadata(name)
        .is_ok_and(|m| m.is_dir() && (m.dev(), m.ino()) == id);
    if !named {
        return Err(refused(
            TransportText::ExtractChanged {
                path: final_dir.display().to_string(),
            }
            .to_string(),
        ));
    }
    match checked {
        Ok(_) => Ok(()),
        Err(ExtractError::Tampered { .. }) => {
            evict_at(store.dir, OsStr::new(name), final_dir)?;
            Err(ExtractError::Tampered {
                path: PathBuf::from(slopvac_fs::display_under_root(final_dir, Path::new(".")))
                    .into(),
            })
        }
        Err(e) => Err(e),
    }
}

/// The name of the snapshot directory, beside the staged tree in its private staging directory.
const SNAPSHOT_DIR: &str = "snapshot";

/// [`install`], with `observe` called at each [`Stage`]. The unit tests use it to write to the
/// tree at the moments a same-user writer could.
///
/// The staged tree must already have the modes of the executable set. It is copied into a new
/// private snapshot directory beside it while it is hashed, and nothing in it is sealed or changed:
/// a staged tree held across lock acquisitions (`plugins add`) can hold a link that another
/// process put there. Only a snapshot whose hash is `hash` is sealed and moved into the
/// store, so a write through a handle that was open on a staged file reaches no published file.
/// Once published, the tree is hashed again, and a tree that no
/// longer has `hash` is removed and refused. A same-user writer that opens the snapshot by path
/// inside the private staging directory is the accepted residual risk (threat model R6).
///
/// Every step goes through handles: the copy and the hash from the handles of the staged tree
/// and the snapshot, the seal through the handles of the snapshot, the move with `renameat` from
/// the staging directory into `store`, and the second hash and any removal from `store`. The
/// paths only name the trees.
fn publish_snapshot(
    run: &mut StagingRun,
    tree: &cap_std::fs::Dir,
    store: &Target<'_>,
    hash: &TreeHash,
    exec: &HashSet<&str>,
    source: ExecSource,
    observe: &mut dyn FnMut(Stage, &Path) -> io::Result<()>,
) -> Result<(PathBuf, Option<PathBuf>), ExtractError> {
    let root = run.path().join(STAGED_TREE_DIR);
    // The staging directory is private to this run; only its shape is shown.
    let tampered = || ExtractError::Tampered {
        path: PathBuf::from(slopvac_fs::display_under_root(&root, Path::new("."))).into(),
    };
    let snapshot = create_private_dir_at(run.dir()?, SNAPSHOT_DIR)
        .map_err(io_err(TransportPhrase::ExtractCreateTree.as_static()))?;
    match snapshot_copy(tree, &root, &snapshot, source) {
        Ok(copied) if copied == *hash => {}
        Ok(_) | Err(ExtractError::Refused(_)) => return Err(tampered()),
        Err(e) => return Err(e),
    }
    // Only `Stage::Reading` acts on what the observer returns.
    drop(observe(Stage::Accepted, &root));
    seal_at(&snapshot, "", exec)?;
    let name = format!("tree-{}", hash.hex());
    let final_dir = store.path.join(&name);
    let mut quarantined = None;
    // The handle on the tree that the store holds under `name` once this install is done: the
    // snapshot when this install moves it there, never the name opened again.
    let (stored, published) = match run.dir()?.rename(SNAPSHOT_DIR, store.dir, &name) {
        Ok(()) => (snapshot, true),
        Err(_) if store.dir.symlink_metadata(&name).is_ok() => {
            // Another process stored the same tree first. Keep it only if it verifies.
            let kept = open_dir_at(store.dir, &name).ok().filter(|dir| {
                verify_tree_inner(
                    &final_dir,
                    Some(dir),
                    hash,
                    source,
                    None,
                    None,
                    &mut Hooks::default(),
                )
                .is_ok()
            });
            if let Some(dir) = kept {
                (dir, false)
            } else {
                if let EvictedAt::Quarantined(aside) =
                    evict_at(store.dir, OsStr::new(&name), &final_dir)?
                {
                    quarantined = Some(store.path.join(aside));
                }
                run.dir()?
                    .rename(SNAPSHOT_DIR, store.dir, &name)
                    .map_err(io_err(TransportPhrase::ExtractStoreTree.as_static()))?;
                (snapshot, true)
            }
        }
        Err(e) => {
            return Err(ExtractError::Io {
                what: TransportPhrase::ExtractStoreTree.as_static().into(),
                source: e,
            });
        }
    };
    let id = identity_of(&stored).map_err(io_err(TransportPhrase::ExtractSealTree.as_static()))?;
    // Renaming a directory needs write access to it, so the root is sealed last, through the
    // handle on the tree the store keeps.
    crate::run_copy::set_mode(&stored, 0o555)
        .map_err(io_err(TransportPhrase::ExtractSealTree.as_static()))?;
    drop(observe(Stage::Published, &final_dir));
    if !published {
        // The tree another process stored verified, and it is the one the store keeps.
        return Ok((final_dir, quarantined));
    }
    // The second check: what the store now holds under `hash` must still have it. Only a
    // confirmed mismatch removes the tree. A tree that cannot be read may be valid, so the
    // install fails closed with the I/O error and leaves it in place.
    let mut before_read = |_: &str, file: &Path| observe(Stage::Reading, file);
    let checked = verify_tree_inner(
        &final_dir,
        Some(&stored),
        hash,
        source,
        None,
        None,
        &mut walk_hooks(&mut before_read),
    );
    drop(stored);
    confirm_published(store, &name, id, &final_dir, checked)?;
    Ok((final_dir, quarantined))
}

/// Read `src` to the end, hash it and optionally copy it to `sink`.
fn hash_stream(
    src: &mut dyn Read,
    mut sink: Option<&mut File>,
    what: &str,
    cap: Option<u64>,
) -> Result<([u8; 32], u64), ExtractError> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; HASH_CHUNK];
    let mut len = 0u64;
    loop {
        let n = src.read(&mut buf).map_err(|e| read_failure(what, e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        if let Some(out) = sink.as_deref_mut() {
            out.write_all(&buf[..n]).map_err(io_err(
                TransportText::ExtractEntryWrite {
                    what: what.to_owned(),
                }
                .to_string(),
            ))?;
        }
        len += n as u64;
        if cap.is_some_and(|c| len > c) {
            return Err(refused(
                TransportText::ExtractEntrySize {
                    what: what.to_owned(),
                }
                .to_string(),
            ));
        }
    }
    Ok((hasher.finalize().into(), len))
}

#[cfg(unix)]
fn is_executable(file: &File) -> bool {
    use std::os::unix::fs::PermissionsExt;
    file.metadata()
        .is_ok_and(|m| m.permissions().mode() & 0o100 != 0)
}

#[cfg(not(unix))]
fn is_executable(_: &File) -> bool {
    false
}

/// Open the state file `path` for reading, following a link. `None` when nothing is at `path`.
///
/// A link whose target does not exist is not a missing file: it fails, so a read that treats a
/// missing file as first use cannot be fooled by one.
///
/// # Errors
/// An [`io::ErrorKind::InvalidInput`] error when `path` is a dangling link, or the open's own
/// error.
pub(crate) fn open_state_file(path: &Path) -> io::Result<Option<File>> {
    match File::open(path) {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if std::fs::symlink_metadata(path).is_ok() {
                Err(not_regular())
            } else {
                Ok(None)
            }
        }
        Err(e) => Err(e),
    }
}

/// Open `path` for reading and require that the opened handle is a regular file.
///
/// A path checked a moment ago may have been swapped for a FIFO or a link to a device. The open
/// does not block (a FIFO with no writer would hang an ordinary open), and the check runs on the
/// handle, not the name, so a swap cannot slip between check and read. Regular files ignore the
/// non-blocking flag. A link is not followed: the open of one fails, and that failure is reported
/// like any other handle that is not a regular file.
///
/// # Errors
/// An [`io::ErrorKind::InvalidInput`] error when the handle is not a regular file or the path is
/// a link, or the open's own error.
#[cfg_attr(
    all(unix, not(test)),
    expect(
        dead_code,
        reason = "the tree walk opens through directory handles; off Unix `open_regular_under` uses it"
    )
)]
pub(crate) fn open_regular(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOFOLLOW;
        opts.custom_flags(i32::try_from(flags.bits()).unwrap_or_default());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_BACKUP_SEMANTICS lets a directory open, so the handle check names it
        // (InvalidInput) instead of the open failing with PermissionDenied.
        opts.custom_flags(0x0200_0000);
    }
    let file = opts.open(path).map_err(|e| {
        #[cfg(unix)]
        if e.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error()) {
            return not_regular();
        }
        e
    })?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(not_regular())
    }
}

/// Open the entry `path` under `root` for reading, as [`open_regular`] does, without following a
/// link at any component. Each directory of `path` is opened from the one above it through a
/// handle that refuses a link, so a link put in place of a parent directory is refused, not
/// followed. `root` itself is opened as named.
///
/// # Errors
/// An [`io::ErrorKind::InvalidInput`] error when a component is a link or not a directory, or the
/// handle is not a regular file, and the open's own error otherwise.
#[cfg(unix)]
pub(crate) fn open_regular_under(root: &Path, path: &Path) -> io::Result<File> {
    open_regular_in(
        &cap_std::fs::Dir::open_ambient_dir(root, cap_std::ambient_authority())?,
        path,
    )
}

/// [`open_regular_under`] from the open directory `root` instead of a path, so a root that is
/// renamed or replaced after it was opened is not followed.
///
/// # Errors
/// As [`open_regular_under`].
#[cfg(unix)]
pub(crate) fn open_regular_in(root: &cap_std::fs::Dir, path: &Path) -> io::Result<File> {
    use std::path::Component;
    let mut names = Vec::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => names.push(name),
            _ => return Err(not_regular()),
        }
    }
    let Some((file_name, parents)) = names.split_last() else {
        return Err(not_regular());
    };
    let mut dir = root.try_clone()?;
    for name in parents {
        dir = open_dir_at(&dir, name)?;
    }
    open_regular_at(&dir, file_name)
}

/// Whether `e` is the error of an open that met a link, or something other than a directory
/// where a directory is expected.
fn is_link_error(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        [rustix::io::Errno::LOOP, rustix::io::Errno::NOTDIR]
            .iter()
            .any(|errno| e.raw_os_error() == Some(errno.raw_os_error()))
    }
    #[cfg(not(unix))]
    {
        let _ = e;
        false
    }
}

/// Open the directory `name` of `dir` without following a link.
///
/// # Errors
/// An [`io::ErrorKind::InvalidInput`] error when `name` is a link or not a directory, and the
/// open's own error otherwise.
pub(crate) fn open_dir_at(
    dir: &cap_std::fs::Dir,
    name: impl AsRef<Path>,
) -> io::Result<cap_std::fs::Dir> {
    use cap_fs_ext::DirExt as _;
    dir.open_dir_nofollow(name)
        .map_err(|e| if is_link_error(&e) { not_regular() } else { e })
}

/// [`open_dir_at`] for a directory that is only passed through, never listed: the handle needs
/// search permission on the directory and no read permission, where the platform has such an
/// open. `cap-std` already opens a directory it does not list with `O_PATH` on Linux, Android
/// and FreeBSD. On macOS this opens it with `O_SEARCH`. Other platforms open it for reading, so
/// the directory must be listable there. A handle from this open can still be listed through
/// `entries`, which opens the directory again for reading.
///
/// # Errors
/// As [`open_dir_at`].
pub(crate) fn open_search_dir_at(
    dir: &cap_std::fs::Dir,
    name: impl AsRef<Path>,
) -> io::Result<cap_std::fs::Dir> {
    #[cfg(target_os = "macos")]
    {
        rustix::fs::openat(
            dir,
            name.as_ref(),
            macos_search_flags() | rustix::fs::OFlags::NOFOLLOW,
            rustix::fs::Mode::empty(),
        )
        .map(|fd| cap_std::fs::Dir::from_std_file(fd.into()))
        .map_err(|e| {
            let e = io::Error::from(e);
            if is_link_error(&e) { not_regular() } else { e }
        })
    }
    #[cfg(not(target_os = "macos"))]
    open_dir_at(dir, name)
}

/// The root of a walk through [`open_search_dir_at`], opened by `path` with the same search-only
/// mode. A link in `path` is followed, as `Dir::open_ambient_dir` follows it.
///
/// # Errors
/// The open's own error.
pub(crate) fn open_search_root(path: &Path) -> io::Result<cap_std::fs::Dir> {
    #[cfg(target_os = "macos")]
    {
        rustix::fs::open(path, macos_search_flags(), rustix::fs::Mode::empty())
            .map(|fd| cap_std::fs::Dir::from_std_file(fd.into()))
            .map_err(io::Error::from)
    }
    #[cfg(not(target_os = "macos"))]
    cap_std::fs::Dir::open_ambient_dir(path, cap_std::ambient_authority())
}

/// `O_SEARCH` on macOS, which `<fcntl.h>` defines as `O_EXEC | O_DIRECTORY`, with `O_CLOEXEC`.
/// `rustix` names no `O_EXEC`, so its value (`0x40000000`) is given here.
#[cfg(target_os = "macos")]
fn macos_search_flags() -> rustix::fs::OFlags {
    rustix::fs::OFlags::from_bits_retain(0x4000_0000)
        | rustix::fs::OFlags::DIRECTORY
        | rustix::fs::OFlags::CLOEXEC
}

/// Open the entry `name` of `dir` for reading, as [`open_regular`] does: the open does not
/// block, does not follow a link, and the handle must be a regular file.
///
/// # Errors
/// As [`open_regular`].
pub(crate) fn open_regular_at(dir: &cap_std::fs::Dir, name: impl AsRef<Path>) -> io::Result<File> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt as _};
    let mut opts = cap_std::fs::OpenOptions::new();
    opts.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt as _;
        opts.custom_flags(i32::try_from(rustix::fs::OFlags::NONBLOCK.bits()).unwrap_or_default());
    }
    let file = dir
        .open_with(name, &opts)
        .map_err(|e| if is_link_error(&e) { not_regular() } else { e })?
        .into_std();
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(not_regular())
    }
}

/// [`open_regular`] on `root` joined with `path` off Unix, where no handle walk is used.
#[cfg(not(unix))]
pub(crate) fn open_regular_under(root: &Path, path: &Path) -> io::Result<File> {
    open_regular(&root.join(path))
}

/// The error of a handle that is not a regular file.
fn not_regular() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        TransportPhrase::ExtractNotRegular.as_static(),
    )
}

/// A reader that keeps a copy of what it reads, so a file hashed in one pass is parsed from the
/// same bytes instead of being opened a second time.
struct Capture<'a, R: Read> {
    inner: &'a mut R,
    kept: Vec<u8>,
    /// Most bytes to keep. A file over it is still hashed, and `over` says it did not fit.
    cap: u64,
    /// Most bytes the buffer may hold in capacity. It grows by doubling, but never past this, so
    /// a file read to a budget does not leave a buffer rounded up far beyond it.
    limit: usize,
    over: bool,
    /// Bytes pulled through the reader, kept or not. A test hook: it exists only with the
    /// `test-support` feature, so a release build has no such state on the read path.
    #[cfg(feature = "test-support")]
    seen: u64,
}

/// Most bytes a hash pass keeps of one file it is asked to capture by name. The executable
/// list has its own bound, the size of the tree, so a valid list over this still verifies.
const MAX_CAPTURE_BYTES: u64 = 1 << 20;

/// Most bytes read past a tree budget failure to find out whether a captured file also crossed
/// its capture cap. It is one hash chunk: the budget check already lets a read overshoot by that
/// much, so the probe at most doubles an overshoot that was already allowed. It is fixed, and
/// does not depend on the caller's cap, so a file that keeps growing costs a bounded read and a
/// bounded buffer however large the cap is.
const PROBE_ALLOWANCE: u64 = HASH_CHUNK as u64;

/// Bytes [`hash_stream`] reads at a time.
const HASH_CHUNK: usize = 64 * 1024;

/// Where the execute bits of a tree come from. The caller says which: a pass never infers it.
///
/// An archive or OCI plugin gets the execute bit on the manifest's `command` only, and its
/// executable list says so. A git or directory plugin keeps the modes of its source, which its
/// digest covers (plugins.md, section 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecSource {
    /// The executable list (`.slopvac-exec`) is the only source. A file with the execute bit that
    /// the list does not name is refused, whether or not the tree has a list.
    Listed,
    /// The executable list when the tree has one, and the modes of its files when it has none.
    /// A tree with a list that omits an executable file is still refused. Modes count on Unix
    /// only: any other platform infers none (threat-model.md, section 1).
    Modes,
}

/// What a hash pass keeps besides the executable list.
enum Keep<'a> {
    /// Nothing.
    Nothing,
    /// The file with this name at the root of the tree, up to [`MAX_CAPTURE_BYTES`].
    File(&'a str),
    /// The file with this name at the root of the tree, up to this many bytes.
    Sized(&'a str, u64),
    /// Every file, up to this many bytes in all.
    All(u64),
    /// Every file of at most this many bytes. A larger file is hashed as a stream and only its
    /// name is kept, and so is one that grows past the cap while it is read. The manifest at
    /// the root is the exception: it is kept up to [`MAX_CAPTURE_BYTES`], and a larger one is a
    /// capture limit. The tree budget bounds the total.
    Each(u64),
}

/// The capture buffer could not be allocated. It is the inner error of the `io::Error` that a
/// failed reservation raises, so the read that was filling the buffer fails with it, and its
/// source is the allocator's [`std::collections::TryReserveError`].
#[derive(Debug)]
struct CaptureAlloc(std::collections::TryReserveError);

impl std::fmt::Display for CaptureAlloc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&TransportText::ExtractCaptureAlloc.to_string())
    }
}

impl std::error::Error for CaptureAlloc {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

/// Reserve room for exactly `additional` more bytes in `kept`.
fn reserve_exact(kept: &mut Vec<u8>, additional: usize) -> io::Result<()> {
    kept.try_reserve_exact(additional)
        .map_err(|e| io::Error::new(io::ErrorKind::OutOfMemory, CaptureAlloc(e)))
}

/// The error of a failed read of `what` while it is hashed. A failed capture reservation keeps
/// its cause as [`ExtractError::Io`], whose source chain ends in the allocator's error. Any
/// other failed read is a malformed entry, as it was.
fn read_failure(what: &str, e: io::Error) -> ExtractError {
    if matches!(e.get_ref(), Some(inner) if inner.is::<CaptureAlloc>()) {
        return ExtractError::Io {
            what: TransportText::ExtractReadingFile {
                path: what.to_owned(),
            }
            .to_string(),
            source: e,
        };
    }
    ExtractError::Malformed(
        TransportText::ExtractEntryRead {
            what: what.to_owned(),
            detail: e.to_string(),
        }
        .to_string(),
    )
}

/// What one captured read left behind.
struct Captured {
    hashed: Result<([u8; 32], u64), ExtractError>,
    kept: Vec<u8>,
    over: bool,
    #[cfg(feature = "test-support")]
    seen: u64,
}

/// Hash `src` through a [`Capture`] that keeps up to `cap` bytes, reading at most `bound` bytes
/// of it, and stops with a refusal when the file passes `budget`. When `probe` is set and the
/// budget ran out before the cap was seen to be crossed, it reads on for at most
/// [`PROBE_ALLOWANCE`] bytes to find out whether the cap was crossed too. A probe that cannot
/// show it leaves the budget refusal as it was.
fn hash_captured<R: Read>(
    src: &mut R,
    cap: u64,
    bound: u64,
    budget: u64,
    probe: bool,
    rel: &str,
) -> Captured {
    let mut limited = src.take(bound);
    // The buffer holds what was read, which is at most the smaller of the cap and the budget plus
    // the chunk that crossed it.
    // `budget` and `cap` are caller values: the sum may overflow `u64` and the result need not
    // fit a `usize`. Both are checked, and a failure is a refusal of the file, never a silently
    // smaller or larger buffer.
    let limit = cap
        .min(budget)
        .checked_add(1 + HASH_CHUNK as u64)
        .and_then(|n| usize::try_from(n).ok());
    let Some(limit) = limit else {
        return Captured {
            hashed: Err(refused(
                TransportText::ExtractTreeSize {
                    path: rel.to_owned(),
                }
                .to_string(),
            )),
            kept: Vec::new(),
            over: false,
            #[cfg(feature = "test-support")]
            seen: 0,
        };
    };
    let mut tee = Capture::new(&mut limited, cap, limit);
    let hashed = hash_stream(&mut tee, None, rel, Some(budget));
    // Only a budget refusal is probed. A read error is kept as it was.
    if probe && matches!(hashed, Err(ExtractError::Refused(_))) && !tee.over {
        tee.probe(PROBE_ALLOWANCE);
    }
    Captured {
        hashed,
        kept: tee.kept,
        over: tee.over,
        #[cfg(feature = "test-support")]
        seen: tee.seen,
    }
}

/// Test hooks of a walk. With the `test-support` feature they hold the callbacks a test hangs on
/// the walk. Without it the type is zero-sized and its methods are empty, so a release build
/// compiles the hooks, the byte counter they report and the calls to them out.
#[cfg(feature = "test-support")]
type BeforeRead<'a> = &'a mut dyn FnMut(&str, &Path) -> io::Result<()>;

/// Called with the bytes pulled from a file, the capacity of its buffer and the bytes retained.
#[cfg(feature = "test-support")]
type AfterRead<'a> = &'a mut dyn FnMut(u64, usize, usize);

#[cfg(feature = "test-support")]
#[derive(Default)]
struct Hooks<'a> {
    before_read: Option<BeforeRead<'a>>,
    after_read: Option<AfterRead<'a>>,
}

#[cfg(feature = "test-support")]
impl Hooks<'_> {
    /// Call the hook for a file about to be opened. Its `Err` is the result of the open.
    fn before_read(&mut self, rel: &str, path: &Path) -> io::Result<()> {
        self.before_read.as_mut().map_or(Ok(()), |f| f(rel, path))
    }

    /// Report the bytes pulled from a captured file and the capacity of its buffer.
    fn after_read(&mut self, c: &Captured) {
        if let Some(f) = self.after_read.as_mut() {
            f(c.seen, c.kept.capacity(), c.kept.len());
        }
    }
}

#[cfg(not(feature = "test-support"))]
#[derive(Default)]
struct Hooks<'a>(std::marker::PhantomData<&'a ()>);

#[cfg(not(feature = "test-support"))]
#[expect(
    clippy::unused_self,
    clippy::unnecessary_wraps,
    reason = "the release hooks do nothing, and keep the signature of the test hooks"
)]
impl Hooks<'_> {
    fn before_read(&mut self, _rel: &str, _path: &Path) -> io::Result<()> {
        Ok(())
    }

    fn after_read(&mut self, _captured: &Captured) {}
}

impl<'a, R: Read> Capture<'a, R> {
    fn new(inner: &'a mut R, cap: u64, limit: usize) -> Self {
        Self {
            inner,
            kept: Vec::new(),
            cap,
            limit,
            over: false,
            #[cfg(feature = "test-support")]
            seen: 0,
        }
    }

    /// Append to the buffer, growing it by doubling up to `limit` and never past what is needed
    /// beyond that.
    fn keep(&mut self, data: &[u8]) -> io::Result<()> {
        let need = self.kept.len() + data.len();
        if need > self.kept.capacity() {
            let target = need.max(self.kept.capacity().saturating_mul(2).min(self.limit));
            let extra = target - self.kept.len();
            reserve_exact(&mut self.kept, extra)?;
        }
        self.kept.extend_from_slice(data);
        Ok(())
    }

    /// Read on for at most `allowance` bytes to find out whether the cap is crossed. The bytes
    /// are counted and dropped, so the probe adds nothing to the buffer.
    fn probe(&mut self, allowance: u64) {
        let mut rest = [0u8; 4096];
        let mut left = allowance;
        let mut extra = 0u64;
        while left > 0 {
            let want = rest.len().min(usize::try_from(left).unwrap_or(rest.len()));
            let n = match self.inner.read(&mut rest[..want]) {
                Ok(n) if n > 0 => n as u64,
                _ => break,
            };
            #[cfg(feature = "test-support")]
            {
                self.seen += n;
            }
            left -= n;
            extra += n;
            if self.kept.len() as u64 + extra > self.cap {
                self.over = true;
                break;
            }
        }
    }
}

impl<R: Read> Read for Capture<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        #[cfg(feature = "test-support")]
        {
            self.seen += n as u64;
        }
        // `usize` widens to `u64` without loss on every supported target.
        if self.kept.len() as u64 + n as u64 <= self.cap {
            self.keep(&buf[..n])?;
        } else {
            self.over = true;
        }
        Ok(n)
    }
}

/// Test seam: [`tree_hash_capturing_files_as`], with `after_hash` called for each file right after
/// the pass has read it.
///
/// # Errors
/// As [`tree_hash_capturing_files_as`].
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub fn tree_hash_capturing_files_observed(
    dir: &Path,
    opened: Option<&cap_std::fs::Dir>,
    cap: u64,
    exec: ExecSource,
    after_hash: &mut dyn FnMut(&str, &Path),
) -> Result<(TreeHash, KeptFiles), ExtractError> {
    kept_walk(dir, opened, &Keep::All(cap), exec, after_hash)
}

/// Test seam: [`tree_hash_capturing_as`] with the tree byte budget given, `before_read` called with
/// each file's path after its metadata was checked and before it is read, and `after_read` called
/// with the bytes pulled from each captured file the capacity of the buffer that kept them and the number of bytes it retained.
///
/// # Errors
/// As [`tree_hash_as`].
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub fn tree_hash_capturing_probed(
    dir: &Path,
    name: &str,
    tree_budget: u64,
    before_read: &mut dyn FnMut(&Path),
    after_read: &mut dyn FnMut(u64, usize, usize),
) -> Result<(TreeHash, Option<Vec<u8>>), ExtractError> {
    let mut before = |_: &str, p: &Path| {
        before_read(p);
        Ok(())
    };
    let mut walked = hash_walk_with(
        dir,
        &Keep::File(name),
        &mut |_, _| {},
        &mut Hooks {
            before_read: Some(&mut before),
            after_read: Some(after_read),
        },
        &Walk {
            tree_budget,
            ..Walk::new(ExecSource::Listed)
        },
        None,
    )?;
    Ok((walked.hash, walked.kept.remove(name)))
}

/// Test seam: [`tree_hash_capturing_files_as`] with the same hooks as [`tree_hash_capturing_probed`].
///
/// # Errors
/// As [`tree_hash_capturing_files_as`].
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub fn tree_hash_capturing_files_probed(
    dir: &Path,
    cap: u64,
    tree_budget: u64,
    before_read: &mut dyn FnMut(&Path),
    after_read: &mut dyn FnMut(u64, usize, usize),
) -> Result<(TreeHash, std::collections::BTreeMap<String, Vec<u8>>), ExtractError> {
    let mut before = |_: &str, p: &Path| {
        before_read(p);
        Ok(())
    };
    hash_walk_with(
        dir,
        &Keep::All(cap),
        &mut |_, _| {},
        &mut Hooks {
            before_read: Some(&mut before),
            after_read: Some(after_read),
        },
        &Walk {
            tree_budget,
            ..Walk::new(ExecSource::Listed)
        },
        None,
    )
    .map(|walked| (walked.hash, walked.kept))
}

/// [`verify_tree_as`], and the content of the manifest at the root of the tree as the same pass read
/// it, or `None` when the tree has none. A caller that accepts the tree on this result parses the
/// manifest from these bytes and never reads the file again.
///
/// # Errors
/// [`ExtractError::Tampered`] only when a hash finished and differs from `expected`. A walk that
/// is refused ends in [`ExtractError::Refused`] (this differs from [`verify_tree_as`], which reports
/// it as tampering), and [`ExtractError::CaptureLimit`] when the manifest is over 1 MiB. A tree
/// over the byte budget is one of those refusals. A stored tree passed that budget when it was
/// stored, so sync treats the refusal as tampering: offline it evicts the tree and reports
/// `cache-tampered`, and online it attempts a repair.
pub fn verify_tree_capturing(
    dir: &Path,
    expected: &TreeHash,
    exec: ExecSource,
) -> Result<Option<Vec<u8>>, ExtractError> {
    verify_capturing(dir, None, expected, exec)
}

/// [`verify_tree_capturing`] from the open directory `opened`, whose path is `dir`, as
/// [`tree_hash_capturing_files_in`] walks it.
///
/// # Errors
/// As [`verify_tree_capturing`].
pub(crate) fn verify_tree_capturing_in(
    opened: &cap_std::fs::Dir,
    dir: &Path,
    expected: &TreeHash,
    exec: ExecSource,
) -> Result<Option<Vec<u8>>, ExtractError> {
    verify_capturing(dir, Some(opened), expected, exec)
}

fn verify_capturing(
    dir: &Path,
    opened: Option<&cap_std::fs::Dir>,
    expected: &TreeHash,
    exec: ExecSource,
) -> Result<Option<Vec<u8>>, ExtractError> {
    match hash_walk_in(
        dir,
        opened,
        &Keep::File(MANIFEST_FILE),
        exec,
        &mut |_, _| {},
    ) {
        Ok((actual, mut kept)) if actual == *expected => Ok(kept.remove(MANIFEST_FILE)),
        Ok(_) => Err(ExtractError::Tampered { path: dir.into() }),
        // A walk that refused did not finish a hash, so nothing was compared: the refusal is
        // reported as it is.
        Err(e) => Err(e),
    }
}

/// Recompute the hash of a stored tree.
///
/// Refuses anything but regular files and directories, a root that is a link,
/// names the extractor would refuse, and trees past the entry, depth or size
/// bounds. The walk is iterative.
///
/// `exec` picks where the execute bits come from:
///
/// - [`ExecSource::Listed`] (archive and OCI trees): only from the sidecar file
///   (`.slopvac-exec`), and on Unix the file modes must match it. A tree without a sidecar has no
///   executable file. The hash is the same on every platform.
/// - [`ExecSource::Modes`] (git and directory trees, which keep the modes of their source;
///   plugins.md, section 2): the owner-execute bits of the source's files, and the sidecar is
///   optional. With no sidecar, those bits are part of the hash on Unix, and any other platform
///   infers none, so the same tree can hash differently there. Native Windows is out of scope
///   (threat-model.md, section 1), so the hash is the same on every supported platform.
///
/// # Errors
/// [`ExtractError::Refused`] for a link, special file, bad name or bound
/// breach, [`ExtractError::Io`] for read failures.
pub fn tree_hash_as(dir: &Path, exec: ExecSource) -> Result<TreeHash, ExtractError> {
    tree_hash_observed(dir, exec, &mut |_, _| {})
}

/// [`tree_hash_as`] with [`ExecSource::Listed`]: the one entry point that picks a source for the
/// caller. It treats the tree as an archive or OCI tree, whose execute bits come only from the
/// sidecar. A caller that knows the source of its tree calls [`tree_hash_as`].
///
/// # Errors
/// As [`tree_hash_as`].
pub fn tree_hash(dir: &Path) -> Result<TreeHash, ExtractError> {
    tree_hash_as(dir, ExecSource::Listed)
}

/// [`tree_hash_as`], and every file of the tree as the same pass hashed it, by relative path, in
/// [`KeptFiles::files`]. A caller that loads the tree from these bytes never opens a file again,
/// so what it loads is what the hash covers. The files are kept in memory, so `cap` bounds their
/// total size.
///
/// # Errors
/// As [`tree_hash_as`], and [`ExtractError::CaptureLimit`] when the files together are over `cap`.
pub fn tree_hash_capturing_files_as(
    dir: &Path,
    cap: u64,
    exec: ExecSource,
) -> Result<(TreeHash, KeptFiles), ExtractError> {
    kept_walk(dir, None, &Keep::All(cap), exec, &mut |_, _| {})
}

/// [`tree_hash_capturing_files_as`] from the open directory `opened`, whose path is `dir`. The
/// walk opens every entry from the handle of its directory and never follows a link, so a
/// directory renamed or replaced after `opened` was resolved is not followed. `dir` only names
/// the files in a test seam.
///
/// # Errors
/// As [`tree_hash_capturing_files_as`].
pub fn tree_hash_capturing_files_in(
    opened: &cap_std::fs::Dir,
    dir: &Path,
    cap: u64,
    exec: ExecSource,
) -> Result<(TreeHash, KeptFiles), ExtractError> {
    kept_walk(dir, Some(opened), &Keep::All(cap), exec, &mut |_, _| {})
}

/// What a pass that keeps files read besides the hash: the files it kept, by relative path, as
/// it hashed them, the names of the files it hashed as a stream and did not keep, and every
/// entry it walked.
#[derive(Debug, Default)]
pub struct KeptFiles {
    /// The bytes of each file that the pass kept.
    pub files: std::collections::BTreeMap<String, Vec<u8>>,
    /// The files that [`tree_hash_keeping_small_as`] found over its cap. A pass that keeps every
    /// file lists none.
    pub over: std::collections::BTreeSet<String>,
    /// Every file and directory that the pass walked, by relative path, in the order it met
    /// them: the entries of the very tree whose bytes the pass kept. Only a pass from a
    /// directory opened in place lists them, for the load that checks them against the listing
    /// limits; any other pass leaves this empty.
    pub entries: Vec<String>,
}

/// [`tree_hash_as`], and every file of at most `per_file` bytes as the same pass hashed it. A
/// larger file is hashed as a stream and never held in memory, so a code plugin whose program is
/// one large executable loads without keeping it. The tree budget bounds what is kept.
///
/// The manifest at the root is always kept, up to 1 MiB, as [`tree_hash_capturing_as`] keeps it.
/// A file that grows past `per_file` while the pass reads it is hashed to its end and listed in
/// [`KeptFiles::over`].
///
/// # Errors
/// As [`tree_hash_as`], and [`ExtractError::CaptureLimit`] for a manifest over 1 MiB, naming it.
pub fn tree_hash_keeping_small_as(
    dir: &Path,
    per_file: u64,
    exec: ExecSource,
) -> Result<(TreeHash, KeptFiles), ExtractError> {
    tree_hash_keeping_small(dir, None, per_file, exec, &mut |_, _| {})
}

/// [`tree_hash_keeping_small_as`] from the open directory `opened`, whose path is `dir`, as
/// [`tree_hash_capturing_files_in`] walks it.
///
/// # Errors
/// As [`tree_hash_keeping_small_as`].
pub fn tree_hash_keeping_small_in(
    opened: &cap_std::fs::Dir,
    dir: &Path,
    per_file: u64,
    exec: ExecSource,
) -> Result<(TreeHash, KeptFiles), ExtractError> {
    tree_hash_keeping_small(dir, Some(opened), per_file, exec, &mut |_, _| {})
}

/// Test seam: [`tree_hash_keeping_small_as`], with `after_hash` called for each file right after
/// the pass has read it.
///
/// # Errors
/// As [`tree_hash_keeping_small_as`].
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub fn tree_hash_keeping_small_observed(
    dir: &Path,
    opened: Option<&cap_std::fs::Dir>,
    per_file: u64,
    exec: ExecSource,
    after_hash: &mut dyn FnMut(&str, &Path),
) -> Result<(TreeHash, KeptFiles), ExtractError> {
    tree_hash_keeping_small(dir, opened, per_file, exec, after_hash)
}

fn tree_hash_keeping_small(
    dir: &Path,
    opened: Option<&cap_std::fs::Dir>,
    per_file: u64,
    exec: ExecSource,
    after_hash: &mut dyn FnMut(&str, &Path),
) -> Result<(TreeHash, KeptFiles), ExtractError> {
    kept_walk(dir, opened, &Keep::Each(per_file), exec, after_hash)
}

/// What one pass over a tree gives a spawn: the hash, every file by relative path, and the files
/// that have the execute bit in the hash. The executable files are metadata of the pass: no file
/// stands in for them.
pub(crate) struct Snapshot {
    pub(crate) hash: TreeHash,
    pub(crate) files: std::collections::BTreeMap<String, Vec<u8>>,
    pub(crate) executable: HashSet<String>,
}

/// [`tree_hash_capturing_files_as`] bounded only by the tree's own limits. The private copy that
/// a spawn runs from is written from these bytes. With `opened`, the walk starts from that open
/// directory, whose path is `dir`, as [`tree_hash_capturing_files_in`] walks it.
///
/// # Errors
/// As [`tree_hash_as`]. A tree past the byte bound is a [`ExtractError::CaptureLimit`].
pub(crate) fn tree_snapshot(
    dir: &Path,
    opened: Option<&cap_std::fs::Dir>,
    exec: ExecSource,
) -> Result<Snapshot, ExtractError> {
    let walked = hash_walk_with(
        dir,
        &Keep::All(MAX_TREE_BYTES),
        &mut |_, _| {},
        &mut Hooks::default(),
        &Walk {
            opened,
            ..Walk::new(exec)
        },
        None,
    )?;
    Ok(Snapshot {
        hash: walked.hash,
        files: walked.kept,
        executable: walked.executable.into_iter().collect(),
    })
}

/// [`tree_hash_as`], and the bytes of the file `name` at the root of the tree as the same pass
/// hashed it. A caller that parses the manifest uses these bytes and never opens the file again.
///
/// # Errors
/// As [`tree_hash_as`].
pub fn tree_hash_capturing_as(
    dir: &Path,
    name: &str,
    exec: ExecSource,
) -> Result<(TreeHash, Option<Vec<u8>>), ExtractError> {
    let (hash, mut kept) = hash_walk_as(dir, &Keep::File(name), exec, &mut |_, _| {})?;
    Ok((hash, kept.remove(name)))
}

/// [`tree_hash_capturing_as`] from the open directory `opened`, whose path is `dir`, as
/// [`tree_hash_capturing_files_in`] walks it.
///
/// # Errors
/// As [`tree_hash_as`].
pub fn tree_hash_capturing_in(
    opened: &cap_std::fs::Dir,
    dir: &Path,
    name: &str,
    exec: ExecSource,
) -> Result<(TreeHash, Option<Vec<u8>>), ExtractError> {
    let (hash, mut kept) =
        hash_walk_in(dir, Some(opened), &Keep::File(name), exec, &mut |_, _| {})?;
    Ok((hash, kept.remove(name)))
}

/// [`tree_hash_as`] with a callback after each file is hashed, given its relative name and path.
///
/// The callback is the test seam for the single-read guarantee: a test rewrites the sidecar from
/// it, and the result must still come from the bytes that were hashed.
fn tree_hash_observed(
    dir: &Path,
    exec: ExecSource,
    after_hash: &mut dyn FnMut(&str, &Path),
) -> Result<TreeHash, ExtractError> {
    hash_walk_as(dir, &Keep::Nothing, exec, after_hash).map(|(hash, _)| hash)
}

/// The walk behind [`tree_hash_as`] and the capturing variants: one pass that hashes every file,
/// reads the executable list, and keeps what `keep` asks for, by relative path. `exec` says where
/// the execute bits come from.
fn hash_walk_as(
    dir: &Path,
    keep: &Keep<'_>,
    exec: ExecSource,
    after_hash: &mut dyn FnMut(&str, &Path),
) -> Result<(TreeHash, std::collections::BTreeMap<String, Vec<u8>>), ExtractError> {
    hash_walk_in(dir, None, keep, exec, after_hash)
}

/// [`hash_walk_as`] from the open directory `opened` when one is given, else from `dir`.
fn hash_walk_in(
    dir: &Path,
    opened: Option<&cap_std::fs::Dir>,
    keep: &Keep<'_>,
    exec: ExecSource,
    after_hash: &mut dyn FnMut(&str, &Path),
) -> Result<(TreeHash, std::collections::BTreeMap<String, Vec<u8>>), ExtractError> {
    let walked = hash_walk_with(
        dir,
        keep,
        after_hash,
        &mut Hooks::default(),
        &Walk {
            opened,
            ..Walk::new(exec)
        },
        None,
    )?;
    Ok((walked.hash, walked.kept))
}

/// [`hash_walk_in`], with every file it kept, the files it hashed without keeping them and, for a
/// walk from the open directory `opened`, every entry it walked.
fn kept_walk(
    dir: &Path,
    opened: Option<&cap_std::fs::Dir>,
    keep: &Keep<'_>,
    exec: ExecSource,
    after_hash: &mut dyn FnMut(&str, &Path),
) -> Result<(TreeHash, KeptFiles), ExtractError> {
    let walked = hash_walk_with(
        dir,
        keep,
        after_hash,
        &mut Hooks::default(),
        &Walk {
            opened,
            list_entries: opened.is_some(),
            ..Walk::new(exec)
        },
        None,
    )?;
    Ok((
        walked.hash,
        KeptFiles {
            files: walked.kept,
            over: walked.unkept,
            entries: walked.entries,
        },
    ))
}

/// What a walk takes besides the tree: where the execute bits come from, the byte budget of the
/// tree, the directory that receives a copy of it, and the tree's directory when the caller has
/// already opened it.
struct Walk<'a> {
    exec: ExecSource,
    tree_budget: u64,
    copy_to: Option<&'a cap_std::fs::Dir>,
    opened: Option<&'a cap_std::fs::Dir>,
    /// Whether the walk records every entry it visits in [`Walked::entries`], for the load of a
    /// directory read in place that checks them against the listing limits.
    list_entries: bool,
}

impl Walk<'_> {
    fn new(exec: ExecSource) -> Self {
        Self {
            exec,
            tree_budget: MAX_TREE_BYTES,
            copy_to: None,
            opened: None,
            list_entries: false,
        }
    }
}

/// One directory of a walk that is open: its handle, the names of its entries that are left to
/// visit, its path and its path relative to the root of the tree. The names are read in full and
/// the listing closed before the walk descends, so a level holds one descriptor.
struct Level {
    dir: cap_std::fs::Dir,
    entries: std::vec::IntoIter<std::ffi::OsString>,
    path: PathBuf,
    prefix: String,
    /// The directory of the copy that receives this directory's entries, when the walk copies.
    /// It is closed while the walk is below this directory and opened again from the root of the
    /// copy when the walk comes back ([`reopen_copy`]), so the copy holds the descriptor of one
    /// directory, never one per level.
    copy: Option<cap_std::fs::Dir>,
    /// The device and inode of the directory of the copy, which the open that comes back checks.
    copy_id: Option<Identity>,
}

impl Level {
    fn open(
        dir: cap_std::fs::Dir,
        path: PathBuf,
        prefix: String,
        copy: Option<cap_std::fs::Dir>,
        nodes: &mut NodeBudget,
    ) -> Result<Self, ExtractError> {
        let copy_id = copy
            .as_ref()
            .map(identity_of)
            .transpose()
            .map_err(io_err(TransportPhrase::ExtractCreateDirectory.as_static()))?;
        let mut names = Vec::new();
        for entry in dir
            .entries()
            .map_err(io_err(TransportPhrase::ExtractReadDirectory.as_static()))?
        {
            let entry = entry.map_err(io_err(TransportPhrase::ExtractReadDirectory.as_static()))?;
            nodes.charge(1)?;
            names.push(entry.file_name());
        }
        Ok(Self {
            dir,
            entries: names.into_iter(),
            path,
            prefix,
            copy,
            copy_id,
        })
    }

    /// Open this directory of the copy again, when the walk closed it to go below it.
    fn restore_copy(&mut self, root: Option<&cap_std::fs::Dir>) -> Result<(), ExtractError> {
        if let (Some(root), None, Some(id)) = (root, &self.copy, self.copy_id) {
            self.copy = Some(reopen_copy(root, &self.prefix, id)?);
        }
        Ok(())
    }
}

/// Open the directory `prefix` of the copy at `root` again, one name at a time without following
/// a link, only while it is still the directory `id` that the walk created there.
///
/// # Errors
/// [`ExtractError::Refused`] when a name is a link or not a directory, or `prefix` leads to
/// another directory, and [`ExtractError::Io`] when a directory cannot be opened.
fn reopen_copy(
    root: &cap_std::fs::Dir,
    prefix: &str,
    id: Identity,
) -> Result<cap_std::fs::Dir, ExtractError> {
    let changed = || {
        refused(
            TransportText::ExtractChanged {
                path: Path::new(SNAPSHOT_DIR).join(prefix).display().to_string(),
            }
            .to_string(),
        )
    };
    let failed = |e: io::Error| {
        if e.kind() == io::ErrorKind::InvalidInput {
            changed()
        } else {
            io_err(TransportPhrase::ExtractCreateDirectory.as_static())(e)
        }
    };
    let mut dir = root.try_clone().map_err(failed)?;
    for name in prefix.split('/').filter(|name| !name.is_empty()) {
        dir = open_dir_at(&dir, name).map_err(failed)?;
    }
    if identity_of(&dir).map_err(failed)? != id {
        return Err(changed());
    }
    Ok(dir)
}

/// What a walk found: the hash, the files it kept, and the files that have the execute bit in
/// the hash, by relative path. The executable files are metadata of the walk and never a file of
/// the tree.
struct Walked {
    hash: TreeHash,
    kept: std::collections::BTreeMap<String, Vec<u8>>,
    /// The files that [`Keep::Each`] hashed without keeping them.
    unkept: std::collections::BTreeSet<String>,
    executable: Vec<String>,
    /// Every file and directory the walk visited, by relative path, in visiting order, when
    /// [`Walk::list_entries`] is set; empty otherwise.
    entries: Vec<String>,
}

/// Copy the tree open at `opened`, whose path is `dir`, into the new, empty directory `to`
/// while hashing it, with the rules and bounds of [`tree_hash_as`], and return the hash of the
/// bytes that were copied. The copy is a set of new files created through the handles of `to`
/// and its directories, so a handle open on a file of the tree cannot reach it.
fn snapshot_copy(
    opened: &cap_std::fs::Dir,
    dir: &Path,
    to: &cap_std::fs::Dir,
    exec: ExecSource,
) -> Result<TreeHash, ExtractError> {
    hash_walk_with(
        dir,
        &Keep::Nothing,
        &mut |_, _| {},
        &mut Hooks::default(),
        &Walk {
            copy_to: Some(to),
            opened: Some(opened),
            ..Walk::new(exec)
        },
        None,
    )
    .map(|walked| walked.hash)
}

/// [`hash_walk_as`] with the tree byte budget given, and `before_read` called for each file after its
/// metadata was checked and before it is opened. The unit tests use the two to make a file grow
/// at the one moment a read would see more bytes than its metadata said. When `copy_to` is set,
/// every directory and file is also written below it, from the bytes that are hashed.
#[expect(
    clippy::too_many_lines,
    reason = "one pass: the hash, the executable list and the capture share its state"
)]
fn hash_walk_with(
    dir: &Path,
    keep: &Keep<'_>,
    after_hash: &mut dyn FnMut(&str, &Path),
    hooks: &mut Hooks<'_>,
    walk: &Walk<'_>,
    mut digests: Option<&mut FileDigests>,
) -> Result<Walked, ExtractError> {
    let Walk {
        exec,
        tree_budget,
        copy_to,
        opened,
        list_entries,
    } = *walk;
    let dir = normalised(dir);
    let dir = dir.as_path();
    let root = if let Some(opened) = opened {
        opened
            .try_clone()
            .map_err(io_err(TransportPhrase::ExtractInspectRoot.as_static()))?
    } else {
        let root_meta = fs::symlink_metadata(dir)
            .map_err(io_err(TransportPhrase::ExtractInspectRoot.as_static()))?;
        if !root_meta.is_dir() {
            return Err(refused(TransportPhrase::ExtractRootType.as_static()));
        }
        cap_std::fs::Dir::open_ambient_dir(dir, cap_std::ambient_authority())
            .map_err(io_err(TransportPhrase::ExtractInspectRoot.as_static()))?
    };
    let mut files = Vec::new();
    let mut names: HashMap<String, (String, bool)> = HashMap::new();
    // Each directory is walked through its own handle, opened from its parent's without
    // following a link, so a directory renamed or replaced during the walk cannot point the
    // rest of it somewhere else. The walk is depth first and descends into one child at a time,
    // so it holds the handles of one directory per level, never those of all its siblings: the
    // depth bound of the names bounds the descriptors it holds. A copy holds the handle of the
    // one directory it is writing ([`Level::copy`]). The paths only name the files
    // for the test seams.
    let mut nodes = NodeBudget::new(MAX_TREE_NODES);
    let copy_root = copy_to
        .map(cap_std::fs::Dir::try_clone)
        .transpose()
        .map_err(io_err(TransportPhrase::ExtractCreateTree.as_static()))?;
    let mut stack = vec![Level::open(
        root,
        dir.to_owned(),
        String::new(),
        copy_root,
        &mut nodes,
    )?];
    let mut budget = tree_budget;
    let mut sidecar: Option<Vec<u8>> = None;
    let mut captured = std::collections::BTreeMap::new();
    let mut unkept = std::collections::BTreeSet::new();
    let mut keep_left = match keep {
        Keep::All(total) => *total,
        _ => 0,
    };
    let mut on_disk_exec: HashSet<String> = HashSet::new();
    let mut entries = list_entries.then(Vec::new);
    while let Some(level) = stack.last_mut() {
        let Some(name) = level.entries.next() else {
            stack.pop();
            continue;
        };
        level.restore_copy(copy_to)?;
        let (handle, path, prefix, copy) =
            (&level.dir, &level.path, &level.prefix, level.copy.as_ref());
        let mut descend = None;
        let name = name
            .into_string()
            .map_err(|_| refused(TransportPhrase::ExtractNameUtf8.as_static()))?;
        let child = path.join(&name);
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        check_name(&rel).map_err(|e| {
            refused(
                TransportText::ExtractPath {
                    path: rel.clone(),
                    detail: e,
                }
                .to_string(),
            )
        })?;
        let meta = handle
            .symlink_metadata(&name)
            .map_err(io_err(TransportPhrase::ExtractInspectEntry.as_static()))?;
        if meta.is_dir() {
            claim(&mut names, &rel, true)?;
            list_entry(&mut entries, &rel);
            let sub_copy = copy
                .map(|to| create_private_dir_at(to, &name))
                .transpose()
                .map_err(io_err(TransportPhrase::ExtractCreateDirectory.as_static()))?;
            // The walk goes below this directory: its copy is closed until the walk comes back.
            drop(level.copy.take());
            let sub = open_dir_at(handle, &name).map_err(|e| {
                if e.kind() == io::ErrorKind::InvalidInput {
                    refused(TransportText::ExtractSpecialFile { path: rel.clone() }.to_string())
                } else {
                    io_err(TransportPhrase::ExtractReadDirectory.as_static())(e)
                }
            })?;
            descend = Some(Level::open(sub, child, rel, sub_copy, &mut nodes)?);
        } else if meta.is_file() {
            claim(&mut names, &rel, false)?;
            list_entry(&mut entries, &rel);
            let wanted = match keep {
                Keep::Nothing => false,
                Keep::File(name) | Keep::Sized(name, _) => *name == rel,
                Keep::All(_) => true,
                // The manifest is always kept, under its own cap, so an oversized one is a
                // capture limit that names it and never a file the load lists as over.
                Keep::Each(cap) => rel == MANIFEST_FILE || meta.len() <= *cap,
            };
            if !wanted && matches!(keep, Keep::Each(_)) {
                unkept.insert(rel.clone());
            }
            // A file other than the manifest that [`Keep::Each`] keeps is hashed to its end even
            // when it grows past the cap during the read. It is then listed as over, as it would
            // have been had it been that large before the read, so its own read reports it.
            let lists_growth = matches!(keep, Keep::Each(_)) && rel != MANIFEST_FILE;
            // The capture cap is checked first, before the tree budget, so a file over
            // both is a capture limit and never a tree size violation.
            let (capture_cap, reported_cap) = match keep {
                Keep::All(total) => (keep_left, *total),
                Keep::Each(_) if rel == MANIFEST_FILE => (MAX_CAPTURE_BYTES, MAX_CAPTURE_BYTES),
                Keep::Sized(_, cap) | Keep::Each(cap) => (*cap, *cap),
                _ => (MAX_CAPTURE_BYTES, MAX_CAPTURE_BYTES),
            };
            if wanted && meta.len() > capture_cap {
                return Err(ExtractError::CaptureLimit {
                    path: rel,
                    cap: reported_cap,
                });
            }
            if meta.len() > budget {
                return Err(refused(
                    TransportText::ExtractTreeSize { path: rel.clone() }.to_string(),
                ));
            }
            let mut f = hooks
                .before_read(&rel, &child)
                .and_then(|()| open_regular_at(handle, &name))
                .map_err(|e| {
                    if e.kind() == io::ErrorKind::InvalidInput {
                        refused(TransportText::ExtractFileType { path: rel.clone() }.to_string())
                    } else {
                        io_err(TransportText::ExtractReadingFile { path: rel.clone() }.to_string())(
                            e,
                        )
                    }
                })?;
            // The execute bit comes from the handle that is read, never from the name.
            if is_executable(&f) {
                on_disk_exec.insert(rel.clone());
            }
            let mut out = copy
                .map(|to| create_file_at(to, &name, false))
                .transpose()
                .map_err(io_err(
                    TransportText::ExtractCreatingFile { path: rel.clone() }.to_string(),
                ))?;
            let (sha, len) = if wanted || rel == EXEC_SIDECAR {
                // The list is bounded by the tree, and so is a file whose growth is listed. A
                // file kept for the caller is bounded by what the caller allows.
                let strict = wanted && !lists_growth;
                let cap = if wanted && !(lists_growth && rel == EXEC_SIDECAR) {
                    capture_cap
                } else {
                    budget
                };
                // A file kept under a strict cap is read to its cap plus one byte at most, so a
                // file that grew since its metadata was read costs no more than that.
                let bound = if strict {
                    cap.min(u64::MAX - 1) + 1
                } else {
                    u64::MAX
                };
                let tee = hash_captured(&mut f, cap, bound, budget, strict, &rel);
                hooks.after_read(&tee);
                let Captured {
                    hashed, kept, over, ..
                } = tee;
                // The capture cap decides first: a file that outgrew it is a capture limit,
                // whether or not the tree budget ran out in the same read.
                if over && strict {
                    return Err(ExtractError::CaptureLimit {
                        path: rel.clone(),
                        cap: reported_cap,
                    });
                }
                // A file whose growth is listed was hashed to its end: it is over the tree
                // budget only when the hash says so.
                let grew = over && lists_growth && rel != EXEC_SIDECAR;
                if over && !grew {
                    // The executable list over the tree budget is a tree size violation.
                    return Err(refused(
                        TransportText::ExtractTreeSize { path: rel.clone() }.to_string(),
                    ));
                }
                let hashed = hashed?;
                // `Keep::Each` never copies, so a dropped capture is never a partial copy.
                debug_assert!(!lists_growth || out.is_none());
                if let Some(out) = out.as_mut() {
                    out.write_all(&kept).map_err(io_err(
                        TransportText::ExtractEntryWrite { what: rel.clone() }.to_string(),
                    ))?;
                }
                if rel == EXEC_SIDECAR {
                    sidecar = Some(kept.clone());
                }
                if grew || (lists_growth && wanted && kept.len() as u64 > capture_cap) {
                    // It outgrew the cap during the read: it is listed as over, as it would
                    // have been had it been that large before, and its bytes are dropped.
                    unkept.insert(rel.clone());
                } else if wanted {
                    // The capture held at most `keep_left` bytes, so this cannot underflow.
                    if matches!(keep, Keep::All(_)) {
                        keep_left -= kept.len() as u64;
                    }
                    captured.insert(rel.clone(), kept);
                }
                hashed
            } else {
                hash_stream(&mut f, out.as_mut(), &rel, Some(budget))?
            };
            after_hash(&rel, &child);
            budget -= len;
            if let Some(d) = digests.as_deref_mut() {
                d.insert(rel.clone(), sha);
            }
            files.push(FileRecord {
                path: rel,
                executable: false,
                sha,
                len,
            });
        } else {
            return Err(refused(
                TransportText::ExtractSpecialFile { path: rel.clone() }.to_string(),
            ));
        }
        if let Some(next) = descend {
            stack.push(next);
        }
    }
    files.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    if let Some(bytes) = sidecar {
        mark_executables(&bytes, &mut files)?;
    } else if exec == ExecSource::Modes && cfg!(unix) {
        // A git or directory tree with no executable list keeps the modes of its files. They
        // are part of the hash, and the files that have them are reported beside the capture,
        // never as a file of the tree.
        for f in &mut files {
            f.executable = on_disk_exec.contains(f.path.as_str());
        }
    }
    if cfg!(unix) {
        for f in &files {
            let on_disk = on_disk_exec.contains(f.path.as_str());
            if on_disk && !f.executable {
                return Err(refused(
                    TransportPhrase::ExtractExecutableUnlisted.as_static(),
                ));
            }
            if !on_disk && f.executable {
                return Err(refused(TransportPhrase::ExtractExecutableBit.as_static()));
            }
        }
    }
    let executable = files
        .iter()
        .filter(|f| f.executable)
        .map(|f| f.path.clone())
        .collect();
    Ok(Walked {
        hash: tree_hash_of(files),
        kept: captured,
        unkept,
        executable,
        entries: entries.unwrap_or_default(),
    })
}

/// Record `rel` in `entries` when the walk lists its entries ([`Walk::list_entries`]).
fn list_entry(entries: &mut Option<Vec<String>>, rel: &str) {
    if let Some(entries) = entries {
        entries.push(rel.to_owned());
    }
}

/// Parse the sidecar bytes (read once while the tree was hashed) and flag the files it lists.
///
/// The format is canonical: one path per line, each ending in a newline, in
/// strictly ascending byte order, each naming a file in the tree other than the
/// sidecar. Each line is read under a length cap and checked as it is parsed, so
/// the work and memory are bounded by the (already bounded) set of files.
/// `files` must be sorted by path.
fn mark_executables(bytes: &[u8], files: &mut [FileRecord]) -> Result<(), ExtractError> {
    let mut reader = io::BufReader::new(bytes);
    let mut previous: Vec<u8> = Vec::new();
    let mut line: Vec<u8> = Vec::new();
    loop {
        line.clear();
        let n = (&mut reader)
            .take(MAX_SIDECAR_LINE)
            .read_until(b'\n', &mut line)
            .map_err(io_err(
                TransportPhrase::ExtractReadExecutableList.as_static(),
            ))?;
        if n == 0 {
            return Ok(());
        }
        if line.pop() != Some(b'\n') {
            return Err(refused(TransportPhrase::ExtractExecutableLine.as_static()));
        }
        if !previous.is_empty() && line <= previous {
            return Err(refused(TransportPhrase::ExtractExecutableOrder.as_static()));
        }
        let idx = files
            .binary_search_by(|r| r.path.as_bytes().cmp(line.as_slice()))
            .map_err(|_| refused(TransportPhrase::ExtractExecutableMissing.as_static()))?;
        if files[idx].path == EXEC_SIDECAR {
            return Err(refused(TransportPhrase::ExtractExecutableSelf.as_static()));
        }
        files[idx].executable = true;
        std::mem::swap(&mut previous, &mut line);
    }
}

/// Check that a stored tree still has `expected` as its hash. A git or directory tree is
/// verified as [`ExecSource::Modes`], any other tree as [`ExecSource::Listed`].
///
/// # Errors
/// [`ExtractError::Tampered`] on any difference. Callers evict the entry and fail the run (exit 2).
pub fn verify_tree_as(
    dir: &Path,
    expected: &TreeHash,
    exec: ExecSource,
) -> Result<(), ExtractError> {
    verify_tree_inner(dir, None, expected, exec, None, None, &mut Hooks::default()).map(|_| ())
}

/// The sha256 of each file of a tree, by relative path, as one hash pass read it.
pub(crate) type FileDigests = std::collections::BTreeMap<String, [u8; 32]>;

/// [`verify_tree_as`], the file `keep` names at the root of the tree as the same pass hashed it
/// (up to the byte cap it gives, or `None` when the tree has no such file), and the sha256 of
/// every file as the verifying pass read it. A caller that checks a file it reads again against
/// these digests uses only bytes the tree hash covers.
///
/// # Errors
/// As [`verify_tree_as`], and [`ExtractError::CaptureLimit`] when the kept file is over its cap.
pub(crate) fn verify_tree_recording(
    dir: &Path,
    expected: &TreeHash,
    exec: ExecSource,
    keep: Option<(&str, u64)>,
) -> Result<(Option<Vec<u8>>, FileDigests), ExtractError> {
    let mut digests = FileDigests::new();
    let kept = verify_tree_inner(
        dir,
        None,
        expected,
        exec,
        keep,
        Some(&mut digests),
        &mut Hooks::default(),
    )?;
    Ok((kept, digests))
}

/// The hooks of a walk that call `before_read` for each file. Without `test-support` the hooks
/// do nothing.
#[cfg(feature = "test-support")]
fn walk_hooks(before_read: &mut dyn FnMut(&str, &Path) -> io::Result<()>) -> Hooks<'_> {
    Hooks {
        before_read: Some(before_read),
        after_read: None,
    }
}

#[cfg(not(feature = "test-support"))]
fn walk_hooks(_before_read: &mut dyn FnMut(&str, &Path) -> io::Result<()>) -> Hooks<'_> {
    Hooks::default()
}

/// The walk behind the verifying calls, from the open directory `opened` when one is given,
/// else from `dir`.
fn verify_tree_inner(
    dir: &Path,
    opened: Option<&cap_std::fs::Dir>,
    expected: &TreeHash,
    exec: ExecSource,
    keep: Option<(&str, u64)>,
    digests: Option<&mut FileDigests>,
    hooks: &mut Hooks<'_>,
) -> Result<Option<Vec<u8>>, ExtractError> {
    let rule = keep.map_or(Keep::Nothing, |(name, cap)| Keep::Sized(name, cap));
    let walk = Walk {
        opened,
        ..Walk::new(exec)
    };
    match hash_walk_with(dir, &rule, &mut |_, _| {}, hooks, &walk, digests) {
        Ok(mut walked) if walked.hash == *expected => {
            Ok(keep.and_then(|(name, _)| walked.kept.remove(name)))
        }
        Ok(_) | Err(ExtractError::Refused(_)) => Err(ExtractError::Tampered { path: dir.into() }),
        Err(e) => Err(e),
    }
}

/// Prefix of the directories [`evict`] renames oversized trees to.
const QUARANTINE_PREFIX: &str = ".quarantine-";

/// How long a quarantined tree is kept before the next install or [`clean_staging`] deletes it.
pub const QUARANTINE_RETENTION: Duration = Duration::from_hours(168);

/// The work one sweep of expired quarantines does, in entries: the node bound of one tree, so a
/// sweep costs about as much as verifying one install while it holds the store lock. Listing
/// takes at most [`QUARANTINE_SWEEP_LISTED`] of it, so deletion always has the rest, however many
/// entries the store holds. Each quarantine whose deletion starts costs one, empty or not, as
/// does each entry removed below one. A tree that is not gone when the budget runs out keeps what
/// is left, and the next sweep goes on with it.
pub const QUARANTINE_SWEEP_ENTRIES: usize = MAX_TREE_NODES;

/// The entries one sweep lists at most, half of [`QUARANTINE_SWEEP_ENTRIES`]: those of `.staging`
/// first, then those of the top level of the store. Each result of a listing costs one, whatever
/// its name, and so does a result that is an error. No scan progress is kept: each sweep lists
/// from the start, so a sweep reaches only the quarantines among the entries it lists within this
/// bound.
pub const QUARANTINE_SWEEP_LISTED: usize = QUARANTINE_SWEEP_ENTRIES / 2;

/// The sweep that an install and [`clean_staging`] run on `store`, with the clock at `now` and a
/// retention of [`QUARANTINE_RETENTION`], so a test can place a quarantine exactly at its
/// retention. Returns how many trees were deleted.
#[cfg(feature = "test-support")]
#[must_use]
pub fn sweep_quarantines_at(store: &Path, now: SystemTime) -> usize {
    match cap_std::fs::Dir::open_ambient_dir(store, cap_std::ambient_authority()) {
        Ok(dir) => sweep_quarantines(&dir, QUARANTINE_RETENTION, now),
        Err(_) => 0,
    }
}

/// Delete the `.quarantine-*` trees directly under `store` and under its `.staging` that were
/// quarantined at least `max_age` before `now`, within [`QUARANTINE_SWEEP_ENTRIES`] of work. Only
/// a name in the form [`evict`] writes counts, and its age is the timestamp in it; any other
/// name is kept. The sweep first lists `.staging` and then the store, within
/// [`QUARANTINE_SWEEP_LISTED`], and then deletes what it found with the rest of the work. Every
/// open and removal goes through directory handles relative to `store` and follows no link. A
/// failure logs a warning with its kind and no path, and the tree is kept. Returns how many trees
/// were deleted.
fn sweep_quarantines(store: &cap_std::fs::Dir, max_age: Duration, now: SystemTime) -> usize {
    use cap_fs_ext::DirExt as _;
    let staging = match store.open_dir_nofollow(".staging") {
        Ok(staging) => Some(staging),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            tracing::warn!(
                kind = %e.kind(),
                "{}",
                TransportPhrase::ExtractQuarantineStagingNotOpened.as_static()
            );
            None
        }
    };
    let mut listed = 0;
    let mut expired = Vec::new();
    // `.staging` first: it holds staging runs and quarantines, and the store can hold many trees.
    for dir in staging.iter().chain([store]) {
        let names = list_expired(dir.entries(), max_age, now, &mut listed);
        expired.extend(names.into_iter().map(|name| (dir, name)));
    }
    let mut budget = QUARANTINE_SWEEP_ENTRIES.saturating_sub(listed);
    let mut swept = 0;
    for (dir, name) in expired {
        // The quarantine itself, which costs its removal even when it is empty.
        let Some(left) = budget.checked_sub(1) else {
            tracing::debug!(
                "{}",
                TransportPhrase::ExtractQuarantineSweepBound.as_static()
            );
            break;
        };
        budget = left;
        match crate::run_copy::remove_sealed_tree(dir, &name, &mut budget) {
            Ok(()) => swept += 1,
            Err(crate::run_copy::RemoveFailure::OverBound) => {
                tracing::debug!(
                    "{}",
                    TransportPhrase::ExtractQuarantineSweepBound.as_static()
                );
                break;
            }
            Err(failure) => {
                tracing::warn!(
                    failure = ?failure,
                    "{}",
                    TransportPhrase::ExtractQuarantineNotDeleted.as_static()
                );
            }
        }
    }
    swept
}

/// An entry of a directory that holds quarantines, as the sweep reads it.
trait SweepEntry {
    fn name(&self) -> std::ffi::OsString;
    fn is_dir(&self) -> io::Result<bool>;
}

impl SweepEntry for cap_std::fs::DirEntry {
    fn name(&self) -> std::ffi::OsString {
        self.file_name()
    }

    fn is_dir(&self) -> io::Result<bool> {
        self.file_type().map(|t| t.is_dir())
    }
}

/// The names of the directories among `entries` that are quarantines expired at `now`, adding
/// each result read to `listed` and reading none once `listed` is [`QUARANTINE_SWEEP_LISTED`].
/// A listing that fails, or a result or file type that cannot be read, logs a warning with its
/// kind and ends the listing of that directory with what was found before it.
fn list_expired<E: SweepEntry>(
    entries: io::Result<impl Iterator<Item = io::Result<E>>>,
    max_age: Duration,
    now: SystemTime,
    listed: &mut usize,
) -> Vec<std::ffi::OsString> {
    let unreadable = |e: &io::Error| {
        tracing::warn!(
            kind = %e.kind(),
            "{}",
            TransportPhrase::ExtractQuarantineEntryUnreadable.as_static()
        );
    };
    let entries = match entries {
        Ok(entries) => entries,
        Err(e) => {
            tracing::warn!(
                kind = %e.kind(),
                "{}",
                TransportPhrase::ExtractQuarantineNotListed.as_static()
            );
            return Vec::new();
        }
    };
    let mut expired = Vec::new();
    for entry in entries {
        if *listed >= QUARANTINE_SWEEP_LISTED {
            break;
        }
        *listed += 1;
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                unreadable(&e);
                break;
            }
        };
        let name = entry.name();
        let is_expired = name
            .to_str()
            .and_then(quarantined_at)
            .is_some_and(|at| now.duration_since(at).is_ok_and(|age| age >= max_age));
        if !is_expired {
            continue;
        }
        match entry.is_dir() {
            Ok(true) => expired.push(name),
            Ok(false) => {}
            Err(e) => {
                unreadable(&e);
                break;
            }
        }
    }
    expired
}

/// When the tree named `name` was quarantined, read from the
/// `.quarantine-<name>-<pid>-<serial>-<nanos>` form that [`evict`] writes: a nonempty
/// `<name>`, and each of the three numbers in ASCII digits with no sign and no leading zero, as
/// `format!` writes them. `None` for any other name.
fn quarantined_at(name: &str) -> Option<SystemTime> {
    let rest = name.strip_prefix(QUARANTINE_PREFIX)?;
    let mut fields = rest.rsplitn(4, '-');
    let (nanos, serial, pid) = (fields.next()?, fields.next()?, fields.next()?);
    // The original name, which may itself hold dashes.
    if fields.next()?.is_empty() {
        return None;
    }
    let digits = |f: &str| {
        !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()) && (f == "0" || !f.starts_with('0'))
    };
    if !(digits(nanos) && digits(serial) && digits(pid)) {
        return None;
    }
    pid.parse::<u32>().ok()?;
    serial.parse::<u64>().ok()?;
    let nanos = nanos.parse::<u64>().ok()?;
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_nanos(nanos))
}

/// Remove a stored tree, restoring write permission first.
///
/// The walk is iterative and bounded by the same node and depth limits as
/// verification. A tree past those limits is hostile: it is renamed at once, whole
/// and unread, to `.quarantine-<name>-<unique>` next to itself, and the call
/// succeeds because `dir` no longer exists; the result is
/// [`Evicted::Quarantined`] with the new path so the caller can report the
/// retained storage. The quarantined tree is kept for [`QUARANTINE_RETENTION`].
/// After that, in the plugin store, a later install or [`clean_staging`]
/// deletes it, in steps of at most [`QUARANTINE_SWEEP_ENTRIES`] entries of work
/// each. Nothing below such a tree is touched past the bound. A link
/// at `dir` is removed itself, never followed.
///
/// The parent of `dir` is opened once, and the tree is walked, unsealed, renamed and removed
/// through handles from there, never by path.
///
/// # Errors
/// [`ExtractError::Io`] when removal or quarantine fails.
pub fn evict(dir: &Path) -> Result<Evicted, ExtractError> {
    let dir = normalised(dir);
    let removing = |e: io::Error| {
        io_err(
            TransportText::ExtractRemoving {
                path: dir.display().to_string(),
            }
            .to_string(),
        )(e)
    };
    let Some(name) = dir.file_name() else {
        return Err(removing(io::Error::from(io::ErrorKind::InvalidInput)));
    };
    let parent_path = match dir.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let parent = match cap_std::fs::Dir::open_ambient_dir(parent_path, cap_std::ambient_authority())
    {
        Ok(parent) => parent,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Evicted::Removed),
        Err(e) => return Err(removing(e)),
    };
    Ok(match evict_at(&parent, name, &dir)? {
        EvictedAt::Removed => Evicted::Removed,
        EvictedAt::Quarantined(aside) => Evicted::Quarantined(parent_path.join(aside)),
    })
}

/// Remove the tree `tree-<hex>` named `name` in the store `trees`, whose path is `trees_path`,
/// through the handle, as [`evict`] removes a tree. Returns where it was moved when it was too
/// large to delete. With `fault`, a test's OS error code, the removal fails with it instead.
///
/// # Errors
/// As [`evict`].
pub(crate) fn evict_in(
    trees: &cap_std::fs::Dir,
    trees_path: &Path,
    name: &std::ffi::OsStr,
    fault: Option<i32>,
) -> Result<Option<PathBuf>, ExtractError> {
    if let Some(code) = fault {
        return Err(io_err(
            TransportText::ExtractRemoving {
                path: trees_path.join(name).display().to_string(),
            }
            .to_string(),
        )(io::Error::from_raw_os_error(code)));
    }
    Ok(match evict_at(trees, name, &trees_path.join(name))? {
        EvictedAt::Removed => None,
        EvictedAt::Quarantined(aside) => Some(trees_path.join(aside)),
    })
}

/// The name of the staged tree in its private staging directory.
const STAGED_TREE_DIR: &str = "tree";

/// Remove staging directories older than `max_age`, for example left by a killed run.
///
/// The `.staging` directory is inspected without following links first: a link,
/// a non-directory, or a directory owned by someone else is refused and nothing
/// is listed, changed or removed. An absent directory removes no staging entries.
/// A `.quarantine-*` tree in the store or in `.staging` is kept for [`QUARANTINE_RETENTION`] and
/// then deleted, counted in [`StagingReport::swept`], whether or not `.staging` exists. One call
/// does at most [`QUARANTINE_SWEEP_ENTRIES`] entries of that work. A stale entry too large to walk
/// is renamed aside and listed in [`StagingReport::quarantined`].
///
/// An install that was interrupted can leave both its staged tree and its snapshot in a staging
/// directory, each a tree within the node and depth bounds, so each of those two children is
/// charged to a node budget of its own and its depth counts from its own root.
///
/// # Errors
/// [`ExtractError::Refused`] for an unsafe `.staging` directory. Entries that
/// cannot be removed are skipped.
pub fn clean_staging(store: &Path, max_age: Duration) -> Result<StagingReport, ExtractError> {
    let parent = store.join(".staging");
    let mut report = StagingReport::default();
    let staging = inspect_private_child(&parent)?;
    let store_dir = match cap_std::fs::Dir::open_ambient_dir(store, cap_std::ambient_authority()) {
        Ok(dir) => dir,
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                tracing::warn!(
                    kind = %e.kind(),
                    "{}",
                    TransportPhrase::ExtractQuarantineStoreNotOpened.as_static()
                );
            }
            return Ok(report);
        }
    };
    report.swept = sweep_quarantines(&store_dir, QUARANTINE_RETENTION, SystemTime::now());
    if staging.is_none() {
        return Ok(report);
    }
    let Ok(staging) = open_dir_at(&store_dir, ".staging") else {
        return Ok(report);
    };
    let Ok(entries) = staging.entries() else {
        return Ok(report);
    };
    for e in entries.flatten() {
        let name = e.file_name();
        if name.to_string_lossy().starts_with(QUARANTINE_PREFIX) {
            continue;
        }
        let old = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| {
            SystemTime::now()
                .duration_since(t.into_std())
                .unwrap_or_default()
                >= max_age
        });
        if !old {
            continue;
        }
        match evict_run_at(&staging, &name, None, &parent.join(&name)) {
            Ok(EvictedAt::Removed) => report.removed += 1,
            Ok(EvictedAt::Quarantined(aside)) => report.quarantined.push(parent.join(aside)),
            Err(_) => {}
        }
    }
    Ok(report)
}

#[cfg(test)]
mod open_regular_tests {
    use super::*;
    #[cfg(unix)]
    use slopvac_fs::fork_fence::FencedCommand as _;
    use std::sync::mpsc;

    /// Run `f` on a thread and fail the test if it does not return in ten seconds, which is what
    /// a blocking open of a FIFO with no writer would do.
    fn within_ten_seconds<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(Duration::from_secs(10))
            .expect("the open blocked")
    }

    #[test]
    fn a_regular_file_opens_and_reads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        fs::write(&path, b"hello").unwrap();
        let mut text = String::new();
        open_regular(&path)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "hello");
    }

    #[test]
    fn a_missing_file_keeps_its_own_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = open_regular(&dir.path().join("nope")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn a_directory_is_not_a_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_owned();
        let err = within_ten_seconds(move || open_regular(&path).unwrap_err());
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_and_a_link_to_one_are_refused_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("fifo");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status_fenced()
                .unwrap()
                .success()
        );
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&fifo, &link).unwrap();
        for path in [fifo, link] {
            let err = within_ten_seconds(move || open_regular(&path).unwrap_err());
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        }
    }
}

#[cfg(test)]
mod single_read_tests {
    use super::*;
    #[cfg(unix)]
    use slopvac_fs::fork_fence::FencedCommand as _;

    /// A tree with one executable file and the sidecar that lists it.
    fn tree(root: &Path) {
        fs::create_dir_all(root).unwrap();
        fs::write(root.join("run.sh"), b"#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(root.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::write(root.join(EXEC_SIDECAR), b"run.sh\n").unwrap();
    }

    /// A git or directory tree that holds no executable list keeps the modes of its files
    /// (plugins.md, section 2): the executable bit is part of the hash, and the file is reported
    /// as metadata of the pass, never as a file of the tree.
    #[cfg(unix)]
    #[test]
    fn a_modes_tree_with_no_list_keeps_the_modes_of_its_files() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("tree");
        tree(&root);
        fs::remove_file(root.join(EXEC_SIDECAR)).unwrap();

        let snapshot = tree_snapshot(&root, None, ExecSource::Modes).unwrap();

        assert_eq!(
            snapshot
                .executable
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["run.sh"]
        );
        assert!(!snapshot.files.contains_key(EXEC_SIDECAR));
        // The mode is part of the hash.
        fs::set_permissions(
            root.join("run.sh"),
            std::os::unix::fs::PermissionsExt::from_mode(0o644),
        )
        .unwrap();
        let plain = tree_snapshot(&root, None, ExecSource::Modes).unwrap();
        assert_ne!(plain.hash, snapshot.hash);
        assert!(plain.executable.is_empty());
    }

    /// The same tree is refused as an archive or OCI tree: only its list gives an execute bit.
    #[cfg(unix)]
    #[test]
    fn a_listed_tree_with_no_list_refuses_an_executable_file() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("tree");
        tree(&root);
        fs::remove_file(root.join(EXEC_SIDECAR)).unwrap();

        assert!(matches!(
            tree_snapshot(&root, None, ExecSource::Listed),
            Err(ExtractError::Refused(_))
        ));
        assert!(matches!(
            tree_hash_as(&root, ExecSource::Listed),
            Err(ExtractError::Refused(_))
        ));
    }

    /// A list that omits an executable file is refused whatever the source, so a git or
    /// directory tree with a list gains nothing from its modes.
    #[cfg(unix)]
    #[test]
    fn a_list_that_omits_an_executable_file_is_refused_for_every_source() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("tree");
        tree(&root);
        fs::write(root.join(EXEC_SIDECAR), b"").unwrap();

        for exec in [ExecSource::Listed, ExecSource::Modes] {
            assert!(
                matches!(
                    tree_snapshot(&root, None, exec),
                    Err(ExtractError::Refused(_))
                ),
                "{exec:?}"
            );
        }
    }

    /// A directory named like the list is a directory: the executable files are no file of the
    /// tree, so the capture holds no file that collides with it.
    #[cfg(unix)]
    #[test]
    fn an_executable_list_directory_is_a_directory_of_the_snapshot() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("tree");
        tree(&root);
        fs::remove_file(root.join(EXEC_SIDECAR)).unwrap();
        fs::create_dir(root.join(EXEC_SIDECAR)).unwrap();
        fs::write(root.join(EXEC_SIDECAR).join("x"), b"x\n").unwrap();

        let snapshot = tree_snapshot(&root, None, ExecSource::Modes).unwrap();

        assert_eq!(
            snapshot
                .files
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            [".slopvac-exec/x", "run.sh"]
        );
        assert!(snapshot.executable.contains("run.sh"));
        let run = scratch.path().join("runs");
        fs::create_dir(&run).unwrap();
        fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        // `make` takes a resolved run directory, as the trust gate passes it; the temp root on
        // macOS is behind the /var -> /private/var link.
        let run = crate::run_copy::resolve_run_dir(&run).unwrap();
        let copy = crate::run_copy::RunCopy::make(&run, &snapshot.files, &snapshot.executable)
            .map_err(|e| e.what)
            .unwrap();
        // At the launch boundary: the copy holds the bytes that were hashed, the list is a
        // directory, and the executable file runs.
        let launched = copy.tree().join("run.sh");
        assert_eq!(fs::read(&launched).unwrap(), b"#!/bin/sh\n");
        assert!(copy.tree().join(EXEC_SIDECAR).is_dir());
        assert_eq!(
            fs::read(copy.tree().join(EXEC_SIDECAR).join("x")).unwrap(),
            b"x\n"
        );
        let status = std::process::Command::new(&launched)
            .status_fenced()
            .unwrap();
        assert!(status.success(), "{status:?}");
    }

    /// A tree that an earlier release accepted keeps its hash: the list and the modes it holds
    /// hash as they did, and a tree with no executable file hashes the same for every source.
    #[test]
    fn a_tree_that_was_accepted_before_keeps_its_hash() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("tree");
        tree(&root);
        fs::write(root.join("data.txt"), b"data\n").unwrap();

        #[cfg(unix)]
        for exec in [ExecSource::Listed, ExecSource::Modes] {
            assert_eq!(
                tree_snapshot(&root, None, exec).unwrap().hash.as_str(),
                PINNED_LISTED_TREE,
                "{exec:?}"
            );
        }
        assert_eq!(
            tree_hash_as(&root, ExecSource::Listed).unwrap().as_str(),
            PINNED_LISTED_TREE
        );
    }

    /// The hash of the tree of `a_tree_that_was_accepted_before_keeps_its_hash`, as the release
    /// before this change computed it.
    const PINNED_LISTED_TREE: &str =
        "sha256:bce168aead13370e071b15f3a4f2e8ce30d5dfa69e3fff7cca3b70ca326c6b86";

    #[test]
    fn the_sidecar_is_parsed_from_the_bytes_that_were_hashed() {
        let scratch = tempfile::tempdir().unwrap();
        let plain = scratch.path().join("plain");
        let swapped = scratch.path().join("swapped");
        tree(&plain);
        tree(&swapped);
        let expected = tree_hash_as(&plain, ExecSource::Listed).unwrap();

        // Right after the sidecar is hashed, replace it with a list that names a missing file.
        // A second open would read that list and fail; the captured bytes ignore it.
        let got = tree_hash_observed(&swapped, ExecSource::Listed, &mut |rel, path| {
            if rel == EXEC_SIDECAR {
                fs::write(path, b"missing.sh\n").unwrap();
            }
        })
        .expect("the hashed bytes are what gets parsed");
        assert_eq!(got, expected);
    }

    #[test]
    fn the_seam_sees_every_file_once() {
        let scratch = tempfile::tempdir().unwrap();
        tree(scratch.path());
        let mut seen = Vec::new();
        tree_hash_observed(scratch.path(), ExecSource::Listed, &mut |rel, _| {
            seen.push(rel.to_owned());
        })
        .unwrap();
        seen.sort();
        assert_eq!(seen, [EXEC_SIDECAR, "run.sh"]);
    }

    #[test]
    fn a_captured_file_holds_the_bytes_that_were_hashed() {
        let scratch = tempfile::tempdir().unwrap();
        let plain = scratch.path().join("plain");
        let swapped = scratch.path().join("swapped");
        for root in [&plain, &swapped] {
            fs::create_dir_all(root).unwrap();
            fs::write(root.join("m.toml"), b"first\n").unwrap();
        }
        let expected = tree_hash_as(&plain, ExecSource::Listed).unwrap();

        // Right after the file is hashed, replace it. A second read would see the new bytes;
        // the capture holds the ones that were hashed.
        let (hash, kept) = hash_walk_as(
            &swapped,
            &Keep::File("m.toml"),
            ExecSource::Listed,
            &mut |rel, path| {
                if rel == "m.toml" {
                    fs::write(path, b"second\n").unwrap();
                }
            },
        )
        .unwrap();

        assert_eq!(hash, expected);
        assert_eq!(kept.get("m.toml").map(Vec::as_slice), Some(&b"first\n"[..]));
    }

    /// A pass that keeps small files keeps each file at or under the cap, lists each larger one
    /// by name without its bytes, and hashes the tree as a plain hash does.
    #[test]
    fn keeping_small_files_lists_the_larger_ones_and_hashes_the_whole_tree() {
        let scratch = tempfile::tempdir().unwrap();
        fs::write(scratch.path().join("m.toml"), b"1234").unwrap();
        fs::create_dir_all(scratch.path().join("bin")).unwrap();
        fs::write(scratch.path().join("bin/program"), b"12345").unwrap();

        let (hash, kept) =
            tree_hash_keeping_small_as(scratch.path(), 4, ExecSource::Listed).unwrap();

        assert_eq!(
            hash,
            tree_hash_as(scratch.path(), ExecSource::Listed).unwrap()
        );
        assert_eq!(
            kept.files.into_iter().collect::<Vec<_>>(),
            [("m.toml".to_owned(), b"1234".to_vec())]
        );
        assert_eq!(kept.over.into_iter().collect::<Vec<_>>(), ["bin/program"]);
    }

    /// A single-file executable with an embedded runtime, such as one from `bun build
    /// --compile`, keeps its bundled script and native addon at the end of the file. A pass that
    /// keeps small files hashes a larger program as a stream, through every read, so a change to
    /// its last byte changes the hash.
    #[test]
    fn keeping_small_files_hashes_a_larger_program_to_its_last_byte() {
        let scratch = tempfile::tempdir().unwrap();
        fs::write(scratch.path().join(MANIFEST_FILE), b"m").unwrap();
        let program = scratch.path().join("program");
        let mut bytes = vec![0_u8; 2 * HASH_CHUNK + 1];
        fs::write(&program, &bytes).unwrap();
        let (before, _) =
            tree_hash_keeping_small_as(scratch.path(), 4, ExecSource::Listed).unwrap();
        *bytes.last_mut().unwrap() = 1;
        fs::write(&program, &bytes).unwrap();

        let (after, kept) =
            tree_hash_keeping_small_as(scratch.path(), 4, ExecSource::Listed).unwrap();

        assert_eq!(kept.over.into_iter().collect::<Vec<_>>(), ["program"]);
        assert_ne!(after, before);
    }

    /// A pass that keeps small files keeps the manifest under its own 1 MiB cap, whatever the
    /// per-file cap, and refuses a larger manifest as a capture limit that names it.
    #[rstest::rstest]
    #[case::at_the_cap(0)]
    #[case::one_byte_over(1)]
    fn keeping_small_files_caps_the_manifest_at_1_mib(#[case] over: u64) {
        let scratch = tempfile::tempdir().unwrap();
        let len = usize::try_from(MAX_CAPTURE_BYTES + over).unwrap();
        fs::write(scratch.path().join(MANIFEST_FILE), vec![b'#'; len]).unwrap();

        let kept = tree_hash_keeping_small_as(scratch.path(), 4, ExecSource::Listed);

        if over == 0 {
            let (_, kept) = kept.unwrap();
            assert_eq!(kept.files.get(MANIFEST_FILE).map(Vec::len), Some(len));
            assert!(kept.over.is_empty());
        } else {
            assert!(
                matches!(&kept, Err(ExtractError::CaptureLimit { path, cap })
                    if path == MANIFEST_FILE && *cap == MAX_CAPTURE_BYTES),
                "{kept:?}"
            );
        }
    }

    /// A file that grows past the per-file cap while the pass reads it is hashed to its end and
    /// listed as over, as a file that size before the read would be: never a capture limit.
    #[test]
    fn keeping_small_files_lists_a_file_that_grew_while_it_was_read() {
        let scratch = tempfile::tempdir().unwrap();
        fs::write(scratch.path().join(MANIFEST_FILE), b"m").unwrap();
        let grows = scratch.path().join("c.json");
        fs::write(&grows, b"1234").unwrap();
        let mut before = |rel: &str, path: &Path| {
            if rel == "c.json" {
                fs::write(path, b"1234567890").unwrap();
            }
            Ok(())
        };

        let walked = hash_walk_with(
            scratch.path(),
            &Keep::Each(4),
            &mut |_, _| {},
            &mut Hooks {
                before_read: Some(&mut before),
                after_read: None,
            },
            &Walk::new(ExecSource::Listed),
            None,
        )
        .unwrap();

        assert_eq!(
            walked.hash,
            tree_hash_as(scratch.path(), ExecSource::Listed).unwrap()
        );
        assert_eq!(walked.kept.keys().collect::<Vec<_>>(), [MANIFEST_FILE]);
        assert_eq!(walked.unkept.into_iter().collect::<Vec<_>>(), ["c.json"]);
    }

    #[test]
    fn nothing_is_captured_when_the_named_file_is_absent() {
        let scratch = tempfile::tempdir().unwrap();
        tree(scratch.path());
        let (_, kept) = hash_walk_as(
            scratch.path(),
            &Keep::File("m.toml"),
            ExecSource::Listed,
            &mut |_, _| {},
        )
        .unwrap();
        assert!(kept.is_empty());
    }

    #[test]
    fn every_file_is_captured_as_it_was_hashed() {
        let scratch = tempfile::tempdir().unwrap();
        fs::create_dir_all(scratch.path().join("rules")).unwrap();
        fs::write(scratch.path().join("m.toml"), b"one\n").unwrap();
        fs::write(scratch.path().join("rules/a.yml"), b"two\n").unwrap();
        let expected = tree_hash_as(scratch.path(), ExecSource::Listed).unwrap();

        let (hash, KeptFiles { files, .. }) =
            tree_hash_capturing_files_as(scratch.path(), 1 << 20, ExecSource::Listed).unwrap();

        assert_eq!(hash, expected);
        assert_eq!(files.get("m.toml").map(Vec::as_slice), Some(&b"one\n"[..]));
        assert_eq!(
            files.get("rules/a.yml").map(Vec::as_slice),
            Some(&b"two\n"[..])
        );
    }

    /// Only a pass from a directory opened in place lists the entries it walked, for the load
    /// that checks them against the listing limits; a pass from a path keeps no listing.
    #[test]
    fn only_a_pass_from_an_opened_directory_lists_its_entries() {
        let scratch = tempfile::tempdir().unwrap();
        fs::create_dir_all(scratch.path().join("rules")).unwrap();
        fs::write(scratch.path().join("m.toml"), b"one\n").unwrap();
        fs::write(scratch.path().join("rules/a.yml"), b"two\n").unwrap();
        let opened =
            cap_std::fs::Dir::open_ambient_dir(scratch.path(), cap_std::ambient_authority())
                .unwrap();

        let (_, from_path) =
            tree_hash_capturing_files_as(scratch.path(), 1 << 20, ExecSource::Listed).unwrap();
        let (_, in_place) =
            tree_hash_capturing_files_in(&opened, scratch.path(), 1 << 20, ExecSource::Listed)
                .unwrap();

        assert!(from_path.entries.is_empty(), "{:?}", from_path.entries);
        let mut listed = in_place.entries;
        listed.sort();
        assert_eq!(listed, ["m.toml", "rules", "rules/a.yml"]);
    }

    #[test]
    fn files_over_the_capture_total_are_a_limit_of_their_own() {
        let scratch = tempfile::tempdir().unwrap();
        fs::write(scratch.path().join("a"), vec![b'x'; 10]).unwrap();
        fs::write(scratch.path().join("b"), vec![b'y'; 10]).unwrap();

        let err = tree_hash_capturing_files_as(scratch.path(), 15, ExecSource::Listed).unwrap_err();

        assert!(
            matches!(err, ExtractError::CaptureLimit { cap: 15, .. }),
            "{err:?}"
        );
    }

    #[test]
    fn a_refused_install_shows_no_absolute_path() {
        let scratch = tempfile::tempdir().unwrap();
        let store = scratch.path().join("trees");
        let mut staged = StagedTree::new(&store, Limits::default()).unwrap();
        staged.write_file("a", &mut &b"x"[..], false).unwrap();
        let other = scratch.path().join("other");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("a"), b"y").unwrap();
        let wrong = tree_hash_as(&other, ExecSource::Listed).unwrap();

        let trees =
            cap_std::fs::Dir::open_ambient_dir(&store, cap_std::ambient_authority()).unwrap();
        let err = staged.install(&trees, &store, &wrong).unwrap_err();

        assert!(matches!(err, ExtractError::Tampered { .. }), "{err:?}");
        let text = err.to_string();
        assert!(
            !text.contains(scratch.path().to_str().unwrap()),
            "the text names the staging path: {text}"
        );
        assert_eq!(
            absolute_path_in(&text),
            None,
            "the text holds an absolute path: {text}"
        );
        assert!(
            text.contains("<external>/tree"),
            "the staging directory is not shown in its redacted form: {text}"
        );
    }

    /// The text of a tampered-tree error names the tree as `<external>/<file name>`, whatever
    /// directory it lives in.
    #[test]
    fn a_tampered_tree_text_names_no_absolute_path() {
        let err = ExtractError::Tampered {
            path: Path::new("/home/u/.local/share/slopvac/trees/abc").into(),
        };

        let text = err.to_string();

        assert!(text.contains("<external>/abc"), "{text}");
        assert!(!text.contains("/home/u"), "{text}");
    }

    /// A relative tree path (a relative store root) is still external: no private parent shows.
    #[test]
    fn a_tampered_tree_text_redacts_a_relative_path() {
        let err = ExtractError::Tampered {
            path: Path::new("private-home/trees/abc").into(),
        };

        let text = err.to_string();

        assert!(text.contains("<external>/abc"), "{text}");
        assert!(!text.contains("private-home"), "{text}");
    }

    /// A tree that changed after it was hashed fails verification with the directory held as an
    /// external path, so `{:?}` of the error, bare or wrapped by the trust gate, shows no raw
    /// directory.
    #[test]
    fn a_changed_tree_fails_verification_without_its_directory_in_debug() {
        let scratch = tempfile::tempdir().unwrap();
        let tree = scratch.path().join("hostile-tree-dir");
        fs::create_dir(&tree).unwrap();
        fs::write(tree.join("a"), b"x").unwrap();
        let hash = tree_hash_as(&tree, ExecSource::Listed).unwrap();
        fs::write(tree.join("a"), b"changed").unwrap();

        let err = verify_tree_as(&tree, &hash, ExecSource::Listed).unwrap_err();
        assert!(matches!(err, ExtractError::Tampered { .. }), "{err:?}");
        let wrapped = crate::trust::TrustError::from(err);

        let debug = format!("{wrapped:?}");
        assert!(
            !debug.contains(scratch.path().to_str().unwrap()),
            "the debug output names the directory: {debug}"
        );
        assert_eq!(absolute_path_in(&debug), None, "{debug}");
    }

    /// Make `path` grow to `len` bytes (sparse) just before the walk reads it.
    fn grow(path: &Path, len: u64) {
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_len(len).unwrap();
    }

    #[test]
    fn a_file_that_grows_past_the_cap_as_the_tree_budget_runs_out_is_a_capture_limit() {
        let scratch = tempfile::tempdir().unwrap();
        let manifest = scratch.path().join("m.toml");
        fs::write(&manifest, b"x").unwrap();

        // The budget is 1 KiB under the 1 MiB capture cap. The file grows to 3 MiB (sparse)
        // between its metadata and its read, so the budget trips first. A bounded probe then
        // finds that the cap was crossed too, and the cap decides.
        let err = tree_hash_capturing_probed(
            scratch.path(),
            "m.toml",
            MAX_CAPTURE_BYTES - 1024,
            &mut |_| grow(&manifest, 3 << 20),
            &mut |_, _, _| {},
        )
        .unwrap_err();

        assert!(
            matches!(err, ExtractError::CaptureLimit { cap, .. } if cap == MAX_CAPTURE_BYTES),
            "{err:?}"
        );
    }

    #[test]
    fn a_file_that_grows_far_past_the_budget_stays_refused_and_is_read_only_a_little_further() {
        let scratch = tempfile::tempdir().unwrap();
        let big = scratch.path().join("big.bin");
        fs::write(&big, b"x").unwrap();
        let budget: u64 = 256 << 10;
        let mut seen = Vec::new();
        let mut capacity = Vec::new();
        let mut retained = Vec::new();

        // The caller's cap is 64 MiB, far above the budget. The file grows to 3 MiB, so the
        // budget trips and the cap cannot be shown crossed: the original refusal stands, and the
        // walk has pulled at most the budget plus one hash chunk plus the probe allowance, a
        // bound that does not depend on the cap or on how far the file grew.
        let err = tree_hash_capturing_files_probed(
            scratch.path(),
            64 << 20,
            budget,
            &mut |_| grow(&big, 3 << 20),
            &mut |n, cap, kept| {
                seen.push(n);
                capacity.push(cap);
                retained.push(kept);
            },
        )
        .unwrap_err();

        assert!(matches!(err, ExtractError::Refused(_)), "{err:?}");
        assert_eq!(seen.len(), 1, "one captured file");
        assert!(
            seen[0] <= budget + 2 * (64 << 10),
            "{} bytes pulled from a file over a {budget} byte budget",
            seen[0]
        );
        // The buffer that kept the bytes is bounded the same way, not rounded up by doubling.
        assert!(
            capacity[0] == 327_681,
            "a buffer of {} bytes for a file over a {budget} byte budget, not 327681",
            capacity[0]
        );
        // The probe counts its bytes and drops them: what is retained stops at the hash read,
        // which ends with the chunk that crossed the budget, and the probe read more than that.
        assert!(
            retained[0] as u64 <= budget + HASH_CHUNK as u64,
            "{} bytes retained for a file over a {budget} byte budget",
            retained[0]
        );
        assert!(
            seen[0] > retained[0] as u64,
            "the probe read nothing past the hash read ({} of {} bytes)",
            retained[0],
            seen[0]
        );
    }

    /// A reader that yields 16 bytes, fails once, and then yields bytes without end.
    struct FailsOnce(u8);

    impl Read for FailsOnce {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0 += 1;
            match self.0 {
                1 => {
                    buf[..16].fill(b'x');
                    Ok(16)
                }
                2 => Err(io::Error::other("injected")),
                _ => {
                    buf.fill(b'x');
                    Ok(buf.len())
                }
            }
        }
    }

    #[test]
    fn a_read_error_during_capture_is_kept_and_never_turned_into_a_capture_limit() {
        // The cap is 20 bytes and the reader would cross it right after the error: a probe that
        // ran after the error would report a capture limit for a file that failed to read.
        let captured = hash_captured(&mut FailsOnce(0), 20, 1 << 20, 1 << 20, true, "m.toml");

        assert!(!captured.over, "the cap was not crossed before the failure");
        assert!(
            matches!(captured.hashed, Err(ExtractError::Malformed(_))),
            "{:?}",
            captured.hashed
        );
    }

    /// A reader whose every read fails as a failed capture reservation does.
    struct OutOfMemory;

    impl Read for OutOfMemory {
        fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
            Err(reserve_exact(&mut Vec::new(), usize::MAX).unwrap_err())
        }
    }

    #[test]
    fn a_failed_capture_reservation_keeps_the_allocator_error_as_its_source() {
        let err = reserve_exact(&mut Vec::new(), usize::MAX).unwrap_err();

        assert!(
            matches!(err.get_ref(), Some(inner) if inner.is::<CaptureAlloc>()),
            "{err:?}"
        );
        assert!(std::error::Error::source(&err).is_some(), "{err:?}");
    }

    #[test]
    fn a_failed_capture_reservation_in_a_hash_pass_is_not_a_malformed_archive() {
        // The tar-entry path and the tree-capture path both hash through `hash_stream`.
        let err = hash_stream(&mut OutOfMemory, None, "m.toml", None).unwrap_err();

        assert!(matches!(&err, ExtractError::Io { .. }), "{err:?}");
        let io = std::error::Error::source(&err).expect("the io error");
        assert!(std::error::Error::source(io).is_some(), "{io:?}");
    }

    #[test]
    fn a_failed_capture_reservation_in_a_tree_capture_is_not_a_malformed_archive() {
        let captured = hash_captured(&mut OutOfMemory, 1 << 20, 1 << 20, 1 << 20, true, "m.toml");

        assert!(
            matches!(captured.hashed, Err(ExtractError::Io { .. })),
            "{:?}",
            captured.hashed
        );
    }

    #[test]
    fn a_cap_and_budget_that_overflow_the_buffer_limit_are_refused() {
        // `cap.min(budget) + 1 + a chunk` overflows `u64`; it must not saturate into a limit.
        let captured = hash_captured(
            &mut &b"x"[..],
            u64::MAX,
            u64::MAX,
            u64::MAX,
            false,
            "m.toml",
        );

        assert!(
            matches!(captured.hashed, Err(ExtractError::Refused(_))),
            "{:?}",
            captured.hashed
        );
    }

    /// The first absolute path in `text`: a `/` that starts a path segment, that is, one that does
    /// not follow a letter, digit or one of `._-~`. The one exemption is the exact marker
    /// `<external>/`. A relative `a/b` follows a letter, so it does not count.
    fn absolute_path_in(text: &str) -> Option<&str> {
        let mut prev: Option<char> = None;
        for (i, c) in text.char_indices() {
            let starts_segment = prev.is_none_or(|p| !(p.is_alphanumeric() || "._-~".contains(p)));
            if c == '/' && starts_segment && !text[..i].ends_with("<external>") {
                return Some(&text[i..]);
            }
            prev = Some(c);
        }
        None
    }

    #[test]
    fn a_file_over_the_capture_cap_and_the_tree_budget_is_a_capture_limit() {
        // A sparse file, so it costs no disk: over the tree budget by its metadata alone.
        let scratch = tempfile::tempdir().unwrap();
        let file = fs::File::create(scratch.path().join("m.toml")).unwrap();
        file.set_len(MAX_TREE_BYTES + 1).unwrap();

        let err = tree_hash_capturing_as(scratch.path(), "m.toml", ExecSource::Listed).unwrap_err();

        assert!(
            matches!(err, ExtractError::CaptureLimit { cap, .. } if cap == MAX_CAPTURE_BYTES),
            "{err:?}"
        );
    }

    #[test]
    fn a_named_file_over_the_capture_cap_is_a_limit_of_its_own() {
        let scratch = tempfile::tempdir().unwrap();
        let big = vec![b'x'; usize::try_from(MAX_CAPTURE_BYTES).unwrap() + 1];
        fs::write(scratch.path().join("m.toml"), big).unwrap();

        let err = tree_hash_capturing_as(scratch.path(), "m.toml", ExecSource::Listed).unwrap_err();

        assert!(
            matches!(err, ExtractError::CaptureLimit { ref path, cap } if path == "m.toml" && cap == MAX_CAPTURE_BYTES),
            "{err:?}"
        );
    }

    #[test]
    fn nightly_an_executable_list_over_the_manifest_cap_still_hashes() {
        // A sorted, unique list of files that exist, over 1 MiB: 4,300 names of 241 bytes.
        let scratch = tempfile::tempdir().unwrap();
        let bin = scratch.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let pad = "x".repeat(236);
        let mut list = String::new();
        for i in 0..4_300 {
            let name = format!("{i:04}-{pad}");
            fs::write(bin.join(&name), b"#!/bin/sh\n").unwrap();
            #[cfg(unix)]
            fs::set_permissions(
                bin.join(&name),
                std::os::unix::fs::PermissionsExt::from_mode(0o755),
            )
            .unwrap();
            list.push_str("bin/");
            list.push_str(&name);
            list.push('\n');
        }
        assert!(list.len() as u64 > MAX_CAPTURE_BYTES);
        fs::write(scratch.path().join(EXEC_SIDECAR), &list).unwrap();

        let hash = tree_hash_as(scratch.path(), ExecSource::Listed).unwrap();

        // The same hash through the capturing pass: the list is read once, whatever its size.
        assert_eq!(
            tree_hash_capturing_as(scratch.path(), "m.toml", ExecSource::Listed)
                .unwrap()
                .0,
            hash
        );
    }
}

#[cfg(test)]
mod scan_tests {
    use rstest::rstest;

    use super::*;

    const NATIVE: &str = "kind = \"code\"\n[plugin]\ncommand = \"bin/run\"\n";
    const PYTHON: &str = "kind = \"code\"\n[plugin]\nruntime = \"python\"\ncommand = \"bin/run\"\n";

    pub(super) fn targz(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (name, data) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_entry_type(tar::EntryType::Regular);
            builder.append_data(&mut header, name, *data).unwrap();
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&builder.into_inner().unwrap()).unwrap();
        gz.finish().unwrap()
    }

    /// The loader's pass, a scan and then `finish`, gives the hash that extraction gives, with
    /// and without a manifest that names an executable.
    #[rstest]
    #[case::native(Some(NATIVE))]
    #[case::python(Some(PYTHON))]
    #[case::no_manifest(None)]
    fn a_scan_then_finish_gives_the_hash_of_extraction(#[case] manifest: Option<&str>) {
        let mut files: Vec<(&str, &[u8])> = vec![("bin/run", b"#!/bin/sh\n"), ("a.txt", b"a")];
        if let Some(text) = manifest {
            files.push((MANIFEST_FILE, text.as_bytes()));
        }
        let bytes = targz(&files);
        let store = tempfile::tempdir().unwrap();

        let extracted = extract_targz(
            bytes.as_slice(),
            &store.path().join("trees"),
            Limits::default(),
        )
        .unwrap();
        let scanned = scan_targz(bytes.as_slice(), Limits::default())
            .unwrap()
            .finish()
            .unwrap();

        assert_eq!(scanned.hash, extracted.hash);
    }

    /// `plugins update` reads a new version's manifest through `manifest_of_targz`, so a native
    /// archive that only the executable list takes past the node limit is refused there too.
    #[test]
    fn the_manifest_read_charges_the_executable_list_like_the_loader() {
        let bytes = targz(&[
            ("x", b"x"),
            ("slopvac-plugin.toml", NATIVE.as_bytes()),
            ("bin/run", b"#!"),
        ]);
        let at = |nodes| Limits {
            nodes,
            ..Limits::default()
        };
        // x, the manifest, bin and bin/run: four nodes, five with the executable list.
        assert!(
            manifest_of_targz(bytes.as_slice(), at(5))
                .unwrap()
                .is_some()
        );
        let err = manifest_of_targz(bytes.as_slice(), at(4)).expect_err("5 > 4");
        assert!(matches!(err, ExtractError::Refused(_)), "{err:?}");
    }
}

/// What reaches the store is exactly the tree that was accepted (slopvac-8l4.9.111, item 2).
#[cfg(test)]
#[cfg(unix)]
mod publish_tests {
    use std::io::Seek as _;

    use super::*;

    /// A temp directory that the drop guard makes removable first: the install seals the trees
    /// it publishes (`0555`), and `TempDir` ignores the error from deleting inside one, so a
    /// bare `TempDir` would leave the tree behind, also when the test panics.
    struct Scratch(tempfile::TempDir);

    impl Scratch {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }

        fn path(&self) -> &Path {
            self.0.path()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            /// Give the owner access to every real directory under `path`; links are not followed.
            fn open_up(path: &Path) {
                use std::os::unix::fs::PermissionsExt as _;
                let Ok(meta) = fs::symlink_metadata(path) else {
                    return;
                };
                if !meta.is_dir() {
                    return;
                }
                let _ = fs::set_permissions(
                    path,
                    fs::Permissions::from_mode(meta.permissions().mode() | 0o700),
                );
                if let Ok(entries) = fs::read_dir(path) {
                    for entry in entries.flatten() {
                        open_up(&entry.path());
                    }
                }
            }
            // The field drops after this body, and `TempDir` removes the tree then.
            open_up(self.0.path());
        }
    }

    /// A staged tree under `scratch`: its staging directory, the handle on the tree, the store
    /// to publish it into and its path, and the hash of the tree.
    struct Staged {
        run: StagingRun,
        tree: cap_std::fs::Dir,
        trees: cap_std::fs::Dir,
        store: PathBuf,
        hash: TreeHash,
    }

    impl Staged {
        fn root(&self) -> PathBuf {
            self.run.path().join(STAGED_TREE_DIR)
        }

        fn publish(
            &mut self,
            observe: &mut dyn FnMut(Stage, &Path) -> io::Result<()>,
        ) -> Result<(PathBuf, Option<PathBuf>), ExtractError> {
            let target = Target {
                dir: &self.trees,
                path: &self.store,
            };
            publish_snapshot(
                &mut self.run,
                &self.tree,
                &target,
                &self.hash,
                &HashSet::new(),
                ExecSource::Listed,
                observe,
            )
        }
    }

    fn staged(scratch: &Path) -> Staged {
        let open =
            |p: &Path| cap_std::fs::Dir::open_ambient_dir(p, cap_std::ambient_authority()).unwrap();
        let staging = scratch.join("staging");
        fs::create_dir(&staging).unwrap();
        let mut run = StagingRun::create(Arc::new(open(&staging)), &staging).unwrap();
        let tree = create_private_dir_at(run.dir().unwrap(), STAGED_TREE_DIR).unwrap();
        let root = run.path().join(STAGED_TREE_DIR);
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("a.txt"), b"honest").unwrap();
        fs::write(root.join("sub/b.txt"), b"also honest").unwrap();
        let store = scratch.join("trees");
        fs::create_dir(&store).unwrap();
        let hash = tree_hash_as(&root, ExecSource::Listed).unwrap();
        Staged {
            run,
            tree,
            trees: open(&store),
            store,
            hash,
        }
    }

    /// A handle opened on a staged file before the seal can still write after the tree was
    /// hashed, because a mode change does not revoke it. The write must not reach the store.
    #[test]
    fn a_write_through_a_handle_opened_before_the_seal_does_not_reach_the_store() {
        let scratch = Scratch::new();
        let mut staged = staged(scratch.path());
        let mut held = OpenOptions::new()
            .write(true)
            .open(staged.root().join("a.txt"))
            .unwrap();

        let (published, _) = staged
            .publish(&mut |at, _| {
                if at == Stage::Accepted {
                    held.rewind().unwrap();
                    held.write_all(b"swapped").unwrap();
                }
                Ok(())
            })
            .unwrap();

        assert_eq!(fs::read(published.join("a.txt")).unwrap(), b"honest");
        verify_tree_as(&published, &staged.hash, ExecSource::Listed).unwrap();
    }

    /// A tree that changes once it is in the store, before the install returns, is refused and
    /// removed, so no tree is left under a hash it does not have.
    #[test]
    fn a_tree_changed_after_it_was_published_is_refused_and_removed() {
        use std::os::unix::fs::PermissionsExt as _;
        let scratch = Scratch::new();
        let mut staged = staged(scratch.path());
        let mut seen = None;

        let result = staged.publish(&mut |at, dir| {
            if at == Stage::Published {
                let file = dir.join("a.txt");
                fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
                fs::write(&file, b"swapped").unwrap();
                seen = Some(dir.to_owned());
            }
            Ok(())
        });

        assert!(
            matches!(result, Err(ExtractError::Tampered { .. })),
            "{result:?}"
        );
        let published = seen.expect("the tree was published");
        assert!(!published.exists(), "the changed tree is left in the store");
    }

    /// A published tree that cannot be read during the second check is an I/O failure, not
    /// tampering: the install fails closed with the I/O error, and the tree, which may be
    /// valid, is not removed (#940 review).
    #[test]
    fn a_read_failure_after_publish_is_an_io_error_and_keeps_the_tree() {
        let scratch = Scratch::new();
        let mut staged = staged(scratch.path());
        let mut seen = None;

        let result = staged.publish(&mut |at, dir| {
            if at == Stage::Published {
                seen = Some(dir.to_owned());
            }
            // The open fails whoever runs the test; mode 000 would not fail for a user that
            // overrides permissions.
            if at == Stage::Reading {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
            Ok(())
        });

        match &result {
            Err(ExtractError::Io { source, .. }) => {
                assert_eq!(source.kind(), io::ErrorKind::PermissionDenied);
            }
            other => panic!("{other:?}"),
        }
        let published = seen.expect("the tree was published");
        assert!(
            published.exists(),
            "a tree that could not be read was removed"
        );
        verify_tree_as(&published, &staged.hash, ExecSource::Listed).unwrap();
    }

    /// A tree put in place of the published name before the second hash is not what the hash
    /// checks: the hash reads the tree this install moved, through its own handle. Publication
    /// then fails, since the name no longer holds the accepted tree, and the tree in its place is
    /// left as it is (slopvac-8l4.9.185).
    #[test]
    fn a_tree_swapped_in_after_publication_fails_it_and_is_left_untouched() {
        let scratch = Scratch::new();
        let mut staged = staged(scratch.path());
        let mut seen = None;

        let result = staged.publish(&mut |at, dir| {
            if at == Stage::Published {
                // Within `trees`: a sealed directory cannot move to another parent.
                fs::rename(dir, dir.with_file_name("detached")).unwrap();
                fs::create_dir(dir).unwrap();
                fs::write(dir.join("planted"), b"other").unwrap();
                seen = Some(dir.to_owned());
            }
            Ok(())
        });

        assert!(
            matches!(result, Err(ExtractError::Refused(_))),
            "{result:?}"
        );
        let published = seen.expect("the tree was published");
        assert_eq!(fs::read(published.join("planted")).unwrap(), b"other");
    }

    /// `plugins add` holds the tree that its check staged until the install, so a same-user
    /// process can put a link in it meanwhile. The install refuses that tree, publishes nothing,
    /// removes the stage, and leaves the mode of the file that the link names as it was.
    #[test]
    fn a_link_put_in_a_held_staged_tree_is_refused_and_its_target_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt as _;
        let scratch = Scratch::new();
        let store = scratch.path().join("trees");
        let sentinel = scratch.path().join("sentinel");
        fs::write(&sentinel, b"outside the stage").unwrap();
        fs::set_permissions(&sentinel, fs::Permissions::from_mode(0o644)).unwrap();
        let archive = super::scan_tests::targz(&[("a.txt", b"honest")]);
        let trees = open_store(&store).unwrap();
        let staging = open_tree_staging(&trees, &store).unwrap();
        let staged = stage_targz(
            archive.as_slice(),
            &trees,
            &store,
            staging,
            Limits::default(),
        )
        .unwrap();
        let run = staged.run.path().to_owned();
        std::os::unix::fs::symlink(&sentinel, run.join(STAGED_TREE_DIR).join("link")).unwrap();

        let result = staged.install(&trees, &store);

        assert!(
            matches!(result, Err(ExtractError::Tampered { .. })),
            "{result:?}"
        );
        let mode = fs::metadata(&sentinel).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o644,
            "the install changed the mode of the link target"
        );
        assert!(!run.exists(), "the stage is left in staging");
        let published: Vec<_> = fs::read_dir(&store)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|n| n.to_string_lossy().starts_with("tree-"))
            .collect();
        assert_eq!(published, Vec::<std::ffi::OsString>::new());
    }

    /// An archive read that runs `at_end` once, the first time the stream reports its end. The
    /// scan drains the stream past the tar end marker, so this falls after every entry is
    /// written and before the execute bits are set.
    struct SwapAtEnd<F: FnMut()> {
        bytes: io::Cursor<Vec<u8>>,
        at_end: Option<F>,
    }

    impl<F: FnMut()> Read for SwapAtEnd<F> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.bytes.read(buf)?;
            if n == 0
                && !buf.is_empty()
                && let Some(mut at_end) = self.at_end.take()
            {
                at_end();
            }
            Ok(n)
        }
    }

    /// The stage gives the executable that its manifest names mode 0755 through the handle of
    /// the tree. An executable, or its directory, that a same-user process replaces with a link
    /// after it was written makes the stage fail: the file that the link names keeps its mode,
    /// nothing is published and the stage is removed (slopvac-8l4.9.185).
    #[test]
    fn an_executable_replaced_by_a_link_before_its_mode_is_set_changes_no_other_file() {
        use std::os::unix::fs::PermissionsExt as _;
        const NATIVE: &str = "kind = \"code\"\n[plugin]\ncommand = \"bin/run\"\n";
        // Past the read buffer of the decoder, so the stream ends after `bin/run` is written.
        let mut padding = vec![0_u8; 256 * 1024];
        let mut state = 0x2545_f491_u32;
        for byte in &mut padding {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            *byte = state.to_le_bytes()[0];
        }
        for link_the_directory in [false, true] {
            let scratch = Scratch::new();
            let store = scratch.path().join("trees");
            let outside = scratch.path().join("outside");
            fs::create_dir(&outside).unwrap();
            let sentinel = outside.join("run");
            fs::write(&sentinel, b"outside the stage").unwrap();
            fs::set_permissions(&sentinel, fs::Permissions::from_mode(0o644)).unwrap();
            let archive = super::scan_tests::targz(&[
                ("bin/run", b"#!/bin/sh\n"),
                (MANIFEST_FILE, NATIVE.as_bytes()),
                ("padding", &padding),
            ]);
            let trees = open_store(&store).unwrap();
            let staging = open_tree_staging(&trees, &store).unwrap();
            let (staging_path, aside) = (store.join(STAGING_DIR), scratch.path().join("aside"));
            let (outside_dir, sentinel_file) = (outside.clone(), sentinel.clone());
            let mut swapped = false;
            let reader = SwapAtEnd {
                bytes: io::Cursor::new(archive),
                at_end: Some(|| {
                    let runs: Vec<PathBuf> = fs::read_dir(&staging_path)
                        .unwrap()
                        .map(|e| e.unwrap().path())
                        .collect();
                    let [run] = runs.as_slice() else {
                        panic!("one staging run: {runs:?}");
                    };
                    let bin = run.join(STAGED_TREE_DIR).join("bin");
                    assert!(
                        fs::symlink_metadata(bin.join("run")).unwrap().is_file(),
                        "bin/run is not written yet"
                    );
                    if link_the_directory {
                        fs::rename(&bin, &aside).unwrap();
                        std::os::unix::fs::symlink(&outside_dir, &bin).unwrap();
                    } else {
                        fs::rename(bin.join("run"), &aside).unwrap();
                        std::os::unix::fs::symlink(&sentinel_file, bin.join("run")).unwrap();
                    }
                    swapped = true;
                }),
            };

            let result = stage_targz(reader, &trees, &store, staging, Limits::default());

            let case = format!("link the directory: {link_the_directory}");
            assert!(swapped, "{case}: the stream end was never read");
            let mode = fs::metadata(&sentinel).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o644, "{case}: the stage changed the link target");
            assert!(
                matches!(result, Err(ExtractError::Io { .. })),
                "{case}: {result:?}"
            );
            let left: Vec<_> = fs::read_dir(store.join(STAGING_DIR))
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            assert_eq!(left, Vec::<std::ffi::OsString>::new(), "{case}");
            let published: Vec<_> = fs::read_dir(&store)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .filter(|n| n.to_string_lossy().starts_with("tree-"))
                .collect();
            assert_eq!(published, Vec::<std::ffi::OsString>::new(), "{case}");
        }
    }

    /// `count` empty files in a new directory `dir`.
    fn wide(dir: &Path, count: usize) {
        fs::create_dir(dir).unwrap();
        for i in 0..count {
            File::create(dir.join(format!("f{i}"))).unwrap();
        }
    }

    /// An install interrupted with both the staged tree and its snapshot in place leaves two
    /// trees in one staging directory. Each is in the node bounds, so the sweep removes both
    /// and quarantines neither (#940 review).
    #[test]
    fn nightly_the_sweep_bounds_the_staged_tree_and_its_snapshot_each_on_its_own() {
        use std::os::unix::fs::PermissionsExt as _;
        let scratch = Scratch::new();
        let store = scratch.path().join("trees");
        let parent = store.join(".staging");
        fs::create_dir_all(&parent).unwrap();
        fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        let run = parent.join("x-interrupted");
        fs::create_dir(&run).unwrap();
        // Each tree is in the bounds, and the two together are over them.
        let each = MAX_TREE_NODES / 2 + 1;
        wide(&run.join("tree"), each);
        wide(&run.join(SNAPSHOT_DIR), each);

        let report = clean_staging(&store, Duration::ZERO).unwrap();

        assert_eq!(report.quarantined, Vec::<PathBuf>::new());
        assert!(!run.exists(), "the interrupted install is left in staging");
    }

    /// A staged tree and a snapshot each nested exactly to the depth bound pass verification, so
    /// the sweep must count their depth from their own roots and remove them, not quarantine the
    /// staging directory that holds them (#940 review, round 2).
    #[test]
    fn the_sweep_measures_the_depth_of_the_tree_and_snapshot_from_their_own_roots() {
        use std::os::unix::fs::PermissionsExt as _;
        let scratch = Scratch::new();
        let store = scratch.path().join("trees");
        let parent = store.join(".staging");
        fs::create_dir_all(&parent).unwrap();
        fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        let run = parent.join("x-deep");
        for child in ["tree", SNAPSHOT_DIR] {
            let mut p = run.join(child);
            for _ in 0..MAX_TREE_DEPTH {
                p.push("d");
            }
            fs::create_dir_all(&p).unwrap();
            // A directory path of exactly the bound, which a tree on its own may hold.
            tree_hash_as(&run.join(child), ExecSource::Listed).unwrap();
        }

        let report = clean_staging(&store, Duration::ZERO).unwrap();

        assert_eq!(report.quarantined, Vec::<PathBuf>::new());
        assert!(!run.exists(), "the interrupted install is left in staging");
    }

    /// A staged tree is built, installed and evicted through the store handle it was given, so a
    /// store put in place of the store's path after the handle was opened receives nothing, and
    /// the tree lands in, and leaves, the store the handle names (slopvac-8l4.9.185).
    #[test]
    fn a_store_put_in_place_of_the_handle_receives_no_staged_tree_install_or_eviction() {
        use std::os::unix::fs::PermissionsExt as _;
        let scratch = Scratch::new();
        let private = |dir: &Path| {
            fs::create_dir(dir).unwrap();
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        };
        let store = scratch.path().join("trees");
        private(&store);
        let verified =
            cap_std::fs::Dir::open_ambient_dir(&store, cap_std::ambient_authority()).unwrap();
        let moved = scratch.path().join("moved");
        fs::rename(&store, &moved).unwrap();
        private(&store);

        let staging = open_tree_staging(&verified, &store).unwrap();
        let mut staged = StagedTree::new_at(&verified, &store, staging, Limits::default()).unwrap();
        staged
            .write_file("sub/a.txt", &mut &b"honest"[..], true)
            .unwrap();
        let hash = staged.hash().unwrap();
        let done = staged.install(&verified, &store, &hash).unwrap();
        let name = done.root.file_name().unwrap().to_owned();
        let installed: Vec<_> = fs::read_dir(&moved)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        let replacement = || fs::read_dir(&store).unwrap().count();

        assert!(installed.contains(&name), "{installed:?}");
        verify_tree_as(&moved.join(&name), &hash, ExecSource::Modes).unwrap();
        assert_eq!(replacement(), 0, "the replacement received the install");
        assert_eq!(evict_in(&verified, &store, &name, None).unwrap(), None);
        assert!(!moved.join(&name).exists(), "the tree was not evicted");
        assert_eq!(replacement(), 0, "the replacement was touched");
    }

    /// Sync verifies its `trees` handle and passes it on. A store put in place of that path after
    /// the check is not swept: only the verified store is (#1408 review).
    #[test]
    fn the_sweep_deletes_nothing_in_a_store_put_in_place_of_the_verified_one() {
        use std::os::unix::fs::PermissionsExt as _;
        let scratch = Scratch::new();
        let private = |dir: &Path| {
            fs::create_dir(dir).unwrap();
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        };
        // Quarantined one microsecond after the epoch, long past any retention.
        let expired = ".quarantine-tree-a-4242-7-1000";
        let store = scratch.path().join("trees");
        private(&store);
        private(&store.join(expired));
        let verified =
            cap_std::fs::Dir::open_ambient_dir(&store, cap_std::ambient_authority()).unwrap();
        let moved = scratch.path().join("moved");
        fs::rename(&store, &moved).unwrap();
        private(&store);
        private(&store.join(expired));

        let _ = extract_targz_accepting(
            &b"not a gzip stream"[..],
            &verified,
            &store,
            Limits::default(),
            |_| Ok::<(), ()>(()),
        );

        assert!(store.join(expired).exists(), "the replacement was swept");
        assert!(
            !moved.join(expired).exists(),
            "the verified store was not swept"
        );
    }
}

/// How the sweep reads a listing that fails part way (#1408 review, round 3). Neither failure can
/// be caused from outside on a local file system, so these feed the listing through a fake.
#[cfg(test)]
mod sweep_listing_tests {
    use std::ffi::OsString;

    use super::*;

    /// A listed entry whose file type reads as `is_dir`.
    struct Fake(&'static str, Option<bool>);

    impl SweepEntry for Fake {
        fn name(&self) -> OsString {
            self.0.into()
        }

        fn is_dir(&self) -> io::Result<bool> {
            self.1
                .ok_or_else(|| io::Error::from(io::ErrorKind::PermissionDenied))
        }
    }

    /// Quarantined one microsecond after the epoch, long past any retention.
    const OLD_A: &str = ".quarantine-a-1-1-1000";
    const OLD_B: &str = ".quarantine-b-1-1-1000";

    fn list(entries: Vec<io::Result<Fake>>) -> (Vec<OsString>, usize) {
        let mut listed = 0;
        let names = list_expired(
            Ok(entries.into_iter()),
            QUARANTINE_RETENTION,
            SystemTime::now(),
            &mut listed,
        );
        (names, listed)
    }

    #[test]
    fn a_result_that_is_an_error_costs_one_and_ends_the_listing() {
        let (names, listed) = list(vec![
            Ok(Fake(OLD_A, Some(true))),
            Err(io::Error::from(io::ErrorKind::Other)),
            Ok(Fake(OLD_B, Some(true))),
        ]);

        assert_eq!(names, [OsString::from(OLD_A)]);
        assert_eq!(listed, 2);
    }

    #[test]
    fn a_file_type_that_cannot_be_read_ends_the_listing() {
        let (names, listed) = list(vec![
            Ok(Fake(OLD_A, Some(true))),
            Ok(Fake(OLD_B, None)),
            Ok(Fake(".quarantine-c-1-1-1000", Some(true))),
        ]);

        assert_eq!(names, [OsString::from(OLD_A)]);
        assert_eq!(listed, 2);
    }

    #[test]
    fn a_listing_that_fails_lists_nothing() {
        let mut listed = 0;
        let names = list_expired(
            Err::<std::iter::Empty<io::Result<Fake>>, _>(io::Error::from(
                io::ErrorKind::PermissionDenied,
            )),
            QUARANTINE_RETENTION,
            SystemTime::now(),
            &mut listed,
        );

        assert_eq!(names, Vec::<OsString>::new());
        assert_eq!(listed, 0);
    }

    #[test]
    fn the_listing_stops_at_its_bound() {
        let mut listed = QUARANTINE_SWEEP_LISTED - 1;
        let names = list_expired(
            Ok([Ok(Fake(OLD_A, Some(true))), Ok(Fake(OLD_B, Some(true)))].into_iter()),
            QUARANTINE_RETENTION,
            SystemTime::now(),
            &mut listed,
        );

        assert_eq!(names, [OsString::from(OLD_A)]);
        assert_eq!(listed, QUARANTINE_SWEEP_LISTED);
    }
}

#[cfg(all(test, unix))]
mod descriptor_tests {
    use super::*;
    use slopvac_fs::fork_fence::FencedCommand as _;

    const WIDE_TREE_CHILD: &str = "SLOPVAC_TEST_WIDE_TREE_CHILD";

    /// The descriptor limit of the child: far below the 300 directories of the wide tree, and
    /// below two descriptors for each level of a tree nested to the depth bound.
    const CHILD_DESCRIPTOR_LIMIT: u64 = 64;

    /// The walk holds one descriptor per level, so a wide tree well within the
    /// node bound hashes under a descriptor limit below its number of directories, and so does a
    /// tree nested to the depth bound. The child
    /// process lowers its own limit; this process keeps its own.
    #[test]
    fn a_wide_tree_hashes_under_a_descriptor_limit_below_its_directory_count() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "extract::descriptor_tests::wide_tree_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(WIDE_TREE_CHILD, "1")
            .output_fenced()
            .unwrap();
        let shown = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{shown}");
        assert!(
            shown.contains("WIDE_TREE_HASHED"),
            "the child ran no walk: {shown}"
        );
    }

    const DEEP_ARCHIVE_CHILD: &str = "SLOPVAC_TEST_DEEP_ARCHIVE_CHILD";

    /// The descriptors the deep-archive child leaves free when it lowers its limit: one for each
    /// level of a tree nested to the depth bound and a few for the install, below two for each
    /// level.
    const DEEP_ARCHIVE_SPARE: usize = MAX_TREE_DEPTH + 20;

    /// The install copies the staged tree into its snapshot through the handle of one directory of
    /// the copy at a time, so an archive nested to the depth bound is published, and verifies,
    /// under a descriptor limit below two for each level. The child process lowers its own limit.
    #[test]
    fn an_archive_nested_to_the_depth_bound_is_published_under_a_descriptor_limit_below_two_per_level()
     {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "extract::descriptor_tests::deep_archive_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(DEEP_ARCHIVE_CHILD, "1")
            .output_fenced()
            .unwrap();
        let shown = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{shown}");
        assert!(
            shown.contains("DEEP_ARCHIVE_PUBLISHED"),
            "the child published nothing: {shown}"
        );
    }

    /// A directory of the copy put in place of the one the walk made, while the walk is below it,
    /// is refused when the walk comes back to it, and the copy writes nothing into it.
    #[cfg(feature = "test-support")]
    #[test]
    fn a_copy_directory_replaced_while_the_walk_is_below_it_is_refused() {
        let src = tempfile::tempdir().unwrap();
        // `a` holds only directories, so the walk comes back to it before its second entry.
        for sub in ["a/b", "a/c"] {
            fs::create_dir_all(src.path().join(sub)).unwrap();
            fs::write(src.path().join(sub).join("f"), b"x").unwrap();
        }
        let dst = tempfile::tempdir().unwrap();
        let to =
            cap_std::fs::Dir::open_ambient_dir(dst.path(), cap_std::ambient_authority()).unwrap();
        let mut swapped = false;
        let mut before_read = |_: &str, _: &Path| {
            if !swapped {
                swapped = true;
                fs::rename(dst.path().join("a"), dst.path().join("moved")).unwrap();
                fs::create_dir(dst.path().join("a")).unwrap();
            }
            Ok(())
        };
        let walked = hash_walk_with(
            src.path(),
            &Keep::Nothing,
            &mut |_, _| {},
            &mut walk_hooks(&mut before_read),
            &Walk {
                copy_to: Some(&to),
                ..Walk::new(ExecSource::Modes)
            },
            None,
        );
        assert!(
            matches!(walked, Err(ExtractError::Refused(_))),
            "{:?}",
            walked.map(|w| w.hash)
        );
        assert_eq!(fs::read_dir(dst.path().join("a")).unwrap().count(), 0);
    }

    #[test]
    fn deep_archive_child() {
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        use std::io::Write as _;
        if std::env::var_os(DEEP_ARCHIVE_CHILD).is_none() {
            return;
        }
        // The file's path has exactly the bound's segments.
        let name = format!("{}f", "d/".repeat(MAX_TREE_DEPTH - 1));
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(1);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        builder.append_data(&mut header, &name, &b"x"[..]).unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&builder.into_inner().unwrap()).unwrap();
        let archive = gz.finish().unwrap();
        let plain = tempfile::tempdir().unwrap();
        let path = plain.path().join(&name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"x").unwrap();
        let expected = tree_hash_as(plain.path(), ExecSource::Listed).unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let store = scratch.path().join("trees");
        let held = fs::read_dir("/dev/fd").unwrap().count();
        let limit = getrlimit(Resource::Nofile);
        let lowered = Rlimit {
            current: Some(u64::try_from(held + DEEP_ARCHIVE_SPARE).unwrap()),
            maximum: limit.maximum,
        };
        setrlimit(Resource::Nofile, lowered).unwrap();
        let extracted = extract_targz(&archive[..], &store, Limits::default());
        setrlimit(Resource::Nofile, limit).unwrap();
        match &extracted {
            Ok(out) => assert_eq!(out.hash, expected),
            // The removal of the staging run holds more descriptors per level than the copy
            // (slopvac-8l4.9.260); it runs after the tree is published.
            Err(ExtractError::Io { what, .. })
                if what == TransportPhrase::ExtractRemoveStaging.as_static() => {}
            Err(e) => panic!("the install failed before it published the tree: {e:?}"),
        }
        let root = store.join(format!("tree-{}", expected.hex()));
        verify_tree_as(&root, &expected, ExecSource::Listed).unwrap();
        assert_eq!(fs::read(root.join(&name)).unwrap(), b"x");
        evict(&root).unwrap();
        clean_staging(&store, Duration::ZERO).unwrap();
        println!("DEEP_ARCHIVE_PUBLISHED");
    }

    #[test]
    fn wide_tree_child() {
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        if std::env::var_os(WIDE_TREE_CHILD).is_none() {
            return;
        }
        let scratch = tempfile::tempdir().unwrap();
        for i in 0..300 {
            let sub = scratch.path().join(format!("d{i:03}"));
            fs::create_dir(&sub).unwrap();
            fs::write(sub.join("f"), b"x").unwrap();
        }
        let deep = tempfile::tempdir().unwrap();
        let mut p = deep.path().to_owned();
        // The deepest directory holds a file, so the file's path has exactly the bound's segments.
        for _ in 1..MAX_TREE_DEPTH {
            p.push("d");
        }
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("f"), b"x").unwrap();
        let hard = getrlimit(Resource::Nofile).maximum;
        setrlimit(
            Resource::Nofile,
            Rlimit {
                current: Some(CHILD_DESCRIPTOR_LIMIT),
                maximum: hard,
            },
        )
        .unwrap();
        let hash = tree_hash_as(scratch.path(), ExecSource::Modes);
        assert!(hash.is_ok(), "{hash:?}");
        // A tree nested to the depth bound holds one descriptor per level, under the same limit.
        let hash = tree_hash_as(deep.path(), ExecSource::Modes);
        assert!(hash.is_ok(), "{hash:?}");
        println!("WIDE_TREE_HASHED");
    }
}
