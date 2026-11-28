//! The private copy of a verified plugin tree that each spawn runs from (threat model P10, P11).
//!
//! The trust gate hashes the store tree in one pass that keeps every file's bytes, and compares
//! the hash with the verified one. The copy holds only those bytes, so a change to the store tree
//! after that pass never reaches the plugin. A change during the pass changes the hash, so the
//! spawn fails with `plugin-hash-mismatch`. A process of the same user can still change the copy
//! before the exec, which residual risk R6 accepts.
//!
//! Layout, under a run directory that the caller names (by default `plugin-runs` in the per-user
//! cache directory):
//!
//! - the run directory: mode 0700, owned by the user. Slopvac refuses one that is a link, not a
//!   directory, owned by another user or open to group or others, and never repairs it. It also
//!   refuses one with an ancestor that another user could rename (`trusted_path`).
//! - `<random>/`: one copy, mode 0700. Slopvac fills it under a name that starts with `.new-`,
//!   and renames it to `<random>` once it is complete and locked.
//! - `<random>/lock`: mode 0600. The run holds an exclusive lock on it while the copy is in use.
//! - `<random>/tree/`: the copy, with directories 0700, files 0400 and executables 0500.
//!
//! Every removal goes through the run directory handle that the copy was made in, and through a
//! handle on the copy itself. It never follows a link: a link is unlinked, and a directory is
//! removed only while its name still leads to the directory that was emptied. A renamed ancestor
//! therefore cannot redirect a removal outside the run directory. The lock goes last, so a copy
//! whose tree could not be emptied keeps its lock, and a later sweep tries again. A copy whose
//! name no longer leads to it, or that is past the bounds of a tree, stays until the user deletes
//! it, which residual risk R6 accepts. Each failed removal logs a warning with the operation and
//! the failure, and no path.
//!
//! [`RunCopy`] removes its copy when it drops. Before each new copy, a sweep removes the copies
//! whose lock it can take, because the run that held the lock has ended. It keeps the lock until
//! the copy is gone. It also removes a staging directory with no lock file once that directory
//! is older than [`STALE_STAGING`]: the lock file is created right after the directory, so only
//! a run that died between those two steps leaves such a directory. It leaves everything else,
//! including a copy whose lock is not a regular file.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{File, TryLockError};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, Metadata, MetadataExt, OpenOptions, OpenOptionsExt};
use rustix::fs::{Mode, OFlags, fchmod};
use slopvac_fs::{WriteOptions, write_atomic};

use crate::extract::{self, MAX_TREE_DEPTH, MAX_TREE_NODES};
use crate::messages::trust::TrustPhrase;
use crate::trusted_path::owned_by_root_or_me;

/// The name of the run directory in the per-user cache directory.
pub(crate) const RUN_DIR: &str = "plugin-runs";

/// The guard file of one copy.
const LOCK: &str = "lock";

/// The directory of one copy that holds the tree.
const TREE: &str = "tree";

/// The prefix of a copy that is still being filled.
const STAGING_PREFIX: &str = ".new-";

/// The age after which a staging directory with no lock file belongs to a run that died before
/// it created the lock. A live run creates the lock right after the directory.
const STALE_STAGING: Duration = Duration::from_secs(600);

/// Why a copy could not be made: the operation and its cause. Neither names a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CopyFailure {
    /// The operation that failed.
    pub(crate) what: TrustPhrase,
    /// Why it failed.
    pub(crate) cause: Cause,
}

/// The cause of a [`CopyFailure`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cause {
    /// The run directory is unsafe to use, for the reason this phrase gives.
    Refused(TrustPhrase),
    /// A file system call failed with this kind.
    Io(io::ErrorKind),
}

fn run_dir_failed(cause: Cause) -> CopyFailure {
    CopyFailure {
        what: TrustPhrase::RunDir,
        cause,
    }
}

fn copy_failed(kind: io::ErrorKind) -> CopyFailure {
    CopyFailure {
        what: TrustPhrase::CopyTree,
        cause: Cause::Io(kind),
    }
}

fn failed_io(e: &io::Error) -> CopyFailure {
    copy_failed(e.kind())
}

/// The kind of a `slopvac-fs` failure, which is all of it that names no path.
fn fs_kind(e: &slopvac_fs::Error) -> io::ErrorKind {
    std::error::Error::source(e)
        .and_then(|s| s.downcast_ref::<io::Error>())
        .map_or(io::ErrorKind::Other, io::Error::kind)
}

