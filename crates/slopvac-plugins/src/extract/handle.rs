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
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use cap_fs_ext::{DirExt as _, FollowSymlinks, OpenOptionsFollowExt as _};
use cap_std::fs::{Dir, DirBuilder, MetadataExt as _, OpenOptions, OpenOptionsExt as _};

use super::{
    ExtractError, MAX_TREE_DEPTH, MAX_TREE_NODES, NodeBudget, QUARANTINE_PREFIX, io_err,
    open_dir_at, open_regular_at, refused,
};
use crate::messages::transport::{TransportPhrase, TransportText};
use crate::run_copy::{RemoveFailure, open_unsealed_dir, remove_sealed_tree, set_mode};

/// Create the directory `name` in `parent` with mode 0700, whatever the umask, and open it
/// without following a link.
///
/// The directory is made with mode 0700, which the umask can cut. When the handle then shows
/// another mode, the mode is set by name in `parent` and checked again through the handle, so a
/// change that reached another file is refused.
///
/// # Errors
/// The error of the create or the open, `AlreadyExists` when `name` exists, and
/// `PermissionDenied` when the mode cannot be set.
pub(crate) fn create_private_dir_at(parent: &Dir, name: impl AsRef<Path>) -> io::Result<Dir> {
    use cap_std::fs::DirBuilderExt as _;
    let name = name.as_ref();
    let mut builder = DirBuilder::new();
    builder.mode(0o700);
    parent.create_dir_with(name, &builder)?;
    let dir = parent.open_dir_nofollow(name)?;
    if dir.dir_metadata()?.mode() & 0o7777 != 0o700 {
        rustix::fs::chmodat(
            parent,
            name,
            rustix::fs::Mode::from_raw_mode(0o700),
            rustix::fs::AtFlags::empty(),
        )?;
        if dir.dir_metadata()?.mode() & 0o7777 != 0o700 {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
    }
    Ok(dir)
}

/// Create the new file `name` in `dir` for writing, without following a link. An executable
/// file gets mode 0755 through its handle, whatever the umask, since the execute bit is part of
/// the hash of a git or directory tree.
///
/// # Errors
/// The error of the open, `AlreadyExists` when `name` exists.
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
    if executable {
        file.set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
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
    let dir = open_dir_at(parent, name).map_err(|e| {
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
    set_mode(&dir, 0o700).map_err(io_err(
        TransportText::ExtractSecuring { path: shown() }.to_string(),
    ))?;
    Ok(dir)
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
#[derive(Debug)]
pub(crate) struct StagingRun {
    staging: Dir,
    name: String,
    dir: Dir,
    path: PathBuf,
    closed: bool,
}

impl StagingRun {
    /// A new staging directory in `staging`, the handle on `.staging` whose path is
    /// `staging_path`.
    ///
    /// # Errors
    /// [`ExtractError::Io`] when it cannot be made.
    pub(crate) fn create(staging: Dir, staging_path: &Path) -> Result<Self, ExtractError> {
        let failed = io_err(TransportPhrase::ExtractCreateStaging.as_static());
        let name = match random_hex() {
            Ok(hex) => format!("x-{hex}"),
            Err(e) => return Err(failed(e)),
        };
        let dir = create_private_dir_at(&staging, &name).map_err(failed)?;
        let path = staging_path.join(&name);
        Ok(Self {
            staging,
            name,
            dir,
            path,
            closed: false,
        })
    }

    /// The handle on the staging directory.
    pub(crate) fn dir(&self) -> &Dir {
        &self.dir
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

    fn remove(&self) -> Result<(), ExtractError> {
        evict_at(
            &self.staging,
            OsStr::new(&self.name),
            &[super::STAGED_TREE_DIR, super::SNAPSHOT_DIR],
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

/// What [`evict_at`] did with a tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EvictedAt {
    /// The tree is gone.
    Removed,
    /// The tree was past the walk bounds and was renamed, whole, to this name in its parent.
    Quarantined(OsString),
}

/// One directory of the eviction walk: its handle, the entries left to visit, its depth and the
/// node budget it is charged to.
struct Level {
    dir: Dir,
    entries: std::vec::IntoIter<OsString>,
    depth: usize,
    budget: usize,
}

/// Remove the tree `name` in `parent`, restoring owner access first, through handles.
///
/// A walk bounded by the node and depth limits of verification first counts the tree, unsealing
/// each directory through its own handle, and holds the handles of one directory per level. A
/// tree past those limits is renamed at once in `parent`, whole and unread past the bound, to
/// `.quarantine-<name>-<unique>`. Otherwise the tree is removed through the handles of each
/// directory, within a budget of twice the bound, and a tree that grew past it during the
/// removal is quarantined as it stands. A link at `name` is removed itself, never followed.
/// Each child of the root named in `own_budget` is counted under a node budget of its own, and
/// its depth counts from its own root. `path` names the tree in errors.
///
/// # Errors
/// [`ExtractError::Io`] when the removal or the quarantine fails.
pub(crate) fn evict_at(
    parent: &Dir,
    name: &OsStr,
    own_budget: &[&str],
    path: &Path,
) -> Result<EvictedAt, ExtractError> {
    let removing = |e: io::Error| {
        io_err(
            TransportText::ExtractRemoving {
                path: path.display().to_string(),
            }
            .to_string(),
        )(e)
    };
    match parent.symlink_metadata(name) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(EvictedAt::Removed),
        Err(e) => return Err(removing(e)),
        Ok(meta) if !meta.is_dir() => {
            return match parent.remove_file(name) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(removing(e)),
                _ => Ok(EvictedAt::Removed),
            };
        }
        Ok(_) => {}
    }
    let counted = count_within_bounds(parent, name, own_budget).map_err(removing)?;
    if !counted {
        return quarantine_at(parent, name, path);
    }
    let mut budget = MAX_TREE_NODES.saturating_mul(2);
    match remove_sealed_tree(parent, name, &mut budget) {
        Ok(()) => Ok(EvictedAt::Removed),
        Err(RemoveFailure::OverBound) => quarantine_at(parent, name, path),
        Err(RemoveFailure::Io(kind)) => Err(removing(io::Error::from(kind))),
        Err(RemoveFailure::Moved) => Err(removing(io::Error::from(io::ErrorKind::Other))),
    }
}

/// Whether the tree `name` in `parent` is within the node and depth bounds, counted as
/// [`evict_at`] says. Each directory is unsealed as the walk opens it. A directory that cannot be
/// opened or listed is skipped, as the removal then reports it.
fn count_within_bounds(parent: &Dir, name: &OsStr, own_budget: &[&str]) -> io::Result<bool> {
    let root = open_unsealed_dir(parent, name)?;
    let mut budgets = vec![NodeBudget::new(MAX_TREE_NODES)];
    let mut stack = vec![Level {
        entries: names_in(&root).unwrap_or_default().into_iter(),
        dir: root,
        depth: 0,
        budget: 0,
    }];
    while let Some(level) = stack.last_mut() {
        let Some(entry) = level.entries.next() else {
            stack.pop();
            continue;
        };
        let (depth, budget) = (level.depth, level.budget);
        if budgets[budget].charge(1).is_err() {
            return Ok(false);
        }
        let is_dir = level.dir.symlink_metadata(&entry).is_ok_and(|m| m.is_dir());
        if !is_dir {
            continue;
        }
        if depth >= MAX_TREE_DEPTH {
            return Ok(false);
        }
        let Ok(sub) = open_unsealed_dir(&level.dir, &entry) else {
            continue;
        };
        // A tree with a budget of its own is also a root for the depth bound, as it was when it
        // was verified on its own.
        let own = depth == 0 && own_budget.iter().any(|n| entry.to_str() == Some(*n));
        let next = if own {
            budgets.push(NodeBudget::new(MAX_TREE_NODES));
            budgets.len() - 1
        } else {
            budget
        };
        stack.push(Level {
            entries: names_in(&sub).unwrap_or_default().into_iter(),
            dir: sub,
            depth: if own { 0 } else { depth + 1 },
            budget: next,
        });
    }
    Ok(true)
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
