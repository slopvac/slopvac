//! Store writes through directory handles (slopvac-8l4.9.185).
//!
//! The plugin store resolves its root once, when it takes the store lock, and keeps a handle on
//! its `trees` directory. Everything here works relative to such a handle: each directory is
//! created and opened from its parent's handle without following a link, each file is created
//! exclusively in its directory's handle, modes change through handles, and trees are renamed and
//! removed through the handles of their parents. A `trees` directory renamed or replaced after
//! the handle was opened therefore cannot redirect an extraction, an install or an eviction.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use cap_fs_ext::{DirExt as _, FollowSymlinks, OpenOptionsFollowExt as _};
use cap_std::fs::{Dir, DirBuilder, MetadataExt as _, OpenOptions, OpenOptionsExt as _};

use super::{
    ExtractError, MAX_TREE_DEPTH, MAX_TREE_NODES, NodeBudget, QUARANTINE_PREFIX, io_err,
    open_dir_at, open_regular_at, refused,
};
use crate::messages::transport::{TransportPhrase, TransportText};
use crate::run_copy::{
    RemoveFailure, grant_owner_through, open_unsealed_dir, remove_sealed_tree, set_mode,
};

/// Create the directory `name` in `parent` with mode 0700, whatever the umask, and open it
/// without following a link.
///
/// The directory is made with mode 0700, which the umask can cut. When the handle then shows
/// another mode, the mode is set through a descriptor on that same directory, never by name, as
/// [`make_private`] says.
///
/// # Errors
/// The error of the create or the open, `AlreadyExists` when `name` exists, and
/// `PermissionDenied` when the mode cannot be set or `name` no longer leads to the directory.
pub(crate) fn create_private_dir_at(parent: &Dir, name: impl AsRef<Path>) -> io::Result<Dir> {
    use cap_std::fs::DirBuilderExt as _;
    let name = name.as_ref();
    let mut builder = DirBuilder::new();
    builder.mode(0o700);
    parent.create_dir_with(name, &builder)?;
    let dir = parent.open_dir_nofollow(name)?;
    #[cfg(test)]
    tests::AFTER_OPEN.with(|hook| hook.take().map(|f| f()));
    if dir.dir_metadata()?.mode() & 0o7777 != 0o700 {
        make_private(parent, name, &dir)?;
    }
    Ok(dir)
}

/// Give `dir`, which `name` in `parent` led to when it was opened, mode 0700 through a
/// descriptor bound to its device and inode. A full descriptor is opened by `name` without
/// following a link and used only while it is `dir`. When the directory is closed to reading,
/// that open fails, and the mode is changed through the procfs entry of `dir` itself
/// ([`grant_owner_through`]), which only Linux has. Each failed check refuses.
///
/// # Errors
/// `PermissionDenied` when the open led to another directory, the mode cannot be changed
/// through `dir`, `dir` does not show mode 0700 after the change, or `name` no longer leads to
/// `dir`, and the open's own error otherwise, `InvalidInput` for a link.
fn make_private(parent: &Dir, name: &Path, dir: &Dir) -> io::Result<()> {
    let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
    let id = identity_of(dir)?;
    match open_readable_dir_at(parent, name) {
        Ok(full) => {
            if identity_of(&full)? != id {
                return Err(denied());
            }
            rustix::fs::fchmod(&full, rustix::fs::Mode::from_raw_mode(0o700))?;
        }
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            grant_owner_through(dir).map_err(|_| denied())?;
        }
        Err(e) => return Err(e),
    }
    let named = parent.symlink_metadata(name)?;
    if dir.dir_metadata()?.mode() & 0o7777 != 0o700
        || !named.is_dir()
        || (named.dev(), named.ino()) != id
    {
        return Err(denied());
    }
    Ok(())
}

/// Create the new file `name` in `dir` for writing, without following a link, and give it mode
/// 0755 when it is executable and 0644 otherwise through its handle, whatever the umask: the
/// execute bit is part of the hash of a git or directory tree, and the file is read back before
/// it is sealed.
///
/// # Errors
/// The error of the open or of the mode change, `AlreadyExists` when `name` exists.
pub(crate) fn create_file_at(
    dir: &Dir,
    name: impl AsRef<Path>,
    executable: bool,
) -> io::Result<File> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = if executable { 0o755 } else { 0o644 };
    let mut opts = OpenOptions::new();
    opts.write(true)
        .create_new(true)
        .mode(mode)
        .follow(FollowSymlinks::No);
    let file = dir.open_with(name, &opts)?.into_std();
    file.set_permissions(std::fs::Permissions::from_mode(mode))?;
    Ok(file)
}

