//! Access control lists on an open file.
//!
//! macOS keeps its ACL out of reach of the extended attribute calls, so [`entries`] reads it
//! through the descriptor with `acl_get_fd_np`, and the lookup can never land on another
//! object than the one the caller holds. Those calls are `unsafe` foreign functions and live
//! in the private `ffi` module, the one exception to the workspace's ban on `unsafe` in this
//! crate. On other platforms [`entries`] reports no entries.
//!
//! The lookup fails closed: a failed read, an entry kind, a right or a count it does not know
//! are errors, never a pass. Only `ENOENT`, the answer for a file without an extended ACL,
//! reads as no entry.
//!
//! Linux keeps a POSIX ACL in an extended attribute, so [`has_posix_acl`] reads it from the
//! descriptor. It answers whether the ACL is there; each caller decides whether that refuses
//! its write.

use std::io;

#[cfg(target_os = "macos")]
mod ffi;

/// Whether an entry grants or refuses its rights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The entry grants the rights.
    Allow,
    /// The entry refuses the rights.
    Deny,
}

/// A right or inheritance flag of a macOS ACL entry, named as `ls -e` prints it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Right {
    /// Read a file.
    Read,
    /// Write a file.
    Write,
    /// Execute a file.
    Execute,
    /// Append to a file.
    Append,
    /// Delete the object.
    Delete,
    /// List a directory.
    List,
    /// Search a directory.
    Search,
    /// Add a file to a directory.
    AddFile,
    /// Add a subdirectory to a directory.
    AddSubdirectory,
    /// Delete an entry of a directory.
    DeleteChild,
    /// Read attributes.
    ReadAttr,
    /// Write attributes.
    WriteAttr,
    /// Read extended attributes.
    ReadExtAttr,
    /// Write extended attributes.
    WriteExtAttr,
    /// Read the ACL and the ownership.
    ReadSecurity,
    /// Change the ACL.
    WriteSecurity,
    /// Change the owner.
    Chown,
    /// Synchronise on the object.
    Synchronize,
    /// New files inherit the entry.
    FileInherit,
    /// New directories inherit the entry.
    DirectoryInherit,
    /// Inheritance stops after one level.
    LimitInherit,
    /// The entry only passes down and does not apply to this directory.
    OnlyInherit,
}

impl Right {
    /// Whether holding this right lets a principal change the object, its entries, its
    /// attributes or its ACL.
    fn writes(self) -> bool {
        matches!(
            self,
            Right::Write
                | Right::Append
                | Right::AddFile
                | Right::AddSubdirectory
                | Right::Delete
                | Right::DeleteChild
                | Right::WriteAttr
                | Right::WriteExtAttr
                | Right::WriteSecurity
                | Right::Chown
        )
    }
}

/// One entry of an ACL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AclEntry {
    /// Whether the entry came from the parent directory.
    pub inherited: bool,
    /// Whether the entry allows or denies.
    pub kind: Kind,
    /// The rights, then the inheritance flags, each in the order of their bits.
    pub rights: Vec<Right>,
}

/// Whether the entry allows a right that changes the object, its entries, its attributes or
/// its ACL. A `deny` entry grants nothing.
#[must_use]
pub fn grants_write(entry: &AclEntry) -> bool {
    entry.kind == Kind::Allow && entry.rights.iter().any(|r| r.writes())
}

/// Why the entries of an open file could not be read.
#[derive(Debug, thiserror::Error)]
#[error("the access control list could not be read")]
pub struct Unreadable;

/// `ACL_EXTENDED_ALLOW` and `ACL_EXTENDED_DENY` (`<sys/acl.h>`).
#[cfg(any(target_os = "macos", test))]
const TAG_ALLOW: std::ffi::c_int = 1;
#[cfg(any(target_os = "macos", test))]
const TAG_DENY: std::ffi::c_int = 2;