/// The device and inode of an entry.
type Identity = (u64, u64);

fn identity(meta: &Metadata) -> Identity {
    (meta.dev(), meta.ino())
}

/// Why a removal stopped. Nothing here names a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoveFailure {
    /// A file system call failed with this kind.
    Io(io::ErrorKind),
    /// The copy is past the node or depth bound of a tree, so it was kept.
    OverBound,
    /// The copy's name no longer leads to the copy, so its directory was kept.
    Moved,
}

impl From<io::Error> for RemoveFailure {
    fn from(e: io::Error) -> Self {
        Self::Io(e.kind())
    }
}

/// One private copy of a verified tree. Dropping it removes the copy.
#[derive(Debug)]
pub(crate) struct RunCopy {
    /// The run directory that the copy was made in.
    runs: Dir,
    /// The copy's name in `runs`.
    name: String,
    /// The copy itself.
    copy: Dir,
    /// The copy's device and inode.
    id: Identity,
    /// `<run dir>/<name>/tree`, which the spawn uses.
    tree: PathBuf,
    /// The guard file, locked while the copy is in use. Close-on-exec, so no plugin holds it.
    _lock: File,
}

impl RunCopy {
    /// Write `files`, the bytes that a verifying hash pass read by relative path, as a new copy
    /// in `run_dir`, which must be absolute. The files that the tree's executable list names get
    /// mode 0500.
    ///
    /// # Errors
    /// A [`CopyFailure`] for an unsafe run directory or a failed write. A copy made in part is
    /// removed.
    pub(crate) fn make(
        run_dir: &Path,
        files: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Self, CopyFailure> {
        let runs = open_run_dir(run_dir)?;
        sweep(&runs);
        let name = random_name()?;
        let staged = format!("{STAGING_PREFIX}{name}");
        runs.create_dir(&staged).map_err(|e| failed_io(&e))?;
        let copy = runs.open_dir_nofollow(&staged).map_err(|e| failed_io(&e))?;
        let id = copy
            .dir_metadata()
            .map(|m| identity(&m))
            .map_err(|e| failed_io(&e))?;
        let filled = fill(&copy, files).and_then(|lock| {
            runs.rename(&staged, &runs, &name)
                .map_err(|e| failed_io(&e))?;
            Ok(lock)
        });
        let lock = match filled {
            Ok(lock) => lock,
            Err(e) => {
                // The failure that stopped the copy is the one to return.
                report(
                    Op::Abort,
                    remove_copy(&runs, OsStr::new(&staged), &copy, id),
                );
                return Err(e);
            }
        };
        Ok(Self {
            tree: run_dir.join(&name).join(TREE),
            runs,
            name,
            copy,
            id,
            _lock: lock,
        })
    }

    /// The copied tree, which is the plugin's working directory.
    pub(crate) fn tree(&self) -> &Path {
        &self.tree
    }
}

impl Drop for RunCopy {
    fn drop(&mut self) {
        report(
            Op::Drop,
            remove_copy(&self.runs, OsStr::new(&self.name), &self.copy, self.id),
        );
    }
}

/// Set `bits` on the directory `dir`, through a handle on it. A `Dir` may hold a path-only
/// descriptor, which cannot change modes, so the directory is opened again for reading.
fn set_mode(dir: &Dir, bits: u32) -> io::Result<()> {
    let opened = dir.open(".")?;
    fchmod(&opened, Mode::from_raw_mode(bits)).map_err(io::Error::from)
}

/// Lock the new copy and write the tree into it. Returns the locked guard file.
fn fill(copy: &Dir, files: &BTreeMap<String, Vec<u8>>) -> Result<File, CopyFailure> {
    let failed = |e: io::Error| failed_io(&e);
    set_mode(copy, 0o700).map_err(failed)?;
    let mut opts = OpenOptions::new();
    opts.write(true)
        .create_new(true)
        .mode(0o600)
        .follow(FollowSymlinks::No);
    let lock = copy.open_with(LOCK, &opts).map_err(failed)?.into_std();
    lock.try_lock().map_err(|e| match e {
        TryLockError::WouldBlock => copy_failed(io::ErrorKind::WouldBlock),
        TryLockError::Error(e) => failed_io(&e),
    })?;
    copy.create_dir(TREE).map_err(failed)?;
    let tree = copy.open_dir_nofollow(TREE).map_err(failed)?;
    set_mode(&tree, 0o700).map_err(failed)?;
    let executable = extract::listed_executables(files);
    let mut dirs = BTreeSet::new();
    for (name, bytes) in files {
        let file_mode = if executable.contains(name.as_str()) {
            0o500
        } else {
            0o400
        };
        let rel = Path::new(name);
        let opts = WriteOptions::new()
            .forced_mode(file_mode)
            .create_parents(true);
        write_atomic(&tree, rel, bytes, opts).map_err(|e| copy_failed(fs_kind(&e)))?;
        dirs.extend(
            rel.ancestors()
                .skip(1)
                .filter(|a| !a.as_os_str().is_empty()),
        );
    }
    for d in dirs {
        let sub = tree.open_dir_nofollow(d).map_err(failed)?;
        set_mode(&sub, 0o700).map_err(failed)?;
    }
    Ok(lock)
}

/// Create the run directory if it is absent, and open it. The directory above it is the
/// caller's choice, so a link there is followed. The checks run on the open handle: the run
/// directory must be a directory, not a link, owned by the user and closed to group and others,
/// and no ancestor may be one that another user could rename.
fn open_run_dir(run_dir: &Path) -> Result<Dir, CopyFailure> {
    let failed = |e: io::Error| run_dir_failed(Cause::Io(e.kind()));
    let (Some(parent), Some(name)) = (run_dir.parent(), run_dir.file_name()) else {
        return Err(run_dir_failed(Cause::Io(io::ErrorKind::InvalidInput)));
    };
    std::fs::create_dir_all(parent).map_err(failed)?;
    match std::fs::DirBuilder::new().mode(0o700).create(run_dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(failed(e)),
    }
    let above = Dir::open_ambient_dir(parent, ambient_authority()).map_err(failed)?;
    let refused = |why| run_dir_failed(Cause::Refused(why));
    let runs = match above.open_dir_nofollow(name) {
        Ok(d) => d,
        Err(e) => {
            return Err(match above.symlink_metadata(name) {
                Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
                    refused(TrustPhrase::RunDirLink)
                }
                _ => failed(e),
            });
        }
    };
    let meta = runs.dir_metadata().map_err(failed)?;
    if !meta.is_dir() {
        return Err(refused(TrustPhrase::RunDirLink));
    }
    if meta.uid() != rustix::process::getuid().as_raw() {
        return Err(refused(TrustPhrase::RunDirOwner));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(refused(TrustPhrase::RunDirMode));
    }
    let canonical = std::fs::canonicalize(run_dir).map_err(failed)?;
    if !owned_by_root_or_me(&canonical) {
        return Err(refused(TrustPhrase::RunDirAncestor));
    }
    Ok(runs)
}

