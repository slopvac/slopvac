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
//!   refuses one with an ancestor that another user could rename. On macOS that includes an
//!   ancestor whose access control list (ACL) cannot be read or has an `allow` entry with a
//!   write-like right. The trust gate resolves the path once, when it is built, so a link that exists then keeps working. Each spawn walks
//!   that path from the root through directory handles, without following a link, and checks
//!   each directory's owner and mode. A link the walk meets appeared later, so the run directory
//!   is refused. Every path a spawn uses is built from the walked path.
//! - `.run-lock`: the run directory's guard, a regular file of mode 0600. A run directory whose
//!   guard is a link or not a regular file is refused.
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
//! the copy is gone. A creator holds the guard's lock from the moment it creates its staging
//! directory until the copy has its final name, or until a copy made in part is removed, and the
//! sweep runs under the same lock. So the sweep also removes a staging directory with no lock
//! file, because only a run that died leaves one. Creators in one run directory therefore wait
//! for each other while a tree is copied. The sweep also removes an empty directory with no
//! lock under a name that a run issues for a final copy, 32 lowercase hex digits: cleanup removes
//! the lock last, so that is a copy whose own final removal failed. It leaves the guard and
//! everything else, including an empty directory under any other name, a directory that holds
//! anything and a copy whose lock is not a regular file.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Component, Path, PathBuf};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, Metadata, MetadataExt, OpenOptions, OpenOptionsExt};
use rustix::fs::{Mode, OFlags, RawMode, fchmod};
use slopvac_fs::{WriteOptions, write_atomic};

use crate::extract::{self, MAX_TREE_DEPTH, MAX_TREE_NODES};
use crate::messages::trust::TrustPhrase;

/// The name of the run directory in the per-user cache directory.
pub(crate) const RUN_DIR: &str = "plugin-runs";

/// The guard file of one copy.
const LOCK: &str = "lock";

/// The guard file of the run directory, whose lock creators and the sweep take.
const GUARD: &str = ".run-lock";

/// The directory of one copy that holds the tree.
const TREE: &str = "tree";

