//! The private copy of a verified plugin tree that each spawn runs from (threat model P10, P11).
//!
//! The trust gate hashes the store tree in one pass that keeps every file's bytes, and compares
//! the hash with the verified one. The copy holds only those bytes, so a change to the store tree
//! after that pass never reaches the plugin. A change during the pass changes the hash, so the
//! spawn fails with `plugin-hash-mismatch`. A process of the same user can still change the copy before the exec, which
//! residual risk R6 accepts.
//!
//! Layout, under a run directory that the caller names (by default `plugin-runs` in the per-user
//! cache directory):
//!
//! - the run directory: mode 0700, owned by the user. Slopvac refuses one that is a link, not a
//!   directory, owned by another user or open to group or others, and never repairs it.
//! - `<random>/`: one copy, mode 0700. Slopvac fills it under a name that starts with a dot, and
//!   renames it to `<random>` once it is complete and locked.
//! - `<random>/lock`: mode 0600. The run holds an exclusive lock on it while the copy is in use.
//! - `<random>/tree/`: the copy, with directories 0700, files 0400 and executables 0500.
//!
//! [`RunCopy`] removes its copy when it drops. A copy that a killed run left keeps a lock that no
//! process holds, so the next copy made in the same run directory removes it first.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{File, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use cap_fs_ext::DirExt;
use cap_std::ambient_authority;
use cap_std::fs::{Dir, MetadataExt, OpenOptions, OpenOptionsExt, Permissions};
use slopvac_fs::{WriteOptions, write_atomic};

use crate::extract;
use crate::messages::trust::TrustPhrase;

/// The name of the run directory in the per-user cache directory.
pub(crate) const RUN_DIR: &str = "plugin-runs";

/// The guard file of one copy.
const LOCK: &str = "lock";

/// The directory of one copy that holds the tree.
const TREE: &str = "tree";

/// The prefix of a copy that is still being made. The sweep leaves such names alone.
const STAGING_PREFIX: &str = ".new-";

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

/// The kind of a `slopvac-fs` failure, which is all of it that names no path.
fn fs_kind(e: &slopvac_fs::Error) -> io::ErrorKind {
    std::error::Error::source(e)
        .and_then(|s| s.downcast_ref::<io::Error>())
        .map_or(io::ErrorKind::Other, io::Error::kind)
}

/// One private copy of a verified tree. Dropping it removes the copy.
#[derive(Debug)]
pub(crate) struct RunCopy {
    /// `<run dir>/<random>`.
    dir: PathBuf,
    /// `<run dir>/<random>/tree`.
    tree: PathBuf,
    /// The guard file, locked while the copy is in use. Close-on-exec, so no plugin holds it.
    _lock: File,
}

impl RunCopy {
    /// Write `files`, the bytes that a verifying hash pass read by relative path, as a new copy
    /// in `run_dir`. The files that the tree's executable list names get mode 0500.
    ///
    /// # Errors
    /// A [`CopyFailure`] for an unsafe run directory or a failed write. A copy made in part is
    /// removed.
    pub(crate) fn make(
        run_dir: &Path,
        files: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Self, CopyFailure> {
        let runs = open_run_dir(run_dir)?;
        sweep(&runs, run_dir);
        let name = random_name()?;
        let staged = format!("{STAGING_PREFIX}{name}");
        let failed = |e: io::Error| copy_failed(e.kind());
        runs.create_dir(&staged).map_err(failed)?;
        let mut copy = Staged {
            runs: &runs,
            name: staged,
            done: false,
            run_dir,
        };
        let lock = copy.fill(files)?;
        runs.rename(&copy.name, &runs, &name).map_err(failed)?;
        copy.done = true;
        let dir = run_dir.join(&name);
        Ok(Self {
            tree: dir.join(TREE),
            dir,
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
        // Best effort: a copy that stays behind keeps a free lock, so the next copy removes it.
        let _ = extract::evict(&self.dir);
    }
}

/// A copy under its staging name. Dropping it removes the copy, unless `done` is set.
struct Staged<'a> {
    runs: &'a Dir,
    name: String,
    done: bool,
    run_dir: &'a Path,
}

impl Staged<'_> {
    /// Lock the copy and write the tree into it. Returns the locked guard file.
    fn fill(&mut self, files: &BTreeMap<String, Vec<u8>>) -> Result<File, CopyFailure> {
        let failed = |e: io::Error| copy_failed(e.kind());
        self.runs
            .set_permissions(&self.name, mode(0o700))
            .map_err(failed)?;
        let copy = self.runs.open_dir_nofollow(&self.name).map_err(failed)?;
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true).mode(0o600);
        let lock = copy.open_with(LOCK, &opts).map_err(failed)?.into_std();
        lock.try_lock().map_err(|e| match e {
            TryLockError::WouldBlock => copy_failed(io::ErrorKind::WouldBlock),
            TryLockError::Error(e) => copy_failed(e.kind()),
        })?;
        copy.create_dir(TREE).map_err(failed)?;
        let tree = copy.open_dir_nofollow(TREE).map_err(failed)?;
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
            tree.set_permissions(d, mode(0o700)).map_err(failed)?;
        }
        copy.set_permissions(TREE, mode(0o700)).map_err(failed)?;
        Ok(lock)
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        if !self.done {
            // Best effort: the failure that stopped the copy is the one to report.
            let _ = extract::evict(&self.run_dir.join(&self.name));
        }
    }
}

fn mode(bits: u32) -> Permissions {
    Permissions::from_std(std::fs::Permissions::from_mode(bits))
}

/// Create the run directory if it is absent, and open it. The directory above it is the
/// caller's choice, so a link there is followed. The run directory itself is checked on the open
/// handle: it must be a directory, not a link, owned by the user and closed to group and others.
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
    Ok(runs)
}

/// Remove the copies whose lock no process holds, because the run that made them has ended. A
/// copy whose lock is held belongs to a live run and stays, and so does an entry with no lock
/// file or a staging name. Failures are skipped: the sweep only reclaims space.
fn sweep(runs: &Dir, run_dir: &Path) {
    let Ok(entries) = runs.entries() else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        if ended(runs, &name) {
            let _ = extract::evict(&run_dir.join(&name));
        }
    }
}

/// Whether the copy `name` has a lock file that this call could lock.
fn ended(runs: &Dir, name: &OsStr) -> bool {
    let Ok(copy) = runs.open_dir_nofollow(name) else {
        return false;
    };
    let mut opts = OpenOptions::new();
    opts.read(true);
    let Ok(lock) = copy.open_with(LOCK, &opts) else {
        return false;
    };
    lock.into_std().try_lock().is_ok()
}

/// A name for a new copy: 128 random bits in hex.
fn random_name() -> Result<String, CopyFailure> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| copy_failed(io::ErrorKind::Other))?;
    Ok(extract::hex(&bytes))
}
