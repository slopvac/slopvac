//! Project file access anchored to a directory handle.
//!
//! Every read and write goes through a `cap_std` directory opened once for the
//! project root. Path resolution happens inside the kernel relative to that
//! handle, so a directory swapped for a symlink between a check and its use
//! cannot lead outside the project (CWE-59, CWE-367). Absolute symlinks and links
//! that climb out of the root fail with [`AgentsError::UnsafeTarget`].
//!
//! One lookup is outside that confinement: `Project::retained_identity` compares a file that
//! setup only leaves alone, such as a peer harness's steering file or a skill it keeps. It reads
//! metadata only, follows every link (also absolute ones and ones that leave the project), and
//! applies no target policy. On Unix it is a `stat` relative to the project directory handle.
//!
//! Identity limit: without inodes (every platform but Unix), a file is identified by its
//! canonical absolute path, on the write side and the retained side alike
//! (`written_path_identity`, `retained_path_identity`). Two spellings of one path, a
//! link, and a relative or absolute `--root` therefore compare equal, but a hard link of a
//! written target is a different path and is not caught there. A file identity through the
//! platform file id needs a Windows binding that the workspace does not carry.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::Dir;

use crate::error::AgentsError;

/// Longest symlink chain setup follows for a steering file.
const MAX_LINKS: usize = 8;

/// A project directory opened as a capability.
pub struct Project {
    dir: Dir,
    root: PathBuf,
}

/// A point inside a read, write or delete where a test can change the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The final look at the target comes next, and its open follows.
    FinalOpen,
    /// The path is resolved, and the open comes next.
    Open,
    /// The new state is ready, and the final check against the expected bytes
    /// comes next.
    Commit,
}

/// The I/O cause of a failed confined read, or a plain error when it carries none. Only the
/// kind and the OS code are kept, so the error chain holds no path.
pub(crate) fn read_failure(e: &slopvac_fs::Error) -> std::io::Error {
    match std::error::Error::source(e).and_then(|s| s.downcast_ref::<std::io::Error>()) {
        Some(io) => io.raw_os_error().map_or_else(
            || std::io::Error::from(io.kind()),
            std::io::Error::from_raw_os_error,
        ),
        None => std::io::Error::other(e.to_string()),
    }
}

/// One step of a path being resolved.
enum Step {
    Name(OsString),
    Up,
}

/// Split a relative path into steps; `None` for an absolute path or a prefix.
fn steps(path: &Path) -> Option<VecDeque<Step>> {
    let mut out = VecDeque::new();
    for part in path.components() {
        match part {
            Component::Normal(p) => out.push_back(Step::Name(p.to_owned())),
            Component::ParentDir => out.push_back(Step::Up),
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

fn is_git(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|n| n.eq_ignore_ascii_case(".git"))
}

/// Check a project-relative target lexically: normal components only, no
/// `.git`, and a `.md` file name.
pub fn target(relative: &str) -> Result<PathBuf, AgentsError> {
    let bad = || AgentsError::UnsafeTarget(relative.to_owned());
    let mut clean = PathBuf::new();
    for part in Path::new(relative).components() {
        match part {
            Component::Normal(p) if !is_git(p) => clean.push(p),
            _ => return Err(bad()),
        }
    }
    if clean.extension().and_then(|e| e.to_str()) != Some("md") {
        return Err(bad());
    }
    Ok(clean)
}

/// What [`Project::identity`] compares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Identity {
    /// An existing file: device and inode.
    #[cfg_attr(not(unix), allow(dead_code, reason = "only unix has inodes"))]
    File(u64, u64),
    /// A destination with no file yet, or any destination without inodes. Two spellings of a
    /// missing destination differ here even when a case-insensitive volume would make them one
    /// file (`README.md` and `readme.md`), because no inode exists to compare. On Unix, once
    /// a write creates the file, the spellings share an inode and compare equal. Elsewhere
    /// they compare by canonical path, so they are equal only where canonicalization returns
    /// the stored spelling. Setup compares before it writes, so it sees the limit either way;
    /// the built-in setup contract (`docs/contract/policies.md:443`) governs.
    Path(PathBuf),
}

/// The identity of write target `dest`, resolved relative to `root`, without inodes: the
/// canonical path of the file, or of `root` joined with `dest` when there is no file yet.
/// It uses the same base as [`retained_path_identity`], so the two compare.
#[cfg_attr(unix, allow(dead_code, reason = "unix compares inodes; tests use it"))]
pub(crate) fn written_path_identity(root: &Path, dest: &Path) -> std::io::Result<Identity> {
    match std::fs::canonicalize(root.join(dest)) {
        Ok(full) => Ok(Identity::Path(full)),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            Ok(Identity::Path(std::fs::canonicalize(root)?.join(dest)))
        }
        Err(e) => Err(e),
    }
}