/// The prefix of a copy that is still being filled.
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
    /// The per-user cache directory needs the home directory, which is not known.
    NoHome,
    /// This variable, which names the per-user cache directory, is not valid UTF-8.
    NotUtf8Env(&'static str),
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
    /// in `run_dir`, a path from [`resolve_run_dir`]. The files in `executable` get mode 0500: for an
    /// archive or OCI tree, those that its `.slopvac-exec` list names; for a git or directory tree,
    /// those whose source has the owner-execute bit, and the sidecar is optional.
    ///
    /// # Errors
    /// A [`CopyFailure`] for an unsafe run directory or a failed write. A copy made in part is
    /// removed.
    pub(crate) fn make(
        run_dir: &Path,
        files: &BTreeMap<String, Vec<u8>>,
        executable: &HashSet<String>,
    ) -> Result<Self, CopyFailure> {
        let runs = open_run_dir(run_dir)?;
        let name = random_name()?;
        let staged = format!("{STAGING_PREFIX}{name}");
        // Held through the rename, or through the removal of a copy made in part, so the sweep
        // never decides on a staging copy that this run still changes.
        let held = lock_run_dir(&runs)?;
        sweep(&runs);
        runs.create_dir(&staged).map_err(|e| failed_io(&e))?;
        let copy = runs.open_dir_nofollow(&staged).map_err(|e| failed_io(&e))?;
        let id = copy
            .dir_metadata()
            .map(|m| identity(&m))
            .map_err(|e| failed_io(&e))?;
        let made = start_copy(&copy).and_then(|lock| {
            fill(&copy, files, executable)?;
            runs.rename(&staged, &runs, &name)
                .map_err(|e| failed_io(&e))?;
            Ok(lock)
        });
        let lock = match made {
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
        drop(held);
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
pub(crate) fn set_mode(dir: &Dir, bits: RawMode) -> io::Result<()> {
    let opened = dir.open(".")?;
    fchmod(&opened, Mode::from_raw_mode(bits)).map_err(io::Error::from)
}

/// Take the lock of the run directory's guard, creating the guard if it is absent. The guard is
/// opened for writing, which an exclusive lock on a network file system needs, and without
/// following a link or blocking on a pipe. Waits until the lock is free.
fn lock_run_dir(runs: &Dir) -> Result<File, CopyFailure> {
    let failed = |e: io::Error| run_dir_failed(Cause::Io(e.kind()));
    let not_regular = || run_dir_failed(Cause::Refused(TrustPhrase::RunDirLink));
    let mut opts = OpenOptions::new();
    opts.read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .follow(FollowSymlinks::No);
    opts.custom_flags(i32::try_from(OFlags::NONBLOCK.bits()).unwrap_or_default());
    let guard = match runs.open_with(GUARD, &opts) {
        Ok(guard) => guard.into_std(),
        Err(e) => {
            return Err(match runs.symlink_metadata(GUARD) {
                Ok(m) if !m.is_file() => not_regular(),
                _ => failed(e),
            });
        }
    };
    if !guard.metadata().map_err(failed)?.is_file() {
        return Err(not_regular());
    }
    guard.lock().map_err(failed)?;
    Ok(guard)
}

/// Close the new copy to group and others, and create and lock its guard file.
fn start_copy(copy: &Dir) -> Result<File, CopyFailure> {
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
    Ok(lock)
}

/// Write the tree into the new copy.
fn fill(
    copy: &Dir,
    files: &BTreeMap<String, Vec<u8>>,
    executable: &HashSet<String>,
) -> Result<(), CopyFailure> {
    let failed = |e: io::Error| failed_io(&e);
    copy.create_dir(TREE).map_err(failed)?;
    let tree = copy.open_dir_nofollow(TREE).map_err(failed)?;
    set_mode(&tree, 0o700).map_err(failed)?;
    let mut dirs = BTreeSet::new();
    for (name, bytes) in files {
        let is_executable = executable.contains(name);
        let file_mode = if is_executable { 0o500 } else { 0o400 };
        let rel = Path::new(name);
        let opts = WriteOptions::new()
            .forced_mode(file_mode)
            .create_parents(true);
        // The plugin may run this file, so no spawn of this process may copy its descriptor
        // while it is open for writing. `write_atomic` has closed it when it returns.
        let fenced = is_executable.then(slopvac_fs::fork_fence::writing);
        write_atomic(&tree, rel, bytes, opts).map_err(|e| copy_failed(fs_kind(&e)))?;
        drop(fenced);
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
    Ok(())
}

/// `run_dir` with the part above it that exists resolved, so a link that exists now keeps
/// working. The run directory's own name is kept, so a link there is refused at the open. The
/// trust gate resolves its run directory once, when it is built.
///
/// # Errors
/// The kind of a failure other than a missing directory, or `InvalidInput` for a path with no
/// parent or no name.
pub(crate) fn resolve_run_dir(run_dir: &Path) -> Result<PathBuf, Cause> {
    let (Some(above), Some(own)) = (run_dir.parent(), run_dir.file_name()) else {
        return Err(Cause::Io(io::ErrorKind::InvalidInput));
    };
    let mut missing = vec![own];
    let mut existing = above;
    loop {
        match std::fs::canonicalize(existing) {
            Ok(mut path) => {
                path.extend(missing.iter().rev());
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else {
                    return Err(Cause::Io(e.kind()));
                };
                missing.push(name);
                existing = parent;
            }
            Err(e) => return Err(Cause::Io(e.kind())),
        }
    }
}

/// Open `run_dir`, a path from [`resolve_run_dir`], one directory at a time from the root,
/// without following a link. A link the walk meets appeared after the path was resolved, so the
/// run directory is refused. Each directory above the run directory must be owned by root or the
/// user and closed to writes by group and others, except a sticky directory that root owns. A
/// missing directory is created through the one above it with mode 0700 (less the umask) and
/// checked the same way. The run directory itself is created the same way if it is absent, and
/// must be a directory owned by the user and closed to group and others.
fn open_run_dir(run_dir: &Path) -> Result<Dir, CopyFailure> {
    let failed = |e: io::Error| run_dir_failed(Cause::Io(e.kind()));
    let refused = |why| run_dir_failed(Cause::Refused(why));
    let invalid = || run_dir_failed(Cause::Io(io::ErrorKind::InvalidInput));
    if !run_dir.is_absolute() {
        return Err(invalid());
    }
    let mut names = Vec::new();
    for part in run_dir.components() {
        match part {
            Component::RootDir => {}
            Component::Normal(name) => names.push(name),
            _ => return Err(invalid()),
        }
    }
    let Some((own, above)) = names.split_last() else {
        return Err(invalid());
    };
    let mut dir = Dir::open_ambient_dir("/", ambient_authority()).map_err(failed)?;
    check_above(&dir)?;
    for name in above {
        dir = open_child(&dir, name, 0o700)?;
        check_above(&dir)?;
    }
    let runs = open_child(&dir, own, 0o700)?;
    let meta = runs.dir_metadata().map_err(failed)?;
    if meta.uid() != rustix::process::getuid().as_raw() {
        return Err(refused(TrustPhrase::RunDirOwner));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(refused(TrustPhrase::RunDirMode));
    }
    Ok(runs)
}

/// Open the directory `name` in `dir` without following a link, after creating it with `mode`
/// (less the umask) if it is absent. A link or anything other than a directory is refused.
fn open_child(dir: &Dir, name: &OsStr, mode: RawMode) -> Result<Dir, CopyFailure> {
    let failed = |e: io::Error| run_dir_failed(Cause::Io(e.kind()));
    let open = || match dir.open_dir_nofollow(name) {
        Ok(child) => Ok(child),
        Err(e) => Err(match dir.symlink_metadata(name) {
            Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
                run_dir_failed(Cause::Refused(TrustPhrase::RunDirLink))
            }
            _ => failed(e),
        }),
    };
    if dir
        .symlink_metadata(name)
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    {
        match rustix::fs::mkdirat(dir, name, Mode::from_raw_mode(mode)) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => {}
            Err(e) => return Err(failed(e.into())),
        }
    }
    open()
}

/// Whether the ACL of an ancestor passes: it could be read, and no `allow` entry holds a
/// write-like right. A `deny` entry and a read-only `allow` pass, so the `everyone deny delete`
/// entry of a macOS home directory does not refuse. An inherited entry counts like a direct one.
fn acl_passes(entries: &io::Result<Vec<slopvac_fs::acl::AclEntry>>) -> bool {
    match entries {
        Ok(all) => !all.iter().any(slopvac_fs::acl::grants_write),
        Err(e) => {
            // The event names the operation and the failure kind, and no path; the refusal that
            // follows keeps the ancestor phrase, which a failed lookup shares with a writable
            // ancestor.
            tracing::debug!(
                operation = "acl_lookup",
                kind = ?e.kind(),
                "{}",
                TrustPhrase::RunDirAncestor.as_static()
            );
            false
        }
    }
}

/// Refuse a directory above the run directory that another user could rename an entry in: one
/// owned by a user other than root or the current one, or open to writes by group or others
/// unless it is sticky and root owns it, or, on macOS, one whose ACL lookup fails or has an
/// `allow` entry with a write-like right. The ACL is read through the held handle, so a rename
/// of the ancestor cannot make the check read another directory.
fn check_above(dir: &Dir) -> Result<(), CopyFailure> {
    let meta = dir
        .dir_metadata()
        .map_err(|e| run_dir_failed(Cause::Io(e.kind())))?;
    let owner_ok = meta.uid() == 0 || meta.uid() == rustix::process::getuid().as_raw();
    let sticky_root = meta.uid() == 0 && meta.mode() & 0o1000 != 0;
    if owner_ok
        && (sticky_root || meta.mode() & 0o022 == 0)
        && acl_passes(&slopvac_fs::acl::entries(dir))
    {
        Ok(())
    } else {
        Err(run_dir_failed(Cause::Refused(TrustPhrase::RunDirAncestor)))
    }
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
        if name == GUARD {
            continue;
        }
        let Ok(ty) = entry.file_type() else {
            continue;
        };
        if ty.is_symlink() {
            report(
                Op::Sweep,
                runs.remove_file(&name).map_err(RemoveFailure::from),
            );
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
        sweep_copy(runs, &name, &copy, identity(&meta));
    }
}

/// Remove the copy `copy`, named `name` in `runs` with identity `id`, when its run has ended.
fn sweep_copy(runs: &Dir, name: &OsStr, copy: &Dir, id: Identity) {
    match lock_of(copy) {
        Lock::File(lock) => {
            if lock.try_lock().is_ok() {
                report(Op::Sweep, remove_copy(runs, name, copy, id));
            }
            drop(lock);
        }
        Lock::Absent if is_staging(name) => {
            report(Op::Sweep, remove_copy(runs, name, copy, id));
        }
        // A copy emptied by a removal whose last step failed: only an empty directory under a
        // name that `random_name` issues goes, and `remove_dir` fails on one that holds anything.
        Lock::Absent if is_copy_name(name) => remove_emptied(runs, name, id),
        Lock::Absent | Lock::Other => {}
    }
}

/// Remove the directory `name` in `runs`, a copy with identity `id` and no lock, when it is
/// still that directory and empty. `remove_dir` removes no directory that holds anything.
fn remove_emptied(runs: &Dir, name: &OsStr, id: Identity) {
    if !copy_still_named(runs, name, id) {
        return;
    }
    match runs.remove_dir(name) {
        // Something else's directory: kept, and no failure to report.
        Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => {}
        removed => report(Op::Sweep, removed.map_err(RemoveFailure::from)),
    }
}

/// Whether `name` in `runs` is still the directory with identity `id`, not a link or a
/// replacement.
fn copy_still_named(runs: &Dir, name: &OsStr, id: Identity) -> bool {
    runs.symlink_metadata(name)
        .is_ok_and(|m| m.is_dir() && identity(&m) == id)
}

/// Whether `name` is the final name of a copy: what [`random_name`] issues, 32 lowercase hex
/// digits.
fn is_copy_name(name: &OsStr) -> bool {
    name.to_str().is_some_and(|n| {
        n.len() == 32
            && n.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// Whether `name` is the name of a copy that is still being filled.
fn is_staging(name: &OsStr) -> bool {
    name.to_string_lossy().starts_with(STAGING_PREFIX)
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
    empty(copy, &mut budget, 0, Some(OsStr::new(LOCK)), Emptying::COPY)?;
    match copy.remove_file(LOCK) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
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

/// What [`empty`] does besides removing.
#[derive(Debug, Clone, Copy)]
struct Emptying<'a> {
    /// Give each directory owner access before it is listed, as a sealed store tree needs.
    unseal: Option<Unseal<'a>>,
    /// Where a directory past the depth bound moves, for a later pass to remove. Without it such
    /// a directory fails the removal with [`RemoveFailure::OverBound`].
    flatten_into: Option<&'a Dir>,
}

impl Emptying<'_> {
    /// A copy: its directories are writable, and a tree past the depth bound is kept.
    const COPY: Self = Self {
        unseal: None,
        flatten_into: None,
    };
}

/// The calls that give a directory owner access, which a test replaces to make them fail.
#[derive(Clone, Copy)]
struct Unseal<'a> {
    /// Change the mode of an open directory.
    set_mode: &'a dyn Fn(&Dir, RawMode) -> io::Result<()>,
    /// Open this process's descriptor directory in procfs, which [`grant_owner`] checks before
    /// it trusts an entry of it.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    open_fds: &'a dyn Fn() -> io::Result<rustix::fd::OwnedFd>,
}

impl Unseal<'_> {
    /// The calls of the system.
    const SYSTEM: Unseal<'static> = Unseal {
        set_mode: &set_mode,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        open_fds: &open_fds,
    };
}

impl std::fmt::Debug for Unseal<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Unseal").finish_non_exhaustive()
    }
}

