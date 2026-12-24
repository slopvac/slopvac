//! The one directory walk behind both the planner and the linter.

use std::fs;
use std::path::{Path, PathBuf};

use slopvac_engine::discover::{self, FileKind};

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

fn walk(
    root: &Path,
    dir: &Path,
    budget: &mut Budget,
    warnings: &mut Capped,
    tree: &mut Tree,
) -> Result<(), Error> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| Error::io(dir, e))? {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        budget.charge_entry(&entry.path())?;
        entries.push(entry);
    }
    entries.sort_by_key(fs::DirEntry::file_name);
    let mut here = Dir {
        path: dir.to_owned(),
        main: false,
        dot: false,
        pyproject: false,
    };
    let mut subdirs = Vec::new();
    let mut docs = Vec::new();
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let kind = entry.file_type().map_err(|e| Error::io(&path, e))?;
        if kind.is_dir() {
            // A backup directory, `.slopvac/migrate-backup`, at any depth.
            let backups = name == BACKUPS_NAME && dir.file_name().is_some_and(|n| n == PROJECT_DIR);
            if !backups && !discover::SKIP_DIRS.contains(&name.as_ref()) && !is_repository(&path) {
                subdirs.push(path);
            }
        } else if kind.is_symlink() {
            let to_dir = fs::metadata(&path).is_ok_and(|m| m.is_dir());
            if to_dir || is_candidate(&name) {
                warnings.push(
                    MigrateText::NotCheckedSymlink {
                        path: rel(root, &path),
                    }
                    .to_string(),
                );
            }
        } else if kind.is_file() {
            match name.as_ref() {
                "slopvac.toml" => here.main = true,
                ".slopvac.toml" => here.dot = true,
                "pyproject.toml" => here.pyproject = true,
                _ => {}
            }
            match FileKind::from_file_name(&name) {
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
        } else if is_candidate(&name) {
            warnings.push(
                MigrateText::NotCheckedIrregular {
                    path: rel(root, &path),
                }
                .to_string(),
            );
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
