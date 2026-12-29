//! How `slopvac terms` writes a terms file it changed: through the guarded atomic write of
//! `slopvac-fs`, confined to a root directory, under an advisory lock, and only while the file
//! still holds the text the edit started from.
//!
//! The default file, `.slopvac/terms.toml` at the root of the working directory's config, is
//! confined to that root: a symlinked file or `.slopvac` directory whose target lies outside it
//! is refused with `terms-write-unsafe`, and the target keeps its bytes. A `--files` file is the
//! user's own choice of target, so its symlinks resolve first, as they did before, and the write
//! is confined to the directory that holds the resolved file. Which of the two a file is comes
//! from the [`WriteTarget`] of the command, never from comparing paths. Either way the write
//! follows no symlink after that.
//!
//! The read, the edit, the compare and the rename run under an exclusive OS lock (`flock`) on
//! the lock file `.<name>.lock` beside the file, opened without following a link: the command
//! takes it with [`Confined::hold`] before it reads the file. A file that does not exist yet is
//! locked at its save instead, so a command that stops before then leaves no lock file and no
//! directory; the lock file of an existing file appears with the first command that may change
//! it, even one that then changes nothing, such as a `remove` of a missing term. A writer that finds the
//! lock held is refused with `terms-write-conflict`, since the file is being changed under it; a
//! file that changed since it was read is refused the same way. The OS drops the lock when its
//! holder exits, so a lock file that a dead process left behind blocks nothing. A lock that
//! cannot be opened or taken is `terms-io`, and the file is not written. An editor that
//! rewrites the file without the lock is not ordered by it: only the compare guards against it.

use std::path::{Path, PathBuf};

use slopvac_terms::{Save, TermsError, WriteProblem};

/// Which file a `terms` command writes, and where it came from.
pub(super) enum WriteTarget {
    /// The command named its files with `--files`: each is written where its symlinks lead.
    Named,
    /// The command writes the default file `file` of its config, confined to `root`.
    Default { file: PathBuf, root: PathBuf },
    /// The command has no file to write: a save is refused.
    None,
}

impl WriteTarget {
    /// The default file `file`, confined to `root`, the root of its config.
    pub(super) fn default_in(file: PathBuf, root: &Path) -> Self {
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        Self::Default { file, root }
    }
}

/// The [`Save`] of `slopvac terms`.
pub(super) struct Confined {
    target: WriteTarget,
    /// The lock that [`Confined::hold`] took, with the root and the relative path it covers.
    held: std::cell::OnceCell<(PathBuf, PathBuf, std::fs::File)>,
    /// The path and the text of each save that wrote, in order.
    written: std::cell::RefCell<Vec<(PathBuf, String)>>,
}

impl Confined {
    /// A writer of `target`.
    pub(super) const fn new(target: WriteTarget) -> Self {
        Self {
            target,
            held: std::cell::OnceCell::new(),
            written: std::cell::RefCell::new(Vec::new()),
        }
    }

    /// The path and the text of each save that wrote, in order: the text that the command
    /// checked against its read, confined and under the lock.
    pub(super) fn written(&self) -> Vec<(PathBuf, String)> {
        self.written.borrow().clone()
    }

