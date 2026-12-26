//! How `slopvac terms` writes a terms file it changed: through the guarded atomic write of
//! `slopvac-fs`, confined to a root directory, and only while the file still holds the text the
//! edit started from.
//!
//! The default file, `.slopvac/terms.toml` at the root of the working directory's config, is
//! confined to that root: a symlinked file or `.slopvac` directory whose target lies outside it
//! is refused with `terms-write-unsafe`, and the target keeps its bytes. A `--files` file is the
//! user's own choice of target, so its symlinks resolve first, as they did before, and the write
//! is confined to the directory that holds the resolved file. Either way the write follows no
//! symlink after that, and a file that changed since it was read is refused with
//! `terms-write-conflict`.

use std::path::{Path, PathBuf};

use slopvac_terms::{Save, TermsError, WriteProblem};

/// The [`Save`] of `slopvac terms`.
pub(super) struct Confined {
    /// The default file of the command and the canonical root of its config, when it has one.
    default: Option<(PathBuf, PathBuf)>,
}

impl Confined {
    /// A writer that confines `default`, the default terms file of the command, to `root`, the
    /// root of its config.
    pub(super) fn new(default: Option<(PathBuf, &Path)>) -> Self {
        Self {
            default: default.map(|(file, root)| {
                let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
                (file, root)
            }),
        }
    }
}

impl Save for Confined {
    fn save(
        &self,
        path: &Path,
        shown: &str,
        before: Option<&str>,
        text: &str,
    ) -> Result<(), TermsError> {
        let refused = |problem| TermsError::Write {
            path: shown.to_owned(),
            problem,
        };
        let resolved = crate::stdin::resolve_identity(path).map_err(|e| match e {
            crate::stdin::Unresolved::Parent => refused(WriteProblem::Unsafe),
            crate::stdin::Unresolved::Io(e) => TermsError::Io {
                path: shown.to_owned(),
                message: scrub(&e),
            },
        })?;
        let (root, rel) = match &self.default {
            Some((file, root)) if file == path => {
                let rel = resolved
                    .strip_prefix(root)
                    .map_err(|_| refused(WriteProblem::Unsafe))?;
                (root.clone(), rel.to_path_buf())
            }
            _ => {
                let dir = crate::stdin::walk_start(&resolved);
                let rel = resolved
                    .strip_prefix(&dir)
                    .map_err(|_| refused(WriteProblem::Unsafe))?;
                (dir.clone(), rel.to_path_buf())
            }
        };
        write(&root, &rel, before.map(str::as_bytes), text.as_bytes()).map_err(|e| match e {
            Failure::Problem(problem) => refused(problem),
            Failure::Io(message) => TermsError::Io {
                path: shown.to_owned(),
                message,
            },
        })
    }
}

/// Why [`write`] wrote nothing.
enum Failure {
    Problem(WriteProblem),
    /// The text of the I/O error, which names no path.
    Io(String),
}

/// Replace `rel` under `root` with `after`, only while it holds `before` (`None`: absent).
/// `rel` is canonical, so a directory on it that turns into a symlink meanwhile fails to open
/// and the write stops.
fn write(root: &Path, rel: &Path, before: Option<&[u8]>, after: &[u8]) -> Result<(), Failure> {
    let dir = cap_std::fs::Dir::open_ambient_dir(root, cap_std::ambient_authority())
        .map_err(|e| Failure::Io(scrub(&e)))?;
    let opts = slopvac_fs::WriteOptions::new().create_parents(true);
    let written = slopvac_fs::write_atomic_if(&dir, rel, after, opts, |parent, name| {
        holds(parent, name, before)
    });
    match written {
        Ok(()) => Ok(()),
        Err(slopvac_fs::Error::Precondition { .. }) => {
            Err(Failure::Problem(WriteProblem::Conflict))
        }
        Err(slopvac_fs::Error::UnsafeTarget { .. }) => Err(Failure::Problem(WriteProblem::Unsafe)),
        Err(e) => Err(Failure::Io(e.to_string())),
    }
}

/// Whether `name` in `parent` still holds `before`: the same bytes, or no file for `None`. An
/// entry that is not a regular file, or is over the terms file cap, holds no such text.
fn holds(
    parent: &cap_std::fs::Dir,
    name: &std::ffi::OsStr,
    before: Option<&[u8]>,
) -> std::io::Result<bool> {
    match slopvac_fs::read_capped_regular_in_with(
        parent,
        Path::new(name),
        slopvac_terms::MAX_TERMS_FILE_BYTES,
        slopvac_fs::ReadOptions::new(),
    ) {
        Ok(bytes) => Ok(before == Some(bytes.as_slice())),
        Err(e) if e.input_kind() == Some(slopvac_fs::InputKind::NotFound) => Ok(before.is_none()),
        Err(e) if e.input_kind().is_some() => Ok(false),
        Err(e) => Err(std::io::Error::other(e.to_string())),
    }
}

/// The OS text of `e`, or its kind, without a path that a library may have put in it.
fn scrub(e: &std::io::Error) -> String {
    e.raw_os_error().map_or_else(
        || e.kind().to_string(),
        |code| std::io::Error::from_raw_os_error(code).to_string(),
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

    use super::Confined;
    use slopvac_terms::{Save as _, TermsError, WriteProblem};

    /// Two edits that start from the same snapshot do not both commit: the second finds the
    /// file changed and is refused, and the first edit's bytes stay. The default file commits
    /// when it still holds the snapshot, or is still absent.
    #[test]
    fn two_edits_from_one_snapshot_do_not_both_commit() {
        let guard = tempfile::tempdir().unwrap();
        let root = guard.path().canonicalize().unwrap();
        let file = root.join(".slopvac/terms.toml");
        let saver = Confined::new(Some((file.clone(), root.as_path())));
        let shown = ".slopvac/terms.toml";

        saver.save(&file, shown, None, "first\n").unwrap();
        let second = saver.save(&file, shown, None, "second\n");
        saver
            .save(&file, shown, Some("first\n"), "third\n")
            .unwrap();
        let stale = saver.save(&file, shown, Some("first\n"), "fourth\n");

        let conflict = Err(TermsError::Write {
            path: shown.to_owned(),
            problem: WriteProblem::Conflict,
        });
        assert_eq!(second, conflict);
        assert_eq!(stale, conflict);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "third\n");
    }
}