/// Create or reuse the directory `name` that the store owns in `parent` (`.staging`), and
/// restrict it to the owner through its handle. A link, a non-directory or a directory owned by
/// someone else is refused before any mode changes. `path` names it in errors.
///
/// # Errors
/// [`ExtractError::Refused`] for a link, a non-directory or another owner, and
/// [`ExtractError::Io`] when it cannot be created, opened or secured.
pub(crate) fn ensure_private_child_at(
    parent: &Dir,
    name: &str,
    path: &Path,
) -> Result<Dir, ExtractError> {
    let shown = || path.display().to_string();
    match create_private_dir_at(parent, name) {
        Ok(dir) => return Ok(dir),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => {
            return Err(io_err(
                TransportText::ExtractCreating { path: shown() }.to_string(),
            )(e));
        }
    }
    // Opened for reading, not as a path-only handle, so the mode changes through this handle
    // even when a run killed before its mode change left the directory without its search bit.
    let dir = open_readable_dir_at(parent, name).map_err(|e| {
        if e.kind() == io::ErrorKind::InvalidInput {
            refused(TransportText::ExtractDirectory { path: shown() }.to_string())
        } else {
            io_err(TransportText::ExtractOpening { path: shown() }.to_string())(e)
        }
    })?;
    let meta = dir.dir_metadata().map_err(io_err(
        TransportText::ExtractInspecting { path: shown() }.to_string(),
    ))?;
    if meta.uid() != rustix::process::getuid().as_raw() {
        return Err(refused(
            TransportText::ExtractOwner { path: shown() }.to_string(),
        ));
    }
    rustix::fs::fchmod(&dir, rustix::fs::Mode::from_raw_mode(0o700))
        .map_err(io::Error::from)
        .map_err(io_err(
            TransportText::ExtractSecuring { path: shown() }.to_string(),
        ))?;
    Ok(dir)
}

/// Open the directory `name` of `parent` for reading, without following a link. The handle is
/// a full descriptor, never a path-only one, so its mode can change through it, and the open
/// needs read permission on the directory, not search permission.
///
/// # Errors
/// An [`io::ErrorKind::InvalidInput`] error when `name` is a link or not a directory, and the
/// open's own error otherwise.
fn open_readable_dir_at(parent: &Dir, name: impl AsRef<Path>) -> io::Result<Dir> {
    use rustix::fs::{Mode, OFlags};
    rustix::fs::openat(
        parent,
        name.as_ref(),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(|fd| Dir::from_std_file(fd.into()))
    .map_err(|e| {
        let e = io::Error::from(e);
        if super::is_link_error(&e) {
            super::not_regular()
        } else {
            e
        }
    })
}

/// 32 random hex digits.
fn random_hex() -> io::Result<String> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(io::Error::other)?;
    Ok(super::hex(&random))
}

/// One private staging directory `x-<random>` in the `.staging` directory of a store, for one
/// extraction or staged tree. Dropping it removes it and everything in it through the handle on
/// `.staging`, as [`StagingRun::close`] does.
///
/// The handle on `.staging` can be shared by the runs of one store lock, and the run's own
/// handle can be closed while the run waits ([`StagingRun::park`]), so a run that waits holds
/// no descriptor of its own. It is opened again from `.staging` by name, and only while it is
/// still the directory that this run made.
#[derive(Debug)]
pub(crate) struct StagingRun {
    staging: Arc<Dir>,
    name: String,
    dir: Option<Dir>,
    id: Identity,
    path: PathBuf,
    closed: bool,
}

/// The device and inode of a directory.
pub(crate) type Identity = (u64, u64);

/// The device and inode of the directory `dir`.
pub(crate) fn identity_of(dir: &Dir) -> io::Result<Identity> {
    dir.dir_metadata().map(|m| (m.dev(), m.ino()))
}