/// Why [`open_unsealed`] failed: the open, or the mode change of the directory it opened.
#[derive(Debug)]
enum OpenFailure {
    /// The directory could not be opened.
    Open(io::Error),
    /// The directory opened, and its mode could not be changed.
    Mode(io::Error),
}

impl OpenFailure {
    fn kind(&self) -> io::ErrorKind {
        match self {
            Self::Open(e) | Self::Mode(e) => e.kind(),
        }
    }
}

impl From<OpenFailure> for RemoveFailure {
    fn from(failure: OpenFailure) -> Self {
        Self::Io(failure.kind())
    }
}

/// The prefix of a directory that [`remove_sealed_tree`] moved up to the root of its tree.
const FLATTENED_PREFIX: &str = ".flat-";

/// Remove the directory `name` in `parent` and everything below it through handles, whatever
/// its modes or depth, charging each entry to `budget`. A link is never followed: `name` must be
/// a directory when it is opened, each directory is unsealed through its own handle, and each
/// entry is removed through the handle of its parent. A directory closed to its owner, which a
/// bounded evict can leave below its bound, first gets owner access through a handle on it that
/// follows no link: on Linux a path-only handle, changed through its entry in a checked procfs,
/// and elsewhere `fchmodat` with `AT_SYMLINK_NOFOLLOW`. A directory past the depth bound moves to
/// the root of the tree, so the open handles stay within that bound. The root goes last, and only
/// while `name` still leads to it.
///
/// # Errors
/// [`RemoveFailure::OverBound`] when `budget` runs out; what was removed stays removed, and a
/// later call goes on with the rest. [`RemoveFailure::Moved`] when an entry was replaced during
/// the walk, and [`RemoveFailure::Io`] for a failed call, with `PermissionDenied` for a directory
/// whose owner access could not be restored.
pub(crate) fn remove_sealed_tree(
    parent: &Dir,
    name: &OsStr,
    budget: &mut usize,
) -> Result<(), RemoveFailure> {
    remove_sealed_tree_with(parent, name, budget, Unseal::SYSTEM)
}

