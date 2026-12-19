//! The platform layer of [`fix_file`](crate::fix_file): confined opens and an atomic commit.
//!
//! This file depends on nothing else in the crate, so it can be compiled alone for another
//! target. Every open goes through a [`cap_std::fs::Dir`] handle, which resolves a name
//! relative to a directory handle instead of through the path, on unix with `openat`. It
//! keeps the unsafe calls out of this crate. `cap-std` is the same crate the plugin host
//! uses for its own file writes.
//!
//! In-place writes exist on unix only. On other platforms reading works, so a dry run and a
//! diff do, and a write is refused with [`Refusal::UnsupportedPlatform`]. A safe Windows
//! write needs a handle-relative rename and a way to keep the original's ACL, and neither
//! exists in safe Rust today (bead slopvac-8l4.3.35).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, File, OpenOptions};

/// The largest file [`fix_file`](crate::fix_file) reads.
pub const MAX_FILE_BYTES: u64 = slopvac_fs::MAX_DOCUMENT_BYTES;

/// Why [`fix_file`](crate::fix_file) left a file alone. A refused file is never read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refusal {
    /// The path is outside the project root.
    OutsideRoot,
    /// The file or a directory above it is a symbolic link or other reparse point.
    Symlink,
    /// The file is not a regular file: a FIFO, a device or a directory.
    NotRegular,
    /// The file has more than one hard link. Writing would change every name.
    Hardlinked,
    /// Another user owns the file.
    NotOwner,
    /// The file is larger than [`MAX_FILE_BYTES`].
    TooLarge,
    /// The parent directory is writable by group or others, so a name in it could be
    /// swapped under the write.
    UnsafeDirectory,
    /// The replacement could not get the original's group, and a different group would
    /// change who can read the file.
    GroupMismatch,
    /// The file has an access ACL, or its directory a default ACL. A replacement would get
    /// different permissions than the original.
    AclPresent,
    /// This platform has no safe in-place write. A dry run and a diff still work.
    UnsupportedPlatform,
    /// The file changed, or its name was swapped, between the read and the commit.
    Changed,
}

impl Refusal {
    /// The stable code of the refusal, in kebab-case. `document-too-large` is the code the
    /// input size caps use for [`Refusal::TooLarge`]. The other refusals each have a code
    /// that starts with `fix-`.
    #[must_use]
    pub fn code(self) -> &'static str {
        use crate::messages::FixRefusal;
        use slopvac_messages::Catalog;
        match self {
            Refusal::OutsideRoot => FixRefusal::OutsideRoot.code(),
            Refusal::Symlink => FixRefusal::Symlink.code(),
            Refusal::NotRegular => FixRefusal::NotRegular.code(),
            Refusal::Hardlinked => FixRefusal::Hardlinked.code(),
            Refusal::NotOwner => FixRefusal::NotOwner.code(),
            Refusal::TooLarge => slopvac_config::Code::DocumentTooLarge.as_str(),
            Refusal::UnsafeDirectory => FixRefusal::UnsafeDirectory.code(),
            Refusal::GroupMismatch => FixRefusal::GroupMismatch.code(),
            Refusal::AclPresent => FixRefusal::AclPresent.code(),
            Refusal::UnsupportedPlatform => FixRefusal::UnsupportedPlatform.code(),
            Refusal::Changed => FixRefusal::Changed.code(),
        }
    }
}

/// Where in a write a hook runs, before the step it names.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Creating the temporary file.
    Create,
    /// Writing the fixed text. It runs before the temporary file is created, so the hook
    /// sees no temporary file at this step.
    Write,
    /// Giving it the original's group. An error here fails the assignment.
    Group,
    /// Setting its mode and flushing it.
    Flush,
    /// Re-checking the original. Tests change the file here.
    Verify,
    /// Renaming over the original. Tests change the temporary name here.
    Rename,
}

pub(crate) type Hook<'a> = &'a mut dyn FnMut(Step) -> std::io::Result<()>;

/// A directory entry that is a link, or not a plain directory, in a place that must be one.
fn link_or_error(dir: &Dir, name: &OsStr, error: std::io::Error) -> std::io::Result<Refusal> {
    match dir.symlink_metadata(name) {
        Ok(_) => Ok(Refusal::Symlink),
        Err(_) => Err(error),
    }
}

/// The cap on a file this module reads or writes: [`MAX_FILE_BYTES`], except in unit tests,
/// which lower it so a few bytes cross it.
fn max_bytes() -> u64 {
    #[cfg(test)]
    {
        seam::cap()
    }
    #[cfg(not(test))]
    {
        MAX_FILE_BYTES
    }
}