/// Open the directory `name` of `parent` without following a link, only while it is still the
/// directory `id`. `path` names it in errors.
///
/// # Errors
/// [`ExtractError::Refused`] when `name` is a link, not a directory or another directory, and
/// [`ExtractError::Io`] when it cannot be opened.
pub(crate) fn reopen_at(
    parent: &Dir,
    name: &str,
    id: Identity,
    path: &Path,
) -> Result<Dir, ExtractError> {
    let changed = || {
        refused(
            TransportText::ExtractChanged {
                path: path.display().to_string(),
            }
            .to_string(),
        )
    };
    let dir = match open_dir_at(parent, name) {
        Ok(dir) => dir,
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => return Err(changed()),
        Err(e) => {
            return Err(io_err(
                TransportText::ExtractOpening {
                    path: path.display().to_string(),
                }
                .to_string(),
            )(e));
        }
    };
    let opened = identity_of(&dir).map_err(io_err(
        TransportText::ExtractInspecting {
            path: path.display().to_string(),
        }
        .to_string(),
    ))?;
    if opened == id {
        Ok(dir)
    } else {
        Err(changed())
    }
}

impl StagingRun {
    /// A new staging directory in `staging`, the handle on `.staging` whose path is
    /// `staging_path`.
    ///
    /// # Errors
    /// [`ExtractError::Io`] when it cannot be made.
    pub(crate) fn create(staging: Arc<Dir>, staging_path: &Path) -> Result<Self, ExtractError> {
        let name = match random_hex() {
            Ok(hex) => format!("x-{hex}"),
            Err(e) => return Err(io_err(TransportPhrase::ExtractCreateStaging.as_static())(e)),
        };
        let dir = create_private_dir_at(&staging, &name)
            .map_err(io_err(TransportPhrase::ExtractCreateStaging.as_static()))?;
        let id =
            identity_of(&dir).map_err(io_err(TransportPhrase::ExtractCreateStaging.as_static()))?;
        let path = staging_path.join(&name);
        Ok(Self {
            staging,
            name,
            dir: Some(dir),
            id,
            path,
            closed: false,
        })
    }

    /// The handle on the staging directory, opened again first when the run was parked.
    ///
    /// # Errors
    /// As [`reopen_at`].
    pub(crate) fn dir(&mut self) -> Result<&Dir, ExtractError> {
        if self.dir.is_none() {
            self.dir = Some(self.reopen()?);
        }
        self.dir.as_ref().ok_or_else(|| {
            io_err(TransportPhrase::ExtractCreateStaging.as_static())(io::Error::from(
                io::ErrorKind::NotFound,
            ))
        })
    }

    /// A new handle on the staging directory, opened from `.staging` by name, only while it is
    /// still the directory that this run made.
    ///
    /// # Errors
    /// As [`reopen_at`].
    pub(crate) fn reopen(&self) -> Result<Dir, ExtractError> {
        reopen_at(&self.staging, &self.name, self.id, &self.path)
    }

    /// Close the handle on the staging directory. [`StagingRun::dir`] opens it again.
    pub(crate) fn park(&mut self) {
        self.dir = None;
    }

    /// The path of the staging directory, which only names it.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Remove the staging directory and everything in it. A run too large to walk is renamed
    /// aside in `.staging`, where a later sweep deletes it.
    ///
    /// # Errors
    /// [`ExtractError::Io`] when the removal fails.
    pub(crate) fn close(mut self) -> Result<(), ExtractError> {
        self.closed = true;
        self.remove()
    }

    /// Remove the run through [`evict_run_at`], only while its name still leads to the
    /// directory this run made.
    fn remove(&self) -> Result<(), ExtractError> {
        evict_run_at(
            &self.staging,
            OsStr::new(&self.name),
            Some(self.id),
            &self.path,
        )
        .map(drop)
        .map_err(|e| match e {
            ExtractError::Io { source, .. } => {
                io_err(TransportPhrase::ExtractRemoveStaging.as_static())(source)
            }
            other => other,
        })
    }
}

impl Drop for StagingRun {
    fn drop(&mut self) {
        if !self.closed {
            let _ = self.remove();
        }
    }
}

/// Writes the files of a tree below the handle on its root. Each missing parent directory is
/// created from the handle of the one above it, and each existing one is opened without
/// following a link. The handle of the last parent is kept, so files of one directory do not
/// reopen its ancestors.
#[derive(Debug)]
pub(crate) struct TreeWriter {
    root: Dir,
    last: Option<(String, Dir)>,
}

impl TreeWriter {
    pub(crate) fn new(root: Dir) -> Self {
        Self { root, last: None }
    }

    /// The handle on the root of the tree.
    pub(crate) fn root(&self) -> &Dir {
        &self.root
    }