/// What stands at a copy's lock file.
enum Lock {
    /// No entry.
    Absent,
    /// A regular file, open.
    File(File),
    /// Anything else: a link, a pipe, a directory, or an entry that cannot be opened.
    Other,
}

/// Open the lock file of `copy` without following a link and without blocking on a pipe.
fn lock_of(copy: &Dir) -> Lock {
    match copy.symlink_metadata(LOCK) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Lock::Absent,
        Ok(m) if m.is_file() => {}
        _ => return Lock::Other,
    }
    let mut opts = OpenOptions::new();
    opts.read(true).follow(FollowSymlinks::No);
    let nonblock = i32::try_from(OFlags::NONBLOCK.bits()).unwrap_or_default();
    opts.custom_flags(nonblock);
    match copy.open_with(LOCK, &opts) {
        Ok(f) if f.metadata().is_ok_and(|m| m.is_file()) => Lock::File(f.into_std()),
        _ => Lock::Other,
    }
}

/// Remove the copies whose run has ended (see the module documentation for the rule). A link in
/// place of a copy is unlinked. Failures are skipped: the sweep only reclaims space.
fn sweep(runs: &Dir) {
    let Ok(entries) = runs.entries() else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Ok(ty) = entry.file_type() else {
            continue;
        };
        if ty.is_symlink() {
            // Best effort: the sweep only reclaims space.
            let _ = runs.remove_file(&name);
            continue;
        }
        if !ty.is_dir() {
            continue;
        }
        let Ok(copy) = runs.open_dir_nofollow(&name) else {
            continue;
        };
        let Ok(meta) = copy.dir_metadata() else {
            continue;
        };
        let id = identity(&meta);
        match lock_of(&copy) {
            Lock::File(lock) => {
                if lock.try_lock().is_ok() {
                    report(Op::Sweep, remove_copy(runs, &name, &copy, id));
                }
                drop(lock);
            }
            Lock::Absent if is_stale_staging(&name, &meta) => {
                report(Op::Sweep, remove_copy(runs, &name, &copy, id));
            }
            Lock::Absent | Lock::Other => {}
        }
    }
}

