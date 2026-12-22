//! The steps of a root-bound write that a caller records between: a no-follow walk, a staged
//! file renamed with or without replace, a read of a target's identity, and the removal of a
//! directory the caller created.
//!
//! [`write_atomic_if`](crate::write_atomic_if) runs every step of a write in one call. A
//! caller that must journal the staged file before the rename, and check the target again
//! after that, uses these steps instead. Every step goes through a directory handle and
//! follows no link, so a link planted anywhere on the way is refused, never followed.
//!
//! The same limit as the rest of the crate applies: a same-user process that writes to the
//! target's directory can still change the target in the gap between the caller's last check
//! and the rename or unlink (residual risk R6; see the crate docs).

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;

use cap_fs_ext::DirExt;
use cap_std::fs::{Dir, File, Metadata, MetadataExt, Permissions};
use rustix::fs::RenameFlags;

use crate::io::{
    MAX_DOCUMENT_BYTES, create_readable_temp, remove_if_ours, staged_holds, sync_dir, write_to,
};
use crate::read::{clear_nonblocking, open_nonblocking};
use crate::read_capped;

/// What a directory entry is, read without following a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    /// A regular file.
    File,
    /// A directory.
    Dir,
    /// A symbolic link.
    Symlink,
    /// Anything else: a FIFO, a socket or a device.
    Other,
}

/// The identity of a directory entry: its kind, device, inode, length and link count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Node {
    /// What the entry is.
    pub kind: NodeKind,
    /// The device that holds it.
    pub device: u64,
    /// Its inode on that device.
    pub inode: u64,
    /// Its length in bytes.
    pub len: u64,
    /// Its hard link count.
    pub links: u64,
    /// Its permission bits.
    pub mode: u32,
    /// The user id of its owner.
    pub uid: u32,
}

impl Node {
    fn of(meta: &Metadata) -> Self {
        let kind = if meta.is_symlink() {
            NodeKind::Symlink
        } else if meta.is_dir() {
            NodeKind::Dir
        } else if meta.is_file() {
            NodeKind::File
        } else {
            NodeKind::Other
        };
        Self {
            kind,
            device: meta.dev(),
            inode: meta.ino(),
            len: meta.len(),
            links: meta.nlink(),
            mode: meta.mode() & 0o7777,
            uid: meta.uid(),
        }
    }

    /// The device and inode.
    #[must_use]
    pub const fn id(&self) -> (u64, u64) {
        (self.device, self.inode)
    }

    /// Whether the entry belongs to the effective user of this process.
    #[must_use]
    pub fn owned_by_user(&self) -> bool {
        self.uid == rustix::process::geteuid().as_raw()
    }
}