    /// Take the lock of `path`, the file the command changes, before the command reads it, and
    /// keep it until the writer is dropped, so the read, the edit, the compare and the rename
    /// all run under it. A default file that leads outside its root is refused here, before
    /// anything reads it, so the refusal does not depend on what the file holds. A file that is
    /// not there is not locked here: its save locks it.
    ///
    /// # Errors
    /// [`TermsError::Write`] with [`WriteProblem::Conflict`] when another writer holds the
    /// lock, or [`WriteProblem::Unsafe`]; [`TermsError::Io`] when the lock cannot be taken.
    pub(super) fn hold(&self, path: &Path, shown: &str) -> Result<(), TermsError> {
        let (root, rel) = self.locate(path, shown)?;
        // A file that is not there yet has no text to snapshot: the save takes the lock, and its
        // compare refuses a file that appeared meanwhile. So a hold creates no directory and no
        // lock file for it.
        if std::fs::symlink_metadata(root.join(&rel))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(());
        }
        let dir = cap_std::fs::Dir::open_ambient_dir(&root, cap_std::ambient_authority())
            .map_err(|e| io_error(shown, scrub(&e)))?;
        let file = lock(&dir, &rel).map_err(|e| failed(shown, e))?;
        // A second hold keeps the first lock: the command changes one file.
        let _ = self.held.set((root, rel, file));
        Ok(())
    }

    /// The root that the write of `path` is confined to, and the path under it.
    fn locate(&self, path: &Path, shown: &str) -> Result<(PathBuf, PathBuf), TermsError> {
        match &self.target {
            // The command writes only its default file; any other path is not its target.
            WriteTarget::Default { file, root } if file == path => {
                Ok((root.clone(), confine(file, root, shown)?))
            }
            WriteTarget::Default { .. } | WriteTarget::None => Err(unsafe_write(shown)),
            WriteTarget::Named => {
                let resolved = resolve(path, shown)?;
                let dir = crate::stdin::walk_start(&resolved);
                let rel = resolved
                    .strip_prefix(&dir)
                    .map_err(|_| unsafe_write(shown))?
                    .to_path_buf();
                Ok((dir, rel))
            }
        }
    }
}

/// The terms error of `failure` for the file shown as `shown`.
fn failed(shown: &str, failure: Failure) -> TermsError {
    match failure {
        Failure::Problem(problem) => TermsError::Write {
            path: shown.to_owned(),
            problem,
        },
        Failure::Io(message) => io_error(shown, message),
    }
}

/// The resolved `file` relative to `root`, or the refusal of a file outside it.
fn confine(file: &Path, root: &Path, shown: &str) -> Result<PathBuf, TermsError> {
    let resolved = resolve(file, shown)?;
    resolved
        .strip_prefix(root)
        .map(Path::to_path_buf)
        .map_err(|_| unsafe_write(shown))
}

fn unsafe_write(shown: &str) -> TermsError {
    TermsError::Write {
        path: shown.to_owned(),
        problem: WriteProblem::Unsafe,
    }
}

fn io_error(shown: &str, message: String) -> TermsError {
    TermsError::Io {
        path: shown.to_owned(),
        message,
    }
}

/// `path` with its symlinks resolved, as far as it exists.
fn resolve(path: &Path, shown: &str) -> Result<PathBuf, TermsError> {
    crate::stdin::resolve_identity(path).map_err(|e| match e {
        crate::stdin::Unresolved::Parent => unsafe_write(shown),
        crate::stdin::Unresolved::Io(e) => io_error(shown, scrub(&e)),
    })
}

impl Save for Confined {
    fn save(
        &self,
        path: &Path,
        shown: &str,
        before: Option<&str>,
        text: &str,
    ) -> Result<(), TermsError> {
        let (root, rel) = self.locate(path, shown)?;
        let held = self
            .held
            .get()
            .is_some_and(|(r, p, _)| *r == root && *p == rel);
        write(
            &root,
            &rel,
            held,
            before.map(str::as_bytes),
            text.as_bytes(),
        )
        .map_err(|e| failed(shown, e))?;
        self.written
            .borrow_mut()
            .push((path.to_path_buf(), text.to_owned()));
        Ok(())
    }
}

/// Why [`write()`] wrote nothing.
enum Failure {
    Problem(WriteProblem),
    /// The text of the I/O error, which names no path.
    Io(String),
}

