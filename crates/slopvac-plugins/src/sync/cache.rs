use std::fs::{self, File};
use std::io::{self, Read, Seek as _, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cap_fs_ext::{DirExt as _, FollowSymlinks, OpenOptionsFollowExt as _};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, MetadataExt as _, OpenOptions as DirOptions, OpenOptionsExt as _};
use sha2::{Digest as _, Sha256};

use super::error::{CacheCause, SyncError};
use super::verified::cause_of;
use crate::extract::{
    ExecSource, ExtractError, TreeHash, ensure_private_child, ensure_private_dir, evict_in,
    open_dir_at, open_tree_staging, verify_tree_capturing, verify_tree_capturing_in,
};
use crate::lock::{Digest as LockDigest, PluginId};
use crate::messages::sync as messages;
use crate::messages::transport::TransportText;
use crate::oci::Digest;

/// The staging area of the store, in `blobs`.
const STAGING: &str = ".tmp";

/// A tree that a hashing pass accepted: its hash, and the manifest at its root as that same pass
/// read it. What is later derived from the tree comes from these, never from a second read.
#[derive(Debug, Clone)]
pub(super) struct Accepted {
    pub(super) hash: TreeHash,
    pub(super) manifest: Option<Vec<u8>>,
}

/// What the store holds for one locked digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeState {
    /// Nothing recorded, or the recorded tree is gone.
    Absent,
    /// The recorded tree exists and hashes to its record. This is "intact against its record",
    /// and the record is only a hint: it does not mean the tree is the one the lock pins.
    /// Trust and loading use [`Store::verified_tree`] instead.
    Intact(PathBuf),
    /// The recorded tree exists and differs from its record.
    Tampered(PathBuf),
}

/// A verified private copy of a cached archive, in the staging area of the store. Only the store
/// builds one, from bytes it hashed while it wrote them. Dropping it removes the file, so a copy
/// never outlives the sync that made it, on success or on error.
///
/// The copy is closed once it is written, so a sync of many plugins holds no descriptor per
/// archive until install. It is created, reopened and removed through the handle on the staging
/// area that the store opened without following a link, so a link put in place of `blobs/.tmp`
/// later cannot move a copy out of the store.
#[derive(Debug)]
pub(crate) struct StagedArchive {
    staging: Arc<Dir>,
    name: String,
    id: PluginId,
    digest: Digest,
    size: u64,
    /// The cached blob the copy was made from, which its errors name.
    blob: PathBuf,
    #[cfg(feature = "test-support")]
    seek_fault: Option<i32>,
}

impl StagedArchive {
    /// The copy, open at its first byte, for extraction. It is reopened through the handle that
    /// made it, without following a link, and hashed again, so it holds exactly the bytes that
    /// were checked when it was made.
    ///
    /// # Errors
    /// [`SyncError::CacheUnreadable`] when the copy cannot be opened, read or rewound, or is not a
    /// regular file, and [`SyncError::DigestMismatch`] when it holds other bytes.
    pub(crate) fn open(&self) -> Result<File, SyncError> {
        let unreadable = |cause| Store::unreadable_at(&self.id, &self.blob, cause);
        let mut opts = DirOptions::new();
        // Non-blocking, so a FIFO put in place of the copy cannot hang the open while the store
        // lock is held. A regular file ignores the flag, and the check below runs on the handle.
        opts.read(true)
            .follow(FollowSymlinks::No)
            .custom_flags(i32::try_from(rustix::fs::OFlags::NONBLOCK.bits()).unwrap_or_default());
        let mut file = self
            .staging
            .open_with(&self.name, &opts)
            .map_err(|e| unreadable(cause_of(&e)))?
            .into_std();
        if !file
            .metadata()
            .map_err(|e| unreadable(CacheCause::io(&e)))?
            .is_file()
        {
            return Err(unreadable(CacheCause::NotRegular));
        }
        let (read, actual) =
            hash_capped(&mut file, self.size).map_err(|e| unreadable(CacheCause::io(&e)))?;
        if read != self.size || actual != self.digest {
            return Err(SyncError::DigestMismatch {
                id: self.id.clone(),
                expected: self.digest.to_string(),
                actual: actual.to_string(),
                relock: None,
            });
        }
        #[cfg(feature = "test-support")]
        let fault = self.seek_fault;
        #[cfg(not(feature = "test-support"))]
        let fault = None;
        Store::rewind_staged(&mut file, fault).map_err(|e| unreadable(CacheCause::io(&e)))?;
        Ok(file)
    }
}

impl Drop for StagedArchive {
    fn drop(&mut self) {
        let _ = self.staging.remove_file(&self.name);
    }
}

/// The bytes of `file` from where it stands, at most `size` plus one, and their digest.
fn hash_capped(file: &mut File, size: u64) -> io::Result<(u64, Digest)> {
    let mut reader = file.take(size.saturating_add(1));
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut read = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok((read, Digest::from_hasher(hasher)));
        }
        hasher.update(&buf[..n]);
        read += n as u64;
    }
}

/// What a lookup of a cached archive found.
pub(crate) enum Lookup {
    /// The archive, copied and verified.
    Intact(StagedArchive),
    /// No file.
    Absent,
    /// A file over the size cap or with another digest, left where it is.
    Damaged,
}

/// What copying a cached archive found.
enum Copied {
    Staged(StagedArchive),
    Absent,
    Wrong(Verdict),
}

/// Why a cached archive is not the archive that the lock names.
enum Verdict {
    /// It is over the size cap.
    Over,
    /// It hashes to another digest.
    Digest(Digest),
}