/// Open the private directory `name` in `dir` without following a link, after creating it with
/// mode 0700 when it is absent. The directory must belong to the effective user and give group
/// and others no access; its mode is never changed. A link at `name` fails the open, and a
/// directory of another user or with a wider mode is `PermissionDenied`.
///
/// # Errors
/// The OS error of the create or the open, and `PermissionDenied` as above.
pub fn open_private_dir(dir: &Dir, name: &OsStr) -> std::io::Result<Dir> {
    use cap_std::fs::DirBuilderExt as _;
    let mut builder = cap_std::fs::DirBuilder::new();
    builder.mode(0o700);
    match dir.create_dir_with(name, &builder) {
        Ok(()) => sync_dir(dir)?,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let opened = dir.open_dir_nofollow(name)?;
    let node = dir_node(&opened)?;
    if !node.owned_by_user() || node.mode & 0o077 != 0 {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(opened)
}

/// Open the lock file `name` in `dir` for reading and writing, without following a link, after
/// creating it with mode 0600 when it is absent. The file must be a regular file of the
/// effective user that group and others cannot write; otherwise the open is `PermissionDenied`.
///
/// # Errors
/// The OS error of the open, and `PermissionDenied` as above.
pub fn open_lock_file(dir: &Dir, name: &OsStr) -> std::io::Result<std::fs::File> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt as _};
    use cap_std::fs::OpenOptionsExt as _;
    let mut options = cap_std::fs::OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .follow(FollowSymlinks::No)
        .mode(0o600);
    let file = dir.open_with(name, &options)?;
    let node = Node::of(&file.metadata()?);
    if node.kind != NodeKind::File || !node.owned_by_user() || node.mode & 0o022 != 0 {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(file.into_std())
}

/// The entry `name` in `dir`, read without following a link, or `None` when there is none.
///
/// # Errors
/// The OS error of the read, other than "not found".
pub fn node_at(dir: &Dir, name: &OsStr) -> std::io::Result<Option<Node>> {
    match dir.symlink_metadata(name) {
        Ok(meta) => Ok(Some(Node::of(&meta))),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The identity of the open directory `dir` itself.
///
/// # Errors
/// The OS error of the read.
pub fn dir_node(dir: &Dir) -> std::io::Result<Node> {
    dir.dir_metadata().map(|m| Node::of(&m))
}

/// Open the directory `name` in `dir` without following a link. A link there fails the open.
///
/// # Errors
/// The OS error of the open, `NotFound` included.
pub fn open_dir_nofollow(dir: &Dir, name: &OsStr) -> std::io::Result<Dir> {
    dir.open_dir_nofollow(name)
}

/// Create the directory `name` in `dir`, sync `dir` so the new entry survives a crash, and open
/// the new directory without following a link. An entry that already has the name fails with
/// `AlreadyExists`, so the caller knows it created what it opens.
///
/// # Errors
/// The OS error of the create, the sync or the open.
pub fn create_dir_nofollow(dir: &Dir, name: &OsStr) -> std::io::Result<Dir> {
    dir.create_dir(name)?;
    sync_dir(dir)?;
    dir.open_dir_nofollow(name)
}

/// What [`read_target`] found at a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// No entry has the name.
    Absent,
    /// A regular file, its identity and its bytes, read through one handle.
    File {
        /// The identity of the file that was read.
        node: Node,
        /// Its bytes.
        bytes: Vec<u8>,
    },
    /// A link, a directory or another entry that is not a regular file. It was not read.
    Other(Node),
}

/// Read the entry `name` in `dir` without following a link. A regular file opens once,
/// without blocking, and its identity comes from the open handle, so the identity and the bytes
/// belong to one file. A file over [`MAX_DOCUMENT_BYTES`] fails.
///
/// # Errors
/// The OS error of the read, and `InvalidData` for a file over the cap.
pub fn read_target(dir: &Dir, name: &OsStr) -> std::io::Result<Target> {
    let file = match open_nonblocking(dir, name) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Target::Absent),
        // A link fails the no-follow open, and a socket fails any open: report the entry.
        Err(e) => {
            return match node_at(dir, name)? {
                Some(node) => Ok(Target::Other(node)),
                None if e.kind() == ErrorKind::NotFound => Ok(Target::Absent),
                None => Err(e),
            };
        }
    };
    let node = Node::of(&file.metadata()?);
    if node.kind != NodeKind::File {
        return Ok(Target::Other(node));
    }
    clear_nonblocking(&file)?;
    let bytes = read_capped(file, MAX_DOCUMENT_BYTES)
        .map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e.to_string()))?;
    Ok(Target::File { node, bytes })
}

/// A file staged beside its destination: written and synced under a random name, not yet
/// renamed into place.
#[derive(Debug)]
pub struct Staged {
    file: File,
    temp: std::ffi::OsString,
    node: Node,
}

impl Staged {
    /// The random name of the staged file, in the destination's directory.
    #[must_use]
    pub fn temp_name(&self) -> &OsStr {
        &self.temp
    }

    /// The identity of the staged file. A rename keeps it, so it proves a later commit.
    #[must_use]
    pub const fn node(&self) -> &Node {
        &self.node
    }
}

/// Stage `bytes` in `dir` for the destination `name`: a new file with a random name, created
/// exclusively and without following a link, written, given `mode` and synced. The destination
/// is not looked at.
///
/// # Errors
/// The OS error of a step. The staged file is removed on failure, while the name still names it.
pub fn stage(dir: &Dir, name: &OsStr, bytes: &[u8], mode: u32) -> std::io::Result<Staged> {
    let (mut file, temp) = create_readable_temp(dir, name)?;
    let written = write_to(&mut file, bytes)
        .and_then(|()| {
            file.set_permissions(Permissions::from_std(std::fs::Permissions::from_mode(mode)))
        })
        .and_then(|()| file.sync_all())
        .and_then(|()| file.metadata());
    match written {
        Ok(meta) => Ok(Staged {
            file,
            temp,
            node: Node::of(&meta),
        }),
        Err(e) => {
            remove_if_ours(dir, &temp, &file);
            Err(e)
        }
    }
}