/// Each permission bit of `<sys/acl.h>` with its right on a file and on a directory, which
/// share bits.
#[cfg(any(target_os = "macos", test))]
const PERM_BITS: [(u64, Right, Right); 14] = [
    (1 << 1, Right::Read, Right::List),
    (1 << 2, Right::Write, Right::AddFile),
    (1 << 3, Right::Execute, Right::Search),
    (1 << 4, Right::Delete, Right::Delete),
    (1 << 5, Right::Append, Right::AddSubdirectory),
    (1 << 6, Right::DeleteChild, Right::DeleteChild),
    (1 << 7, Right::ReadAttr, Right::ReadAttr),
    (1 << 8, Right::WriteAttr, Right::WriteAttr),
    (1 << 9, Right::ReadExtAttr, Right::ReadExtAttr),
    (1 << 10, Right::WriteExtAttr, Right::WriteExtAttr),
    (1 << 11, Right::ReadSecurity, Right::ReadSecurity),
    (1 << 12, Right::WriteSecurity, Right::WriteSecurity),
    (1 << 13, Right::Chown, Right::Chown),
    (1 << 20, Right::Synchronize, Right::Synchronize),
];

/// `ACL_ENTRY_INHERITED` (`<sys/acl.h>`).
#[cfg(any(target_os = "macos", test))]
const FLAG_INHERITED: u32 = 1 << 4;

/// The inheritance flags of `<sys/acl.h>` with their rights.
#[cfg(any(target_os = "macos", test))]
const INHERIT_BITS: [(u32, Right); 4] = [
    (1 << 5, Right::FileInherit),
    (1 << 6, Right::DirectoryInherit),
    (1 << 7, Right::LimitInherit),
    (1 << 8, Right::OnlyInherit),
];

/// Every entry flag the lookup asks about.
#[cfg(target_os = "macos")]
const FLAG_BITS: [u32; 5] = [
    FLAG_INHERITED,
    INHERIT_BITS[0].0,
    INHERIT_BITS[1].0,
    INHERIT_BITS[2].0,
    INHERIT_BITS[3].0,
];

/// The error of a lookup that failed: `Unreadable`, with the kind of `cause`.
#[cfg(any(target_os = "macos", test))]
fn refused(cause: &io::Error) -> io::Error {
    io::Error::new(cause.kind(), Unreadable)
}

/// `ACL_FIRST_ENTRY` and `ACL_NEXT_ENTRY` (`<sys/acl.h>`), the selectors of `acl_get_entry`.
#[cfg(any(target_os = "macos", test))]
const ACL_FIRST_ENTRY: std::ffi::c_int = 0;
#[cfg(any(target_os = "macos", test))]
const ACL_NEXT_ENTRY: std::ffi::c_int = -1;
/// `ACL_MAX_ENTRIES` (`<sys/acl.h>`): the most entries the system builds into one ACL.
#[cfg(any(target_os = "macos", test))]
const ACL_MAX_ENTRIES: usize = 128;
/// `_FILESEC_REMOVE_ACL` from `<sys/fcntl.h>`, a marker address that is not an ACL.
#[cfg(any(target_os = "macos", test))]
const FILESEC_REMOVE_ACL: usize = 1;

/// The ACL that `acl_get_fd_np` returned as `raw`, if it is one the caller may own. A null
/// return fails with `cause`, the `errno` of the call, which [`absent_or_refused`] reads. The
/// `_FILESEC_REMOVE_ACL` marker is not an ACL and not the caller's to free, so it refuses.
///
/// # Errors
/// `cause()` for a null return, and an [`io::Error`] that holds [`Unreadable`] for the marker.
#[cfg(any(target_os = "macos", test))]
fn owned_acl<P>(
    raw: *mut P,
    cause: impl FnOnce() -> io::Error,
) -> io::Result<std::ptr::NonNull<P>> {
    let Some(acl) = std::ptr::NonNull::new(raw) else {
        return Err(cause());
    };
    if acl.as_ptr().addr() == FILESEC_REMOVE_ACL {
        return Err(io::Error::other(Unreadable));
    }
    Ok(acl)
}

