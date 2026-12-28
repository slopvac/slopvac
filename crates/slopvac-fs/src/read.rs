//! Reads of regular files within a cap, confined and without following links.

use std::ffi::OsStr;
use std::io::{ErrorKind, Read as _};
use std::path::{Component, Path, PathBuf};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, File, MetadataExt, OpenOptions, OpenOptionsExt};
use rustix::fs::OFlags;

use crate::io::split_plain;
use crate::{Error, InputKind, Result, read_capped};

/// Options for [`read_capped_regular`] and [`read_capped_regular_to_string`].
///
/// Build one with [`ReadOptions::new`] and the chained setters.
#[derive(Debug, Clone, Copy, Default)]
#[non_exhaustive]
pub struct ReadOptions {
    /// Refuse a file that has more than one hard link, with [`InputKind::MultiplyLinked`].
    /// Off by default here. [`read_capped_regular_in`] and its `_to_string` variant always
    /// refuse; [`read_capped_regular_in_with`] follows this setting.
    pub reject_multiply_linked: bool,
}

impl ReadOptions {
    /// The defaults: hard-linked files are accepted.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            reject_multiply_linked: false,
        }
    }

    /// Refuse a file with more than one hard link, or accept it.
    #[must_use]
    pub const fn reject_multiply_linked(mut self, reject: bool) -> Self {
        self.reject_multiply_linked = reject;
        self
    }
}

/// Read the regular file at `rel` below `root`, failing when it holds more than `cap` bytes.
///
/// - `rel` may have several components. Each one is opened through a directory handle without
///   following links, so a symlink anywhere on the way, the last component included, fails
///   with [`InputKind::Symlink`]. `..`, a root and an empty path are refused with
///   [`InputKind::UnsafePath`], before anything is opened. (`root` itself is whatever the
///   caller opened.)
/// - The file opens non-blocking, so a FIFO with no writer cannot hang the call. Anything but
///   a regular file is refused with [`InputKind::NotRegular`]. Then the non-blocking flag is
///   cleared and the read is capped, so memory stays bounded by `cap + 1` bytes.
/// - A file with more than one hard link is always refused with [`InputKind::MultiplyLinked`].
///   This is stricter than [`read_capped_regular`], which accepts such a file by default.
/// - Errors carry `rel` as [`Error::path`] and never put it in their text. A missing file is
///   [`InputKind::NotFound`], apart from other failures, so a caller can treat it as normal.
///
/// Like [`write_atomic`](crate::write_atomic), this narrows but does not close the window
/// for a same-user process that changes the directories involved while the call runs
/// (residual risk R6; see the crate docs).
pub fn read_capped_regular_in(root: &Dir, rel: &Path, cap: u64) -> Result<Vec<u8>> {
    let strict = ReadOptions::new().reject_multiply_linked(true);
    read_capped_regular_in_with(root, rel, cap, strict)
}

/// [`read_capped_regular_in`] with [`ReadOptions`], for a caller that must accept a file with
/// more than one hard link.
///
/// Every other check is the same: confined, no symlink, non-blocking open, a regular file
/// only. Pass `u64::MAX` as `cap` to read without a size limit.
pub fn read_capped_regular_in_with(
    root: &Dir,
    rel: &Path,
    cap: u64,
    opts: ReadOptions,
) -> Result<Vec<u8>> {
    let (name, ancestors) = split_plain(rel).map_err(|_| unsafe_path(rel))?;
    read_in(
        root,
        &ancestors,
        name,
        rel,
        Limit::Refuse(cap),
        opts.reject_multiply_linked,
    )
}

/// [`read_capped_regular_in`] returning the content as UTF-8, or [`InputKind::NotUtf8`].
pub fn read_capped_regular_to_string_in(root: &Dir, rel: &Path, cap: u64) -> Result<String> {
    into_string(read_capped_regular_in(root, rel, cap)?, rel)
}

/// Read the regular file at `path`, failing when it holds more than `cap` bytes.
///
/// This opens the directory that holds the file the way `std` does, following symlinks in the
/// directories above the file. The file itself must not be a symlink. The checks on the file
/// are those of [`read_capped_regular_in`], except that a hard-linked file is accepted unless
/// [`ReadOptions::reject_multiply_linked`] is set.
pub fn read_capped_regular(path: &Path, cap: u64, opts: ReadOptions) -> Result<Vec<u8>> {
    read_in_parent(path, Limit::Refuse(cap), opts)
}

/// Read at most the first `limit` bytes of the regular file at `path`.
///
/// The file is opened and checked as by [`read_capped_regular`]. A larger file is not refused:
/// the read stops after `limit` bytes, so memory stays bounded by `limit` bytes. A caller that
/// compares a file with known bytes reads one byte more than it holds, to tell a longer file
/// from an equal one.
pub fn read_regular_prefix(path: &Path, limit: u64, opts: ReadOptions) -> Result<Vec<u8>> {
    read_in_parent(path, Limit::Prefix(limit), opts)
}

fn read_in_parent(path: &Path, limit: Limit, opts: ReadOptions) -> Result<Vec<u8>> {
    let Some(name) = path.file_name() else {
        return Err(unsafe_path(path));
    };
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let dir =
        Dir::open_ambient_dir(dir, ambient_authority()).map_err(|e| classify_open(&e, path))?;
    read_in(&dir, &[], name, path, limit, opts.reject_multiply_linked)
}

/// How [`read_in`] treats a file over its byte limit.
#[derive(Clone, Copy)]
enum Limit {
    /// Refuse the file with [`InputKind::TooLarge`].
    Refuse(u64),
    /// Return the first bytes of the file, up to the limit.
    Prefix(u64),
}