/// A failed [`commit`], split by whether the rename had happened.
#[derive(Debug, thiserror::Error)]
pub enum CommitError {
    /// The rename did not happen: the destination is as it was.
    #[error("the staged file was not renamed into place: {0}")]
    NotRenamed(#[source] std::io::Error),
    /// The rename happened and a later step failed: the destination is the staged file, but the
    /// new entry may not survive a crash.
    #[error("the staged file was renamed into place, then a later step failed: {0}")]
    Renamed(#[source] std::io::Error),
}

impl CommitError {
    /// The OS error of the step that failed.
    #[must_use]
    pub const fn io(&self) -> &std::io::Error {
        match self {
            Self::NotRenamed(e) | Self::Renamed(e) => e,
        }
    }
}

/// Rename the staged file to `name` in `dir`, then sync `dir`.
///
/// The temporary name must still name the staged file, and the file must still hold `bytes`;
/// otherwise the commit fails with `InvalidData` and the temporary name is left alone. With
/// `replace` unset the rename does not replace an entry (`RENAME_NOREPLACE` on Linux,
/// `RENAME_EXCL` on macOS), so a destination that exists fails with `AlreadyExists`. With
/// `replace` set an existing destination is replaced.
///
/// # Errors
/// [`CommitError::NotRenamed`] with the OS error of a step before the rename, `InvalidData`
/// for a staged file that changed, and `AlreadyExists` as above. Every such failure but a
/// changed staged file removes the staged file. [`CommitError::Renamed`] when the rename
/// happened and the directory sync after it failed: the destination then is the staged file.
pub fn commit(
    dir: &Dir,
    mut staged: Staged,
    name: &OsStr,
    bytes: &[u8],
    replace: bool,
) -> Result<(), CommitError> {
    if !staged_holds(dir, &staged.temp, &mut staged.file, bytes).map_err(CommitError::NotRenamed)? {
        return Err(CommitError::NotRenamed(std::io::Error::new(
            ErrorKind::InvalidData,
            "the staged file changed",
        )));
    }
    let renamed = if replace {
        dir.rename(&staged.temp, dir, name)
    } else {
        rustix::fs::renameat_with(dir, &*staged.temp, dir, name, RenameFlags::NOREPLACE)
            .map_err(Into::into)
    };
    if let Err(e) = renamed {
        remove_if_ours(dir, &staged.temp, &staged.file);
        return Err(CommitError::NotRenamed(e));
    }
    sync_dir(dir).map_err(CommitError::Renamed)
}

/// Remove the staged file, while its temporary name still names it.
#[expect(
    clippy::needless_pass_by_value,
    reason = "a discarded staged file is used up, so no commit can follow"
)]
pub fn discard(dir: &Dir, staged: Staged) {
    remove_if_ours(dir, &staged.temp, &staged.file);
}

/// Remove the directory `name` from `dir` only when it is a directory with the device and
/// inode of `id` and it is empty, then sync `dir`. Whether it was removed.
///
/// # Errors
/// The OS error of a step, other than the entry being absent, another entry or not empty.
pub fn remove_dir_if(dir: &Dir, name: &OsStr, id: (u64, u64)) -> std::io::Result<bool> {
    match node_at(dir, name)? {
        Some(node) if node.kind == NodeKind::Dir && node.id() == id => {}
        _ => return Ok(false),
    }
    match dir.remove_dir(name) {
        Ok(()) => {}
        Err(e) if matches!(e.kind(), ErrorKind::DirectoryNotEmpty | ErrorKind::NotFound) => {
            return Ok(false);
        }
        Err(e) => return Err(e),
    }
    sync_dir(dir)?;
    Ok(true)
}

/// Remove the file `name` from `dir`, then sync `dir`.
///
/// # Errors
/// The OS error of the unlink or the sync.
pub fn remove_file_synced(dir: &Dir, name: &OsStr) -> std::io::Result<()> {
    dir.remove_file(name)?;
    sync_dir(dir)
}