/// [`remove_sealed_tree`] with the calls of `unseal`.
fn remove_sealed_tree_with(
    parent: &Dir,
    name: &OsStr,
    budget: &mut usize,
    unseal: Unseal<'_>,
) -> Result<(), RemoveFailure> {
    let root = open_unsealed(parent, name, unseal)?;
    let id = identity(&root.dir_metadata()?);
    let how = Emptying {
        unseal: Some(unseal),
        flatten_into: Some(&root),
    };
    // A pass ends with the directories it moved to the root, which the next pass removes. Each
    // pass charges what it lists, so `budget` ends the loop.
    while root.entries()?.next().is_some() {
        empty(&root, budget, 0, None, how)?;
    }
    let meta = parent.symlink_metadata(name)?;
    if !meta.is_dir() || identity(&meta) != id {
        return Err(RemoveFailure::Moved);
    }
    parent.remove_dir(name)?;
    Ok(())
}

/// Remove everything in `dir` except `keep` through its handle, never following a link, charging
/// each entry to `budget`. `depth` is the depth of `dir` below the copy, and `how` says what
/// happens to a sealed directory and to a directory past the depth bound.
fn empty(
    dir: &Dir,
    budget: &mut usize,
    depth: usize,
    keep: Option<&OsStr>,
    how: Emptying<'_>,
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
        if depth > MAX_TREE_DEPTH && how.flatten_into.is_none() {
            return Err(RemoveFailure::OverBound);
        }
        let Some(sub) = open_entry(dir, &name, how)? else {
            continue;
        };
        let sub_id = identity(&sub.dir_metadata()?);
        if let Some(root) = how.flatten_into.filter(|_| depth > MAX_TREE_DEPTH) {
            // Moved to the root, the entry is a shallow tree that a later pass removes, and the
            // open handles stay within the depth bound.
            let aside = random_name().map_err(|_| RemoveFailure::Io(io::ErrorKind::Other))?;
            let meta = dir.symlink_metadata(&name)?;
            if !meta.is_dir() || identity(&meta) != sub_id {
                return Err(RemoveFailure::Moved);
            }
            dir.rename(&name, root, format!("{FLATTENED_PREFIX}{aside}"))?;
            continue;
        }
        empty(&sub, budget, depth + 1, None, how)?;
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

/// Open the directory entry `name` of `dir` for [`empty`], with owner access when `how` unseals.
/// `None` when the entry turned into something other than a directory since it was listed, and
/// was unlinked.
///
/// # Errors
/// [`RemoveFailure::Io`] for a failed mode change of the opened directory, as on a read-only file
/// system, or with `PermissionDenied` for a directory still closed to its owner.
/// [`RemoveFailure::Moved`] when another directory took the place of the entry.
fn open_entry(dir: &Dir, name: &OsStr, how: Emptying<'_>) -> Result<Option<Dir>, RemoveFailure> {
    let opened = match how.unseal {
        // Also what a move to another parent needs, which rewrites the directory's `..`.
        Some(unseal) => open_unsealed(dir, name, unseal),
        None => dir.open_dir_nofollow(name).map_err(OpenFailure::Open),
    };
    match opened {
        Ok(sub) => Ok(Some(sub)),
        Err(failure @ OpenFailure::Mode(_)) => Err(failure.into()),
        // Only something that is not a directory is unlinked.
        Err(_) if dir.symlink_metadata(name).is_ok_and(|m| !m.is_dir()) => {
            dir.remove_file(name)?;
            Ok(None)
        }
        Err(failure) if failure.kind() == io::ErrorKind::PermissionDenied => Err(failure.into()),
        Err(_) => Err(RemoveFailure::Moved),
    }
}

/// A name for a new copy: 128 random bits in hex.
fn random_name() -> Result<String, CopyFailure> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| copy_failed(io::ErrorKind::Other))?;
    Ok(extract::hex(&bytes))
}

