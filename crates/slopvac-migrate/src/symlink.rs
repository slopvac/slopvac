//! Which symlinks on the path to a config the comparison refuses (`docs/contract/config.md`,
//! section 5). A link outside the project that resolves to a proper ancestor of the project
//! root is an alias for a directory that the root already sits in, so it does not count. The
//! hosted Linux runners reach their workspace through one, as macOS reaches `/tmp`.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// The most links one resolution follows, as Linux bounds a lookup (`ELOOP`). A path that needs
/// more is refused on the link where the budget runs out.
const MAX_HOPS: usize = 40;

/// One step of a path still to resolve.
enum Step {
    Root(OsString),
    Parent,
    Name(OsString),
}

/// The first symlink on the way to `file` that the comparison refuses, from the top down. See
/// [`resolve`].
#[must_use]
pub fn symlink_on_path(file: &Path, root: &Path) -> Option<PathBuf> {
    resolve(file, root).err()
}

/// Resolve `file` one link at a time, checking every link that the resolution follows: those
/// on the spelled path and those in each link's target. A link counts unless it lies outside
/// the project and resolves to a proper ancestor of `root`. A link inside the project always
/// counts, whatever it points to. `root` is canonical.
///
/// `Ok` is the resolved path: canonical up to the first missing component, and spelled from
/// there, in the spelling of the last target. On a case-insensitive volume that spelling can
/// differ in case from the one on disk, so a caller that compares the path with canonical
/// bounds passes it through [`canonical_prefix`] first. `Err` is the first link that counts, with its parent resolved and its name kept, so
/// a link reached through an alias shows under the canonical project root.
pub(crate) fn resolve(file: &Path, root: &Path) -> Result<PathBuf, PathBuf> {
    let mut todo = steps(file);
    let mut path = PathBuf::new();
    let mut hops = 0;
    while let Some(step) = todo.pop_front() {
        let name = match step {
            Step::Root(prefix) => {
                path = PathBuf::from(prefix);
                continue;
            }
            Step::Parent => {
                // `path` holds no link, so `..` takes its last name off. The root stays.
                let up = matches!(path.components().next_back(), Some(Component::Normal(_)));
                if up {
                    path.pop();
                } else if !path.has_root() {
                    path.push("..");
                }
                continue;
            }
            Step::Name(name) => name,
        };
        let here = path.join(&name);
        let Some(target) = link_target(&here) else {
            path = here;
            continue;
        };
        hops += 1;
        if hops > MAX_HOPS || !ancestor_alias(&path, &here, root) {
            return Err(here);
        }
        // The target replaces the link, so each link in it is checked in turn.
        for step in steps(&target).into_iter().rev() {
            todo.push_front(step);
        }
    }
    Ok(path)
}

/// `path` with its longest existing prefix canonicalized and the missing rest kept as spelled.
/// Call it on a path from [`resolve`], whose every link has been checked.
pub(crate) fn canonical_prefix(path: &Path) -> PathBuf {
    let mut missing = Vec::new();
    let mut head = path;
    loop {
        if let Ok(canon) = fs::canonicalize(head) {
            return missing
                .iter()
                .rev()
                .fold(canon, |done, name| done.join(name));
        }
        match (head.parent(), head.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name);
                head = parent;
            }
            _ => return path.to_owned(),
        }
    }
}

/// The target of `path` when it is a symlink. A link whose target cannot be read resolves
/// nowhere, so it gets an empty target and [`ancestor_alias`] refuses it.
fn link_target(path: &Path) -> Option<PathBuf> {
    fs::symlink_metadata(path)
        .is_ok_and(|m| m.file_type().is_symlink())
        .then(|| fs::read_link(path).unwrap_or_default())
}

/// The steps of `path`, with `.` dropped.
fn steps(path: &Path) -> VecDeque<Step> {
    path.components()
        .filter_map(|part| match part {
            Component::Prefix(_) | Component::RootDir => {
                Some(Step::Root(part.as_os_str().to_owned()))
            }
            Component::CurDir => None,
            Component::ParentDir => Some(Step::Parent),
            Component::Normal(name) => Some(Step::Name(name.to_owned())),
        })
        .fold(VecDeque::new(), |mut all, step| {
            // A prefix and the root directory after it form one root.
            match (all.back_mut(), step) {
                (Some(Step::Root(prefix)), Step::Root(dir)) => prefix.push(dir),
                (_, step) => all.push_back(step),
            }
            all
        })
}

/// Whether `link`, in the resolved directory `parent`, lies outside the project and resolves
/// to a proper ancestor of `root`.
fn ancestor_alias(parent: &Path, link: &Path, root: &Path) -> bool {
    let to_ancestor =
        fs::canonicalize(link).is_ok_and(|canon| canon != root && root.starts_with(canon));
    let outside = fs::canonicalize(parent).is_ok_and(|parent| !parent.starts_with(root));
    to_ancestor && outside
}

#[cfg(test)]
#[cfg(unix)]
#[path = "symlink_tests.rs"]
mod tests;