    /// Create the file `rel`, a normalised relative name with `/` separators, and its missing
    /// parent directories.
    ///
    /// # Errors
    /// [`ExtractError::Io`] when a directory or the file cannot be created, with `what` naming
    /// the file.
    pub(crate) fn create(
        &mut self,
        rel: &str,
        executable: bool,
        what: impl FnOnce() -> String,
    ) -> Result<File, ExtractError> {
        let (parent, file) = rel.rsplit_once('/').unwrap_or(("", rel));
        let dir = if parent.is_empty() {
            &self.root
        } else {
            self.parent(parent)
                .map_err(io_err(TransportPhrase::ExtractCreateDirectory.as_static()))?
        };
        create_file_at(dir, file, executable).map_err(|e| io_err(what())(e))
    }

    /// The handle on the directory `rel`, created with its missing ancestors.
    fn parent(&mut self, rel: &str) -> io::Result<&Dir> {
        let reuse = self.last.as_ref().is_some_and(|(name, _)| name == rel);
        if !reuse {
            let mut dir = self.root.try_clone()?;
            for part in rel.split('/') {
                dir = match open_dir_at(&dir, part) {
                    Ok(sub) => sub,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        create_private_dir_at(&dir, part)?
                    }
                    Err(e) => return Err(e),
                };
            }
            self.last = Some((rel.to_owned(), dir));
        }
        self.last
            .as_ref()
            .map(|(_, dir)| dir)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
}

/// The names in the directory `dir`, read in full so that its listing is closed.
fn names_in(dir: &Dir) -> io::Result<Vec<OsString>> {
    dir.entries()?
        .map(|entry| entry.map(|e| e.file_name()))
        .collect()
}

/// Make the files below `dir` read-only, 0555 for those in `exec` and 0444 for the others, and
/// the directories below it 0555, bottom-up and through handles. A file or directory is opened
/// without following a link, so a link is refused instead of followed. `prefix` is the relative
/// path of `dir` in the tree, and `dir` itself is left for the caller, which seals it last.
///
/// # Errors
/// [`ExtractError::Io`] for a failed listing, open or mode change.
pub(crate) fn seal_at(dir: &Dir, prefix: &str, exec: &HashSet<&str>) -> Result<(), ExtractError> {
    use std::os::unix::fs::PermissionsExt as _;
    let listed =
        names_in(dir).map_err(io_err(TransportPhrase::ExtractReadDirectory.as_static()))?;
    for name in listed {
        let shown = name.to_string_lossy();
        let rel = if prefix.is_empty() {
            shown.into_owned()
        } else {
            format!("{prefix}/{shown}")
        };
        let meta = dir
            .symlink_metadata(&name)
            .map_err(io_err(TransportPhrase::ExtractInspectEntry.as_static()))?;
        if meta.is_dir() {
            let sub = open_dir_at(dir, &name)
                .map_err(io_err(TransportPhrase::ExtractSealDirectory.as_static()))?;
            seal_at(&sub, &rel, exec)?;
            set_mode(&sub, 0o555)
                .map_err(io_err(TransportPhrase::ExtractSealDirectory.as_static()))?;
        } else {
            let mode = if exec.contains(rel.as_str()) {
                0o555
            } else {
                0o444
            };
            open_regular_at(dir, &name)
                .and_then(|file| file.set_permissions(std::fs::Permissions::from_mode(mode)))
                .map_err(io_err(TransportPhrase::ExtractSealFile.as_static()))?;
        }
    }
    Ok(())
}

/// Give the file `rel` below `root`, a normalised relative name with `/` separators, mode 0755
/// through its handle. Each directory on the way and the file are opened without following a
/// link, so a link is refused instead of followed.
///
/// # Errors
/// The error of an open or of the mode change.
pub(crate) fn set_executable_at(root: &Dir, rel: &str) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let (parent, name) = rel.rsplit_once('/').unwrap_or(("", rel));
    let mut dir = root.try_clone()?;
    for part in parent.split('/').filter(|part| !part.is_empty()) {
        dir = open_dir_at(&dir, part)?;
    }
    open_regular_at(&dir, name)?.set_permissions(std::fs::Permissions::from_mode(0o755))
}

/// What [`evict_at`] did with a tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EvictedAt {
    /// The tree is gone.
    Removed,
    /// The tree was past the walk bounds and was renamed, whole, to this name in its parent.
    Quarantined(OsString),
}