/// The exclusive store lock. Dropping it releases the lock.
///
/// It also holds the handles on `blobs`, `refs`, `trees` and the staging area `blobs/.tmp` that
/// this lock holder opened from the root it locked, after it took the lock. Blob reads and
/// writes, ref reads and writes, staged copies, and the extraction, install, verification and
/// eviction of trees of the holder go through those handles, so a root renamed or replaced while
/// the holder waited or after it took the lock, or a second caller that prepares the store,
/// cannot redirect them.
#[derive(Debug)]
pub struct StoreLock {
    _file: File,
    staging: Arc<Dir>,
    blobs: Dir,
    refs: Dir,
    /// The `trees` directory of the locked root, opened once the lock is held.
    trees_dir: Dir,
    /// The staging area `trees/.staging`, opened from `trees_dir` when the first tree is staged
    /// and shared by every staged tree of the holder.
    tree_staging: std::sync::OnceLock<Arc<Dir>>,
    /// An OS error code that each open of a stored tree fails with.
    #[cfg(feature = "test-support")]
    tree_open_fault: Option<i32>,
}

impl StoreLock {
    /// The `trees` directory of the locked root, through the handle opened with the lock, so work
    /// on it never reopens `trees` by path.
    pub(super) fn trees_dir(&self) -> &Dir {
        &self.trees_dir
    }

    /// The staging area of `trees`, whose path is `trees_path`, opened through `trees_dir` once
    /// and shared by the staged trees of this holder, so a staged tree holds no descriptor for
    /// it.
    ///
    /// # Errors
    /// As [`open_tree_staging`].
    pub(super) fn tree_staging(&self, trees_path: &Path) -> Result<Arc<Dir>, ExtractError> {
        if let Some(staging) = self.tree_staging.get() {
            return Ok(Arc::clone(staging));
        }
        let staging = open_tree_staging(&self.trees_dir, trees_path)?;
        Ok(Arc::clone(self.tree_staging.get_or_init(|| staging)))
    }
}

/// A download file in the staging area of the store, created through the staging handle of a
/// store lock under a random name. Dropping it removes the file unless it was committed.
#[derive(Debug)]
pub(crate) struct Download {
    staging: Arc<Dir>,
    name: String,
    file: File,
}

impl Download {
    /// The file, to write the download through.
    pub(crate) fn as_file_mut(&mut self) -> &mut File {
        &mut self.file
    }

    /// The `sha256` of the whole file, read through its own handle.
    pub(crate) fn digest(&mut self) -> io::Result<Digest> {
        self.file.rewind()?;
        hash_reader(&mut self.file)
    }

    /// The file again, open for reading at its first byte.
    pub(crate) fn reopen(&self) -> io::Result<File> {
        let mut file = self.file.try_clone()?;
        file.rewind()?;
        Ok(file)
    }

    /// Whether the staging name, read without following a link, still names the file of this
    /// download. A name that is gone or names another file is `false`.
    pub(super) fn is_staged(&self) -> io::Result<bool> {
        use std::os::unix::fs::MetadataExt as _;
        let own = self.file.metadata()?;
        match self.staging.symlink_metadata(&self.name) {
            Ok(entry) => {
                Ok(entry.is_file() && (entry.dev(), entry.ino()) == (own.dev(), own.ino()))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        let _ = self.staging.remove_file(&self.name);
    }
}

/// A new name in a store directory that no file has: `prefix` and 32 random hex digits.
fn random_name(prefix: &str) -> io::Result<String> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(io::Error::other)?;
    Ok(format!("{prefix}{}", crate::extract::hex(&random)))
}

/// Options that create a new private file and refuse a link or an existing name.
fn create_new_options() -> DirOptions {
    let mut opts = DirOptions::new();
    opts.read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .follow(FollowSymlinks::No);
    opts
}

/// The per-user data directory of plugins: extracted trees, the downloaded
/// artifacts they came from and the records that link a locked digest to a tree.
///
/// ```text
/// <data>/trees/tree-<hex>   extracted, read-only, named by the hash of the tree
/// <data>/blobs/<hex>        downloaded content, named by its sha256
/// <data>/refs/<hex>         lock digest -> tree hash (a hint, never an authority)
/// ```
///
/// The CLI picks the location; it must be private to the user (a per-user
/// directory such as `$XDG_DATA_HOME/slopvac`, never a shared or temporary
/// directory), as `SLOPVAC_CACHE_DIR` content is untrusted (threat model E8).
/// Everything read back is checked again: a blob against its name, a tree
/// against its record, and sync re-derives the tree from verified blobs instead
/// of trusting a record.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
    #[cfg(feature = "test-support")]
    observer: Option<ReadObserver>,
    #[cfg(feature = "test-support")]
    archive_bytes: Option<std::sync::Arc<std::sync::atomic::AtomicU64>>,
    /// Counts each archive that sync extracts into staging.
    #[cfg(feature = "test-support")]
    extractions: Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>,
    /// Called each time the store lock is asked for, once the store is prepared and the lock
    /// file is open, right before the call that can block.
    #[cfg(feature = "test-support")]
    lock_hook: Option<LockHook>,
    /// Called with the path of a path source once sync has resolved it to a handle, right
    /// before the tree is hashed or the archive is read from that handle.
    #[cfg(feature = "test-support")]
    resolve_hook: Option<ReadObserver>,
    /// An OS error code that every write to a staged copy fails with.
    #[cfg(feature = "test-support")]
    staging_fault: Option<i32>,
    /// An OS error code that rewinding a staged copy fails with.
    #[cfg(feature = "test-support")]
    staging_seek_fault: Option<i32>,
    /// Whether making the repair copy of a checked archive fails.
    #[cfg(feature = "test-support")]
    pub(super) repair_copy_fault: bool,
    /// An OS error code that each open of a stored tree through the store lock fails with.
    #[cfg(feature = "test-support")]
    tree_open_fault: Option<i32>,
    /// An OS error code that each removal of a tree through the store lock fails with.
    #[cfg(feature = "test-support")]
    tree_evict_fault: Option<i32>,
    /// Plugins whose cached files sync removed and fetched again in this run.
    repaired: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<PluginId>>>,
}