/// Open the directory `name` in `dir` without following a link, and give it owner access with
/// the calls of `unseal`. A directory closed to its owner cannot be opened for listing, so its
/// owner access is restored first through a handle that follows no link, and it is opened again.
///
/// # Errors
/// [`OpenFailure::Open`] when the open fails, and [`OpenFailure::Mode`] when the mode change of
/// the opened directory fails. Either holds `PermissionDenied` when the directory stays closed:
/// owner access could not be restored, as on a Linux system without a procfs it can trust.
fn open_unsealed(dir: &Dir, name: &OsStr, unseal: Unseal<'_>) -> Result<Dir, OpenFailure> {
    let open = || -> Result<Dir, OpenFailure> {
        let sub = dir.open_dir_nofollow(name).map_err(OpenFailure::Open)?;
        (unseal.set_mode)(&sub, 0o700).map_err(OpenFailure::Mode)?;
        Ok(sub)
    };
    match open() {
        Err(failure) if failure.kind() == io::ErrorKind::PermissionDenied => {
            if grant_owner(dir, name, unseal).is_err() {
                return Err(failure);
            }
            open()
        }
        opened => opened,
    }
}

/// [`open_unsealed`] with the calls of the system: the directory `name` in `dir`, opened without
/// following a link and given owner access, for the eviction walk of the plugin store.
///
/// # Errors
/// The error of the open or of the mode change, `PermissionDenied` when owner access could not be
/// restored.
pub(crate) fn open_unsealed_dir(dir: &Dir, name: &OsStr) -> io::Result<Dir> {
    open_unsealed(dir, name, Unseal::SYSTEM).map_err(|failure| match failure {
        OpenFailure::Open(e) | OpenFailure::Mode(e) => e,
    })
}

/// Give the directory `name` in `dir` owner access without following a link. On Linux rustix
/// exposes no `fchmodat` flag for that, so the directory is opened as a path-only handle that
/// refuses a link, and its mode is changed through that handle, as [`grant_owner_to`] says.
///
/// # Errors
/// As [`grant_owner_to`], and any failure of the open.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn grant_owner(dir: &Dir, name: &OsStr, unseal: Unseal<'_>) -> io::Result<()> {
    let handle = rustix::fs::openat(
        dir,
        name,
        OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    grant_owner_to(&handle, unseal)
}

/// Give the directory `handle` mode 0700 through the handle, which may be a path-only one that
/// cannot change modes itself, so the mode is changed through the handle's entry in this
/// process's descriptor directory of procfs. The change goes ahead only when that directory is
/// procfs and its entry leads to the inode of the handle, and it counts only when the handle
/// then shows the new mode. No name in the file system is looked up.
///
/// # Errors
/// `PermissionDenied` when the descriptor directory cannot be opened or fails a check, or when
/// the handle does not show the new mode, and any failure of the mode change.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn grant_owner_to(handle: &impl rustix::fd::AsFd, unseal: Unseal<'_>) -> io::Result<()> {
    use rustix::fs::{AtFlags, fstat, statat};
    use std::os::fd::AsRawFd as _;
    let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
    let handle = handle.as_fd();
    let fds = (unseal.open_fds)().map_err(|_| denied())?;
    if !is_procfs(&fds) {
        return Err(denied());
    }
    let entry = handle.as_raw_fd().to_string();
    let want = fstat(handle)?;
    let got = statat(&fds, &entry, AtFlags::empty()).map_err(|_| denied())?;
    if (got.st_dev, got.st_ino) != (want.st_dev, want.st_ino) {
        return Err(denied());
    }
    rustix::fs::chmodat(&fds, &entry, Mode::from_raw_mode(0o700), AtFlags::empty())?;
    if fstat(handle)?.st_mode & 0o7777 != 0o700 {
        return Err(denied());
    }
    Ok(())
}

/// Give the open directory `dir` mode 0700 through its handle, for a directory that no full
/// descriptor can be opened on because it is closed to reading. On Linux the mode changes
/// through the checked procfs entry of the handle ([`grant_owner_to`]).
///
/// # Errors
/// As [`grant_owner_to`].
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn grant_owner_through(dir: &Dir) -> io::Result<()> {
    grant_owner_to(dir, Unseal::SYSTEM)
}

/// Elsewhere no mode change through a handle reaches a directory closed to reading, so this
/// refuses.
///
/// # Errors
/// Always `PermissionDenied`.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub(crate) fn grant_owner_through(_: &Dir) -> io::Result<()> {
    Err(io::ErrorKind::PermissionDenied.into())
}

/// The flags of each open of a procfs directory: a directory, never a link.
#[cfg(any(target_os = "linux", target_os = "android"))]
const PROC_DIR: OFlags = OFlags::DIRECTORY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// Whether `fd` is on procfs.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn is_procfs(fd: &rustix::fd::OwnedFd) -> bool {
    rustix::fs::fstatfs(fd).is_ok_and(|s| s.f_type == rustix::fs::PROC_SUPER_MAGIC)
}

/// Open this process's descriptor directory below the procfs root at `/proc`.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn open_fds() -> io::Result<rustix::fd::OwnedFd> {
    proc_fds(&rustix::fs::open("/proc", PROC_DIR, Mode::empty())?)
}

/// The `<pid>/fd` directory of this process below `proc`, after a check that `proc` is the root
/// of a procfs: its inode is 1. The pid names this process even when `self` was replaced.
///
/// # Errors
/// `PermissionDenied` when `proc` is not a procfs root, and the failure of the open.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn proc_fds(proc: &rustix::fd::OwnedFd) -> io::Result<rustix::fd::OwnedFd> {
    if rustix::fs::fstat(proc)?.st_ino != 1 || !is_procfs(proc) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let pid = rustix::process::getpid().as_raw_pid();
    rustix::fs::openat(proc, format!("{pid}/fd"), PROC_DIR, Mode::empty()).map_err(io::Error::from)
}