/// One directory of the eviction walk: its handle, its listing, read one entry at a time, its
/// depth and the node budget it is charged to. A directory that cannot be listed has none.
struct Level {
    dir: Dir,
    entries: Option<cap_std::fs::ReadDir>,
    depth: usize,
    budget: usize,
}

impl Level {
    fn new(dir: Dir, depth: usize, budget: usize) -> Self {
        Self {
            entries: dir.entries().ok(),
            dir,
            depth,
            budget,
        }
    }

    /// The name of the next entry in the listing, `None` at its end. An entry that cannot be
    /// read ends the listing, as the removal then reports it.
    fn next_name(&mut self) -> Option<OsString> {
        let entry = self.entries.as_mut()?.next()?.ok()?;
        #[cfg(test)]
        tests::LISTED.with(|n| n.set(n.get() + 1));
        Some(entry.file_name())
    }
}

/// Remove the tree `name` in `parent`, restoring owner access first, through handles.
///
/// A walk bounded by the node and depth limits of verification first counts the tree, unsealing
/// each directory through its own handle, and holds the handles of one directory per level. A
/// tree past those limits is renamed at once in `parent`, whole and unread past the bound, to
/// `.quarantine-<name>-<unique>`. Otherwise the tree is removed through the handles of each
/// directory, within a budget of twice the bound, and a tree that grew past it during the
/// removal is quarantined as it stands. A link at `name` is removed itself, never followed.
/// `path` names the tree in errors.
///
/// # Errors
/// [`ExtractError::Io`] when the removal or the quarantine fails.
pub(crate) fn evict_at(parent: &Dir, name: &OsStr, path: &Path) -> Result<EvictedAt, ExtractError> {
    evict_within(parent, name, path, MAX_TREE_NODES)
}

/// [`evict_at`] with a node bound of `limit`.
fn evict_within(
    parent: &Dir,
    name: &OsStr,
    path: &Path,
    limit: usize,
) -> Result<EvictedAt, ExtractError> {
    let removing = removing(path);
    if remove_unless_dir(parent, name).map_err(&removing)? {
        return Ok(EvictedAt::Removed);
    }
    let root = open_unsealed_dir(parent, name).map_err(&removing)?;
    if count_within_bounds(root, &[], limit).is_none() {
        return quarantine_at(parent, name, path);
    }
    let mut budget = limit.saturating_mul(2);
    match remove_sealed_tree(parent, name, &mut budget) {
        Ok(()) => Ok(EvictedAt::Removed),
        Err(RemoveFailure::OverBound) => quarantine_at(parent, name, path),
        Err(RemoveFailure::Io(kind)) => Err(removing(io::Error::from(kind))),
        Err(RemoveFailure::Moved) => Err(removing(io::Error::from(io::ErrorKind::Other))),
    }
}

/// The error of a failed removal of `path`.
fn removing(path: &Path) -> impl Fn(io::Error) -> ExtractError + '_ {
    move |e| {
        io_err(
            TransportText::ExtractRemoving {
                path: path.display().to_string(),
            }
            .to_string(),
        )(e)
    }
}

/// Remove the staging run `name` in `staging` and everything in it, through a handle on the run.
///
/// With `expected`, the run's own directory, `name` must still lead to that directory: absence
/// removes nothing and succeeds, and a link, a non-directory or another directory is refused
/// before anything changes. Without it, as for a run a killed process left, a link or a file at
/// `name` is removed itself, and the run is opened with owner access restored.
///
/// The run is counted through its handle as [`evict_at`] counts a tree, with a node budget of
/// its own for its staged tree and for its snapshot, and its entries are then removed through
/// that handle within twice what the count accepted under each budget. The run itself is
/// removed last, only while `name` still leads to it; a run past a bound, or one that grew past
/// its removal budget, is renamed aside in `staging` to `.quarantine-<name>-<unique>` instead,
/// also only while `name` still leads to it. `path` names the run in errors.
///
/// # Errors
/// [`ExtractError::Refused`] when `name` no longer leads to `expected`, and [`ExtractError::Io`]
/// when the removal or the quarantine fails.
pub(crate) fn evict_run_at(
    staging: &Dir,
    name: &OsStr,
    expected: Option<Identity>,
    path: &Path,
) -> Result<EvictedAt, ExtractError> {
    evict_run_within(staging, name, expected, path, MAX_TREE_NODES)
}