/// Sync `dir`, so a rename or an unlink in it survives a crash.
///
/// # Errors
/// The OS error of the sync.
pub fn sync(dir: &Dir) -> std::io::Result<()> {
    sync_dir(dir)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use cap_std::ambient_authority;

    use super::*;

    fn root() -> (tempfile::TempDir, Dir) {
        let scratch = tempfile::tempdir().unwrap();
        let dir = Dir::open_ambient_dir(scratch.path(), ambient_authority()).unwrap();
        (scratch, dir)
    }

    fn name(s: &str) -> OsString {
        OsString::from(s)
    }

    #[test]
    fn a_commit_without_replace_creates_the_file_and_keeps_the_staged_inode() {
        let (scratch, dir) = root();
        let staged = stage(&dir, &name("f"), b"x", 0o600).unwrap();
        let ino = staged.node().inode;
        commit(&dir, staged, &name("f"), b"x", false).unwrap();
        assert_eq!(std::fs::read(scratch.path().join("f")).unwrap(), b"x");
        assert_eq!(node_at(&dir, &name("f")).unwrap().unwrap().inode, ino);
    }

    #[test]
    fn a_commit_without_replace_refuses_an_entry_that_appeared_and_removes_the_staged_file() {
        let (scratch, dir) = root();
        let staged = stage(&dir, &name("f"), b"x", 0o600).unwrap();
        let temp = staged.temp_name().to_owned();
        std::fs::write(scratch.path().join("f"), b"foreign").unwrap();
        let err = commit(&dir, staged, &name("f"), b"x", false).unwrap_err();
        assert!(matches!(err, CommitError::NotRenamed(_)), "{err:?}");
        assert_eq!(err.io().kind(), ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(scratch.path().join("f")).unwrap(), b"foreign");
        assert!(node_at(&dir, &temp).unwrap().is_none());
    }

    #[test]
    fn a_staged_file_that_changed_is_not_committed_and_is_kept() {
        let (scratch, dir) = root();
        let staged = stage(&dir, &name("f"), b"x", 0o600).unwrap();
        let temp = scratch.path().join(staged.temp_name());
        std::fs::write(&temp, b"y").unwrap();
        let err = commit(&dir, staged, &name("f"), b"x", true).unwrap_err();
        assert!(matches!(err, CommitError::NotRenamed(_)), "{err:?}");
        assert_eq!(err.io().kind(), ErrorKind::InvalidData);
        assert!(temp.exists());
        assert!(!scratch.path().join("f").exists());
    }

    #[test]
    fn a_sync_failure_after_the_rename_says_the_file_is_in_place() {
        let (scratch, dir) = root();
        let staged = stage(&dir, &name("f"), b"x", 0o600).unwrap();
        let ino = staged.node().inode;
        crate::fault::fail_directory_sync(0, 1, 5);
        let err = commit(&dir, staged, &name("f"), b"x", false).unwrap_err();
        crate::fault::clear_directory_sync();
        assert!(matches!(err, CommitError::Renamed(_)), "{err:?}");
        assert_eq!(err.io().raw_os_error(), Some(5));
        assert_eq!(node_at(&dir, &name("f")).unwrap().unwrap().inode, ino);
        assert_eq!(std::fs::read(scratch.path().join("f")).unwrap(), b"x");
    }

    #[test]
    fn read_target_reports_a_link_and_a_directory_without_following_them() {
        let (scratch, dir) = root();
        std::fs::write(scratch.path().join("real"), b"r").unwrap();
        std::os::unix::fs::symlink("real", scratch.path().join("link")).unwrap();
        std::fs::create_dir(scratch.path().join("d")).unwrap();
        let kind = |n: &str| match read_target(&dir, &name(n)).unwrap() {
            Target::Other(node) => Some(node.kind),
            Target::File { .. } => Some(NodeKind::File),
            Target::Absent => None,
        };
        assert_eq!(kind("link"), Some(NodeKind::Symlink));
        assert_eq!(kind("d"), Some(NodeKind::Dir));
        assert_eq!(kind("real"), Some(NodeKind::File));
        assert_eq!(kind("none"), None);
    }

    #[test]
    fn open_dir_nofollow_refuses_a_link_to_a_directory() {
        let (scratch, dir) = root();
        std::fs::create_dir(scratch.path().join("d")).unwrap();
        std::os::unix::fs::symlink("d", scratch.path().join("l")).unwrap();
        assert!(open_dir_nofollow(&dir, &name("d")).is_ok());
        assert!(open_dir_nofollow(&dir, &name("l")).is_err());
    }

    #[test]
    fn remove_dir_if_keeps_a_directory_with_another_identity_or_an_entry() {
        let (scratch, dir) = root();
        let created = create_dir_nofollow(&dir, &name("d")).unwrap();
        let id = dir_node(&created).unwrap().id();
        drop(created);
        std::fs::write(scratch.path().join("d/x"), b"x").unwrap();
        assert!(!remove_dir_if(&dir, &name("d"), id).unwrap());
        std::fs::remove_file(scratch.path().join("d/x")).unwrap();
        assert!(!remove_dir_if(&dir, &name("d"), (id.0, id.1 + 1)).unwrap());
        assert!(remove_dir_if(&dir, &name("d"), id).unwrap());
        assert!(!scratch.path().join("d").exists());
    }
}