/// Every entry of an ACL, in order. `get` makes one `acl_get_entry` call with the selector it
/// is passed and returns the entry the call wrote, `None` for a null one, or the error of the
/// call; `read` reads one entry.
///
/// `EINVAL` from `get` past the last entry is the end, which returns the entries read so far.
/// Every other error refuses the whole ACL, never only its tail: a prefix can miss the entry
/// that grants a write. So do a null entry and an entry past the 128th.
///
/// # Errors
/// The error of `get` or `read`, or an [`io::Error`] that holds [`Unreadable`].
#[cfg(any(target_os = "macos", test))]
fn walk<T, E>(
    mut get: impl FnMut(std::ffi::c_int) -> io::Result<Option<T>>,
    mut read: impl FnMut(T) -> io::Result<E>,
) -> io::Result<Vec<E>> {
    let mut out = Vec::new();
    let mut which = ACL_FIRST_ENTRY;
    loop {
        let entry = match get(which) {
            Ok(entry) => entry,
            Err(e) if e.raw_os_error() == Some(rustix::io::Errno::INVAL.raw_os_error()) => {
                return Ok(out);
            }
            Err(e) => return Err(e),
        };
        let Some(entry) = entry else {
            return Err(io::Error::other(Unreadable));
        };
        if out.len() == ACL_MAX_ENTRIES {
            return Err(io::Error::other(Unreadable));
        }
        out.push(read(entry)?);
        which = ACL_NEXT_ENTRY;
    }
}

/// The answer when `acl_get_fd_np` returned no ACL. `ENOENT` is a file without an extended
/// ACL. Every other cause, an error without an `errno` included, refuses.
///
/// # Errors
/// An [`io::Error`] that holds [`Unreadable`], for every cause but `ENOENT`.
#[cfg(any(target_os = "macos", test))]
fn absent_or_refused(cause: &io::Error) -> io::Result<Vec<AclEntry>> {
    if cause.raw_os_error() == Some(rustix::io::Errno::NOENT.raw_os_error()) {
        Ok(Vec::new())
    } else {
        Err(refused(cause))
    }
}

/// One entry from its C tag, permission mask and set flags. A tag other than allow or deny,
/// or a permission bit this table does not know, refuses.
///
/// # Errors
/// An [`io::Error`] that holds [`Unreadable`].
#[cfg(any(target_os = "macos", test))]
fn decode(tag: std::ffi::c_int, perms: u64, flags: u32, directory: bool) -> io::Result<AclEntry> {
    let kind = match tag {
        TAG_ALLOW => Kind::Allow,
        TAG_DENY => Kind::Deny,
        _ => return Err(io::Error::other(Unreadable)),
    };
    let known = PERM_BITS.iter().fold(0, |all, (bit, _, _)| all | bit);
    if perms & !known != 0 {
        return Err(io::Error::other(Unreadable));
    }
    let rights = PERM_BITS
        .iter()
        .filter(|(bit, _, _)| perms & bit != 0)
        .map(|&(_, file, dir)| if directory { dir } else { file })
        .chain(
            INHERIT_BITS
                .iter()
                .filter(|(bit, _)| flags & bit != 0)
                .map(|&(_, right)| right),
        )
        .collect();
    Ok(AclEntry {
        inherited: flags & FLAG_INHERITED != 0,
        kind,
        rights,
    })
}

/// The ACL entries of the file that `fd` holds, read through the descriptor. Linux and other
/// platforms report none: the caller's mode check stands for them.
///
/// # Errors
/// An [`io::Error`] that holds [`Unreadable`] when the ACL cannot be read or holds an entry
/// that the lookup does not know. A caller treats an error as a refusal, never as an empty ACL.
#[cfg(target_os = "macos")]
pub fn entries(fd: impl std::os::fd::AsFd) -> io::Result<Vec<AclEntry>> {
    let fd = fd.as_fd();
    let stat = rustix::fs::fstat(fd).map_err(|e| refused(&e.into()))?;
    let directory = rustix::fs::FileType::from_raw_mode(stat.st_mode).is_dir();
    let mut acl = match ffi::Acl::get(fd) {
        Ok(acl) => acl,
        Err(cause) => return absent_or_refused(&cause),
    };
    acl.entries()
        .map_err(|e| refused(&e))?
        .iter()
        .map(|raw| decode(raw.tag, raw.perms, raw.flags, directory))
        .collect()
}