/// [`evict_run_at`] with a node bound of `limit`.
fn evict_run_within(
    staging: &Dir,
    name: &OsStr,
    expected: Option<Identity>,
    path: &Path,
    limit: usize,
) -> Result<EvictedAt, ExtractError> {
    let removing = removing(path);
    let Some(run) = open_run(staging, name, expected, path)? else {
        return Ok(EvictedAt::Removed);
    };
    let id = identity_of(&run).map_err(&removing)?;
    let counted = run
        .try_clone()
        .map(|root| {
            count_within_bounds(root, &[super::STAGED_TREE_DIR, super::SNAPSHOT_DIR], limit)
        })
        .map_err(&removing)?;
    let Some(budgets) = counted else {
        return quarantine_run(staging, name, id, path);
    };
    // Twice what the count accepted under each of its budgets, as for one tree.
    let mut budget = limit.saturating_mul(2).saturating_mul(budgets);
    if !empty_run(&run, &mut budget, path)? {
        return quarantine_run(staging, name, id, path);
    }
    if !still_names(staging, name, id).map_err(&removing)? {
        return Err(changed(path));
    }
    match staging.remove_dir(name) {
        Ok(()) => Ok(EvictedAt::Removed),
        Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => {
            quarantine_run(staging, name, id, path)
        }
        Err(e) => Err(removing(e)),
    }
}

/// The refusal of a run or tree at `path` that another one took the place of.
fn changed(path: &Path) -> ExtractError {
    refused(
        TransportText::ExtractChanged {
            path: path.display().to_string(),
        }
        .to_string(),
    )
}

/// The handle on the run `name` in `staging` for [`evict_run_at`], `None` when it is gone.
///
/// # Errors
/// As [`evict_run_at`].
fn open_run(
    staging: &Dir,
    name: &OsStr,
    expected: Option<Identity>,
    path: &Path,
) -> Result<Option<Dir>, ExtractError> {
    let removing = removing(path);
    let Some(id) = expected else {
        if remove_unless_dir(staging, name).map_err(&removing)? {
            return Ok(None);
        }
        return open_unsealed_dir(staging, name).map(Some).map_err(removing);
    };
    let run = match open_dir_at(staging, name) {
        Ok(run) => run,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => return Err(changed(path)),
        Err(e) => return Err(removing(e)),
    };
    if identity_of(&run).map_err(&removing)? != id {
        return Err(changed(path));
    }
    Ok(Some(run))
}

/// Remove each entry of the run `run` through its handle, charging each to `budget`: `false`
/// when the budget ran out, which leaves the rest in place.
///
/// # Errors
/// [`ExtractError::Io`] when a removal fails.
fn empty_run(run: &Dir, budget: &mut usize, path: &Path) -> Result<bool, ExtractError> {
    let removing = removing(path);
    let mut entries = Vec::new();
    for entry in run.entries().map_err(&removing)? {
        let Some(left) = budget.checked_sub(1) else {
            return Ok(false);
        };
        *budget = left;
        entries.push(entry.map_err(&removing)?.file_name());
    }
    for entry in entries {
        if remove_unless_dir(run, &entry).map_err(&removing)? {
            continue;
        }
        match remove_sealed_tree(run, &entry, budget) {
            Ok(()) => {}
            Err(RemoveFailure::OverBound) => return Ok(false),
            Err(RemoveFailure::Io(kind)) => return Err(removing(io::Error::from(kind))),
            Err(RemoveFailure::Moved) => {
                return Err(removing(io::Error::from(io::ErrorKind::Other)));
            }
        }
    }
    Ok(true)
}

/// Whether `name` in `parent` is the directory `id`.
fn still_names(parent: &Dir, name: &OsStr, id: Identity) -> io::Result<bool> {
    let meta = parent.symlink_metadata(name)?;
    Ok(meta.is_dir() && (meta.dev(), meta.ino()) == id)
}

/// [`quarantine_at`] for the run `name` in `staging`, only while `name` still leads to the run
/// `id`.
fn quarantine_run(
    staging: &Dir,
    name: &OsStr,
    id: Identity,
    path: &Path,
) -> Result<EvictedAt, ExtractError> {
    if !still_names(staging, name, id).map_err(removing(path))? {
        return Err(changed(path));
    }
    quarantine_at(staging, name, path)
}