/// Give the directory `name` in `dir` owner access without following a link: a link that took
/// its place has its own mode changed, and the open that follows refuses it.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn grant_owner(dir: &Dir, name: &OsStr, _: Unseal<'_>) -> io::Result<()> {
    rustix::fs::chmodat(
        dir,
        name,
        Mode::from_raw_mode(0o700),
        rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
    )
    .map_err(io::Error::from)
}

#[cfg(test)]
mod tests {
    use super::acl_passes;
    use slopvac_fs::acl::{AclEntry, Kind, Right};
    #[cfg(any(target_os = "linux", target_os = "android"))]
    use slopvac_fs::fork_fence::FencedCommand as _;
    use std::io;

    const fn entry(inherited: bool, kind: Kind, rights: &[Right]) -> (bool, Kind, &[Right]) {
        (inherited, kind, rights)
    }

    fn passes(entries: &[(bool, Kind, &[Right])]) -> bool {
        let all = entries
            .iter()
            .map(|&(inherited, kind, rights)| AclEntry {
                inherited,
                kind,
                rights: rights.to_vec(),
            })
            .collect();
        acl_passes(&Ok(all))
    }

    const DENY_DELETE: (bool, Kind, &[Right]) = entry(false, Kind::Deny, &[Right::Delete]);