/// What a test hangs on the lock of the store.
#[cfg(feature = "test-support")]
#[derive(Clone)]
struct LockHook(std::sync::Arc<dyn Fn() + Send + Sync>);

#[cfg(feature = "test-support")]
impl std::fmt::Debug for LockHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LockHook")
    }
}

/// What a test hangs on the read boundary of the store.
#[cfg(feature = "test-support")]
#[derive(Clone)]
struct ReadObserver(std::sync::Arc<dyn Fn(&Path) + Send + Sync>);

#[cfg(feature = "test-support")]
impl std::fmt::Debug for ReadObserver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReadObserver")
    }
}

impl Store {
    /// A store at `root`. Nothing is created until the first write.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            #[cfg(feature = "test-support")]
            observer: None,
            #[cfg(feature = "test-support")]
            archive_bytes: None,
            #[cfg(feature = "test-support")]
            extractions: None,
            #[cfg(feature = "test-support")]
            lock_hook: None,
            #[cfg(feature = "test-support")]
            resolve_hook: None,
            #[cfg(feature = "test-support")]
            staging_fault: None,
            #[cfg(feature = "test-support")]
            staging_seek_fault: None,
            #[cfg(feature = "test-support")]
            repair_copy_fault: false,
            #[cfg(feature = "test-support")]
            tree_open_fault: None,
            #[cfg(feature = "test-support")]
            tree_evict_fault: None,
            repaired: std::sync::Arc::default(),
        }
    }

    /// Call `observer` with the path of each cached file right after the store has checked its
    /// bytes against its name. A test uses it to change the file at the one moment that a
    /// second read of the same path would see other bytes.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_read_observer(
        mut self,
        observer: std::sync::Arc<dyn Fn(&Path) + Send + Sync>,
    ) -> Self {
        self.observer = Some(ReadObserver(observer));
        self
    }

    /// Add the bytes that each hash of a cached archive consumes, drain included, to `counter`.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_archive_byte_counter(
        mut self,
        counter: std::sync::Arc<std::sync::atomic::AtomicU64>,
    ) -> Self {
        self.archive_bytes = Some(counter);
        self
    }

    /// Add one to `counter` each time sync extracts an archive into staging, the check of
    /// `plugins add` included.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_extraction_counter(
        mut self,
        counter: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> Self {
        self.extractions = Some(counter);
        self
    }

    /// Call `hook` each time the store lock is asked for, once the store is prepared and the lock
    /// file is open, right before the call that can block.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_lock_hook(mut self, hook: std::sync::Arc<dyn Fn() + Send + Sync>) -> Self {
        self.lock_hook = Some(LockHook(hook));
        self
    }

    /// Call `hook` with the path of each path source once sync or status has resolved it to a
    /// handle, right before it hashes the tree or reads the archive from that handle, so a test
    /// can change the project at that boundary.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_resolve_hook(mut self, hook: std::sync::Arc<dyn Fn(&Path) + Send + Sync>) -> Self {
        self.resolve_hook = Some(ReadObserver(hook));
        self
    }

    /// Make every write to a staged copy fail with the OS error `code`.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_staging_write_fault(mut self, code: i32) -> Self {
        self.staging_fault = Some(code);
        self
    }

    /// Make the copy that `plugins add` keeps to repair the cached archive fail.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_repair_copy_fault(mut self) -> Self {
        self.repair_copy_fault = true;
        self
    }

    /// Make rewinding a staged copy, after a good copy, fail with the OS error `code`.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_staging_seek_fault(mut self, code: i32) -> Self {
        self.staging_seek_fault = Some(code);
        self
    }

    /// Make each open of a stored tree through the store lock fail with the OS error `code`.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_tree_open_fault(mut self, code: i32) -> Self {
        self.tree_open_fault = Some(code);
        self
    }

    /// Make each removal of a tree through the store lock fail with the OS error `code`.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_tree_evict_fault(mut self, code: i32) -> Self {
        self.tree_evict_fault = Some(code);
        self
    }

    /// Rewind the staged copy, or fail with `fault` as a test asked. The helpers take the
    /// fault as an argument, not `&self`, so no build has an unused `self`.
    fn rewind_staged(staged: &mut File, fault: Option<i32>) -> io::Result<()> {
        if let Some(code) = fault {
            return Err(io::Error::from_raw_os_error(code));
        }
        staged.rewind()
    }

    /// Write `chunk` to the staged copy, or fail with `fault` as a test asked.
    fn write_staged(staged: &mut File, chunk: &[u8], fault: Option<i32>) -> io::Result<()> {
        if let Some(code) = fault {
            return Err(io::Error::from_raw_os_error(code));
        }
        staged.write_all(chunk)
    }

    /// Count `n` bytes of a cached archive, if a test set a counter.
    #[cfg(feature = "test-support")]
    pub(super) fn count_archive_bytes(&self, n: u64) {
        if let Some(counter) = &self.archive_bytes {
            counter.fetch_add(n, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Count one extraction of an archive, if a test set a counter.
    #[cfg(feature = "test-support")]
    pub(super) fn count_extraction(&self) {
        if let Some(counter) = &self.extractions {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Tell the observer, if a test set one, that `path` was just checked.
    #[cfg(feature = "test-support")]
    pub(super) fn observe(&self, path: &Path) {
        if let Some(observer) = &self.observer {
            (observer.0)(path);
        }
    }

    /// Tell the resolve hook, if a test set one, that the path source `path` was just resolved
    /// to a handle.
    #[cfg(feature = "test-support")]
    pub(super) fn resolved(&self, path: &Path) {
        if let Some(hook) = &self.resolve_hook {
            (hook.0)(path);
        }
    }

    /// The data directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn trees(&self) -> PathBuf {
        self.root.join("trees")
    }

    fn blobs(&self) -> PathBuf {
        self.root.join("blobs")
    }

    /// Where the cached blob `digest` lives. The file is not read or checked.
    pub(super) fn blob_path(&self, digest: &Digest) -> PathBuf {
        self.blobs().join(digest.hex())
    }

    /// Open the cached blob `digest` for reading without following a link at `blobs` or at the
    /// blob (slopvac-8l4.9.111). A link put in place of the `blobs` directory is refused, not
    /// followed to a directory that holds another blob. Under `lock` it opens from the `blobs`
    /// handle of the locked root; without one it walks handles from the root path.
    ///
    /// # Errors
    /// As [`crate::extract::open_regular_under`].
    pub(super) fn open_blob(&self, lock: Option<&StoreLock>, digest: &Digest) -> io::Result<File> {
        match lock {
            Some(lock) => crate::extract::open_regular_in(&lock.blobs, Path::new(digest.hex())),
            None => crate::extract::open_regular_under(
                &self.root,
                &Path::new("blobs").join(digest.hex()),
            ),
        }
    }

    fn refs(&self) -> PathBuf {
        self.root.join("refs")
    }

    pub(super) fn prepare(&self) -> Result<(), SyncError> {
        // The kind is kept beside the text, which names the directory, so the command line can
        // report the failure without a path outside the project.
        let store = |e: ExtractError| SyncError::StoreUnprepared {
            kind: match &e {
                ExtractError::Io { source, .. } => Some(source.kind()),
                _ => None,
            },
            detail: e.unescaped(),
        };
        ensure_private_dir(&self.root).map_err(store)?;
        // Every child is checked as an owned, non-link directory before use: extraction
        // chmods and renames inside `trees`, so a planted link must not redirect it.
        for dir in [self.trees(), self.blobs(), self.refs()] {
            ensure_private_child(&dir).map_err(store)?;
        }
        ensure_private_child(&self.blobs().join(STAGING)).map_err(store)
    }

    /// Open the directory `name` under `parent` without following a link, and check that it is
    /// private to the user.
    fn open_private(parent: &Dir, name: &str) -> io::Result<Dir> {
        let dir = parent.open_dir_nofollow(name)?;
        let meta = dir.dir_metadata()?;
        if meta.uid() != rustix::process::getuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        Ok(dir)
    }

    /// Whether `blobs`, `refs` and `trees` of the store path are still the directories that
    /// `lock` holds. Sync works through the handles of the locked root, so a root or `trees`
    /// replaced after the lock was taken receives nothing, and the tree it installed is not one
    /// the store path names. Sync checks this before it reports an install, so it never reports
    /// success against a store that moved.
    ///
    /// # Errors
    /// [`SyncError::StoreMoved`] when one of them is another directory or gone.
    pub(super) fn check_unmoved(&self, lock: &StoreLock) -> Result<(), SyncError> {
        use std::os::unix::fs::MetadataExt as _;
        let same = |name: &str, held: &Dir| {
            held.dir_metadata().is_ok_and(|held| {
                fs::symlink_metadata(self.root.join(name))
                    .is_ok_and(|m| m.is_dir() && (m.dev(), m.ino()) == (held.dev(), held.ino()))
            })
        };
        if same("blobs", &lock.blobs) && same("refs", &lock.refs) && same("trees", &lock.trees_dir)
        {
            Ok(())
        } else {
            Err(SyncError::StoreMoved {
                path: PathBuf::from(slopvac_fs::display_under_root(&self.root, Path::new("."))),
            })
        }
    }

    /// A new empty copy for the archive `digest` of `id`, made through the staging handle of
    /// `lock` under a random name that must not exist, and the file to write it through.
    fn new_copy(
        &self,
        lock: &StoreLock,
        id: &PluginId,
        digest: &Digest,
    ) -> Result<(StagedArchive, File), SyncError> {
        let failed = |e: &io::Error| SyncError::Store(messages::download_file(e));
        let staging = Arc::clone(&lock.staging);
        let name = random_name(".copy-").map_err(|e| failed(&e))?;
        let file = staging
            .open_with(&name, &create_new_options())
            .map_err(|e| failed(&e))?
            .into_std();
        let staged = StagedArchive {
            staging,
            name,
            id: id.clone(),
            digest: digest.clone(),
            size: 0,
            blob: self.blob_path(digest),
            #[cfg(feature = "test-support")]
            seek_fault: self.staging_seek_fault,
        };
        Ok((staged, file))
    }

    /// Open the lock file `.lock` in the store root `root`, and create it when it does not exist.
    /// It opens with `O_NOFOLLOW` and `O_NONBLOCK`, so it refuses a link in place of the file and
    /// a FIFO there cannot hang the open.
    ///
    /// It opens the file without `O_CREAT` first, and creates it with `O_EXCL` only when it does
    /// not exist. On macOS an `openat` with `O_CREAT` and no `O_EXCL` fails with ENOENT when
    /// another caller creates the same name at the same moment. Callers that race to create the
    /// lock of a new store then fail before the lock can order them. A caller that loses the
    /// exclusive create opens the file that the winner made.
    fn open_lock_file(root: &Dir) -> io::Result<cap_std::fs::File> {
        /// How often a caller tries again when the lock file disappears between the two opens.
        const ATTEMPTS: usize = 8;
        let mut opts = DirOptions::new();
        opts.write(true)
            .follow(FollowSymlinks::No)
            .custom_flags(i32::try_from(rustix::fs::OFlags::NONBLOCK.bits()).unwrap_or_default());
        let mut create = opts.clone();
        create.create_new(true).mode(0o600);
        let mut last = io::Error::from(io::ErrorKind::NotFound);
        for _ in 0..ATTEMPTS {
            match root.open_with(".lock", &opts) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                opened => return opened,
            }
            match root.open_with(".lock", &create) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = e,
                created => return created,
            }
        }
        Err(last)
    }

    /// Take the exclusive store lock, waiting until another process releases it.
    ///
    /// `sync` holds it from the first inspection to the last record, so two
    /// syncs cannot evict and restore the same tree under each other (threat
    /// model E9). The OS drops the lock if the holder dies. Read-only calls such
    /// as [`status`](super::status) do not take it.
    ///
    /// # Errors
    /// [`SyncError::Store`] when the data directory or lock file cannot be used.
    pub fn lock(&self) -> Result<StoreLock, SyncError> {
        self.prepare()?;
        let path = self.root.join(".lock");
        if fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
            return Err(SyncError::Store(messages::not_plain_file(&path)));
        }
        // The root is resolved once. The lock file and, under the lock, the staging area are
        // opened from this handle, so a root replaced while the call waits cannot split the
        // lock from the staging area.
        let root = Dir::open_ambient_dir(&self.root, ambient_authority())
            .map_err(|e| SyncError::Store(messages::store_lock_open(&e)))?;
        let file = Self::open_lock_file(&root)
            .map_err(|e| SyncError::Store(messages::store_lock_open(&e)))?
            .into_std();
        if !file
            .metadata()
            .map_err(|e| SyncError::Store(messages::store_lock_open(&e)))?
            .is_file()
        {
            return Err(SyncError::Store(messages::not_plain_file(&path)));
        }
        #[cfg(feature = "test-support")]
        if let Some(hook) = &self.lock_hook {
            (hook.0)();
        }
        file.lock()
            .map_err(|e| SyncError::Store(messages::store_lock_take(&e)))?;
        // Opened only once the lock is held, from the locked root, and kept with it.
        let opened = |e: io::Error| SyncError::Store(messages::store_lock_open(&e));
        let blobs = Self::open_private(&root, "blobs").map_err(opened)?;
        let refs = Self::open_private(&root, "refs").map_err(opened)?;
        let trees_dir = Self::open_private(&root, "trees").map_err(opened)?;
        let staging = Self::open_private(&blobs, STAGING)
            .map_err(|e| SyncError::Store(messages::download_file(&e)))?;
        Ok(StoreLock {
            _file: file,
            staging: Arc::new(staging),
            blobs,
            refs,
            trees_dir,
            tree_staging: std::sync::OnceLock::new(),
            #[cfg(feature = "test-support")]
            tree_open_fault: self.tree_open_fault,
        })
    }

    /// The directory of a tree.
    #[must_use]
    pub fn tree_dir(&self, hash: &TreeHash) -> PathBuf {
        self.trees().join(format!("tree-{}", hash.hex()))
    }

    /// A private copy of the cached archive `digest`, verified while it was copied, or `None`
    /// when the archive is absent or sync removed it because it was over `max` or hashed to
    /// something else (the repair is recorded). Only sync calls it.
    ///
    /// The cached file is opened once, without following a link. The bytes are hashed as they are
    /// written to a new private file in the staging area, never more than `max` plus one, so the
    /// copy is exactly what was checked and nothing opens the cached file by path again.
    ///
    /// # Errors
    /// [`SyncError::CacheUnreadable`] when the file exists and cannot be read, is not a regular
    /// file, or cannot be removed. Nothing is removed in the first two cases.
    pub(super) fn blob(
        &self,
        lock: &StoreLock,
        id: &PluginId,
        digest: &Digest,
        max: u64,
    ) -> Result<Option<StagedArchive>, SyncError> {
        match self.lookup_blob(lock, id, digest, max)? {
            Lookup::Intact(staged) => Ok(Some(staged)),
            Lookup::Absent => Ok(None),
            Lookup::Damaged => {
                self.evict_blob(lock, id, digest)?;
                Ok(None)
            }
        }
    }

    /// A private copy of the cached archive `digest`, verified while it was copied, or what kept
    /// it from being one. Nothing is removed: a file over `max` or with another digest stays
    /// where it is and is [`Lookup::Damaged`].
    ///
    /// # Errors
    /// [`SyncError::CacheUnreadable`] when the file exists and cannot be read or is not a regular
    /// file.
    pub(super) fn lookup_blob(
        &self,
        lock: &StoreLock,
        id: &PluginId,
        digest: &Digest,
        max: u64,
    ) -> Result<Lookup, SyncError> {
        Ok(match self.copy_verified(lock, id, digest, max)? {
            Copied::Staged(staged) => Lookup::Intact(staged),
            Copied::Absent => Lookup::Absent,
            Copied::Wrong(_) => Lookup::Damaged,
        })
    }

    /// A private copy made from the download `tmp`, which must hold the archive `digest` of `id`,
    /// at most `max` bytes. The cache does not change: the bytes of `tmp` are hashed as they are
    /// copied, and `tmp` is removed.
    ///
    /// # Errors
    /// [`SyncError::Store`] when `tmp` cannot be read or holds other bytes, and
    /// [`SyncError::CacheUnreadable`] when the copy cannot be written.
    pub(super) fn stage_download(
        &self,
        lock: &StoreLock,
        id: &PluginId,
        tmp: Download,
        digest: &Digest,
        max: u64,
    ) -> Result<StagedArchive, SyncError> {
        let mut tmp = tmp;
        tmp.as_file_mut()
            .rewind()
            .map_err(|e| SyncError::Store(e.to_string()))?;
        match self.stage_from(lock, id, digest, max, tmp.as_file_mut())? {
            Copied::Staged(staged) => Ok(staged),
            Copied::Wrong(Verdict::Digest(actual)) => {
                Err(SyncError::Store(messages::download_hash(&actual, digest)))
            }
            Copied::Wrong(Verdict::Over) | Copied::Absent => {
                Err(self.unreadable(id, digest, CacheCause::TooLarge { cap: max }))
            }
        }
    }

    /// A private copy of the archive `digest` that the store has just written. A cached file that
    /// is not what was written is an error: the run stops.
    ///
    /// # Errors
    /// [`SyncError::CacheUnreadable`] for a missing, unreadable or oversize file, and
    /// [`SyncError::DigestMismatch`] for other bytes.
    pub(super) fn stage_written(
        &self,
        lock: &StoreLock,
        id: &PluginId,
        digest: &Digest,
        max: u64,
    ) -> Result<StagedArchive, SyncError> {
        match self.copy_verified(lock, id, digest, max)? {
            Copied::Staged(staged) => Ok(staged),
            Copied::Absent => Err(self.unreadable(
                id,
                digest,
                CacheCause::Io {
                    kind: io::ErrorKind::NotFound,
                    os_code: None,
                },
            )),
            Copied::Wrong(Verdict::Over) => {
                Err(self.unreadable(id, digest, CacheCause::TooLarge { cap: max }))
            }
            Copied::Wrong(Verdict::Digest(actual)) => Err(SyncError::DigestMismatch {
                id: id.clone(),
                expected: digest.to_string(),
                actual: actual.to_string(),
                relock: None,
            }),
        }
    }

    fn copy_verified(
        &self,
        lock: &StoreLock,
        id: &PluginId,
        digest: &Digest,
        max: u64,
    ) -> Result<Copied, SyncError> {
        #[cfg(feature = "test-support")]
        let path = self.blob_path(digest);
        let mut file = match self.open_blob(Some(lock), digest) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Copied::Absent),
            Err(e) => return Err(self.unreadable(id, digest, cause_of(&e))),
        };
        let copied = self.stage_from(lock, id, digest, max, &mut file)?;
        #[cfg(feature = "test-support")]
        if matches!(copied, Copied::Staged(_)) {
            self.observe(&path);
        }
        Ok(copied)
    }

    /// Copy at most `max` plus one bytes of `source` to a new staged copy, hashing them as they
    /// are written. The copy is closed before it is returned. A copy that is over `max` or has
    /// another digest is removed.
    fn stage_from(
        &self,
        lock: &StoreLock,
        id: &PluginId,
        digest: &Digest,
        max: u64,
        source: &mut File,
    ) -> Result<Copied, SyncError> {
        let (mut staged, mut out) = self.new_copy(lock, id, digest)?;
        let mut reader = source.take(max.saturating_add(1));
        let mut hasher = Sha256::new();
        let mut read = 0u64;
        let mut buf = vec![0u8; 64 * 1024];
        #[cfg(feature = "test-support")]
        let write_fault = self.staging_fault;
        #[cfg(not(feature = "test-support"))]
        let write_fault = None;
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| self.unreadable(id, digest, CacheCause::io(&e)))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            Self::write_staged(&mut out, &buf[..n], write_fault)
                .map_err(|e| self.unreadable(id, digest, CacheCause::io(&e)))?;
            read += n as u64;
        }
        // The copy is closed here and reopened at install, so no descriptor is held per archive.
        drop(out);
        if read > max {
            return Ok(Copied::Wrong(Verdict::Over));
        }
        let actual = Digest::from_hasher(hasher);
        if actual != *digest {
            return Ok(Copied::Wrong(Verdict::Digest(actual)));
        }
        staged.size = read;
        Ok(Copied::Staged(staged))
    }

    /// Remove the cached blob `digest` that sync found to be wrong, and record the repair. Only
    /// sync calls it: a read-only lookup never deletes. A blob that is already gone is fine; any
    /// other failure to remove it stops the run.
    ///
    /// # Errors
    /// [`SyncError::CacheUnreadable`] when the file cannot be removed.
    pub(super) fn evict_blob(
        &self,
        lock: &StoreLock,
        id: &PluginId,
        digest: &Digest,
    ) -> Result<(), SyncError> {
        match lock.blobs.remove_file(digest.hex()) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(self.unreadable(id, digest, CacheCause::io(&e))),
        }
        if let Ok(mut repaired) = self.repaired.lock() {
            repaired.insert(id.clone());
        }
        Ok(())
    }

    /// Forget the repairs recorded so far. Each sync starts from none.
    pub(super) fn clear_repaired(&self) {
        if let Ok(mut repaired) = self.repaired.lock() {
            repaired.clear();
        }
    }

    /// Whether sync repaired a cached file of `id` since the last call, and clear the record.
    pub(super) fn take_repaired(&self, id: &PluginId) -> bool {
        self.repaired
            .lock()
            .is_ok_and(|mut repaired| repaired.remove(id))
    }

    /// The error of a cached blob that exists but cannot be read.
    pub(super) fn unreadable(
        &self,
        id: &PluginId,
        digest: &Digest,
        cause: CacheCause,
    ) -> SyncError {
        Self::unreadable_at(id, &self.blob_path(digest), cause)
    }

    /// The error of a cached path that cannot be read. The path is redacted here, so no text of
    /// the error, `Debug` included, holds an absolute path.
    pub(super) fn unreadable_at(id: &PluginId, path: &Path, cause: CacheCause) -> SyncError {
        SyncError::CacheUnreadable {
            id: id.clone(),
            path: PathBuf::from(slopvac_fs::display_under_root(path, Path::new("."))),
            cause,
        }
    }

    /// A new download file in the staging area of `lock`.
    pub(super) fn blob_tempfile(lock: &StoreLock) -> Result<Download, SyncError> {
        let failed = |e: io::Error| SyncError::Store(messages::download_file(&e));
        let name = random_name(".download-").map_err(failed)?;
        let file = lock
            .staging
            .open_with(&name, &create_new_options())
            .map_err(failed)?
            .into_std();
        Ok(Download {
            staging: Arc::clone(&lock.staging),
            name,
            file,
        })
    }

    /// A private scratch directory for work that must not outlive the sync
    /// (a git fetch). It sits beside the download files, in the checked store.
    pub(super) fn scratch_dir(&self) -> Result<tempfile::TempDir, SyncError> {
        // `tempfile` 3.27 makes the directory with mode 0777 less the umask, so on Unix it is set to
        // 0700: a umask such as 0177 would leave it without owner search permission.
        let dir = tempfile::Builder::new()
            .prefix("work-")
            .tempdir_in(self.blobs().join(STAGING))
            .map_err(|e| SyncError::Store(messages::scratch_dir(&e)))?;
        #[cfg(unix)]
        crate::extract::set_mode(dir.path(), 0o700)
            .map_err(|e| SyncError::Store(messages::scratch_dir(&e)))?;
        Ok(dir)
    }

    /// Move a finished download into the `blobs` directory of `lock`, after hashing it once more
    /// through its own handle and checking that its staging name still names that file.
    ///
    /// # Errors
    /// [`SyncError::DownloadReplaced`] when the staging name names another file, and
    /// [`SyncError::Store`] when the content is not `digest` or the move fails.
    pub(super) fn commit_blob(
        &self,
        lock: &StoreLock,
        tmp: Download,
        digest: &Digest,
    ) -> Result<PathBuf, SyncError> {
        let mut tmp = tmp;
        let actual = tmp.digest().map_err(|e| SyncError::Store(e.to_string()))?;
        if actual != *digest {
            return Err(SyncError::Store(messages::download_hash(&actual, digest)));
        }
        // The rename moves the name, not the handle, so the name must still be the hashed file.
        if !tmp
            .is_staged()
            .map_err(|e| SyncError::Store(messages::download_store(&e)))?
        {
            return Err(SyncError::DownloadReplaced);
        }
        tmp.staging
            .rename(&tmp.name, &lock.blobs, digest.hex())
            .map_err(|e| SyncError::Store(messages::download_store(&e)))?;
        Ok(self.blob_path(digest))
    }

    pub(super) fn put_blob(
        &self,
        lock: &StoreLock,
        digest: &Digest,
        bytes: &[u8],
    ) -> Result<PathBuf, SyncError> {
        let mut tmp = Self::blob_tempfile(lock)?;
        tmp.as_file_mut()
            .write_all(bytes)
            .map_err(|e| SyncError::Store(messages::download_write(&e)))?;
        self.commit_blob(lock, tmp, digest)
    }

    /// Record that `locked` names `tree`, in the `refs` directory of `lock`: a new file under a
    /// random name, renamed over the record.
    pub(super) fn record(
        lock: &StoreLock,
        locked: &LockDigest,
        tree: &TreeHash,
    ) -> Result<(), SyncError> {
        let failed = |e: &io::Error| SyncError::Store(messages::record_install(e));
        let name = random_name(".tmp-ref-").map_err(|e| failed(&e))?;
        let mut file = lock
            .refs
            .open_with(&name, &create_new_options())
            .map_err(|e| failed(&e))?;
        let written = file
            .write_all(tree.hex().as_bytes())
            .and_then(|()| lock.refs.rename(&name, &lock.refs, &locked.as_str()[7..]));
        if let Err(e) = written {
            let _ = lock.refs.remove_file(&name);
            return Err(failed(&e));
        }
        Ok(())
    }

    /// The tree hash that a record names for a locked digest. `None` means the record is missing,
    /// unreadable, not a regular file or malformed, which this call does not tell apart.
    ///
    /// A record is a hint for sync and status, never an authority (threat model E8): whoever
    /// can write the store can write one. Nothing that grants trust or loads a plugin may take
    /// a hash from it; [`Store::verified_tree`] derives the hash from the lock.
    /// Under `lock` the record is read from its `refs` handle; without one the read walks
    /// handles from the root path.
    fn recorded(&self, lock: Option<&StoreLock>, locked: &LockDigest) -> Option<TreeHash> {
        let name = Path::new(&locked.as_str()[7..]);
        // The handle is checked, not the name: a ref swapped for a FIFO cannot hang the read,
        // and no link in the store is followed.
        let mut text = String::new();
        match lock {
            Some(lock) => crate::extract::open_regular_in(&lock.refs, name),
            None => crate::extract::open_regular_under(&self.root, &Path::new("refs").join(name)),
        }
        .ok()?
        .take(65)
        .read_to_string(&mut text)
        .ok()?;
        if text.len() > 64 {
            return None;
        }
        TreeHash::from_hex(text.trim())
    }

    /// What the store holds for a locked digest, judged against its own record, which is a hint.
    /// Reads the tree again, with the execute bits from `exec`.
    ///
    /// # Errors
    /// [`SyncError::Store`] when the tree cannot be read.
    pub fn inspect_as(
        &self,
        locked: &LockDigest,
        exec: ExecSource,
    ) -> Result<TreeState, SyncError> {
        self.inspect_in(None, locked, exec)
    }

    /// [`Self::inspect_as`] under `lock`: the record and the tree are read through the handles
    /// of the locked root.
    ///
    /// # Errors
    /// As [`Self::inspect_as`].
    pub(super) fn inspect_locked(
        &self,
        lock: &StoreLock,
        locked: &LockDigest,
        exec: ExecSource,
    ) -> Result<TreeState, SyncError> {
        self.inspect_in(Some(lock), locked, exec)
    }

    fn inspect_in(
        &self,
        lock: Option<&StoreLock>,
        locked: &LockDigest,
        exec: ExecSource,
    ) -> Result<TreeState, SyncError> {
        match self.inspect_accepted(lock, locked, exec) {
            Ok((state, _)) => Ok(state),
            // Sync repairs a recorded tree that the walk refuses as it repairs one that changed.
            Err(ExtractError::Refused(_)) => {
                let dir = self
                    .recorded(lock, locked)
                    .map_or_default(|hash| self.tree_dir(&hash));
                Ok(TreeState::Tampered(dir))
            }
            Err(e) => Err(SyncError::Store(e.unescaped())),
        }
    }

    /// [`Self::inspect_as`], and for an intact tree the hash the pass accepted and the manifest as
    /// that same pass read it. A caller that acts on the tree uses these and never reads the
    /// manifest again.
    ///
    /// # Errors
    /// The typed cause of a pass that could not finish. A tree that differs from its record is
    /// [`TreeState::Tampered`], not an error.
    pub(super) fn inspect_accepted(
        &self,
        lock: Option<&StoreLock>,
        locked: &LockDigest,
        exec: ExecSource,
    ) -> Result<(TreeState, Option<Accepted>), ExtractError> {
        let Some(hash) = self.recorded(lock, locked) else {
            return Ok((TreeState::Absent, None));
        };
        let dir = self.tree_dir(&hash);
        let verified = if let Some(lock) = lock {
            match lock.open_tree(&hash) {
                Ok(Some(opened)) => verify_tree_capturing_in(&opened, &dir, &hash, exec),
                Ok(None) => return Ok((TreeState::Absent, None)),
                Err(e) => Err(e),
            }
        } else {
            // Only a tree that is not there is absent: a tree that cannot be inspected is an
            // error.
            if let Err(e) = fs::symlink_metadata(&dir) {
                if e.kind() == io::ErrorKind::NotFound {
                    return Ok((TreeState::Absent, None));
                }
                return Err(inspecting(&dir, e));
            }
            verify_tree_capturing(&dir, &hash, exec)
        };
        #[cfg(feature = "test-support")]
        self.observe(&dir);
        match verified {
            Ok(manifest) => Ok((TreeState::Intact(dir), Some(Accepted { hash, manifest }))),
            Err(ExtractError::Tampered { .. }) => Ok((TreeState::Tampered(dir), None)),
            Err(e) => Err(e),
        }
    }
}