/// Remove `name` in `parent` when it is not a directory, a link included, which is never
/// followed. Whether `name` is gone: `false` leaves a directory for the walk.
fn remove_unless_dir(parent: &Dir, name: &OsStr) -> io::Result<bool> {
    match parent.symlink_metadata(name) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e),
        Ok(meta) if meta.is_dir() => Ok(false),
        Ok(_) => match parent.remove_file(name) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(true),
        },
    }
}

/// Whether the tree whose root is `root` is within the node and depth bounds, counted as
/// [`evict_at`] says, with `limit` nodes for each budget: the number of budgets it was charged
/// to, `None` past a bound. Each child of the root named in `own_budget` is counted under a
/// budget of its own, and its depth counts from its own root, as it did when it was verified on
/// its own. Each directory is unsealed as the walk opens it. A directory that cannot be opened
/// or listed is skipped, as the removal then reports it.
fn count_within_bounds(root: Dir, own_budget: &[&str], limit: usize) -> Option<usize> {
    let mut budgets = vec![NodeBudget::new(limit)];
    let mut stack = vec![Level::new(root, 0, 0)];
    while let Some(level) = stack.last_mut() {
        let Some(entry) = level.next_name() else {
            stack.pop();
            continue;
        };
        let (depth, budget) = (level.depth, level.budget);
        budgets[budget].charge(1).ok()?;
        let is_dir = level.dir.symlink_metadata(&entry).is_ok_and(|m| m.is_dir());
        if !is_dir {
            continue;
        }
        if depth >= MAX_TREE_DEPTH {
            return None;
        }
        let Ok(sub) = open_unsealed_dir(&level.dir, &entry) else {
            continue;
        };
        if depth == 0 && own_budget.iter().any(|n| entry.to_str() == Some(*n)) {
            budgets.push(NodeBudget::new(limit));
            stack.push(Level::new(sub, 0, budgets.len() - 1));
        } else {
            stack.push(Level::new(sub, depth + 1, budget));
        }
    }
    Some(budgets.len())
}