/// The size the metadata check sees for a file of `len` bytes. In unit tests a seam can pin it,
/// which stands in for a file that grew after the check and before the read.
fn checked_len(len: u64) -> u64 {
    #[cfg(test)]
    {
        seam::stale_len().unwrap_or(len)
    }
    #[cfg(not(test))]
    {
        len
    }
}

/// Whether `text` fits in a file under the cap.
fn fits(text: &str) -> bool {
    u64::try_from(text.len()).is_ok_and(|len| len <= max_bytes())
}

#[cfg(test)]
mod seam {
    use std::cell::Cell;

    thread_local! {
        static CAP: Cell<u64> = const { Cell::new(super::MAX_FILE_BYTES) };
        static STALE_LEN: Cell<Option<u64>> = const { Cell::new(None) };
    }

    pub(super) fn cap() -> u64 {
        CAP.with(Cell::get)
    }

    pub(super) fn stale_len() -> Option<u64> {
        STALE_LEN.with(Cell::get)
    }

    /// Lower the cap, and optionally pin the size the metadata check sees, until dropped.
    pub(super) struct Guard;

    pub(super) fn set(cap: u64, stale_len: Option<u64>) -> Guard {
        CAP.with(|c| c.set(cap));
        STALE_LEN.with(|c| c.set(stale_len));
        Guard
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            CAP.with(|c| c.set(super::MAX_FILE_BYTES));
            STALE_LEN.with(|c| c.set(None));
        }
    }
}

/// Read the open file, or `None` when it holds more than [`MAX_FILE_BYTES`]. The size check
/// on the metadata can be out of date by the time the read happens, so the read enforces the
/// cap itself.
fn read_all(file: &mut File) -> std::io::Result<Option<Vec<u8>>> {
    match slopvac_fs::read_capped(file, max_bytes()) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(slopvac_fs::Error::CapExceeded { .. }) => Ok(None),
        Err(slopvac_fs::Error::Read { source, .. }) => Err(source),
        Err(e) => Err(std::io::Error::other(e.to_string())),
    }
}

#[cfg(unix)]
fn nonblocking(options: &mut OpenOptions) -> std::io::Result<()> {
    use cap_std::fs::OpenOptionsExt;
    // A FIFO swapped in after the check must not block the open.
    let flag = i32::try_from(rustix::fs::OFlags::NONBLOCK.bits())
        .map_err(|_| std::io::Error::other("O_NONBLOCK does not fit"))?;
    options.custom_flags(flag);
    Ok(())
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
fn nonblocking(_: &mut OpenOptions) -> std::io::Result<()> {
    Ok(())
}

/// The source of the I/O error that a failed ACL check returns, so a caller can tell it
/// from other I/O errors and word it itself.
#[derive(Debug, thiserror::Error)]
#[error("the ACL check failed")]
pub struct AclCheckFailed;

/// The source of the I/O error that [`Root::open`] returns when the root path was replaced
/// while it was being opened, so a caller can tell it from other I/O errors and word it
/// itself.
#[derive(Debug, thiserror::Error)]
#[error("the project root changed while it was opened")]
pub struct RootChanged;

/// The project root as an open directory handle.
///
/// [`Root::open`] is the only place the root is opened by pathname. Every later open, stage
/// and rename goes through the handle, so replacing the path with a link afterwards cannot
/// move a fix to another directory. The path, and its canonical form resolved once at open,
/// are kept only to turn an absolute file path into a relative one.
#[derive(Debug)]
pub struct Root {
    dir: Dir,
    path: PathBuf,
    canonical: Option<PathBuf>,
}

impl Root {
    /// Open the directory at `path` and hold it. A link at `path` is followed here, once.
    ///
    /// # Errors
    ///
    /// Returns the I/O error when `path` is not an openable directory.
    pub fn open(path: &Path) -> std::io::Result<Self> {
        Self::open_hooked(path, &mut || {})
    }

    /// [`Root::open`] with a callback that runs after the directory is open and before its
    /// canonical path is resolved. Tests use it to swap the path in that window.
    #[doc(hidden)]
    pub fn open_hooked(path: &Path, between: &mut dyn FnMut()) -> std::io::Result<Self> {
        let dir = Dir::open_ambient_dir(path, ambient_authority())?;
        between();
        // Resolved here, once, so a link or a relative root still has an absolute spelling
        // to match targets against. It is never resolved again.
        let canonical = path.canonicalize().ok();
        if let Some(canonical) = &canonical {
            Self::check_same_directory(&dir, canonical)?;
        }
        Ok(Self {
            dir,
            path: path.to_path_buf(),
            canonical,
        })
    }

    /// Refuse a canonical path that names another directory than the one held: the path was
    /// swapped between the open and the lookup. A failure to read either side fails too.
    #[cfg(unix)]
    fn check_same_directory(dir: &Dir, canonical: &Path) -> std::io::Result<()> {
        use cap_std::fs::MetadataExt as _;
        use std::os::unix::fs::MetadataExt as _;
        let held = dir.dir_metadata()?;
        let named = std::fs::metadata(canonical)?;
        if (held.dev(), held.ino()) == (named.dev(), named.ino()) {
            Ok(())
        } else {
            Err(std::io::Error::other(RootChanged))
        }
    }

    #[cfg(not(unix))]
    #[expect(
        clippy::unnecessary_wraps,
        reason = "the same signature as the unix check, which can fail"
    )]
    fn check_same_directory(_: &Dir, _: &Path) -> std::io::Result<()> {
        Ok(())
    }

    /// The spellings of the root that an absolute target may start with: the path the root
    /// was opened under and its canonical form. Do not open either again.
    pub(crate) fn spellings(&self) -> impl Iterator<Item = &Path> {
        std::iter::once(self.path.as_path()).chain(self.canonical.as_deref())
    }
}