/// Replace `rel` under `root` with `after`, only while it holds `before` (`None`: absent), under
/// the lock of [`lock`]: the one the writer `held` already, else one taken here. `rel` is
/// canonical, so a directory on it that turns into a symlink meanwhile fails to open and the
/// write stops.
fn write(
    root: &Path,
    rel: &Path,
    held: bool,
    before: Option<&[u8]>,
    after: &[u8],
) -> Result<(), Failure> {
    let dir = cap_std::fs::Dir::open_ambient_dir(root, cap_std::ambient_authority())
        .map_err(|e| Failure::Io(scrub(&e)))?;
    // Another handle of the same lock file would conflict with the lock this process holds.
    let _lock = if held { None } else { Some(lock(&dir, rel)?) };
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

/// The name of the lock file of the file `name`.
fn lock_name(name: &std::ffi::OsStr) -> std::ffi::OsString {
    let mut lock = std::ffi::OsString::from(".");
    lock.push(name);
    lock.push(".lock");
    lock
}

/// Take the exclusive lock of `rel` under `dir`: the lock file `.<name>.lock` in the directory
/// of `rel`, created there when absent and opened without following a link. The lock lasts
/// until the returned file is dropped, and the OS drops it when the process exits. A lock that
/// another writer holds is a conflict; one that cannot be opened or taken is an I/O failure.
fn lock(dir: &cap_std::fs::Dir, rel: &Path) -> Result<std::fs::File, Failure> {
    let io = |e: std::io::Error| Failure::Io(scrub(&e));
    let name = rel
        .file_name()
        .ok_or(Failure::Problem(WriteProblem::Unsafe))?;
    let parent = match rel.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(parent) => {
            dir.create_dir_all(parent).map_err(io)?;
            dir.open_dir(parent).map_err(io)?
        }
        None => dir.try_clone().map_err(io)?,
    };
    let file = slopvac_fs::owned::open_lock_file(&parent, &lock_name(name)).map_err(io)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(Failure::Problem(WriteProblem::Conflict)),
        Err(std::fs::TryLockError::Error(e)) => Err(io(e)),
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

    use super::{Confined, WriteTarget};
    use slopvac_terms::{Save as _, TermsError, WriteProblem};
    use std::path::{Path, PathBuf};

    const SHOWN: &str = ".slopvac/terms.toml";

    /// A writer of the default file of a fresh root, the root and the file.
    fn fresh() -> (tempfile::TempDir, PathBuf, Confined) {
        let guard = tempfile::tempdir().unwrap();
        let root = guard.path().canonicalize().unwrap();
        let file = root.join(SHOWN);
        let saver = Confined::new(WriteTarget::default_in(file.clone(), &root));
        (guard, file, saver)
    }

    fn refused(problem: WriteProblem) -> Result<(), TermsError> {
        Err(TermsError::Write {
            path: SHOWN.to_owned(),
            problem,
        })
    }

    /// The lock of `file`, opened as a second writer opens it.
    fn lock_of(file: &Path) -> std::fs::File {
        let dir = file.parent().unwrap();
        std::fs::create_dir_all(dir).unwrap();
        let name = format!(".{}.lock", file.file_name().unwrap().to_str().unwrap());
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(name))
            .unwrap()
    }

    /// Two edits that start from the same snapshot do not both commit: the second finds the
    /// file changed and is refused, and the first edit's bytes stay. The default file commits
    /// when it still holds the snapshot, or is still absent.
    #[test]
    fn two_edits_from_one_snapshot_do_not_both_commit() {
        let (_guard, file, saver) = fresh();

        saver.save(&file, SHOWN, None, "first\n").unwrap();
        let second = saver.save(&file, SHOWN, None, "second\n");
        saver
            .save(&file, SHOWN, Some("first\n"), "third\n")
            .unwrap();
        let stale = saver.save(&file, SHOWN, Some("first\n"), "fourth\n");

        assert_eq!(second, refused(WriteProblem::Conflict));
        assert_eq!(stale, refused(WriteProblem::Conflict));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "third\n");
    }

    /// Two writers commit the same snapshot at once: while the first holds the lock between
    /// its compare and its rename, the second is refused, and only the first one's bytes
    /// land. The test holds the lock as the first writer, so no timing takes part.
    #[test]
    fn a_writer_inside_the_commit_of_another_is_refused() {
        let (_guard, file, saver) = fresh();
        saver.save(&file, SHOWN, None, "base\n").unwrap();

        let first = lock_of(&file);
        first.lock().unwrap();
        let second = saver.save(&file, SHOWN, Some("base\n"), "second\n");
        // The first writer's rename, still under its lock.
        std::fs::write(&file, "first\n").unwrap();
        drop(first);

        assert_eq!(second, refused(WriteProblem::Conflict));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "first\n");
        // Once the lock is free, the second writer's snapshot is stale.
        let later = saver.save(&file, SHOWN, Some("base\n"), "second\n");
        assert_eq!(later, refused(WriteProblem::Conflict));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "first\n");
    }

    /// A lock file that an earlier writer left behind, locked and then released as the OS
    /// releases the lock of a process that exits, blocks no later write.
    #[test]
    fn a_lock_file_left_behind_blocks_no_write() {
        let (_guard, file, saver) = fresh();
        let earlier = lock_of(&file);
        earlier.lock().unwrap();
        drop(earlier);

        saver.save(&file, SHOWN, None, "after\n").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "after\n");
    }

    /// A lock that cannot be opened is an I/O refusal, and the file is not written unlocked.
    #[cfg(unix)]
    #[rstest::rstest]
    #[case::directory(false)]
    #[case::symlink(true)]
    fn a_lock_that_cannot_be_taken_writes_nothing(#[case] link: bool) {
        let (guard, file, saver) = fresh();
        let lock = file.parent().unwrap().join(".terms.toml.lock");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        if link {
            let target = guard.path().join("elsewhere");
            std::os::unix::fs::symlink(&target, &lock).unwrap();
        } else {
            std::fs::create_dir(&lock).unwrap();
        }

        let result = saver.save(&file, SHOWN, None, "x\n");

        assert!(
            matches!(&result, Err(TermsError::Io { path, .. }) if path == SHOWN),
            "{result:?}"
        );
        assert!(!file.exists());
        assert!(!guard.path().join("elsewhere").exists());
    }

    /// A default target writes only its own file, and a writer with no target writes nothing.
    #[test]
    fn a_default_target_writes_no_other_file_and_none_writes_nothing() {
        let (guard, file, saver) = fresh();
        let other = guard.path().join("other.toml");
        let none = Confined::new(WriteTarget::None);

        assert_eq!(
            saver.save(&other, SHOWN, None, "x\n"),
            refused(WriteProblem::Unsafe)
        );
        assert_eq!(
            none.save(&file, SHOWN, None, "x\n"),
            refused(WriteProblem::Unsafe)
        );
        assert!(!other.exists());
        assert!(!file.exists());
    }

    /// The lock that a real first writer takes with [`Confined::hold`] lasts while that writer
    /// lives: a second writer that read its snapshot meanwhile is refused at its save and its
    /// own hold, and the first writer still commits. Once the first is dropped, the second's
    /// stale snapshot is refused by the compare.
    #[test]
    fn the_hold_of_a_first_writer_refuses_a_second_until_it_is_dropped() {
        let (_guard, file, first) = fresh();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "base\n").unwrap();
        let root = file.parent().unwrap().parent().unwrap().to_path_buf();
        let second = Confined::new(WriteTarget::default_in(file.clone(), &root));

        first.hold(&file, SHOWN).unwrap();
        // The second writer's snapshot, read while the first holds the lock.
        let snapshot = std::fs::read_to_string(&file).unwrap();
        let saved = second.save(&file, SHOWN, Some(&snapshot), "second\n");
        let held = second.hold(&file, SHOWN);
        first.save(&file, SHOWN, Some("base\n"), "first\n").unwrap();
        drop(first);
        let stale = second.save(&file, SHOWN, Some(&snapshot), "second\n");

        assert_eq!(saved, refused(WriteProblem::Conflict));
        assert_eq!(held, refused(WriteProblem::Conflict));
        assert_eq!(stale, refused(WriteProblem::Conflict));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "first\n");
    }

    /// A hold of a file that does not exist yet creates nothing: no directory and no lock file.
    /// The save takes the lock, and its compare refuses a file that appeared meanwhile.
    #[test]
    fn a_hold_of_an_absent_file_creates_nothing() {
        let (_guard, file, saver) = fresh();

        saver.hold(&file, SHOWN).unwrap();

        assert!(!file.parent().unwrap().exists());
        saver.save(&file, SHOWN, None, "x\n").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "x\n");
    }
}