/// The identity of retained path `rel` under `root`, without inodes: the canonical path of
/// the file it names, following every link, or `None` when it names no file.
#[cfg_attr(unix, allow(dead_code, reason = "unix compares inodes; tests use it"))]
pub(crate) fn retained_path_identity(root: &Path, rel: &Path) -> std::io::Result<Option<Identity>> {
    match std::fs::canonicalize(root.join(rel)) {
        Ok(full) => Ok(Some(Identity::Path(full))),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Whether `e` failed because a component of the path is a regular file, so the path names
/// no file and holds no link after that component.
pub(crate) fn under_a_file(e: &AgentsError) -> bool {
    matches!(e, AgentsError::Io { source, .. } if source.kind() == ErrorKind::NotADirectory)
}

impl Project {
    /// Open the project root.
    pub fn open(root: &Path) -> Result<Self, AgentsError> {
        let dir = Dir::open_ambient_dir(root, ambient_authority())
            .map_err(|e| AgentsError::io(".", e))?;
        Ok(Self {
            dir,
            root: root.to_owned(),
        })
    }

    /// The handle of the project root.
    pub(crate) fn dir(&self) -> &Dir {
        &self.dir
    }

    /// The path to show a user for `rel`.
    #[must_use]
    pub fn display(&self, rel: &Path) -> String {
        self.root.join(rel).display().to_string()
    }

    fn map(rel: &Path, e: std::io::Error) -> AgentsError {
        if e.kind() == ErrorKind::PermissionDenied && e.to_string().contains("outside") {
            AgentsError::UnsafeTarget(rel.display().to_string())
        } else {
            AgentsError::io(rel, e)
        }
    }

    /// Resolve every symlink in `rel`, ancestors included, to a plain path inside
    /// the project, then apply the target policy to the destination: no `.git`
    /// component (any case) and a `.md` file name. A link that climbs out of the
    /// project, is absolute, or loops fails with `UnsafeTarget`.
    ///
    /// Trade-off: the policy check reads the links once, and the resolved path is
    /// then opened through the directory handle. The handle keeps every access
    /// inside the project, but a process that rewrites links in the project between
    /// the check and the open could still aim a component at `.git`. A process that
    /// can do that can write `.git` directly, so for a same-user CLI the check is a
    /// guard against mistakes, not a sandbox.
    pub(crate) fn resolve(&self, rel: &Path) -> Result<PathBuf, AgentsError> {
        let done = self.walk(rel, &mut |_| Ok(()))?;
        if done.extension().and_then(|e| e.to_str()) != Some("md") {
            return Err(AgentsError::UnsafeTarget(rel.display().to_string()));
        }
        Ok(done)
    }

    /// The first symlink on the way to `rel`, the destination included, whose target is
    /// missing (or lies under a file that is no directory), as a path in the project with no
    /// link before it. A link out of the project, absolute or climbing, is followed outside
    /// the project as setup's retained lookup follows it, and counts when its missing target
    /// lies in the project, where one of init's writes can create it. `None` when every link
    /// on the way names a file or directory, and when the walk stops at a link that loops or
    /// leaves the project to a missing file there: those are not dangling, and the write
    /// checks refuse them where they matter.
    ///
    /// # Errors
    /// An I/O failure while reading a component or a link.
    pub(crate) fn dangling_link(&self, rel: &Path) -> Result<Option<PathBuf>, AgentsError> {
        let mut found = None;
        let walked = self.walk(rel, &mut |link| {
            let missing = match self.dir.metadata(link) {
                Ok(_) => false,
                Err(e) => {
                    matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
                        || self.dangles_into_project(link)
                }
            };
            if missing && found.is_none() {
                found = Some(link.to_owned());
            }
            Ok(())
        });
        match walked {
            Ok(_) | Err(AgentsError::UnsafeTarget(_)) => Ok(found),
            Err(e) if under_a_file(&e) => Ok(found),
            Err(e) => Err(e),
        }
    }

    /// Whether the symlink `link` (a path with no link before it), followed outside the
    /// project's confinement, ends at a missing file whose nearest existing ancestor lies in
    /// the project. Only a lookup that cap-std refuses gets here: a link that leaves the
    /// project, absolute or climbing. A target under a regular file, a loop, and any other
    /// failure count as no such file, since no write of init can create it.
    fn dangles_into_project(&self, link: &Path) -> bool {
        let Ok(root) = std::fs::canonicalize(&self.root) else {
            return false;
        };
        let mut at = self.root.join(link);
        for _ in 0..=MAX_LINKS {
            match std::fs::symlink_metadata(&at) {
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    return at
                        .ancestors()
                        .skip(1)
                        .find_map(|a| std::fs::canonicalize(a).ok())
                        .is_some_and(|a| a.starts_with(&root));
                }
                Ok(m) if m.file_type().is_symlink() => {
                    let Ok(to) = std::fs::read_link(&at) else {
                        return false;
                    };
                    at = at.parent().map_or_else(|| to.clone(), |dir| dir.join(&to));
                }
                // An existing file or directory, a target under a regular file, or a failure.
                _ => return false,
            }
        }
        false
    }

    /// Whether `candidate`, a path with no link before its last component, is a symlink.
    fn is_link(&self, candidate: &Path) -> Result<bool, AgentsError> {
        match self.dir.symlink_metadata(candidate) {
            Ok(m) => Ok(m.file_type().is_symlink()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(Self::map(candidate, e)),
        }
    }

    /// Follow every symlink in `rel` to a plain path in the project, calling `on_link` with
    /// each link (as a path with no link before it) before it is followed. A `.git`
    /// component, a climb above the root, an absolute link and a chain of more than
    /// `MAX_LINKS` links fail with `UnsafeTarget`.
    fn walk(
        &self,
        rel: &Path,
        on_link: &mut dyn FnMut(&Path) -> Result<(), AgentsError>,
    ) -> Result<PathBuf, AgentsError> {
        let bad = || AgentsError::UnsafeTarget(rel.display().to_string());
        let mut pending: VecDeque<Step> = steps(rel).ok_or_else(bad)?;
        let mut done = PathBuf::new();
        let mut hops = 0;
        while let Some(step) = pending.pop_front() {
            let name = match step {
                Step::Up => {
                    if !done.pop() {
                        return Err(bad());
                    }
                    continue;
                }
                Step::Name(name) => name,
            };
            if is_git(&name) {
                return Err(bad());
            }
            let candidate = done.join(&name);
            if !self.is_link(&candidate)? {
                done = candidate;
                continue;
            }
            hops += 1;
            if hops > MAX_LINKS {
                return Err(bad());
            }
            on_link(&candidate)?;
            let link = self
                .dir
                .read_link_contents(&candidate)
                .map_err(|e| Self::map(&candidate, e))?;
            for step in steps(&link).ok_or_else(bad)?.into_iter().rev() {
                pending.push_front(step);
            }
        }
        Ok(done)
    }

    /// The identity of the file that a write to `rel` reaches, for telling whether two
    /// targets are one file. On Unix, a file that exists is identified by device and
    /// inode, taken from the resolved path's metadata, so two spellings of one file are equal
    /// on a case-insensitive filesystem too, and a path with no file yet is identified by its
    /// resolved path. On a platform without inodes every path is identified by
    /// [`written_path_identity`]. Known limit: two case aliases of a destination that does not
    /// exist yet are unequal on a case-insensitive volume, so setup, which compares before it
    /// writes (see `distinct_destinations`), cannot see them as one target. The built-in setup
    /// contract is `docs/contract/policies.md:443`.
    pub(crate) fn identity(&self, rel: &Path) -> Result<Identity, AgentsError> {
        let dest = self.resolve(rel)?;
        #[cfg(unix)]
        {
            use cap_std::fs::MetadataExt;
            match self.dir.metadata(&dest) {
                Ok(m) => Ok(Identity::File(m.dev(), m.ino())),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(Identity::Path(dest)),
                Err(e) => Err(Self::map(&dest, e)),
            }
        }
        #[cfg(not(unix))]
        {
            written_path_identity(&self.root, &dest).map_err(|e| Self::map(&dest, e))
        }
    }

    /// The identity of the file that `rel` finally names, for a path that setup only
    /// compares and never writes. It applies no target policy, so a link that leaves the
    /// project is followed. On Unix the lookup is relative to the open project directory, so
    /// it neither depends on the spelling of `--root` nor on `PATH_MAX` for a deep project.
    /// `None` means no file: the path is missing or a link dangles, or an ancestor is not a
    /// directory. An `ELOOP` and any other failure is an error, never a sign that the path
    /// lies elsewhere. Without inodes, [`retained_path_identity`] stands in for the identity.
    #[cfg(unix)]
    pub(crate) fn retained_identity(&self, rel: &Path) -> Result<Option<Identity>, AgentsError> {
        slopvac_fs::stat_following_in(&self.dir, rel)
            .map(|found| found.map(|(dev, ino)| Identity::File(dev, ino)))
            .map_err(|e| AgentsError::io(rel, e))
    }

    /// The identity of the file that `rel` finally names, for a path that setup only
    /// compares and never writes: its canonical path, because there are no inodes.
    #[cfg(not(unix))]
    pub(crate) fn retained_identity(&self, rel: &Path) -> Result<Option<Identity>, AgentsError> {
        retained_path_identity(&self.root, rel).map_err(|e| AgentsError::io(rel, e))
    }

    /// The bytes of the file at `rel`, or `None` if it does not exist.
    ///
    /// The file opens once, without following links and without blocking, and the
    /// handle is checked to be a regular file. A FIFO or other special file, also one
    /// that replaces the file after the path is resolved, fails with `UnsafeTarget`
    /// instead of blocking the read. A file with several hard links is refused the same
    /// way, so a steering file cannot be an alias of a file outside the project. There
    /// is no size limit.
    pub fn read(&self, rel: &Path) -> Result<Option<Vec<u8>>, AgentsError> {
        self.read_staged(rel, &mut |_| {})
    }

    /// [`Project::read`], calling `hook` at each [`Stage`], so a test can change the
    /// target there.
    fn read_staged(
        &self,
        rel: &Path,
        hook: &mut dyn FnMut(Stage),
    ) -> Result<Option<Vec<u8>>, AgentsError> {
        let rel = self.resolve(rel)?;
        hook(Stage::Open);
        match slopvac_fs::read_capped_regular_in_with(
            &self.dir,
            &rel,
            u64::MAX,
            slopvac_fs::ReadOptions::new().reject_multiply_linked(true),
        ) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) => match e.input_kind() {
                Some(slopvac_fs::InputKind::NotFound) => Ok(None),
                Some(
                    slopvac_fs::InputKind::NotRegular
                    | slopvac_fs::InputKind::Symlink
                    | slopvac_fs::InputKind::MultiplyLinked
                    | slopvac_fs::InputKind::UnsafePath,
                ) => Err(AgentsError::UnsafeTarget(rel.display().to_string())),
                _ => Err(AgentsError::io(&rel, read_failure(&e))),
            },
        }
    }

    /// Whether a file exists at `rel`.
    pub fn exists(&self, rel: &Path) -> Result<bool, AgentsError> {
        Ok(self.read(rel)?.is_some())
    }

    fn parent_dir(&self, rel: &Path) -> Result<Dir, AgentsError> {
        let parent = rel.parent().filter(|p| !p.as_os_str().is_empty());
        let Some(parent) = parent else {
            return self.dir.try_clone().map_err(|e| Self::map(rel, e));
        };
        self.dir.open_dir(parent).map_err(|e| Self::map(parent, e))
    }

    /// The bytes now at `name` in `parent`, or `None` when no entry has the name.
    ///
    /// This is the last look before a commit, so it does not resolve links
    /// again: a name that has turned into a symlink, a directory or another
    /// special file since the first check counts as changed. The file opens once,
    /// through the shared confined reader, without following links and without
    /// blocking, so a FIFO swapped in before the open is refused and never waited
    /// on. A file with several hard links counts as changed too. There is no size limit.
    fn current(
        parent: &Dir,
        name: &OsStr,
        rel: &Path,
        hook: &mut dyn FnMut(Stage),
    ) -> Result<Option<Vec<u8>>, AgentsError> {
        hook(Stage::FinalOpen);
        match slopvac_fs::read_capped_regular_in_with(
            parent,
            Path::new(name),
            u64::MAX,
            slopvac_fs::ReadOptions::new().reject_multiply_linked(true),
        ) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) => match e.input_kind() {
                Some(slopvac_fs::InputKind::NotFound) => Ok(None),
                Some(
                    slopvac_fs::InputKind::NotRegular
                    | slopvac_fs::InputKind::Symlink
                    | slopvac_fs::InputKind::MultiplyLinked
                    | slopvac_fs::InputKind::UnsafePath,
                ) => Err(AgentsError::Conflict(rel.to_path_buf())),
                _ => Err(AgentsError::io(rel, read_failure(&e))),
            },
        }
    }

    /// Replace the file at `rel` with `after`, but only if it still holds
    /// `before`. Returns whether the file changed.
    ///
    /// The new bytes go through [`slopvac_fs::write_atomic_if`]: a randomly named
    /// temporary file in the target's directory, which is synced and then renamed
    /// over the name. The target is compared with `before` once at the start and
    /// again, as the commit guard, right before the rename, so a change
    /// that another writer, such as an editor or a pre-commit hook, makes while
    /// the temporary file is written ends in [`AgentsError::Conflict`] and keeps
    /// that writer's bytes.
    ///
    /// Guarantee: this narrows the lost-update window to the gap between the
    /// last read and the rename. It is not a lock. A write that lands in that
    /// gap is still replaced. It assumes that no attacker can write to the
    /// target's directory. Such a process could swap the name in that gap, and
    /// the check only guards cooperating writers against a lost update.
    pub fn write_atomic(
        &self,
        rel: &Path,
        before: Option<&[u8]>,
        after: &[u8],
    ) -> Result<bool, AgentsError> {
        self.write_atomic_staged(rel, before, after, &mut |_| {})
    }

    /// [`Project::write_atomic`], calling `hook` at each [`Stage`], so a test can
    /// observe or change the target there.
    fn write_atomic_staged(
        &self,
        rel: &Path,
        before: Option<&[u8]>,
        after: &[u8],
        hook: &mut dyn FnMut(Stage),
    ) -> Result<bool, AgentsError> {
        if before == Some(after) {
            return Ok(false);
        }
        let rel = self.resolve(rel)?;
        if self.read(&rel)?.as_deref() != before {
            return Err(AgentsError::Conflict(rel.clone()));
        }
        // Set by the guard when its own read failed, so the caller sees that error and not a
        // plain refusal.
        let mut guard_failure: Option<AgentsError> = None;
        let written = slopvac_fs::write_atomic_if(
            &self.dir,
            &rel,
            after,
            slopvac_fs::WriteOptions::new().create_parents(true),
            |parent, name| {
                hook(Stage::Commit);
                match Self::current(parent, name, &rel, hook) {
                    Ok(now) => Ok(now.as_deref() == before),
                    Err(AgentsError::Conflict(_)) => Ok(false),
                    Err(other) => {
                        guard_failure = Some(other);
                        Err(std::io::Error::other("the final check failed"))
                    }
                }
            },
        );
        if let Some(failure) = guard_failure {
            return Err(failure);
        }
        match written {
            Ok(()) => Ok(true),
            Err(slopvac_fs::Error::Precondition { .. }) => Err(AgentsError::Conflict(rel)),
            Err(slopvac_fs::Error::UnsafeTarget { .. }) => {
                Err(AgentsError::UnsafeTarget(rel.display().to_string()))
            }
            Err(e) => Err(AgentsError::io(&rel, read_failure(&e))),
        }
    }

    /// Delete the file at `rel`, but only if it still holds `expected`, and its
    /// parent directory if that is now empty.
    ///
    /// The comparison runs right before the delete, so a file that changed
    /// since the caller read it stays and the call fails with
    /// [`AgentsError::Conflict`]. The guarantee and its limits are those of
    /// [`Project::write_atomic`].
    pub fn remove_file(&self, rel: &Path, expected: &[u8]) -> Result<(), AgentsError> {
        self.remove_file_staged(rel, expected, &mut |_| {})
    }

    /// [`Project::remove_file`], calling `hook` at each [`Stage`], so a test can
    /// change the target there.
    fn remove_file_staged(
        &self,
        rel: &Path,
        expected: &[u8],
        hook: &mut dyn FnMut(Stage),
    ) -> Result<(), AgentsError> {
        let rel = self.resolve(rel)?;
        let parent = self.parent_dir(&rel)?;
        let name = rel
            .file_name()
            .ok_or_else(|| AgentsError::UnsafeTarget(rel.display().to_string()))?;
        hook(Stage::Commit);
        if Self::current(&parent, name, &rel, hook)?.as_deref() != Some(expected) {
            return Err(AgentsError::Conflict(rel));
        }
        parent.remove_file(name).map_err(|e| Self::map(&rel, e))?;
        // Windows cannot delete a directory while a handle to it is open.
        drop(parent);
        if let Some(dir) = rel.parent().filter(|p| !p.as_os_str().is_empty()) {
            let _ = self.dir.remove_dir(dir);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    #[cfg(unix)]
    use slopvac_fs::fork_fence::FencedCommand as _;

    use super::*;

    /// The names in `dir`, sorted, so a leftover temporary file shows up.
    fn names(dir: &Path) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        out.sort();
        out
    }

    #[rstest]
    #[case::replaced(Some("checked"))]
    #[case::created(None)]
    fn a_write_keeps_a_change_made_after_the_check(#[case] before: Option<&str>) {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("a.md");
        if let Some(text) = before {
            std::fs::write(&target, text).unwrap();
        }
        let project = Project::open(tmp.path()).unwrap();

        let got = project.write_atomic_staged(
            Path::new("a.md"),
            before.map(str::as_bytes),
            b"ours",
            &mut |stage| {
                if stage == Stage::Commit {
                    std::fs::write(&target, "theirs").unwrap();
                }
            },
        );

        assert!(matches!(got, Err(AgentsError::Conflict(p)) if p == Path::new("a.md")));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "theirs");
        assert_eq!(names(tmp.path()), ["a.md"]);
    }

    #[test]
    fn a_delete_keeps_a_change_made_after_the_check() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("a.md");
        std::fs::write(&target, "checked").unwrap();
        let project = Project::open(tmp.path()).unwrap();

        let got = project.remove_file_staged(Path::new("a.md"), b"checked", &mut |stage| {
            if stage == Stage::Commit {
                std::fs::write(&target, "theirs").unwrap();
            }
        });

        assert!(matches!(got, Err(AgentsError::Conflict(p)) if p == Path::new("a.md")));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "theirs");
    }

    #[cfg(unix)]
    fn mkfifo(path: &Path) {
        let made = std::process::Command::new("mkfifo")
            .arg(path)
            .status_fenced()
            .unwrap();
        assert!(made.success(), "mkfifo failed");
    }

    #[test]
    fn a_missing_file_reads_as_none() {
        let tmp = tempfile::tempdir().unwrap();
        let project = Project::open(tmp.path()).unwrap();
        assert_eq!(project.read(Path::new("a.md")).unwrap(), None);
    }

    #[test]
    fn a_regular_file_reads_whole_whatever_its_size() {
        let tmp = tempfile::tempdir().unwrap();
        let bytes = vec![b'x'; 2 * 1024 * 1024];
        std::fs::write(tmp.path().join("a.md"), &bytes).unwrap();
        let project = Project::open(tmp.path()).unwrap();
        assert_eq!(project.read(Path::new("a.md")).unwrap(), Some(bytes));
    }

    #[test]
    fn a_regular_file_is_read() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a.md"), "steering").unwrap();
        let project = Project::open(tmp.path()).unwrap();
        assert_eq!(
            project.read(Path::new("a.md")).unwrap().as_deref(),
            Some(&b"steering"[..])
        );
    }

    #[cfg(unix)]
    #[test]
    fn two_names_of_one_inode_have_one_identity() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a.md"), "x").unwrap();
        std::fs::write(tmp.path().join("c.md"), "x").unwrap();
        std::fs::hard_link(tmp.path().join("a.md"), tmp.path().join("b.md")).unwrap();
        let project = Project::open(tmp.path()).unwrap();
        let id = |n: &str| project.identity(Path::new(n)).unwrap();
        assert_eq!(id("a.md"), id("b.md"));
        assert_ne!(id("a.md"), id("c.md"));
    }

    #[test]
    fn a_path_with_no_file_is_identified_by_its_resolved_path() {
        let tmp = tempfile::tempdir().unwrap();
        let project = Project::open(tmp.path()).unwrap();
        let id = |n: &str| project.identity(Path::new(n)).unwrap();
        assert_eq!(id("a.md"), Identity::Path("a.md".into()));
        assert_eq!(id("a.md"), id("./a.md"));
        assert_ne!(id("a.md"), id("b.md"));
    }

    #[test]
    fn a_multiply_linked_file_is_an_unsafe_target() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a.md"), "steering").unwrap();
        std::fs::hard_link(tmp.path().join("a.md"), tmp.path().join("b.md")).unwrap();
        let project = Project::open(tmp.path()).unwrap();
        for name in ["a.md", "b.md"] {
            let got = project.read(Path::new(name));
            assert!(
                matches!(got, Err(AgentsError::UnsafeTarget(_))),
                "{name}: {got:?}"
            );
        }
    }

    #[test]
    fn a_file_that_gains_a_hard_link_before_the_commit_counts_as_changed() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("a.md");
        std::fs::write(&target, "checked").unwrap();
        let project = Project::open(tmp.path()).unwrap();

        let got = project.write_atomic_staged(
            Path::new("a.md"),
            Some(b"checked"),
            b"ours",
            &mut |stage| {
                if stage == Stage::FinalOpen {
                    std::fs::hard_link(&target, tmp.path().join("b.md")).unwrap();
                }
            },
        );

        assert!(matches!(got, Err(AgentsError::Conflict(p)) if p == Path::new("a.md")));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "checked");
    }

    #[test]
    fn a_directory_is_an_unsafe_target() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("a.md")).unwrap();
        let project = Project::open(tmp.path()).unwrap();
        assert!(matches!(
            project.read(Path::new("a.md")),
            Err(AgentsError::UnsafeTarget(_))
        ));
    }

    /// The path resolves to a regular file, and a FIFO takes its place before the open. A
    /// blocking open on it would wait for a writer that never comes, so the read must refuse
    /// it at once. The read runs on its own thread, so a regression fails by timeout.
    #[cfg(unix)]
    #[test]
    fn a_fifo_swapped_in_after_the_path_is_resolved_is_refused_promptly() {
        use std::sync::mpsc;
        use std::time::Duration;

        const LIMIT: Duration = Duration::from_secs(10);
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a.md");
        std::fs::write(&file, "steering").unwrap();
        let project = Project::open(tmp.path()).unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let got = project.read_staged(Path::new("a.md"), &mut |stage| {
                if stage == Stage::Open {
                    std::fs::remove_file(&file).unwrap();
                    mkfifo(&file);
                }
            });
            let _ = tx.send(got.map(|_| ()).map_err(|e| e.code()));
        });
        let got = rx
            .recv_timeout(LIMIT)
            .expect("the read blocked on a FIFO swapped in before the open");
        assert_eq!(got, Err("steering-unsafe-target"));
    }

    /// Run `op` on a project whose `a.md` holds `old`. Once the final look at the target has
    /// found that regular file, and before the open, a FIFO takes its place. A blocking open
    /// on it would wait for a writer that never comes, so `op` must come back at once. It
    /// runs on its own thread, so a regression fails by timeout instead of hanging the test.
    #[cfg(unix)]
    fn with_fifo_swapped_in_before_the_final_open<T: Send + 'static>(
        op: impl FnOnce(&Project, &mut dyn FnMut(Stage)) -> T + Send + 'static,
    ) -> (T, tempfile::TempDir) {
        use std::sync::mpsc;
        use std::time::Duration;

        const LIMIT: Duration = Duration::from_secs(10);
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a.md");
        std::fs::write(&file, "old").unwrap();
        let project = Project::open(tmp.path()).unwrap();
        let (tx, rx) = mpsc::channel();
        let swap = file.clone();
        std::thread::spawn(move || {
            let got = op(&project, &mut |stage| {
                if stage == Stage::FinalOpen {
                    std::fs::remove_file(&swap).unwrap();
                    mkfifo(&swap);
                }
            });
            // The receiver is gone only when the test already failed by timeout.
            let _ = tx.send(got);
        });
        let Ok(got) = rx.recv_timeout(LIMIT) else {
            // Release the blocked open, so the thread ends, then fail.
            let _ = std::fs::OpenOptions::new().write(true).open(&file);
            panic!("the final check blocked on a FIFO swapped in before its open");
        };
        (got, tmp)
    }

    #[cfg(unix)]
    #[test]
    fn a_write_refuses_a_fifo_swapped_in_before_the_final_check_opens() {
        let (got, tmp) = with_fifo_swapped_in_before_the_final_open(|project, hook| {
            project.write_atomic_staged(Path::new("a.md"), Some(b"old"), b"new", hook)
        });

        assert!(matches!(got, Err(AgentsError::Conflict(p)) if p == Path::new("a.md")));
        assert_eq!(names(tmp.path()), ["a.md"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_delete_refuses_a_fifo_swapped_in_before_the_final_check_opens() {
        let (got, tmp) = with_fifo_swapped_in_before_the_final_open(|project, hook| {
            project.remove_file_staged(Path::new("a.md"), b"old", hook)
        });

        assert!(matches!(got, Err(AgentsError::Conflict(p)) if p == Path::new("a.md")));
        assert_eq!(names(tmp.path()), ["a.md"]);
    }
}

/// The path identities that stand in for inodes off Unix. They use only `std`, so they run on
/// every platform.
#[cfg(test)]
mod path_identity_tests {
    use super::*;

    #[test]
    fn the_write_and_retained_sides_name_one_file_alike_whatever_the_root_spelling() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.md"), "x\n").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        // The write side gets the resolved project-relative path; the retained side gets the
        // path as setup spells it, under a root spelled another way.
        let written = written_path_identity(dir.path(), Path::new("a.md")).unwrap();
        let retained =
            retained_path_identity(&dir.path().join("."), Path::new("sub/../a.md")).unwrap();
        assert_eq!(retained, Some(written.clone()));
        let canonical = std::fs::canonicalize(dir.path().join("a.md")).unwrap();
        assert_eq!(written, Identity::Path(canonical));
    }

    #[test]
    fn a_target_with_no_file_yet_is_the_canonical_root_joined_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        assert_eq!(
            written_path_identity(&dir.path().join("."), Path::new("new.md")).unwrap(),
            Identity::Path(root.join("new.md"))
        );
        assert_eq!(
            retained_path_identity(dir.path(), Path::new("new.md")).unwrap(),
            None
        );
    }

    /// The documented limit: without inodes a hard link is another path, so it is not
    /// recognised as the written file.
    #[test]
    fn a_hard_link_of_a_written_target_is_another_path_identity() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.md"), "x\n").unwrap();
        std::fs::hard_link(dir.path().join("a.md"), dir.path().join("b.md")).unwrap();
        let written = written_path_identity(dir.path(), Path::new("a.md")).unwrap();
        let retained = retained_path_identity(dir.path(), Path::new("b.md")).unwrap();
        assert_ne!(retained, Some(written));
    }
}

#[cfg(all(test, unix))]
mod mode_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn mode_of(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_new_file_ends_private() {
        let dir = tempfile::tempdir().unwrap();
        let project = Project::open(dir.path()).unwrap();
        project.write_atomic(Path::new("n.md"), None, b"x").unwrap();
        assert_eq!(mode_of(&dir.path().join("n.md")), 0o600);
    }
}