/// Walk to the parent of `relative` below `root` without following a link, and open the
/// file for reading. The caller checks what the file is.
fn open_file(
    root: &Root,
    relative: &Path,
) -> std::io::Result<Result<(Dir, OsString, File), Refusal>> {
    let mut parent = root.dir.try_clone()?;
    let mut names: Vec<&OsStr> = relative.iter().collect();
    let Some(name) = names.pop() else {
        return Ok(Err(Refusal::OutsideRoot));
    };
    for directory in names {
        match parent.open_dir_nofollow(directory) {
            Ok(next) => parent = next,
            Err(e) => return link_or_error(&parent, directory, e).map(Err),
        }
    }
    let entry = parent.symlink_metadata(name)?;
    if entry.is_symlink() {
        return Ok(Err(Refusal::Symlink));
    }
    if !entry.is_file() {
        return Ok(Err(Refusal::NotRegular));
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    nonblocking(&mut options)?;
    match parent.open_with(name, &options) {
        Ok(file) => Ok(Ok((parent, name.to_owned(), file))),
        Err(e) => link_or_error(&parent, name, e).map(Err),
    }
}

/// Open `relative` below `root` without following a link and read it, for a file that is
/// never written. Only what a read needs is checked: a regular file within the size cap. The
/// write checks (link count, owner) do not apply, so a hard link or another owner does not
/// stop the read.
pub(crate) fn read(root: &Root, relative: &Path) -> std::io::Result<Result<Vec<u8>, Refusal>> {
    let (_, _, mut file) = match open_file(root, relative)? {
        Ok(opened) => opened,
        Err(refusal) => return Ok(Err(refusal)),
    };
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Ok(Err(Refusal::NotRegular));
    }
    if checked_len(meta.len()) > max_bytes() {
        return Ok(Err(Refusal::TooLarge));
    }
    Ok(read_all(&mut file)?.ok_or(Refusal::TooLarge))
}

#[cfg(unix)]
pub(crate) use unix::open;

#[cfg(not(unix))]
pub(crate) use other::open;

/// Reading only: a write is refused.
#[cfg(not(unix))]
mod other {
    use std::path::Path;

    use super::{Refusal, Root, read};

    /// Nothing to commit with: this platform does not write in place.
    pub(crate) struct Handle;

    impl Handle {
        #[allow(clippy::unused_self, clippy::unnecessary_wraps)]
        pub(crate) fn commit(
            &mut self,
            _: &str,
            _: &[u8],
            _: super::Hook<'_>,
        ) -> std::io::Result<Option<Refusal>> {
            Ok(Some(Refusal::UnsupportedPlatform))
        }
    }

    pub(crate) fn open(
        root: &Root,
        relative: &Path,
    ) -> std::io::Result<Result<(Handle, Vec<u8>), Refusal>> {
        Ok(read(root, relative)?.map(|bytes| (Handle, bytes)))
    }
}

#[cfg(unix)]
mod unix {
    use std::cell::RefCell;
    use std::ffi::OsString;
    use std::io::Seek;
    use std::path::Path;
    use std::time::SystemTime;