/// The error of a tree that cannot be inspected.
fn inspecting(dir: &Path, source: io::Error) -> ExtractError {
    ExtractError::Io {
        what: TransportText::ExtractInspecting {
            path: dir.display().to_string(),
        }
        .to_string(),
        source,
    }
}

impl StoreLock {
    /// The tree `hash` in the `trees` directory of the locked root, opened through its handle
    /// without following a link, or `None` when there is none.
    ///
    /// # Errors
    /// [`ExtractError::Refused`] when the name is a link or not a directory, which sync repairs
    /// as a tree that changed, and [`ExtractError::Io`] when it cannot be opened.
    pub(super) fn open_tree(&self, hash: &TreeHash) -> Result<Option<Dir>, ExtractError> {
        let name = format!("tree-{}", hash.hex());
        #[cfg(feature = "test-support")]
        if let Some(code) = self.tree_open_fault {
            return Err(inspecting(
                Path::new(&name),
                io::Error::from_raw_os_error(code),
            ));
        }
        match open_dir_at(&self.trees_dir, &name) {
            Ok(dir) => Ok(Some(dir)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => Err(ExtractError::Refused(
                crate::messages::transport::TransportPhrase::ExtractRootType
                    .as_static()
                    .into(),
            )),
            Err(e) => Err(inspecting(Path::new(&name), e)),
        }
    }
}

/// Remove the modified tree `dir`, a tree directory of `store`, through the `trees` handle of
/// `lock`. Returns where it was moved when it was too large to delete.
pub(super) fn evict_tree(
    store: &Store,
    lock: &StoreLock,
    dir: &Path,
) -> Result<Option<PathBuf>, SyncError> {
    let Some(name) = dir.file_name() else {
        return Ok(None);
    };
    #[cfg(feature = "test-support")]
    let fault = store.tree_evict_fault;
    #[cfg(not(feature = "test-support"))]
    let fault = None;
    evict_in(lock.trees_dir(), &store.trees(), name, fault)
        .map_err(|e| SyncError::Store(e.unescaped()))
}

/// `sha256` of everything `f` yields, streamed.
pub(super) fn hash_reader(f: &mut impl Read) -> io::Result<Digest> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(Digest::from_hasher(hasher))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
mod tests {
    use super::*;

    #[test]
    fn evicting_a_blob_that_cannot_be_removed_is_an_error_and_not_a_repair() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let digest = Digest::of(b"x");
        let id: PluginId = "demo".parse().unwrap();
        // A directory with content cannot be unlinked as a file.
        let path = store.blob_path(&digest);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("inner"), b"y").unwrap();

        let lock = store.lock().unwrap();
        let err = store.evict_blob(&lock, &id, &digest).unwrap_err();

        assert!(
            matches!(
                err,
                SyncError::CacheUnreadable {
                    cause: CacheCause::Io { .. },
                    ..
                }
            ),
            "{err:?}"
        );
        assert!(!store.take_repaired(&id), "a failed removal is no repair");
    }

    #[test]
    fn evicting_a_blob_that_is_already_gone_is_a_repair() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let digest = Digest::of(b"x");
        let id: PluginId = "demo".parse().unwrap();

        let lock = store.lock().unwrap();
        store.evict_blob(&lock, &id, &digest).unwrap();

        assert!(store.take_repaired(&id));
    }
}
