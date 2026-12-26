//! The link rule for a path the user names for a write (contract policies, section 1.8).
//!
//! `reference --write`, `lint --out` and `init --path` share it: the path resolves one
//! component at a time, so `..` after a link leaves the link's target; below the working
//! directory a link in any directory of the path or at the file refuses the write; outside
//! it only a link at the file refuses it.

use std::path::{Path, PathBuf};

use slopvac_fs::{InputKind, WriteOptions};

/// Why a guarded write was refused or failed, in the words the caller puts in its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GuardedWriteError {
    /// The link refusal, an I/O error kind or the write error.
    pub(crate) reason: String,
}

impl GuardedWriteError {
    fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

/// Where `lint --out` wrote, spelled for the person and for the opener.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Written {
    /// The path to print: the user's spelling when it reaches the file, else `resolved`.
    pub(crate) shown: PathBuf,
    /// The path without `..` or links, which the opener can open.
    pub(crate) resolved: PathBuf,
}

/// A path that passed the link rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    /// The working directory the rule measured against.
    cwd: PathBuf,
    /// The path after stepwise resolution, absolute.
    pub(crate) path: PathBuf,
}

/// Resolve `path` and refuse it when the link rule does, a link at the file included.
///
/// # Errors
/// The working directory or the path cannot resolve, or a link lies below the working
/// directory or at the file (reason `symlink`).
pub(crate) fn guard(path: &Path) -> Result<Target, GuardedWriteError> {
    refuse_directory_suffix(path)?;
    let target = resolve_target(path)?;
    if std::fs::symlink_metadata(&target.path).is_ok_and(|meta| meta.is_symlink()) {
        return Err(GuardedWriteError::new(InputKind::Symlink.as_str()));
    }
    Ok(target)
}

/// Refuse a path spelled as a directory (a trailing separator or `.` component) unless it
/// names a real directory: stepwise resolution drops the suffix, which would let a write
/// replace a file the filesystem refuses to name that way. Nothing is created or written.
fn refuse_directory_suffix(path: &Path) -> Result<(), GuardedWriteError> {
    let text = path.to_string_lossy();
    let spelled_as_directory = text.ends_with('/') || text.ends_with("/.") || text == ".";
    if !spelled_as_directory {
        return Ok(());
    }
    let cwd = std::env::current_dir().map_err(|e| GuardedWriteError::new(e.kind().to_string()))?;
    let joined = cwd.join(path);
    if joined.is_dir() {
        return Ok(());
    }
    // The suffix is dropped: the kernel refuses `file/` itself, which hides that `file` exists.
    let named: PathBuf = cwd.join(path.components().collect::<PathBuf>());
    let kind = if named.symlink_metadata().is_ok() {
        std::io::ErrorKind::NotADirectory
    } else {
        std::io::ErrorKind::IsADirectory
    };
    Err(GuardedWriteError::new(kind.to_string()))
}

/// Resolve `path` and refuse a link in a directory of it that the rule forbids.
fn resolve_target(path: &Path) -> Result<Target, GuardedWriteError> {
    let cwd = std::env::current_dir().map_err(|e| GuardedWriteError::new(e.kind().to_string()))?;
    let resolved = slopvac_fs::resolve_stepwise(&cwd, path)
        .map_err(|e| GuardedWriteError::new(e.kind().to_string()))?;
    let real_cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.clone());
    if resolved
        .links
        .iter()
        .any(|dir| link_below(dir, &cwd, &real_cwd))
    {
        return Err(GuardedWriteError::new(InputKind::Symlink.as_str()));
    }
    Ok(Target {
        cwd,
        path: resolved.path,
    })
}

/// Whether `dir`, a directory that holds a link, sits below the working directory. The
/// decision is by identity, not spelling: `dir` is canonicalised when it can be, then it and
/// each of its ancestors are compared with the working directory's metadata by device and
/// inode (`slopvac_fs::same_file`). A canonical string is no identity: on a case-folded
/// directory the resolved spelling can differ from the working directory's. When `dir` cannot
/// be resolved, the spelling decides.
fn link_below(dir: &Path, cwd: &Path, real_cwd: &Path) -> bool {
    let Ok(canonical) = dir.canonicalize() else {
        return dir.starts_with(cwd);
    };
    let Ok(identity) = std::fs::metadata(real_cwd) else {
        return canonical.starts_with(real_cwd) || dir.starts_with(cwd);
    };
    canonical.ancestors().any(|ancestor| {
        std::fs::metadata(ancestor).is_ok_and(|meta| slopvac_fs::same_file(&meta, &identity))
    })
}

/// Write `bytes` to `path` in one atomic replace, creating missing parent directories,
/// after the link rule accepts the path. A link at the file is left to
/// `slopvac_fs::write_atomic`, which refuses it without a window between check and write.
///
/// A file under the working directory is written through a handle on that directory, and
/// `slopvac_fs::write_atomic` opens every directory below it without following a link, so a
/// link that appears after the resolution is refused too. A file outside the working
/// directory is written through a handle on its parent, so only a link at the file itself is
/// refused there.
///
/// # Errors
/// The link rule refuses the path, or creating, writing or replacing the file fails.
pub(crate) fn write_guarded(
    path: &Path,
    bytes: &[u8],
    opts: WriteOptions,
) -> Result<(), GuardedWriteError> {
    let target = resolve_target(path)?;
    write_resolved(target, bytes, opts).map(|_| ())
}