/// Whether `name` is a staging directory that no live run can still be creating.
fn is_stale_staging(name: &OsStr, meta: &Metadata) -> bool {
    name.to_string_lossy().starts_with(STAGING_PREFIX)
        && meta.modified().is_ok_and(|t| {
            SystemTime::now()
                .duration_since(t.into_std())
                .is_ok_and(|age| age >= STALE_STAGING)
        })
}

/// The removal that failed, as the cleanup warning names it.
#[derive(Debug, Clone, Copy)]
enum Op {
    /// A copy at the end of its run.
    Drop,
    /// A copy of an ended run, or a stale staging directory.
    Sweep,
    /// A copy made in part.
    Abort,
}

impl Op {
    fn as_str(self) -> &'static str {
        match self {
            Self::Drop => "drop",
            Self::Sweep => "sweep",
            Self::Abort => "abort",
        }
    }
}

/// Log a failed removal as a warning with its operation and failure. Neither names a path.
fn report(op: Op, removed: Result<(), RemoveFailure>) {
    if let Err(failure) = removed {
        tracing::warn!(
            op = op.as_str(),
            failure = ?failure,
            "{}",
            TrustPhrase::RunCopyCleanupFailed.as_static()
        );
    }
}

/// Remove the copy `copy`, named `name` in `runs` with identity `id`. The contents go through
/// the handle on the copy, the lock last, and the copy's own entry goes only while `name` still
/// leads to it. A link at `name` is unlinked.
fn remove_copy(runs: &Dir, name: &OsStr, copy: &Dir, id: Identity) -> Result<(), RemoveFailure> {
    // The tree's own bound, plus the copy's `lock` and `tree` entries.
    let mut budget = MAX_TREE_NODES + 2;
    // The break: the lock goes first, before the tree is empty.
    match copy.remove_file(LOCK) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    empty(copy, &mut budget, 0, Some(OsStr::new(LOCK)))?;
    let meta = runs.symlink_metadata(name)?;
    if meta.file_type().is_symlink() {
        runs.remove_file(name)?;
        return Err(RemoveFailure::Moved);
    }
    if !meta.is_dir() || identity(&meta) != id {
        return Err(RemoveFailure::Moved);
    }
    runs.remove_dir(name)?;
    Ok(())
}

/// Remove everything in `dir` except `keep` through its handle, never following a link, charging
/// each entry to `budget`. `depth` is the depth of `dir` below the copy.
fn empty(
    dir: &Dir,
    budget: &mut usize,
    depth: usize,
    keep: Option<&OsStr>,
) -> Result<(), RemoveFailure> {
    for entry in dir.entries()? {
        let entry = entry?;
        *budget = budget.checked_sub(1).ok_or(RemoveFailure::OverBound)?;
        let name = entry.file_name();
        if keep == Some(name.as_os_str()) {
            continue;
        }
        if !entry.file_type()?.is_dir() {
            dir.remove_file(&name)?;
            continue;
        }
        // The copy holds `tree`, and the tree holds at most the bound's depth below it.
        if depth > MAX_TREE_DEPTH {
            return Err(RemoveFailure::OverBound);
        }
        let Ok(sub) = dir.open_dir_nofollow(&name) else {
            // The entry changed since it was listed. Only something that is not a directory is
            // unlinked.
            if dir.symlink_metadata(&name).is_ok_and(|m| !m.is_dir()) {
                dir.remove_file(&name)?;
                continue;
            }
            return Err(RemoveFailure::Moved);
        };
        let sub_id = identity(&sub.dir_metadata()?);
        empty(&sub, budget, depth + 1, None)?;
        let meta = dir.symlink_metadata(&name)?;
        if meta.file_type().is_symlink() {
            dir.remove_file(&name)?;
        } else if meta.is_dir() && identity(&meta) == sub_id {
            dir.remove_dir(&name)?;
        } else {
            return Err(RemoveFailure::Moved);
        }
    }
    Ok(())
}

/// A name for a new copy: 128 random bits in hex.
fn random_name() -> Result<String, CopyFailure> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| copy_failed(io::ErrorKind::Other))?;
    Ok(extract::hex(&bytes))
}
