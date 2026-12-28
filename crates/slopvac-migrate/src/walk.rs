//! The one directory walk behind both the planner and the linter.

use std::fs;
use std::path::{Path, PathBuf};

use cap_fs_ext::DirExt;
use slopvac_engine::discover::FileKind;

use crate::Error;
use crate::capped::Capped;
use crate::limits::Budget;
use crate::messages::MigrateText;
use crate::plan::{BACKUPS_NAME, PROJECT_DIR};

/// A directory the walk entered, with the 2.x config files it holds.
#[derive(Debug)]
pub(crate) struct Dir {
    pub(crate) path: PathBuf,
    pub(crate) main: bool,
    pub(crate) dot: bool,
    pub(crate) pyproject: bool,
}

/// What a walk found.
#[derive(Debug, Default)]
pub(crate) struct Tree {
    /// Directories in walk order.
    pub(crate) dirs: Vec<Dir>,
    /// Markdown and MDX documents in walk order.
    pub(crate) docs: Vec<(PathBuf, FileKind)>,
    /// Directories of the built-in `exclude` list that the walk held back, in walk order. A
    /// config that re-includes one opens it ([`extend`]), and it stays in the list.
    pub(crate) held: Vec<PathBuf>,
}

fn rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// Whether a file with this name is one migrate would look at.
fn is_candidate(name: &str) -> bool {
    matches!(name, "slopvac.toml" | ".slopvac.toml" | "pyproject.toml")
        || matches!(
            FileKind::from_file_name(name),
            Some(
                FileKind::Markdown
                    | FileKind::Mdx
                    | FileKind::Html
                    | FileKind::Rst
                    | FileKind::Text
            )
        )
}

/// Whether `dir` is the root of a repository: it holds `.git`, as a directory or as a file,
/// such as a worktree or a submodule. The link itself is not followed.
pub(crate) fn is_repository(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join(".git")).is_ok_and(|m| m.is_dir() || m.is_file())
}

/// Whether a walk above the migration root ends at `dir`: a repository root, or the canonical
/// home directory `home`, as for `slopvac lint` (`docs/contract/config.md`, section 2).
pub(crate) fn is_ceiling(dir: &Path, home: Option<&Path>) -> bool {
    is_repository(dir) || home == Some(dir)
}

/// The directories whose config can cover `path`, nearest first: the ancestors of `path` at or
/// below `base`, ending after `home` when it is one of them. `slopvac lint` checks the home
/// directory's own config and then stops, so a config above it never covers `path`
/// (`docs/contract/config.md`, section 2).
pub(crate) fn enclosing_dirs<'a>(
    path: &'a Path,
    base: &'a Path,
    home: Option<&'a Path>,
) -> impl Iterator<Item = &'a Path> {
    let mut ended = false;
    path.ancestors()
        .skip(1)
        .take_while(move |dir| dir.starts_with(base))
        .take_while(move |dir| {
            let more = !ended;
            ended = home == Some(*dir);
            more
        })
}

/// Whether the lookup for `path` ends at `home`, below `base`, so no config above `base`
/// applies to it, even when no config is found on the way.
pub(crate) fn capped_by_home(path: &Path, base: &Path, home: Option<&Path>) -> bool {
    home.is_some_and(|h| h.starts_with(base) && path.starts_with(h) && path != h)
}

/// Open `dir`, a directory of [`Tree::held`], and the directories below it, adding what the walk
/// finds to `tree`, as [`discover`] adds it. `dir` stays in the held list, so a caller decides
/// each held directory once by its place there. The directory is opened as [`listed_held`]
/// opens it, so one that changed since the walk held it is not entered.
pub(crate) fn extend(
    root: &Path,
    dir: &Path,
    budget: &mut Budget,
    warnings: &mut Capped,
    tree: &mut Tree,
) -> Result<(), Error> {
    match listed_held(root, dir, budget, warnings)? {
        Some(entries) => walk_entries(root, dir, entries, budget, warnings, tree),
        None => Ok(()),
    }
}

