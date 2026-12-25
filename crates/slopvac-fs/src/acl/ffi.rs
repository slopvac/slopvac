//! The only module in this crate with `unsafe` code: raw calls into the macOS ACL API of
//! `libSystem` (`<sys/acl.h>`), bound to an open descriptor.
//!
//! [`Acl`] owns one `acl_t` from `acl_get_fd_np` and frees it once, in `Drop`. The invariants
//! every block below relies on:
//!
//! * The pointer in [`Acl`] is non-null, is not the `_FILESEC_REMOVE_ACL` marker (address 1),
//!   came from `acl_get_fd_np` and is owned by exactly one [`Acl`].
//! * An `acl_entry_t` and its flag set point into that `acl_t`, and are used only while the
//!   [`Acl`] is borrowed mutably, so the ACL is neither freed nor changed under them.
//! * `__error` returns the calling thread's `errno` slot, which stays valid for the thread.
//! * Every out pointer is a live local of the right C type: `acl_tag_t` and `acl_type_t` are
//!   C enums (`int`), and `acl_permset_mask_t` is `u_int64_t`.
//!
//! The owner allowed this one FFI exception on 2026-12-25; see the approved departures in
//! `docs/engineering.md`.
#![allow(
    unsafe_code,
    reason = "FFI boundary: the only module in this crate that may use unsafe"
)]

use std::ffi::{c_int, c_void};
use std::io;
use std::os::fd::{AsRawFd as _, BorrowedFd};
use std::ptr::{self, NonNull};

/// `ACL_TYPE_EXTENDED`, the only type `acl_get_fd_np` reads on macOS.
const ACL_TYPE_EXTENDED: c_int = 0x0000_0100;
/// `ACL_FIRST_ENTRY`.
const ACL_FIRST_ENTRY: c_int = 0;
/// `ACL_NEXT_ENTRY`.
const ACL_NEXT_ENTRY: c_int = -1;
/// `ACL_MAX_ENTRIES`: the most entries the system builds into one ACL.
const ACL_MAX_ENTRIES: usize = 128;
/// `_FILESEC_REMOVE_ACL` from `<sys/fcntl.h>`, a marker address that is not an ACL.
const FILESEC_REMOVE_ACL: usize = 1;

unsafe extern "C" {
    fn __error() -> *mut c_int;
    fn acl_get_fd_np(fd: c_int, kind: c_int) -> *mut c_void;
    fn acl_free(obj: *mut c_void) -> c_int;
    fn acl_get_entry(acl: *mut c_void, entry_id: c_int, entry: *mut *mut c_void) -> c_int;
    fn acl_get_tag_type(entry: *mut c_void, tag: *mut c_int) -> c_int;
    fn acl_get_permset_mask_np(entry: *mut c_void, mask: *mut u64) -> c_int;
    fn acl_get_flagset_np(obj: *mut c_void, flagset: *mut *mut c_void) -> c_int;
    fn acl_get_flag_np(flagset: *mut c_void, flag: c_int) -> c_int;
}

/// One entry as the C API reports it: the tag, the permission mask and the entry flags among
/// [`super::FLAG_BITS`] that are set.
pub(super) struct RawEntry {
    pub(super) tag: c_int,
    pub(super) perms: u64,
    pub(super) flags: u32,
}

/// The extended ACL of an open file.
pub(super) struct Acl(NonNull<c_void>);

impl Acl {
    /// Read the extended ACL of the file that `fd` holds. The error is the `errno` of the
    /// failed call: `ENOENT` means the file has no extended ACL. `errno` is cleared first, so
    /// a null return that sets none reads as 0 and refuses, never as a stale `ENOENT`.
    pub(super) fn get(fd: BorrowedFd<'_>) -> io::Result<Self> {
        // SAFETY: `__error` takes nothing and returns the calling thread's `errno` slot.
        let errno = unsafe { __error() };
        if errno.is_null() {
            return Err(io::Error::other(super::Unreadable));
        }
        // SAFETY: `errno` is the live, aligned, thread-local `int` that `__error` returned.
        unsafe { errno.write(0) };
        // SAFETY: `acl_get_fd_np` takes any descriptor number and the type by value; it
        // reads no caller memory. `fd` stays open for the call because it is borrowed.
        let raw = unsafe { acl_get_fd_np(fd.as_raw_fd(), ACL_TYPE_EXTENDED) };
        let Some(acl) = NonNull::new(raw) else {
            return Err(io::Error::last_os_error());
        };
        if acl.as_ptr().addr() == FILESEC_REMOVE_ACL {
            // Not an ACL and not ours to free. Fail closed.
            return Err(io::Error::other(super::Unreadable));
        }
        Ok(Self(acl))
    }

    /// Every entry, in order. An ACL with more entries than the system allows fails.
    pub(super) fn entries(&mut self) -> io::Result<Vec<RawEntry>> {
        let mut out = Vec::new();
        let mut which = ACL_FIRST_ENTRY;
        loop {
            let mut entry = ptr::null_mut();
            // SAFETY: `self.0` is a live ACL (module invariants) and `entry` is a live local
            // out pointer. The call moves the ACL's own iterator, which `&mut self` guards.
            let got = unsafe { acl_get_entry(self.0.as_ptr(), which, &raw mut entry) };
            if got != 0 {
                let e = io::Error::last_os_error();
                // `EINVAL` past the last entry is the end; any other failure refuses.
                return match e.raw_os_error() {
                    Some(code) if code == rustix::io::Errno::INVAL.raw_os_error() => Ok(out),
                    _ => Err(e),
                };
            }
            if entry.is_null() || out.len() == ACL_MAX_ENTRIES {
                return Err(io::Error::other(super::Unreadable));
            }
            out.push(read_entry(entry)?);
            which = ACL_NEXT_ENTRY;
        }
    }
}

impl Drop for Acl {
    fn drop(&mut self) {
        // SAFETY: `self.0` came from `acl_get_fd_np`, is owned by this value alone and is
        // freed here once. The result adds nothing: the memory is gone either way.
        let _ = unsafe { acl_free(self.0.as_ptr()) };
    }
}

/// The tag, permissions and flags of `entry`, a live entry of an ACL the caller borrows.
fn read_entry(entry: *mut c_void) -> io::Result<RawEntry> {
    let fail = || Err(io::Error::last_os_error());
    let mut tag: c_int = 0;
    // SAFETY: `entry` is a live entry (module invariants) and `tag` a live `int`.
    if unsafe { acl_get_tag_type(entry, &raw mut tag) } != 0 {
        return fail();
    }
    let mut perms: u64 = 0;
    // SAFETY: `entry` is a live entry and `perms` a live `u_int64_t`.
    if unsafe { acl_get_permset_mask_np(entry, &raw mut perms) } != 0 {
        return fail();
    }
    let mut flagset = ptr::null_mut();
    // SAFETY: `entry` is a live entry, which the call tells from an ACL by its magic number,
    // and `flagset` a live out pointer.
    if unsafe { acl_get_flagset_np(entry, &raw mut flagset) } != 0 {
        return fail();
    }
    if flagset.is_null() {
        return Err(io::Error::other(super::Unreadable));
    }
    let mut flags = 0;
    for bit in super::FLAG_BITS {
        // SAFETY: `flagset` points into the live entry; the call only reads it.
        match unsafe { acl_get_flag_np(flagset, bit.cast_signed()) } {
            0 => {}
            1 => flags |= bit,
            _ => return fail(),
        }
    }
    Ok(RawEntry { tag, perms, flags })
}