/// The ACL entries of the file that `fd` holds. Linux and other platforms report none: the
/// caller's mode check stands for them.
///
/// # Errors
/// Never on this platform.
#[cfg(not(target_os = "macos"))]
pub fn entries(_: impl std::os::fd::AsFd) -> io::Result<Vec<AclEntry>> {
    Ok(Vec::new())
}

/// Which POSIX ACL [`has_posix_acl`] looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PosixAcl {
    /// The access ACL of the file itself, which a replacement file would lose.
    Access,
    /// The default ACL of a directory, which new files in it inherit.
    Default,
}

/// Whether reading an ACL attribute says there is one: a value means yes, no attribute or no
/// ACL support means no, and a value too big for the buffer means yes.
///
/// # Errors
/// Any other read error, which a caller treats as a refusal, never as no ACL.
pub fn posix_acl_decision(read: Result<usize, rustix::io::Errno>) -> io::Result<bool> {
    use rustix::io::Errno;
    match read {
        Ok(len) => Ok(len > 0),
        Err(Errno::RANGE) => Ok(true),
        Err(Errno::NODATA | Errno::NOTSUP) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Whether the file that `fd` holds carries the POSIX ACL `which`, read from its extended
/// attribute (`system.posix_acl_access` or `system.posix_acl_default`).
///
/// # Errors
/// An attribute read that fails for another reason than a missing attribute or no ACL support.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn has_posix_acl(fd: impl std::os::fd::AsFd, which: PosixAcl) -> io::Result<bool> {
    let name = match which {
        PosixAcl::Access => "system.posix_acl_access",
        PosixAcl::Default => "system.posix_acl_default",
    };
    let mut buffer = [0u8; 4096];
    posix_acl_decision(rustix::fs::fgetxattr(fd, name, &mut buffer[..]))
}

/// Whether the file that `fd` holds carries the POSIX ACL `which`. Only Linux keeps a POSIX
/// ACL in an extended attribute, so other platforms report none here.
///
/// # Errors
/// Never on this platform.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
#[cfg_attr(
    not(target_os = "macos"),
    expect(
        clippy::unnecessary_wraps,
        reason = "the same signature as the platforms that read an ACL and can fail"
    )
)]
pub fn has_posix_acl(_: impl std::os::fd::AsFd, _: PosixAcl) -> io::Result<bool> {
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unreadable(result: &io::Result<Vec<AclEntry>>) -> bool {
        result.as_ref().is_err_and(|e| {
            e.get_ref()
                .is_some_and(<dyn std::error::Error + Send + Sync>::is::<Unreadable>)
        })
    }

    #[test]
    fn only_enoent_from_the_lookup_reads_as_no_acl() {
        use rustix::io::Errno;
        let none = io::Error::from_raw_os_error(Errno::NOENT.raw_os_error());
        assert_eq!(absent_or_refused(&none).unwrap(), Vec::new());
        for errno in [
            Errno::ACCESS,
            Errno::BADF,
            Errno::IO,
            Errno::NOMEM,
            Errno::NOTSUP,
            Errno::INVAL,
            Errno::PERM,
        ] {
            let got = absent_or_refused(&io::Error::from_raw_os_error(errno.raw_os_error()));
            assert!(unreadable(&got), "{errno:?} must refuse");
        }
        // A null return that set no errno reads as 0, which refuses.
        assert!(unreadable(&absent_or_refused(
            &io::Error::from_raw_os_error(0)
        )));
        // A failure without an errno, such as the filesec marker, refuses too.
        assert!(unreadable(&absent_or_refused(&io::Error::other(
            "no errno"
        ))));
    }

    #[test]
    fn a_refusal_keeps_the_kind_of_its_cause() {
        let cause = io::Error::from_raw_os_error(rustix::io::Errno::ACCESS.raw_os_error());
        let err = absent_or_refused(&cause).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    }

    fn errno(code: rustix::io::Errno) -> io::Error {
        io::Error::from_raw_os_error(code.raw_os_error())
    }

    fn holds_unreadable(e: &io::Error) -> bool {
        e.get_ref()
            .is_some_and(<dyn std::error::Error + Send + Sync>::is::<Unreadable>)
    }

    /// A fake `acl_get_entry` over `count` entries: it hands out the index of each, then
    /// answers `end`, and records each selector it was passed.
    fn fake_acl(
        count: usize,
        end: io::Error,
        selectors: &mut Vec<std::ffi::c_int>,
    ) -> impl FnMut(std::ffi::c_int) -> io::Result<Option<usize>> + '_ {
        let mut end = Some(end);
        let mut next = 0;
        move |which| {
            selectors.push(which);
            if next < count {
                next += 1;
                Ok(Some(next - 1))
            } else {
                Err(end
                    .take()
                    .unwrap_or_else(|| io::Error::other("called past the end")))
            }
        }
    }

    #[test]
    fn the_walk_reads_every_entry_up_to_the_system_maximum() {
        use rustix::io::Errno;
        for count in [0, 1, 2, ACL_MAX_ENTRIES] {
            let mut selectors = Vec::new();
            let got = walk(fake_acl(count, errno(Errno::INVAL), &mut selectors), Ok).unwrap();
            assert_eq!(got, (0..count).collect::<Vec<_>>());
            let mut want = vec![ACL_FIRST_ENTRY];
            want.resize(count + 1, ACL_NEXT_ENTRY);
            assert_eq!(selectors, want, "{count}");
        }
    }

    #[test]
    fn an_entry_past_the_system_maximum_refuses_the_acl() {
        let mut selectors = Vec::new();
        let mut read = 0;
        let got = walk(
            fake_acl(
                ACL_MAX_ENTRIES + 1,
                errno(rustix::io::Errno::INVAL),
                &mut selectors,
            ),
            |entry| {
                read += 1;
                Ok(entry)
            },
        );
        assert!(got.as_ref().is_err_and(holds_unreadable), "{got:?}");
        assert_eq!(read, ACL_MAX_ENTRIES);
    }

    /// The error after a valid entry refuses the whole ACL: the tail it hides could hold the
    /// entry that grants a write.
    #[test]
    fn an_iteration_error_after_a_valid_entry_refuses_rather_than_returning_the_prefix() {
        use rustix::io::Errno;
        for code in [Errno::IO, Errno::NOMEM, Errno::ACCESS, Errno::NOENT] {
            let mut selectors = Vec::new();
            let got = walk(fake_acl(1, errno(code), &mut selectors), Ok);
            assert_eq!(
                got.map_err(|e| e.raw_os_error()),
                Err(Some(code.raw_os_error())),
                "{code:?}"
            );
        }
        // An error without an errno refuses too.
        let mut selectors = Vec::new();
        let got = walk(
            fake_acl(1, io::Error::other("no errno"), &mut selectors),
            Ok,
        );
        assert!(got.is_err());
    }

    #[test]
    fn a_null_entry_from_a_successful_call_refuses_the_acl() {
        let mut calls = 0;
        let got = walk(
            |_| {
                calls += 1;
                Ok(if calls == 1 { Some(()) } else { None })
            },
            |()| Ok(()),
        );
        assert!(got.as_ref().is_err_and(holds_unreadable), "{got:?}");
    }

    /// `EINVAL` ends the walk only as the answer of `acl_get_entry`, never from the read of an
    /// entry, which would cut the ACL short.
    #[test]
    fn an_einval_from_reading_an_entry_refuses_rather_than_ending_the_walk() {
        use rustix::io::Errno;
        let mut selectors = Vec::new();
        let got = walk(fake_acl(2, errno(Errno::INVAL), &mut selectors), |entry| {
            if entry == 1 {
                Err(errno(Errno::INVAL))
            } else {
                Ok(entry)
            }
        });
        assert_eq!(
            got.map_err(|e| e.raw_os_error()),
            Err(Some(Errno::INVAL.raw_os_error()))
        );
    }

    #[test]
    fn the_filesec_marker_refuses_and_a_null_return_keeps_its_errno() {
        use rustix::io::Errno;
        let marker = std::ptr::without_provenance_mut::<u8>(FILESEC_REMOVE_ACL);
        let got = owned_acl(marker, || io::Error::other("the errno must not be read"));
        assert!(got.as_ref().is_err_and(holds_unreadable), "{got:?}");

        let got = owned_acl(std::ptr::null_mut::<u8>(), || errno(Errno::NOENT));
        let cause = got.unwrap_err();
        assert_eq!(cause.raw_os_error(), Some(Errno::NOENT.raw_os_error()));
        assert_eq!(absent_or_refused(&cause).unwrap(), Vec::new());

        let mut acl = 0u8;
        let live = &raw mut acl;
        let got = owned_acl(live, || io::Error::other("the errno must not be read"));
        assert_eq!(got.unwrap().as_ptr(), live);
    }

    #[test]
    fn an_entry_kind_other_than_allow_or_deny_refuses() {
        for tag in [0, 3, -1] {
            assert!(decode(tag, 1 << 1, 0, false).is_err(), "{tag}");
        }
    }

    #[test]
    fn an_unknown_permission_bit_refuses() {
        for bit in [1 << 0, 1 << 14, 1 << 19, 1 << 21, 1 << 63] {
            assert!(
                decode(TAG_ALLOW, (1 << 1) | bit, 0, true).is_err(),
                "{bit:#x}"
            );
        }
    }

    #[test]
    fn the_bits_map_to_directory_rights_on_a_directory_and_file_rights_on_a_file() {
        let perms = (1 << 1) | (1 << 2) | (1 << 3) | (1 << 5);
        let dir = decode(TAG_ALLOW, perms, 0, true).unwrap();
        assert_eq!(
            dir.rights,
            [
                Right::List,
                Right::AddFile,
                Right::Search,
                Right::AddSubdirectory
            ]
        );
        let file = decode(TAG_ALLOW, perms, 0, false).unwrap();
        assert_eq!(
            file.rights,
            [Right::Read, Right::Write, Right::Execute, Right::Append]
        );
    }

    #[test]
    fn the_flags_become_inherited_and_the_inheritance_rights() {
        let flags = FLAG_INHERITED | (1 << 5) | (1 << 8);
        let got = decode(TAG_DENY, 1 << 13, flags, true).unwrap();
        assert_eq!(
            got,
            AclEntry {
                inherited: true,
                kind: Kind::Deny,
                rights: vec![Right::Chown, Right::FileInherit, Right::OnlyInherit],
            }
        );
        assert!(!decode(TAG_DENY, 0, 0, true).unwrap().inherited);
    }

    #[test]
    fn only_an_allow_with_a_write_like_right_grants_write() {
        let writes = [
            1 << 2,
            1 << 4,
            1 << 5,
            1 << 6,
            1 << 8,
            1 << 10,
            1 << 12,
            1 << 13,
        ];
        for bit in writes {
            for directory in [false, true] {
                assert!(
                    grants_write(&decode(TAG_ALLOW, bit, 0, directory).unwrap()),
                    "{bit:#x}"
                );
                assert!(
                    !grants_write(&decode(TAG_DENY, bit, 0, directory).unwrap()),
                    "{bit:#x}"
                );
            }
        }
        for bit in [1 << 1, 1 << 3, 1 << 7, 1 << 9, 1 << 11, 1 << 20] {
            assert!(
                !grants_write(&decode(TAG_ALLOW, bit, 1 << 5, true).unwrap()),
                "{bit:#x}"
            );
        }
    }

    /// These read real ACLs through the descriptor, so they run on macOS only, where the
    /// macOS CI leg runs them.
    #[cfg(target_os = "macos")]
    mod macos {
        use super::super::*;
        use std::path::Path;

        /// Add the ACL `entry` to `path` with `chmod +a`, or fail the test.
        fn chmod_acl(entry: &str, path: &Path) {
            let status = crate::fork_fence::status(
                std::process::Command::new("/bin/chmod")
                    .args(["+a", entry])
                    .arg(path),
            )
            .unwrap();
            assert!(status.success(), "chmod +a {entry}");
        }

        #[test]
        fn a_directory_without_an_acl_has_no_entries() {
            let dir = tempfile::tempdir().unwrap();
            let held = std::fs::File::open(dir.path()).unwrap();
            assert_eq!(entries(&held).unwrap(), Vec::new());
        }

        #[test]
        fn a_hostile_allow_entry_on_a_directory_is_read_and_grants_write() {
            let dir = tempfile::tempdir().unwrap();
            chmod_acl("everyone allow add_file,delete_child", dir.path());
            let held = std::fs::File::open(dir.path()).unwrap();
            let got = entries(&held).unwrap();
            assert_eq!(got.len(), 1, "{got:?}");
            assert_eq!(got[0].kind, Kind::Allow);
            assert!(got[0].rights.contains(&Right::AddFile), "{got:?}");
            assert!(grants_write(&got[0]), "the hostile entry must refuse");
        }

        /// The lookup follows the descriptor, not a path. The held directory is renamed into
        /// a parent that this user cannot search, and a clean directory takes its old name.
        /// A lookup by the path the descriptor now resolves to cannot reach the held directory
        /// and fails, and one by the old name finds the clean directory; only a lookup
        /// through the descriptor still reads the hostile entry.
        #[test]
        fn a_held_directory_moved_out_of_reach_still_has_its_acl_read() {
            use std::os::unix::fs::PermissionsExt as _;
            let root = tempfile::tempdir().unwrap();
            let named = root.path().join("d");
            let locked = root.path().join("locked");
            std::fs::create_dir(&named).unwrap();
            std::fs::create_dir(&locked).unwrap();
            chmod_acl("everyone allow add_file", &named);
            let held = std::fs::File::open(&named).unwrap();
            std::fs::rename(&named, locked.join("away")).unwrap();
            std::fs::create_dir(&named).unwrap();
            let mode = |m| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(m));
            mode(0o000).unwrap();
            let reached_by_path = std::fs::symlink_metadata(locked.join("away")).is_ok();
            let got = entries(&held);
            mode(0o700).unwrap();
            // As root the path stays reachable and the test could not tell the two apart.
            assert!(
                !reached_by_path,
                "the moved directory must be out of reach by path"
            );
            let got = got.unwrap();
            assert!(got.iter().any(grants_write), "{got:?}");
            let clean = std::fs::File::open(&named).unwrap();
            assert_eq!(entries(&clean).unwrap(), Vec::new());
        }

        /// `chmod +a` puts a deny entry before an allow entry, so the hostile entry is the
        /// second one the lookup walks.
        #[test]
        fn a_hostile_entry_after_a_harmless_one_is_read() {
            let dir = tempfile::tempdir().unwrap();
            chmod_acl("everyone allow add_file", dir.path());
            chmod_acl("everyone deny delete", dir.path());
            let got = entries(std::fs::File::open(dir.path()).unwrap()).unwrap();
            assert_eq!(got.len(), 2, "{got:?}");
            assert_eq!(got[0].kind, Kind::Deny);
            assert!(!grants_write(&got[0]));
            assert!(grants_write(&got[1]), "{got:?}");
        }

        #[test]
        fn a_deny_entry_on_a_file_is_read_as_a_deny() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("k");
            std::fs::write(&path, b"k").unwrap();
            chmod_acl("everyone deny delete", &path);
            let got = entries(std::fs::File::open(&path).unwrap()).unwrap();
            assert_eq!(got.len(), 1, "{got:?}");
            assert_eq!(got[0].kind, Kind::Deny);
            assert_eq!(got[0].rights, [Right::Delete]);
            assert!(!grants_write(&got[0]));
        }
    }
}