/// Rename the tree `name` in `parent` to a unique sibling without reading it.
fn quarantine_at(parent: &Dir, name: &OsStr, path: &Path) -> Result<EvictedAt, ExtractError> {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let aside = OsString::from(format!(
        "{QUARANTINE_PREFIX}{}-{}-{}-{nanos}",
        name.to_string_lossy(),
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    parent.rename(name, parent, &aside).map_err(io_err(
        TransportText::ExtractQuarantining {
            path: path.display().to_string(),
        }
        .to_string(),
    ))?;
    Ok(EvictedAt::Quarantined(aside))
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    thread_local! {
        /// The directory entries that the walks of this module read, in this thread.
        pub(super) static LISTED: Cell<usize> = const { Cell::new(0) };
        /// Run once by [`create_private_dir_at`] in this thread, right after it opens the new
        /// directory and before it changes its mode.
        pub(super) static AFTER_OPEN: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    }

    fn mode_of(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
    }

    /// A new directory whose name is swapped right after it is opened, while a umask has cut its
    /// mode, is never repaired by name: the directory that took the name keeps its mode, a
    /// directory behind a link too, and the create is refused (slopvac-8l4.9.185).
    #[test]
    fn a_private_directory_swapped_before_its_mode_change_changes_no_other_directory() {
        // 0o600 leaves the owner read bit, 0o300 removes it.
        for (cut, link) in [(0o600, false), (0o600, true), (0o300, false), (0o300, true)] {
            let scratch = tempfile::tempdir().unwrap();
            let other = scratch.path().join("other");
            fs::create_dir(&other).unwrap();
            fs::set_permissions(&other, fs::Permissions::from_mode(0o750)).unwrap();
            let parent =
                Dir::open_ambient_dir(scratch.path(), cap_std::ambient_authority()).unwrap();
            let made = scratch.path().join("d");
            let (aside, swapped_other) = (scratch.path().join("aside"), other.clone());
            AFTER_OPEN.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    fs::set_permissions(&made, fs::Permissions::from_mode(cut)).unwrap();
                    fs::rename(&made, &aside).unwrap();
                    if link {
                        std::os::unix::fs::symlink(&swapped_other, &made).unwrap();
                    } else {
                        fs::rename(&swapped_other, &made).unwrap();
                    }
                }));
            });

            let created = create_private_dir_at(&parent, "d");

            let case = format!("cut {cut:o}, link {link}");
            assert!(created.is_err(), "{case}: {created:?}");
            let replacement = if link {
                other
            } else {
                scratch.path().join("d")
            };
            assert_eq!(mode_of(&replacement), 0o750, "{case}");
            fs::set_permissions(
                scratch.path().join("aside"),
                fs::Permissions::from_mode(0o700),
            )
            .unwrap();
        }
    }

    /// The eviction count stops reading a listing once the bound is charged: a directory far
    /// wider than the bound is read for one entry past it, not in full (slopvac-8l4.9.185).
    #[test]
    fn the_eviction_count_reads_one_entry_past_the_bound() {
        let scratch = tempfile::tempdir().unwrap();
        let wide = scratch.path().join("wide");
        fs::create_dir(&wide).unwrap();
        for i in 0..64 {
            fs::write(wide.join(format!("f{i}")), b"").unwrap();
        }
        let parent = Dir::open_ambient_dir(scratch.path(), cap_std::ambient_authority()).unwrap();
        LISTED.with(|n| n.set(0));

        let root = open_unsealed_dir(&parent, OsStr::new("wide")).unwrap();

        let counted = count_within_bounds(root, &[], 8);

        assert_eq!(counted, None);
        assert_eq!(LISTED.with(Cell::get), 9);
    }

    /// A staging run whose name leads to another directory once it was parked leaves that
    /// directory and its files alone, on close and on drop, and the close is refused
    /// (slopvac-8l4.9.185).
    #[test]
    fn a_staging_run_replaced_while_parked_removes_nothing_of_the_replacement() {
        for close in [true, false] {
            let scratch = tempfile::tempdir().unwrap();
            let staging = Arc::new(
                Dir::open_ambient_dir(scratch.path(), cap_std::ambient_authority()).unwrap(),
            );
            let mut run = StagingRun::create(staging, scratch.path()).unwrap();
            run.park();
            let named = run.path().to_owned();
            fs::rename(&named, scratch.path().join("aside")).unwrap();
            fs::create_dir(&named).unwrap();
            fs::write(named.join("kept"), b"x").unwrap();

            if close {
                let closed = run.close();
                assert!(
                    matches!(closed, Err(ExtractError::Refused(_))),
                    "{closed:?}"
                );
            } else {
                drop(run);
            }

            assert!(named.join("kept").is_file(), "close {close}");
        }
    }

    /// A staging run whose staged tree and snapshot each hold as many entries as the node bound
    /// is removed whole: each is charged to a removal budget of its own, so their wrapper entries
    /// do not exhaust a shared one and leave a partly removed quarantine (slopvac-8l4.9.185).
    #[test]
    fn a_staging_run_with_two_trees_at_the_node_bound_is_removed() {
        const LIMIT: usize = 8;
        let scratch = tempfile::tempdir().unwrap();
        let run = scratch.path().join("x-run");
        for child in [super::super::STAGED_TREE_DIR, super::super::SNAPSHOT_DIR] {
            fs::create_dir_all(run.join(child)).unwrap();
            for i in 0..LIMIT {
                fs::write(run.join(child).join(format!("f{i}")), b"").unwrap();
            }
        }
        let staging = Dir::open_ambient_dir(scratch.path(), cap_std::ambient_authority()).unwrap();

        let evicted = evict_run_within(&staging, OsStr::new("x-run"), None, &run, LIMIT).unwrap();

        assert_eq!(evicted, EvictedAt::Removed);
        assert_eq!(names_in(&staging).unwrap(), Vec::<OsString>::new());
    }

    /// One entry past the node bound in a staged tree quarantines the run instead of walking it.
    #[test]
    fn a_staging_run_one_entry_past_the_node_bound_is_quarantined() {
        const LIMIT: usize = 8;
        let scratch = tempfile::tempdir().unwrap();
        let run = scratch.path().join("x-run");
        let tree = run.join(super::super::STAGED_TREE_DIR);
        fs::create_dir_all(&tree).unwrap();
        for i in 0..=LIMIT {
            fs::write(tree.join(format!("f{i}")), b"").unwrap();
        }
        let staging = Dir::open_ambient_dir(scratch.path(), cap_std::ambient_authority()).unwrap();

        let evicted = evict_run_within(&staging, OsStr::new("x-run"), None, &run, LIMIT).unwrap();

        assert!(matches!(evicted, EvictedAt::Quarantined(_)), "{evicted:?}");
        assert!(!run.exists());
    }
}