    #[rstest::rstest]
    #[case::none(&[], true)]
    #[case::home_default_deny_delete(&[DENY_DELETE], true)]
    #[case::deny_write(&[entry(false, Kind::Deny, &[Right::Write, Right::AddFile])], true)]
    #[case::read_only_allow(
        &[entry(false, Kind::Allow, &[Right::List, Right::Search, Right::Read])],
        true
    )]
    #[case::allow_add_file_and_delete_child(
        &[entry(false, Kind::Allow, &[Right::AddFile, Right::DeleteChild])],
        false
    )]
    #[case::allow_delete_child(&[entry(false, Kind::Allow, &[Right::DeleteChild])], false)]
    #[case::inherited_write_allow(
        &[entry(true, Kind::Allow, &[Right::AddSubdirectory])],
        false
    )]
    #[case::write_after_a_harmless_entry(
        &[
            DENY_DELETE,
            entry(false, Kind::Allow, &[Right::Read]),
            entry(false, Kind::Allow, &[Right::AddFile]),
        ],
        false
    )]
    fn an_ancestor_acl_passes_unless_an_allow_entry_can_write(
        #[case] entries: &[(bool, Kind, &[Right])],
        #[case] want: bool,
    ) {
        assert_eq!(passes(entries), want);
    }

    #[test]
    fn an_acl_that_cannot_be_read_fails_closed() {
        assert!(!acl_passes(&Err(io::Error::other("no ls"))));
    }

    /// Records the fields of every event, as `name=value` text.
    #[derive(Default, Clone)]
    struct Capture(std::sync::Arc<std::sync::Mutex<Vec<Vec<String>>>>);

    struct Fields(Vec<String>);

    impl tracing::field::Visit for Fields {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            self.0.push(format!("{}={value:?}", field.name()));
        }
    }

    impl tracing::Subscriber for Capture {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            let mut fields = Fields(Vec::new());
            event.record(&mut fields);
            self.0
                .lock()
                .expect("the lock is not poisoned")
                .push(fields.0);
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    #[test]
    fn a_failed_acl_lookup_logs_its_operation_and_kind_without_a_path() {
        let capture = Capture::default();
        let events = std::sync::Arc::clone(&capture.0);
        tracing::subscriber::with_default(capture, || {
            assert!(!acl_passes(&Err(io::Error::other("/secret/dir: no ls"))));
        });
        let events = events.lock().expect("the lock is not poisoned");
        assert_eq!(events.len(), 1, "{events:?}");
        assert!(
            events[0].contains(&"operation=\"acl_lookup\"".to_owned()),
            "{events:?}"
        );
        assert!(events[0].contains(&"kind=Other".to_owned()), "{events:?}");
        assert!(
            !events[0].iter().any(|f| f.contains("/secret")),
            "{events:?}"
        );
    }

    /// Gives `0o700` back to each of its paths when it drops, so that a test that panics with a
    /// directory closed still lets `TempDir` delete the tree.
    struct Reopen(Vec<std::path::PathBuf>);

    impl Drop for Reopen {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt as _;
            for path in &self.0 {
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
            }
        }
    }

    /// The permission bits of `path`.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn mode_of(path: &std::path::Path) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::symlink_metadata(path)
            .expect("the path exists")
            .permissions()
            .mode()
            & 0o7777
    }

    /// A directory that stays closed to its owner fails the removal as a permission failure, not
    /// as a moved entry (#1408 review, round 3). On Linux the open takes a path-only handle and
    /// the listing fails. Elsewhere the open fails. Root opens any directory, so only a run as
    /// another user reaches the failure.
    #[test]
    fn a_directory_closed_to_its_owner_fails_as_denied_not_moved() {
        use super::{Emptying, MAX_TREE_NODES, RemoveFailure, empty};
        use cap_std::ambient_authority;
        use cap_std::fs::Dir;
        use std::fs;
        use std::os::unix::fs::PermissionsExt as _;
        if rustix::process::geteuid().is_root() {
            return;
        }
        let tmp = tempfile::tempdir().expect("a temporary directory");
        let closed = tmp.path().join("closed");
        fs::create_dir(&closed).expect("a directory to close");
        let _reopen = Reopen(vec![closed.clone()]);
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).expect("a mode change");
        let dir = Dir::open_ambient_dir(tmp.path(), ambient_authority()).expect("a handle");
        let mut budget = MAX_TREE_NODES;

        let removed = empty(&dir, &mut budget, 0, None, Emptying::COPY);

        assert_eq!(
            removed,
            Err(RemoveFailure::Io(io::ErrorKind::PermissionDenied))
        );
    }

    /// A nested directory that opens but whose mode change fails, as on a read-only file system,
    /// fails the sweep's removal with the kind of that failure, not as a moved entry (#1470
    /// review, round 1). The tree stays.
    #[test]
    fn a_failed_mode_change_below_a_quarantine_keeps_its_kind() {
        use super::{MAX_TREE_NODES, RemoveFailure, Unseal, remove_sealed_tree_with, set_mode};
        use cap_std::ambient_authority;
        use cap_std::fs::Dir;
        use std::cell::Cell;
        use std::ffi::OsStr;
        let tmp = tempfile::tempdir().expect("a temporary directory");
        std::fs::create_dir_all(tmp.path().join("q/d")).expect("a tree");
        let dir = Dir::open_ambient_dir(tmp.path(), ambient_authority()).expect("a handle");
        let calls = Cell::new(0);
        // The quarantine itself takes its mode; the directory below it does not.
        let read_only = |d: &Dir, bits| {
            calls.set(calls.get() + 1);
            if calls.get() == 1 {
                set_mode(d, bits)
            } else {
                Err(io::ErrorKind::ReadOnlyFilesystem.into())
            }
        };
        #[cfg_attr(
            not(any(target_os = "linux", target_os = "android")),
            expect(
                clippy::needless_update,
                reason = "`Unseal` has only `set_mode` here; Linux adds `open_fds`"
            )
        )]
        let unseal = Unseal {
            set_mode: &read_only,
            ..Unseal::SYSTEM
        };
        let mut budget = MAX_TREE_NODES;

        let removed = remove_sealed_tree_with(&dir, OsStr::new("q"), &mut budget, unseal);

        assert_eq!(
            removed,
            Err(RemoveFailure::Io(io::ErrorKind::ReadOnlyFilesystem))
        );
        assert!(tmp.path().join("q/d").is_dir());
    }

    /// On Linux a quarantine closed to its owner gets its access back only through a procfs that
    /// passes its checks. Without procfs, or with another file system in place of the descriptor
    /// directory, the removal fails as denied, the quarantine stays closed and nothing outside it
    /// changes (#1470 review, round 1). The entries of the substitute lead outside the quarantine,
    /// or to the quarantine itself, so that only the file system check refuses them (round 3).
    /// Root opens any directory, so only a run as another user reaches the recovery.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[rstest::rstest]
    #[case::unavailable(None)]
    #[case::not_procfs(Some("outside"))]
    #[case::not_procfs_to_itself(Some("q"))]
    fn a_quarantine_stays_closed_without_a_trusted_procfs(#[case] substitute: Option<&str>) {
        use super::{MAX_TREE_NODES, RemoveFailure, Unseal, remove_sealed_tree_with};
        use cap_std::ambient_authority;
        use cap_std::fs::Dir;
        use rustix::fs::{Mode, OFlags};
        use std::ffi::OsStr;
        use std::fs;
        use std::os::unix::fs::PermissionsExt as _;
        if rustix::process::geteuid().is_root() {
            return;
        }
        let tmp = tempfile::tempdir().expect("a temporary directory");
        let quarantine = tmp.path().join("q");
        fs::create_dir(&quarantine).expect("a quarantine");
        fs::write(quarantine.join("f"), b"kept").expect("a file in it");
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside).expect("a directory outside it");
        // Each descriptor number leads to the target of the substitute.
        let fake = tmp.path().join("fake-proc");
        fs::create_dir_all(fake.join("self/fd")).expect("a fake procfs");
        let target = tmp.path().join(substitute.unwrap_or("outside"));
        for n in 0..1024 {
            std::os::unix::fs::symlink(&target, fake.join(format!("self/fd/{n}"))).expect("a link");
        }
        let _reopen = Reopen(vec![quarantine.clone(), outside.clone()]);
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o500)).expect("a mode change");
        fs::set_permissions(&quarantine, fs::Permissions::from_mode(0o000)).expect("a mode change");
        let dir = Dir::open_ambient_dir(tmp.path(), ambient_authority()).expect("a handle");
        let open_fds = || {
            if substitute.is_some() {
                let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
                rustix::fs::open(fake.join("self/fd"), flags, Mode::empty())
                    .map_err(io::Error::from)
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        };
        let unseal = Unseal {
            open_fds: &open_fds,
            ..Unseal::SYSTEM
        };
        let mut budget = MAX_TREE_NODES;

        let removed = remove_sealed_tree_with(&dir, OsStr::new("q"), &mut budget, unseal);

        assert_eq!(
            removed,
            Err(RemoveFailure::Io(io::ErrorKind::PermissionDenied))
        );
        assert_eq!(mode_of(&quarantine), 0o000);
        assert_eq!(mode_of(&outside), 0o500);
        fs::set_permissions(&quarantine, fs::Permissions::from_mode(0o700)).expect("a mode change");
        assert_eq!(
            fs::read(quarantine.join("f")).expect("the file stays"),
            b"kept"
        );
    }

    /// A genuine procfs descriptor directory of another process, whose entries lead to another
    /// inode, changes nothing: the entry must lead to the inode of the handle (#1470 review,
    /// round 2). The other process is this test binary, run as [`holds_fds_of_hold_fds_dir`], so
    /// the test fails when it cannot set up, and the entry the recovery reads must lead to the
    /// other directory (round 3). Root opens any directory, so only a run as another user
    /// reaches the recovery.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn a_quarantine_stays_closed_through_another_process_fds() {
        use super::{MAX_TREE_NODES, PROC_DIR, RemoveFailure, Unseal, remove_sealed_tree_with};
        use cap_std::ambient_authority;
        use cap_std::fs::Dir;
        use rustix::fs::Mode;
        use std::cell::Cell;
        use std::ffi::OsStr;
        use std::fs;
        use std::io::BufRead as _;
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        use std::process::{Command, Stdio};
        if rustix::process::geteuid().is_root() {
            return;
        }
        let tmp = tempfile::tempdir().expect("a temporary directory");
        let root = fs::canonicalize(tmp.path()).expect("a real path");
        let quarantine = root.join("q");
        fs::create_dir(&quarantine).expect("a quarantine");
        let other = root.join("other");
        fs::create_dir(&other).expect("another directory");
        let _reopen = Reopen(vec![quarantine.clone(), other.clone()]);
        fs::set_permissions(&other, fs::Permissions::from_mode(0o500)).expect("a mode change");
        let theirs_meta = fs::metadata(&other).expect("its metadata");
        // Each free descriptor number of the child leads to `other`.
        let name = concat!(module_path!(), "::holds_fds_of_hold_fds_dir");
        let name = name.split_once("::").map_or(name, |(_, rest)| rest);
        let mut child = Command::new(std::env::current_exe().expect("this test binary"))
            .args([name, "--exact", "--nocapture", "--test-threads=1"])
            .env(HOLD_FDS_DIR, &other)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn_fenced()
            .expect("a child process");
        let ready = std::io::BufReader::new(child.stdout.take().expect("a pipe"))
            .lines()
            .map_while(Result::ok)
            .any(|line| line.ends_with(HOLD_FDS_READY));
        if !ready {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the child did not hold its descriptors");
        }
        let theirs = format!("/proc/{}/fd", child.id());
        fs::set_permissions(&quarantine, fs::Permissions::from_mode(0o000)).expect("a mode change");
        let dir = Dir::open_ambient_dir(&root, ambient_authority()).expect("a handle");
        // The slot of the handle, and where the child's entry of that slot leads.
        let read = Cell::new(None);
        let open_fds = || {
            let slot = fs::read_dir("/proc/self/fd")
                .expect("this process's descriptors")
                .map_while(Result::ok)
                .find(|e| fs::read_link(e.path()).is_ok_and(|p| p == quarantine))
                .map(|e| e.file_name());
            read.set(Some(slot.map(|slot| {
                fs::metadata(std::path::Path::new(&theirs).join(&slot)).map(|m| (m.dev(), m.ino()))
            })));
            rustix::fs::open(theirs.as_str(), PROC_DIR, Mode::empty()).map_err(io::Error::from)
        };
        let unseal = Unseal {
            open_fds: &open_fds,
            ..Unseal::SYSTEM
        };
        let mut budget = MAX_TREE_NODES;

        let removed = remove_sealed_tree_with(&dir, OsStr::new("q"), &mut budget, unseal);

        let _ = child.kill();
        let _ = child.wait();
        let read = read.take().expect("the recovery ran");
        let read = read.expect("the handle has a slot");
        assert_eq!(
            read.expect("the child holds that slot"),
            (theirs_meta.dev(), theirs_meta.ino())
        );
        assert_eq!(
            removed,
            Err(RemoveFailure::Io(io::ErrorKind::PermissionDenied))
        );
        assert_eq!(mode_of(&quarantine), 0o000);
        assert_eq!(mode_of(&other), 0o500);
    }

    /// The variable that names the directory [`holds_fds_of_hold_fds_dir`] holds.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const HOLD_FDS_DIR: &str = "SLOPVAC_TEST_HOLD_FDS_DIR";

    /// The text [`holds_fds_of_hold_fds_dir`] prints once it holds its descriptors. The test
    /// harness prints the test name on the same line first, so the line ends with it.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const HOLD_FDS_READY: &str = "slopvac-test-holds-fds";

    /// The child of [`a_quarantine_stays_closed_through_another_process_fds`]: with
    /// [`HOLD_FDS_DIR`] set, it opens that directory into each free descriptor number below 1024,
    /// prints [`HOLD_FDS_READY`] and waits to be killed. Without the variable it does nothing.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn holds_fds_of_hold_fds_dir() {
        use super::PROC_DIR;
        use rustix::fs::Mode;
        use std::os::fd::AsRawFd as _;
        let Some(path) = std::env::var_os(HOLD_FDS_DIR) else {
            return;
        };
        let mut held = Vec::new();
        loop {
            let fd = rustix::fs::open(&path, PROC_DIR, Mode::empty()).expect("a descriptor");
            let n = fd.as_raw_fd();
            held.push(fd);
            if n >= 1023 {
                break;
            }
        }
        println!("{HOLD_FDS_READY}");
        std::thread::sleep(std::time::Duration::from_secs(60));
    }

    /// Only the root of a procfs leads to the descriptor directory: a procfs directory below it
    /// and a directory of another file system are refused (#1470 review, round 2).
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[rstest::rstest]
    #[case::procfs_root("/proc", true)]
    #[case::below_the_root("/proc/self/task", false)]
    #[case::not_procfs("/", false)]
    fn only_a_procfs_root_leads_to_the_fds(#[case] root: &str, #[case] want: bool) {
        use super::{PROC_DIR, proc_fds};
        use rustix::fs::Mode;
        let proc = rustix::fs::open(root, PROC_DIR, Mode::empty()).expect("a directory");

        let fds = proc_fds(&proc);

        match fds {
            Ok(_) => assert!(want, "{root} was taken as a procfs root"),
            Err(e) => {
                assert!(!want, "{root} failed: {e}");
                assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
            }
        }
    }
}