/// [`read_capped_regular`] returning the content as UTF-8, or [`InputKind::NotUtf8`].
pub fn read_capped_regular_to_string(path: &Path, cap: u64, opts: ReadOptions) -> Result<String> {
    into_string(read_capped_regular(path, cap, opts)?, path)
}

/// Read the regular file at `path` without following a link anywhere on it, failing when it
/// holds more than `cap` bytes, and return the content as UTF-8, or [`InputKind::NotUtf8`].
///
/// This is for a path whose links the caller has already resolved, such as the result of
/// [`std::fs::canonicalize`], so the file read is the one at that path. Each component is
/// opened through a directory handle as [`read_capped_regular_in`] opens it, from the root of
/// `path`, or from the current directory when `path` is relative. So a link put anywhere on
/// the path after it resolved fails with [`InputKind::Symlink`] and is not followed, and a `..`
/// component is refused with [`InputKind::UnsafePath`]. The checks on the file are those of
/// [`read_capped_regular`].
pub fn read_capped_regular_nofollow_to_string(
    path: &Path,
    cap: u64,
    opts: ReadOptions,
) -> Result<String> {
    let mut base = PathBuf::new();
    let mut rel = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => base.push(component),
            other => rel.push(other),
        }
    }
    if base.as_os_str().is_empty() {
        base.push(".");
    }
    let (name, ancestors) = split_plain(&rel).map_err(|_| unsafe_path(path))?;
    let root =
        Dir::open_ambient_dir(&base, ambient_authority()).map_err(|e| classify_open(&e, path))?;
    let bytes = read_in(
        &root,
        &ancestors,
        name,
        path,
        Limit::Refuse(cap),
        opts.reject_multiply_linked,
    )?;
    into_string(bytes, path)
}

fn unsafe_path(path: &Path) -> Error {
    Error::input(InputKind::UnsafePath, path, None)
}

fn into_string(bytes: Vec<u8>, report: &Path) -> Result<String> {
    String::from_utf8(bytes).map_err(|_| Error::input(InputKind::NotUtf8, report, None))
}

fn read_in(
    root: &Dir,
    ancestors: &[&OsStr],
    name: &OsStr,
    report: &Path,
    limit: Limit,
    reject_links: bool,
) -> Result<Vec<u8>> {
    let mut dir = root
        .try_clone()
        .map_err(|e| Error::input(InputKind::Io, report, Some(&e)))?;
    for ancestor in ancestors {
        dir = match dir.open_dir_nofollow(ancestor) {
            Ok(d) => d,
            Err(e) => return Err(classify_step(&dir, ancestor, &e, report, false)),
        };
    }
    let file = match open_nonblocking(&dir, name) {
        Ok(f) => f,
        Err(e) => return Err(classify_step(&dir, name, &e, report, true)),
    };
    let meta = file
        .metadata()
        .map_err(|e| Error::input(InputKind::Io, report, Some(&e)))?;
    if !meta.is_file() {
        return Err(Error::input(InputKind::NotRegular, report, None));
    }
    if reject_links && meta.nlink() > 1 {
        return Err(Error::input(InputKind::MultiplyLinked, report, None));
    }
    if let Limit::Refuse(cap) = limit
        && meta.len() > cap
    {
        return Err(Error::too_large(report, 0));
    }
    clear_nonblocking(&file).map_err(|e| Error::input(InputKind::Io, report, Some(&e)))?;
    let read = match limit {
        Limit::Refuse(cap) => read_capped(file, cap),
        Limit::Prefix(limit) => {
            let mut buf = Vec::new();
            file.take(limit)
                .read_to_end(&mut buf)
                .map(|_| buf)
                .map_err(|e| Error::read(&e))
        }
    };
    read.map_err(|e| match e {
        Error::CapExceeded { cap } => Error::too_large(report, cap.saturating_add(1)),
        Error::Read { source } => Error::input(InputKind::Io, report, Some(&source)),
        other => other,
    })
}

pub(crate) fn open_nonblocking(dir: &Dir, name: &OsStr) -> std::io::Result<File> {
    let flags = i32::try_from(OFlags::NONBLOCK.bits()).map_err(std::io::Error::other)?;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .custom_flags(flags);
    dir.open_with(name, &options)
}

pub(crate) fn clear_nonblocking(file: &File) -> std::io::Result<()> {
    let flags = rustix::fs::fcntl_getfl(file)?;
    rustix::fs::fcntl_setfl(file, flags - OFlags::NONBLOCK)?;
    Ok(())
}

/// Name why opening `name` in `dir` failed: a symlink there, nothing there, a special file at
/// the end of the path, or something else.
fn classify_step(
    dir: &Dir,
    name: &OsStr,
    error: &std::io::Error,
    report: &Path,
    leaf: bool,
) -> Error {
    match dir.symlink_metadata(name) {
        Ok(meta) if meta.is_symlink() => Error::input(InputKind::Symlink, report, None),
        // A socket, an unreadable directory or a device with no backing fails to open; none is regular.
        Ok(meta) if leaf && !meta.is_file() => Error::input(InputKind::NotRegular, report, None),
        // Something that is not a directory sits on the way: nothing can be below it.
        Ok(meta) if !meta.is_dir() && error.kind() == ErrorKind::NotADirectory => {
            Error::input(InputKind::NotFound, report, None)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            Error::input(InputKind::NotFound, report, None)
        }
        _ => classify_open(error, report),
    }
}

fn classify_open(error: &std::io::Error, report: &Path) -> Error {
    if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) {
        Error::input(InputKind::NotFound, report, None)
    } else {
        Error::input(InputKind::Io, report, Some(error))
    }
}