/// [`write_guarded`] for `lint --out`: also refuses a path spelled as a directory unless it
/// names one, and a destination the `out-names-input` probes did not look at. Nothing is
/// created or written when it refuses.
///
/// # Errors
/// As [`write_guarded`], or the path is spelled as a directory, or the probes and the
/// stepwise resolution name different destinations (reason `symlink`).
///
/// Returns the two paths of the file written. `resolved` is absolute, with no `..` component
/// and no link left in it, so it stays the same file if the working directory changes later:
/// the opener takes it. `shown` is the spelling the user gave when that spelling, taken from
/// the working directory, names the written file (same device and inode), and otherwise
/// `resolved` relative to the working directory when the file lies under it, absolute if not.
pub(crate) fn write_out(
    path: &Path,
    bytes: &[u8],
    opts: WriteOptions,
) -> Result<Written, GuardedWriteError> {
    refuse_directory_suffix(path)?;
    let target = resolve_target(path)?;
    // The `out-names-input` probes read the path through `resolve_target` of the engine, which
    // can disagree with the stepwise walk after a link: refuse a write that would land where
    // they did not look.
    let probed = target
        .cwd
        .join(slopvac_engine::discover::resolve_target(path));
    if settled(&probed) != settled(&target.path) {
        return Err(GuardedWriteError::new(InputKind::Symlink.as_str()));
    }
    let short = target
        .path
        .strip_prefix(&target.cwd)
        .map_or_else(|_| target.path.clone(), Path::to_path_buf);
    let cwd = target.cwd.clone();
    let full = target.path.clone();
    let resolved = write_resolved(target, bytes, opts)?;
    let reaches = |spelled: &Path| {
        let (Ok(a), Ok(b)) = (
            std::fs::metadata(cwd.join(spelled)),
            std::fs::metadata(&full),
        ) else {
            return false;
        };
        slopvac_fs::same_file(&a, &b)
    };
    let shown = if reaches(path) {
        path.to_path_buf()
    } else {
        short
    };
    Ok(Written { shown, resolved })
}

/// Write to a target that passed the link rule, and return its resolved path.
fn write_resolved(
    target: Target,
    bytes: &[u8],
    opts: WriteOptions,
) -> Result<PathBuf, GuardedWriteError> {
    let full = target.path;
    let cwd = target.cwd;
    let (base, rel, opts) = if let Ok(rel) = full.strip_prefix(&cwd) {
        (cwd.clone(), rel.to_path_buf(), opts.create_parents(true))
    } else {
        let (Some(parent), Some(name)) = (full.parent(), full.file_name()) else {
            return Err(GuardedWriteError::new(
                std::io::ErrorKind::InvalidInput.to_string(),
            ));
        };
        std::fs::create_dir_all(parent)
            .map_err(|e| GuardedWriteError::new(e.kind().to_string()))?;
        (parent.to_path_buf(), PathBuf::from(name), opts)
    };
    let dir = cap_std::fs::Dir::open_ambient_dir(&base, cap_std::ambient_authority())
        .map_err(|e| GuardedWriteError::new(e.kind().to_string()))?;
    // Every guarded write is host output: the values granted to plugins are redacted.
    let bytes = slopvac_plugins::granted::redact(bytes);
    slopvac_fs::write_atomic(&dir, &rel, &bytes, opts)
        .map_err(|e| GuardedWriteError::new(e.to_string()))?;
    Ok(full)
}

/// `path` with its deepest existing ancestor canonicalised and the missing rest appended, so
/// two spellings of one destination compare equal. A dangling link on the way is followed to
/// where it points, as the write would create it.
fn settled(path: &Path) -> PathBuf {
    settled_within(path, 40)
}

fn settled_within(path: &Path, budget: u8) -> PathBuf {
    let mut rest = Vec::new();
    let mut head = path;
    let base = loop {
        if let Ok(canonical) = head.canonicalize() {
            break canonical;
        }
        if budget > 0
            && let (Ok(link), Some(parent)) = (std::fs::read_link(head), head.parent())
        {
            break settled_within(&parent.join(link), budget - 1);
        }
        match (head.parent(), head.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name);
                head = parent;
            }
            _ => return path.to_path_buf(),
        }
    };
    rest.iter().rev().fold(base, |acc, name| acc.join(name))
}

#[cfg(test)]
mod tests {
    use super::link_below;
    use std::os::unix::fs::symlink;

    /// A directory reached through a link to the working directory is below it, though no
    /// prefix of its path spells the working directory.
    #[test]
    fn an_ancestor_that_is_the_working_directory_by_identity_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let cwd = root.join("work");
        std::fs::create_dir_all(cwd.join("sub/deep")).unwrap();
        std::fs::create_dir(root.join("other")).unwrap();
        let alias = root.join("alias");
        symlink(&cwd, &alias).unwrap();

        // The working directory itself is a symlinked spelling; its real path is `cwd`.
        assert!(link_below(&alias.join("sub/deep"), &alias, &cwd));
        assert!(link_below(&alias, &alias, &cwd));
        assert!(!link_below(&root.join("other"), &alias, &cwd));
        assert!(!link_below(&root, &alias, &cwd));

        // A working directory spelled differently from the resolved path (here with a `..`, on
        // a casefolded volume with another case) is still found by identity.
        let respelled = cwd.join("sub/..");
        assert!(link_below(&cwd.join("sub/deep"), &respelled, &respelled));
    }
}