    use cap_std::fs::{Dir, File, Metadata, MetadataExt};
    use rustix::io::Errno;
    use slopvac_fs::WriteOptions;

    use super::{Hook, Refusal, Root, Step, checked_len, fits, max_bytes, open_file, read_all};

    /// What names a file: device and inode, size and modification time.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Identity {
        id: (u64, u64),
        size: u64,
        modified: Option<SystemTime>,
    }

    fn identity(meta: &Metadata) -> Identity {
        Identity {
            id: (meta.dev(), meta.ino()),
            size: meta.len(),
            modified: meta
                .modified()
                .ok()
                .map(cap_std::time::SystemTime::into_std),
        }
    }

    /// Whether a directory with this mode may hold a file we replace: nobody but the owner
    /// can write to it, or it is sticky and ours.
    pub(super) fn directory_trusted(mode: u32, owner: u32, effective_user: u32) -> bool {
        mode & 0o022 == 0 || (mode & 0o1000 != 0 && owner == effective_user)
    }

    /// Whether the current user may fix a file this user owns. Root does not fix other
    /// users' files.
    pub(super) fn owner_trusted(owner: u32, effective_user: u32) -> bool {
        owner == effective_user
    }

    /// Whether reading an ACL attribute says there is one: a value means yes, no attribute
    /// or no ACL support means no, and a value too big for the buffer means yes.
    #[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
    pub(super) fn acl_decision(read: Result<usize, Errno>) -> std::io::Result<bool> {
        match read {
            Ok(len) => Ok(len > 0),
            Err(Errno::RANGE) => Ok(true),
            Err(Errno::NODATA | Errno::NOTSUP) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// Which ACL a check looks for.
    #[derive(Clone, Copy)]
    pub(super) enum Acl {
        /// An ACL on the file itself, which a replacement file would lose.
        Access,
        /// An ACL on the directory a replacement is written to: one that new files in it
        /// would inherit and, on macOS, any entry that allows access, which could let
        /// another user change the directory while its mode bits look safe.
        Directory,
    }

    /// Whether `fd` carries the ACL. Linux keeps ACLs in extended attributes.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn has_acl(fd: impl std::os::fd::AsFd, which: Acl) -> std::io::Result<bool> {
        let name = match which {
            Acl::Access => "system.posix_acl_access",
            Acl::Directory => "system.posix_acl_default",
        };
        let mut buffer = [0u8; 4096];
        acl_decision(rustix::fs::fgetxattr(fd, name, &mut buffer[..]))
    }

    /// Whether `fd` carries the ACL. macOS hides its ACL attribute from the extended
    /// attribute calls, and `acl_get_fd` is an `unsafe` foreign call that this workspace
    /// forbids. So `ls -lde`, which prints the entries under the file, answers for the path
    /// the descriptor names. An error fails the check instead of passing the file.
    #[cfg(target_os = "macos")]
    fn has_acl(fd: impl std::os::fd::AsFd, which: Acl) -> std::io::Result<bool> {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let path = rustix::fs::getpath(fd)?;
        // `ls` prints the name unescaped, so a newline in it would split the first line and
        // could pass for an entry. Do not guess: treat the ACL as present.
        if path.to_bytes().contains(&b'\n') {
            return Ok(true);
        }
        let output = std::process::Command::new("/bin/ls")
            .env_clear()
            .env("LC_ALL", "C")
            .stdin(std::process::Stdio::null())
            .arg("-lde")
            .arg("--")
            .arg(OsStr::from_bytes(path.to_bytes()))
            .output()?;
        if !output.status.success() {
            return Err(std::io::Error::other(super::AclCheckFailed));
        }
        Ok(lists_acl(&String::from_utf8_lossy(&output.stdout), which))
    }

    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
    #[expect(
        clippy::unnecessary_wraps,
        reason = "the same signature as the platforms that read an ACL and can fail"
    )]
    fn has_acl(_: impl std::os::fd::AsFd, _: Acl) -> std::io::Result<bool> {
        Ok(false)
    }

    /// Whether `ls -lde` output lists an ACL entry (a line like `" 0: group:everyone allow
    /// read"` under the file line). For [`Acl::Directory`] the whole listing must parse, and
    /// only `deny` entries that new files do not inherit pass.
    #[cfg_attr(
        all(not(target_os = "macos"), not(test)),
        expect(dead_code, reason = "only the macOS ACL check parses `ls` output")
    )]
    pub(super) fn lists_acl(output: &str, which: Acl) -> bool {
        /// Whether an entry, the text after `N: `, denies without new files inheriting it.
        /// `ls` prints it as `<principal>[ inherited] <kind> <rights>`, with one space
        /// before and one after the kind even when no rights follow, and the rights as a
        /// comma-separated list of names without spaces (`printacl` in Apple's `file_cmds`
        /// `ls/print.c`). A principal name can hold spaces or a kind word, so the parser
        /// splits the rights off at the last space and the kind off the end of the rest.
        /// An entry without a principal, or with a right it does not know, fails.
        fn denies_without_file_inherit(entry: &str) -> bool {
            /// The rights and flags `ls` prints for a directory.
            const DIRECTORY_RIGHTS: [&str; 17] = [
                "list",
                "add_file",
                "search",
                "delete",
                "add_subdirectory",
                "delete_child",
                "readattr",
                "writeattr",
                "readextattr",
                "writeextattr",
                "readsecurity",
                "writesecurity",
                "chown",
                "file_inherit",
                "directory_inherit",
                "limit_inherit",
                "only_inherit",
            ];
            let Some((head, rights)) = entry.rsplit_once(' ') else {
                return false;
            };
            let Some(principal) = head.strip_suffix(" deny") else {
                return false;
            };
            let principal = principal.strip_suffix(" inherited").unwrap_or(principal);
            let rights_known =
                rights.is_empty() || rights.split(',').all(|r| DIRECTORY_RIGHTS.contains(&r));
            !principal.is_empty()
                && principal.trim() == principal
                && rights_known
                && !rights.split(',').any(|r| r == "file_inherit")
        }
        /// Whether a directory listing passes: entry lines alone follow the header, numbered
        /// from 0 without a gap, and each denies without new files inheriting it. `ls`
        /// counts an entry it cannot read without printing it, so a gap hides an entry. A
        /// header marked `+` (an ACL and no extended attributes) needs at least one entry.
        fn directory_passes(output: &str) -> bool {
            let mut lines = output.lines();
            let Some(header) = lines.next() else {
                return false;
            };
            let mut count = 0usize;
            for line in lines {
                let Some((index, entry)) = line.strip_prefix(' ').and_then(|l| l.split_once(": "))
                else {
                    return false;
                };
                if index != count.to_string() || !denies_without_file_inherit(entry) {
                    return false;
                }
                count += 1;
            }
            count > 0 || header.as_bytes().get(10) != Some(&b'+')
        }
        if let Acl::Directory = which {
            return !directory_passes(output);
        }
        output.lines().skip(1).any(|line| {
            let Some((index, _)) = line.trim_start().split_once(": ") else {
                return false;
            };
            !index.is_empty() && index.chars().all(|c| c.is_ascii_digit())
        })
    }

    /// An open file with the directory it was found in.
    pub(crate) struct Handle {
        parent: Dir,
        name: OsString,
        file: File,
        before: Identity,
        /// The permission bits of the original, which the replacement gets.
        mode: u32,
        group: u32,
    }

    /// Open `relative` below `root` without following a link, check it and read it.
    pub(crate) fn open(
        root: &Root,
        relative: &Path,
    ) -> std::io::Result<Result<(Handle, Vec<u8>), Refusal>> {
        let (parent, name, mut file) = match open_file(root, relative)? {
            Ok(opened) => opened,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let held = file.metadata()?;
        if !held.is_file() {
            return Ok(Err(Refusal::NotRegular));
        }
        if held.nlink() > 1 {
            return Ok(Err(Refusal::Hardlinked));
        }
        if !owner_trusted(held.uid(), rustix::process::geteuid().as_raw()) {
            return Ok(Err(Refusal::NotOwner));
        }
        if checked_len(held.len()) > max_bytes() {
            return Ok(Err(Refusal::TooLarge));
        }
        let before = identity(&held);
        let Some(bytes) = read_all(&mut file)? else {
            return Ok(Err(Refusal::TooLarge));
        };
        Ok(Ok((
            Handle {
                parent,
                name,
                file,
                before,
                mode: held.mode() & 0o7777,
                group: held.gid(),
            },
            bytes,
        )))
    }

    impl Handle {
        /// Replace the file with `text`, or say why not. `original` is what was read.
        ///
        /// The write goes through [`slopvac_fs::write_atomic_with`] on the directory handle
        /// the file was found in. Its two checks give the staged file the original's group
        /// and, right before the rename, compare the original with what was read.
        pub(crate) fn commit(
            &mut self,
            text: &str,
            original: &[u8],
            hook: Hook<'_>,
        ) -> std::io::Result<Option<Refusal>> {
            // The scan found the text within the cap, but a replacement over it would be
            // refused by the staged check, which reads at most the cap. Refuse it up front.
            if !fits(text) {
                return Ok(Some(Refusal::TooLarge));
            }
            let dir = self.parent.dir_metadata()?;
            let me = rustix::process::geteuid().as_raw();
            if !directory_trusted(dir.mode() & 0o7777, dir.uid(), me) {
                return Ok(Some(Refusal::UnsafeDirectory));
            }
            // A replacement is a new file: it gets none of the original's ACL, and the
            // directory's default ACL could add readers once the mode is applied. On macOS
            // an allow entry on the directory can also let another user change it.
            // The directory handle may be a path-only descriptor on Linux, which the
            // attribute calls reject with EBADF. A readable handle to the same directory,
            // opened relative to it, does not have that limit.
            let readable_parent = self.parent.open(".")?;
            if has_acl(&self.file, Acl::Access)? || has_acl(&readable_parent, Acl::Directory)? {
                return Ok(Some(Refusal::AclPresent));
            }
            hook(Step::Create)?;
            hook(Step::Write)?;
            let parent = self.parent.try_clone()?;
            let name = self.name.clone();
            let options = WriteOptions::new().forced_mode(self.mode);
            let steps = RefCell::new(Steps {
                handle: self,
                original,
                hook,
                failed: None,
                refusal: None,
            });
            let written = slopvac_fs::write_atomic_with(
                &parent,
                Path::new(&name),
                text.as_bytes(),
                options,
                |file| steps.borrow_mut().staged(file),
                |_, _| steps.borrow_mut().guard(),
            );
            let steps = steps.into_inner();
            if let Some(error) = steps.failed {
                return Err(error);
            }
            match written {
                Ok(()) => Ok(None),
                Err(slopvac_fs::Error::Precondition { .. }) => {
                    Ok(Some(steps.refusal.unwrap_or(Refusal::Changed)))
                }
                // The name became a link or a directory after the open, or the temporary name
                // no longer holds the staged file as it was written. A verification that
                // failed to run is an I/O error, below.
                Err(
                    slopvac_fs::Error::UnsafeTarget { .. }
                    | slopvac_fs::Error::StagedChanged { .. },
                ) => Ok(Some(Refusal::Changed)),
                Err(slopvac_fs::Error::Io { op, source, .. }) => match op {
                    // The file is replaced; only that the rename survives a crash is not
                    // confirmed, which a fix does not wait for.
                    slopvac_fs::Op::SyncDirectory => Ok(None),
                    _ => Err(source),
                },
                Err(other) => Err(std::io::Error::other(other.to_string())),
            }
        }

        /// Give the replacement the original's group, or report that it cannot. A group
        /// the current user is not in would stay with the directory's group and could
        /// widen access. An error from the hook counts as a failed assignment.
        fn match_group(&self, temp: &File, hook: Hook<'_>) -> std::io::Result<bool> {
            if hook(Step::Group).is_err() {
                return Ok(false);
            }
            if temp.metadata()?.gid() == self.group {
                return Ok(true);
            }
            if std::os::unix::fs::fchown(temp, None, Some(self.group)).is_err() {
                return Ok(false);
            }
            Ok(temp.metadata()?.gid() == self.group)
        }

        /// Whether the name still leads to the file we read, unchanged and singly linked.
        fn unchanged(&mut self, original: &[u8]) -> std::io::Result<bool> {
            let held = self.file.metadata()?;
            if identity(&held) != self.before || held.nlink() > 1 {
                return Ok(false);
            }
            let named = match self.parent.symlink_metadata(&self.name) {
                Ok(named) => named,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(e),
            };
            if !named.is_file() || identity(&named) != self.before {
                return Ok(false);
            }
            self.file.rewind()?;
            Ok(read_all(&mut self.file)?.is_some_and(|b| b == original))
        }
    }

    /// The engine's checks inside [`slopvac_fs::write_atomic_with`], with the hook steps they
    /// run. A hook error is kept here and returned as it is, and so is the reason for a
    /// refusal.
    struct Steps<'h, 'a> {
        handle: &'h mut Handle,
        original: &'h [u8],
        hook: Hook<'a>,
        failed: Option<std::io::Error>,
        refusal: Option<Refusal>,
    }

    impl Steps<'_, '_> {
        /// Run the hook at `step`, and keep its error.
        fn step(&mut self, step: Step) -> std::io::Result<()> {
            (self.hook)(step).map_err(|error| {
                self.failed = Some(error);
                std::io::Error::other("a write step failed")
            })
        }

        /// Refuse the write with `refusal`.
        fn refuse(&mut self, refusal: Refusal) -> bool {
            self.refusal = Some(refusal);
            false
        }
    }

    impl Steps<'_, '_> {
        /// The check on the staged file: give it the original's group.
        fn staged(&mut self, file: &File) -> std::io::Result<bool> {
            if !self.handle.match_group(file, self.hook)? {
                return Ok(self.refuse(Refusal::GroupMismatch));
            }
            self.step(Step::Flush)?;
            Ok(true)
        }

        /// The guard right before the rename: the original must be as it was read.
        fn guard(&mut self) -> std::io::Result<bool> {
            self.step(Step::Verify)?;
            if !self.handle.unchanged(self.original)? {
                return Ok(self.refuse(Refusal::Changed));
            }
            self.step(Step::Rename)?;
            Ok(true)
        }
    }

    #[cfg(test)]
    mod tests {
        use rustix::io::Errno;

        use std::path::Path;

        use super::{Acl, acl_decision, directory_trusted, lists_acl, open, owner_trusted};
        use crate::commit::{Refusal, seam};

        fn project(text: &str) -> tempfile::TempDir {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("doc.md"), text).unwrap();
            dir
        }

        #[test]
        fn a_file_that_grows_after_the_size_check_is_refused_not_read_as_a_prefix() {
            let dir = project("12345");
            // The check sees 0 bytes, as if the file had been empty when it ran.
            let _seam = seam::set(4, Some(0));
            let opened =
                open(&super::Root::open(dir.path()).unwrap(), Path::new("doc.md")).unwrap();
            assert_eq!(opened.err(), Some(Refusal::TooLarge));
        }

        #[test]
        fn a_file_exactly_at_the_cap_is_read_whole() {
            let dir = project("1234");
            let _seam = seam::set(4, None);
            let (_, bytes) = open(&super::Root::open(dir.path()).unwrap(), Path::new("doc.md"))
                .unwrap()
                .unwrap();
            assert_eq!(bytes, b"1234");
        }

        #[test]
        fn a_replacement_over_the_cap_is_refused_before_staging() {
            let dir = project("1234");
            let _seam = seam::set(4, None);
            let (mut handle, bytes) =
                open(&super::Root::open(dir.path()).unwrap(), Path::new("doc.md"))
                    .unwrap()
                    .unwrap();
            let refusal = handle.commit("12345", &bytes, &mut |_| Ok(())).unwrap();
            assert_eq!(refusal, Some(Refusal::TooLarge));
            assert_eq!(std::fs::read(dir.path().join("doc.md")).unwrap(), b"1234");
            let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
            assert_eq!(names.len(), 1, "no temporary file is left");
        }

        #[test]
        fn a_replacement_at_the_cap_is_written() {
            let dir = project("1234");
            let _seam = seam::set(4, None);
            let (mut handle, bytes) =
                open(&super::Root::open(dir.path()).unwrap(), Path::new("doc.md"))
                    .unwrap()
                    .unwrap();
            let refusal = handle.commit("abcd", &bytes, &mut |_| Ok(())).unwrap();
            assert_eq!(refusal, None);
            assert_eq!(std::fs::read(dir.path().join("doc.md")).unwrap(), b"abcd");
        }

        #[test]
        fn a_directory_is_trusted_when_only_its_owner_can_write() {
            for (mode, owner, me, want) in [
                (0o755, 1000, 1000, true),
                (0o700, 1000, 1000, true),
                (0o775, 1000, 1000, false),
                (0o757, 1000, 1000, false),
                (0o1777, 1000, 1000, true),
                (0o1777, 0, 1000, false),
                (0o1775, 1000, 1000, true),
            ] {
                assert_eq!(directory_trusted(mode, owner, me), want, "{mode:o}");
            }
        }

        #[test]
        fn only_the_current_users_files_are_fixed() {
            assert!(owner_trusted(1000, 1000));
            assert!(
                !owner_trusted(1000, 0),
                "root does not fix another user's file"
            );
            assert!(!owner_trusted(0, 1000));
        }

        #[test]
        fn an_acl_attribute_decides_by_what_the_read_returned() {
            assert!(acl_decision(Ok(28)).unwrap(), "a value is an ACL");
            assert!(
                acl_decision(Err(Errno::RANGE)).unwrap(),
                "a long value is an ACL"
            );
            assert!(!acl_decision(Ok(0)).unwrap(), "an empty value is none");
            assert!(
                !acl_decision(Err(Errno::NODATA)).unwrap(),
                "no attribute is none"
            );
            assert!(
                !acl_decision(Err(Errno::NOTSUP)).unwrap(),
                "no ACL support is none"
            );
            assert!(
                acl_decision(Err(Errno::IO)).is_err(),
                "other errors are errors"
            );
        }

        #[test]
        fn listed_entries_under_the_file_line_are_an_acl() {
            let plain = "-rw-r--r--  1 u  staff  2 Nov 21 14:33 f\n";
            let with_acl =
                "-rw-r--r--+ 1 u  staff  2 Nov 21 14:33 f\n 0: group:everyone allow read\n";
            let inheriting = "drwxr-xr-x+ 2 u  staff 64 Nov 21 14:33 d\n 0: group:everyone allow add_file,file_inherit\n";
            assert!(!lists_acl(plain, Acl::Access));
            assert!(lists_acl(with_acl, Acl::Access));
            assert!(lists_acl(with_acl, Acl::Directory), "an allow entry");
            assert!(lists_acl(inheriting, Acl::Directory));
            // A name that looks like an entry is on the first line, which is skipped.
            assert!(!lists_acl(" 0: x\n", Acl::Access));
        }

        /// `ls -lde` output for a directory with one entry.
        fn directory_with(entry: &str) -> String {
            format!("drwx------+ 2 u  staff 64 Nov 21 14:33 d\n 0: {entry}\n")
        }

        #[test]
        fn a_directory_passes_only_with_no_entries_or_deny_entries_new_files_do_not_inherit() {
            let refused = [
                (
                    "group:everyone allow add_file,delete_child",
                    "an allow entry",
                ),
                ("user:u inherited allow list", "an inherited allow entry"),
                (
                    "group:everyone deny chown,file_inherit",
                    "a deny entry new files inherit",
                ),
                ("group:everyone allow", "an entry without permissions"),
                ("group:everyone", "an entry without a kind"),
            ];
            for (entry, why) in refused {
                assert!(lists_acl(&directory_with(entry), Acl::Directory), "{why}");
            }
            let passed = [
                ("group:everyone deny chown", "a deny entry"),
                ("user:u inherited deny delete", "an inherited deny entry"),
                ("group:allowed deny chown", "a principal named like a kind"),
                (
                    "group:everyone deny add_subdirectory,directory_inherit",
                    "a deny entry only new directories inherit",
                ),
            ];
            for (entry, why) in passed {
                assert!(!lists_acl(&directory_with(entry), Acl::Directory), "{why}");
            }
            let plain = "drwx------  2 u  staff 64 Nov 21 14:33 d\n";
            assert!(!lists_acl(plain, Acl::Directory), "no entries");
        }

        // `ls` prints an entry as ` N: <principal>[ inherited] <kind> <rights>`, with a
        // space after the kind even when no rights follow (`printacl` in Apple's `file_cmds`
        // `ls/print.c`).

        #[test]
        fn an_allow_entry_without_rights_for_a_principal_ending_in_deny_is_refused() {
            let entry = "group:may deny allow ";
            assert!(lists_acl(&directory_with(entry), Acl::Directory));
        }

        #[test]
        fn an_entry_without_a_principal_is_refused() {
            let entry = " deny chown";
            assert!(lists_acl(&directory_with(entry), Acl::Directory));
        }

        // `ls` numbers the entries from 0 and counts one it cannot read without printing
        // it. The header carries `+` after the mode when the file has an ACL and no
        // extended attributes, and only entry lines follow it.
        const HEADER: &str = "drwx------+ 2 u  staff 64 Nov 21 14:33 d\n";

        #[test]
        fn a_gap_in_the_entry_numbers_is_refused() {
            let output = format!("{HEADER} 1: group:everyone deny chown\n");
            assert!(lists_acl(&output, Acl::Directory));
        }

        #[test]
        fn a_row_that_is_not_an_entry_is_refused() {
            let output = format!("{HEADER} 0: group:everyone deny chown\nallow list\n");
            assert!(lists_acl(&output, Acl::Directory));
        }

        #[test]
        fn a_header_marked_with_an_acl_but_no_entries_is_refused() {
            assert!(lists_acl(HEADER, Acl::Directory));
        }
    }
}