/// The entries of the held directory `dir`, each charged to `budget`, listed through the handle
/// of [`open_held`]. `None` when that opens none.
fn listed_held(
    root: &Path,
    dir: &Path,
    budget: &mut Budget,
    warnings: &mut Capped,
) -> Result<Option<Vec<Entry>>, Error> {
    let Some(held) = open_held(root, dir, warnings)? else {
        return Ok(None);
    };
    let mut entries = Vec::new();
    for entry in held.entries().map_err(|e| Error::io(dir, e))? {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        let path = dir.join(entry.file_name());
        budget.charge_entry(&path)?;
        let kind = entry.file_type().map_err(|e| Error::io(&path, e))?;
        entries.push(Entry {
            name: entry.file_name(),
            kind: EntryKind::of(kind.is_dir(), kind.is_symlink(), kind.is_file()),
            path,
        });
    }
    Ok(Some(entries))
}

/// A handle on the held directory `dir`, reached from `root` one directory at a time without
/// following a link. `None` when a directory below `root` on the way, `dir` included, is no
/// longer one the walk enters: a link, which goes to `warnings` as [`discover`] reports one, an
/// entry that is not a directory, or, checked through its handle, the root of a nested
/// repository (`docs/contract/config.md`, section 5).
fn open_held(
    root: &Path,
    dir: &Path,
    warnings: &mut Capped,
) -> Result<Option<cap_std::fs::Dir>, Error> {
    let Ok(below) = dir.strip_prefix(root) else {
        return Ok(None);
    };
    let mut held = cap_std::fs::Dir::open_ambient_dir(root, cap_std::ambient_authority())
        .map_err(|e| Error::io(root, e))?;
    let mut path = root.to_owned();
    for name in below {
        path.push(name);
        let kind = held
            .symlink_metadata(name)
            .map_err(|e| Error::io(&path, e))?
            .file_type();
        if kind.is_symlink() {
            warn_link(root, &path, &name.to_string_lossy(), warnings);
            return Ok(None);
        }
        if !kind.is_dir() {
            return Ok(None);
        }
        held = held
            .open_dir_nofollow(name)
            .map_err(|e| Error::io(&path, e))?;
        if held
            .symlink_metadata(".git")
            .is_ok_and(|m| m.is_dir() || m.is_file())
        {
            return Ok(None);
        }
    }
    Ok(Some(held))
}

#[cfg(test)]
thread_local! {
    /// The checks made to decide whether a held directory opens, on this thread: one per
    /// governing-config decision, per directory indexed above a selected document, and per
    /// held directory looked up in that index.
    static HELD_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count one check of a held directory, so a test can bound the work of reopening.
#[cfg(test)]
pub(crate) fn held_checked() {
    HELD_CHECKS.with(|c| c.set(c.get() + 1));
}

/// The checks of held directories on this thread since the last call.
#[cfg(test)]
pub(crate) fn take_held_checks() -> usize {
    HELD_CHECKS.with(|c| c.replace(0))
}

/// Walk `root`. Every entry is charged to `budget` before it is stored. Symbolic links are
/// never followed. A directory below `root` that is the root of a nested repository is not
/// entered, so neither its configs nor its documents are read (`docs/contract/config.md`,
/// section 5). A link, a special file or an unsupported prose file that migrate could
/// have looked at goes to `warnings`.
pub(crate) fn discover(
    root: &Path,
    budget: &mut Budget,
    warnings: &mut Capped,
) -> Result<Tree, Error> {
    let mut tree = Tree::default();
    walk(root, root, budget, warnings, &mut tree)?;
    Ok(tree)
}

/// Route the directory `path`, met in `dir`: into `subdirs` to walk, into the held list when it
/// is a built-in directory, or nowhere for a backup directory, a nested repository or a
/// version-control directory.
fn enter_or_hold(
    dir: &Path,
    path: PathBuf,
    name: &str,
    subdirs: &mut Vec<PathBuf>,
    tree: &mut Tree,
) {
    // A backup directory, `.slopvac/migrate-backup`, at any depth.
    let backups = name == BACKUPS_NAME && dir.file_name().is_some_and(|n| n == PROJECT_DIR);
    if backups || is_repository(&path) {
        return;
    }
    if !slopvac_config::is_default_skipped(name) {
        subdirs.push(path);
    } else if !slopvac_fs::VCS_DIRS.contains(&name) {
        // A built-in directory stays closed unless a config re-includes it.
        tree.held.push(path);
    }
}

/// One entry of a directory that the walk lists.
struct Entry {
    path: PathBuf,
    name: std::ffi::OsString,
    kind: EntryKind,
}

/// What an entry is, as the walk routes it. A link is never followed.
#[derive(Clone, Copy)]
enum EntryKind {
    Dir,
    Symlink,
    File,
    Other,
}

impl EntryKind {
    fn of(is_dir: bool, is_symlink: bool, is_file: bool) -> Self {
        if is_dir {
            Self::Dir
        } else if is_symlink {
            Self::Symlink
        } else if is_file {
            Self::File
        } else {
            Self::Other
        }
    }
}

/// The entries of `dir`, each charged to `budget` before it is stored.
fn listed(dir: &Path, budget: &mut Budget) -> Result<Vec<Entry>, Error> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| Error::io(dir, e))? {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        let path = entry.path();
        budget.charge_entry(&path)?;
        let kind = entry.file_type().map_err(|e| Error::io(&path, e))?;
        entries.push(Entry {
            name: entry.file_name(),
            kind: EntryKind::of(kind.is_dir(), kind.is_symlink(), kind.is_file()),
            path,
        });
    }
    Ok(entries)
}

/// Warn of the link `path`, named `name`, when it leads to a directory or migrate could have
/// looked at the file it names.
fn warn_link(root: &Path, path: &Path, name: &str, warnings: &mut Capped) {
    let to_dir = fs::metadata(path).is_ok_and(|m| m.is_dir());
    if to_dir || is_candidate(name) {
        warnings.push(
            MigrateText::NotCheckedSymlink {
                path: rel(root, path),
            }
            .to_string(),
        );
    }
}

/// Route the regular file `path`, named `name`, met in the directory `here`: a config source
/// marks `here`, a Markdown or MDX document goes to `docs`, and a prose file of a kind that
/// migrate does not check goes to `warnings`.
fn route_file(
    root: &Path,
    path: PathBuf,
    name: &str,
    here: &mut Dir,
    docs: &mut Vec<(PathBuf, FileKind)>,
    warnings: &mut Capped,
) {
    match name {
        "slopvac.toml" => here.main = true,
        ".slopvac.toml" => here.dot = true,
        "pyproject.toml" => here.pyproject = true,
        _ => {}
    }
    match FileKind::from_file_name(name) {
        Some(kind @ (FileKind::Markdown | FileKind::Mdx)) => docs.push((path, kind)),
        Some(kind @ (FileKind::Html | FileKind::Rst | FileKind::Text)) => {
            warnings.push(
                MigrateText::NotCheckedKind {
                    path: rel(root, &path),
                    kind: format!("{kind:?}"),
                }
                .to_string(),
            );
        }
        _ => {}
    }
}

fn walk(
    root: &Path,
    dir: &Path,
    budget: &mut Budget,
    warnings: &mut Capped,
    tree: &mut Tree,
) -> Result<(), Error> {
    let entries = listed(dir, budget)?;
    walk_entries(root, dir, entries, budget, warnings, tree)
}

/// Route `entries`, those of `dir`, into `tree` and walk the sub-directories among them.
fn walk_entries(
    root: &Path,
    dir: &Path,
    mut entries: Vec<Entry>,
    budget: &mut Budget,
    warnings: &mut Capped,
    tree: &mut Tree,
) -> Result<(), Error> {
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let mut here = Dir {
        path: dir.to_owned(),
        main: false,
        dot: false,
        pyproject: false,
    };
    let mut subdirs = Vec::new();
    let mut docs = Vec::new();
    for Entry { path, name, kind } in entries {
        let name = name.to_string_lossy();
        match kind {
            EntryKind::Dir => enter_or_hold(dir, path, &name, &mut subdirs, tree),
            EntryKind::Symlink => warn_link(root, &path, &name, warnings),
            EntryKind::File => route_file(root, path, &name, &mut here, &mut docs, warnings),
            EntryKind::Other if is_candidate(&name) => {
                warnings.push(
                    MigrateText::NotCheckedIrregular {
                        path: rel(root, &path),
                    }
                    .to_string(),
                );
            }
            EntryKind::Other => {}
        }
    }
    tree.dirs.push(here);
    // Documents of this directory come before those of its sub-directories, each group
    // in name order.
    tree.docs.extend(docs);
    for sub in subdirs {
        walk(root, &sub, budget, warnings, tree)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "walk_tests.rs"]
mod tests;
