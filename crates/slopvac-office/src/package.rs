//! The hardened ZIP container: open, list and read entries under the limits.

use std::io::{Cursor, Read};

use zip::ZipArchive;

use crate::central::{self, Entry};
use crate::eocd;
use crate::error::{Budget, Check, ReadError, Result};
use crate::limits::Limits;

/// The size of the buffer that one read step fills.
const CHUNK: usize = 8 * 1024;
/// The most memory reserved up front for one entry, whatever size it declares.
const RESERVE: u64 = 64 * 1024;

/// An open ZIP container whose structure passed every check.
///
/// [`Package::open`] checks the structure, and [`Package::read`] enforces the read limits.
/// The package never opens an archive inside an entry: whether an entry is an archive is
/// the caller's decision, and the caller reads it as bytes.
pub struct Package<'a> {
    bytes: &'a [u8],
    archive: ZipArchive<Cursor<&'a [u8]>>,
    entries: Vec<Entry>,
    limits: Limits,
    read: u64,
}

impl std::fmt::Debug for Package<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Package")
            .field("entries", &self.entries.len())
            .field("read", &self.read)
            .finish_non_exhaustive()
    }
}

/// A structural refusal.
const fn broken() -> ReadError {
    ReadError::malformed(Check::ZipStructure)
}

/// A refusal of the `zip` crate's header consistency check.
const fn inconsistent() -> ReadError {
    ReadError::malformed(Check::HeaderConsistency)
}

impl<'a> Package<'a> {
    /// Open the container in `bytes` under `limits`.
    ///
    /// The input size, the entry count and the central directory size are checked before
    /// the `zip` crate reads any header. Then every entry is checked: no encryption, only
    /// the stored and deflate methods, a safe and unique name, a local header that agrees
    /// with the central one, and no shared bytes. Last, the `zip` crate opens the archive
    /// and runs `validate_header_consistency`.
    pub fn open(bytes: &'a [u8], limits: &Limits) -> Result<Self> {
        let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if len > limits.input_bytes {
            return Err(ReadError::budget(Budget::Input, limits.input_bytes));
        }
        let dir = eocd::directory(bytes, limits)?;
        let entries = central::entries(bytes, dir)?;
        let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|_| broken())?;
        if archive.len() != entries.len()
            || archive.offset() != 0
            || archive.central_directory_start() != dir.offset
        {
            return Err(inconsistent());
        }
        archive
            .validate_header_consistency()
            .map_err(|_| inconsistent())?;
        Ok(Self {
            bytes,
            archive,
            entries,
            limits: *limits,
            read: 0,
        })
    }

    /// The number of entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the container has no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The raw entry names, in central directory order.
    pub fn names(&self) -> impl Iterator<Item = &'a [u8]> + '_ {
        let bytes = self.bytes;
        self.entries
            .iter()
            .map(move |e| bytes.get(e.name.clone()).unwrap_or_default())
    }

    /// The bytes read from all entries so far, which [`Limits::container_bytes`] bounds.
    #[must_use]
    pub const fn bytes_read(&self) -> u64 {
        self.read
    }

    /// The index and the checked entry whose raw name is `name`.
    fn find(&self, name: &[u8]) -> Option<(usize, &Entry)> {
        let bytes = self.bytes;
        self.entries
            .iter()
            .enumerate()
            .find(|(_, e)| bytes.get(e.name.clone()) == Some(name))
    }

    /// The compression method and declared size of the entry whose raw name is `name`.
    pub(crate) fn shape(&self, name: &[u8]) -> Option<(u16, u64)> {
        self.find(name).map(|(_, e)| (e.method, e.declared))
    }

    /// Read the entry whose raw name is `name`. `None` when no entry has that name.
    ///
    /// The read stops with a budget refusal as soon as the entry passes
    /// [`Limits::entry_bytes`], all reads together pass [`Limits::container_bytes`], or the
    /// entry passes [`Limits::zip_ratio`] times its compressed size after
    /// [`Limits::zip_ratio_grace_bytes`]. The bytes read before a refusal still count
    /// toward the container total. An entry that yields more bytes than its central header
    /// declares is refused as a broken structure.
    pub fn read(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>> {
        let Some((index, entry)) = self.find(name) else {
            return Ok(None);
        };
        let (compressed, declared) = (entry.compressed, entry.declared);
        let limits = self.limits;
        if declared > limits.entry_bytes {
            return Err(ReadError::budget(Budget::Entry, limits.entry_bytes));
        }
        if self.read.saturating_add(declared) > limits.container_bytes {
            return Err(ReadError::budget(Budget::Container, limits.container_bytes));
        }
        let file = self.archive.by_index(index).map_err(|_| broken())?;
        if file.name_raw() != name {
            return Err(inconsistent());
        }
        let mut reader = file.take(limits.entry_bytes.saturating_add(1));
        let capacity = usize::try_from(declared.min(RESERVE)).unwrap_or(0);
        let mut out = Vec::with_capacity(capacity);
        let mut buf = [0u8; CHUNK];
        let mut got: u64 = 0;
        loop {
            let n = reader.read(&mut buf).map_err(|_| broken())?;
            if n == 0 {
                return Ok(Some(out));
            }
            let step = u64::try_from(n).unwrap_or(u64::MAX);
            got = got.saturating_add(step);
            self.read = self.read.saturating_add(step);
            if got > limits.entry_bytes {
                return Err(ReadError::budget(Budget::Entry, limits.entry_bytes));
            }
            if self.read > limits.container_bytes {
                return Err(ReadError::budget(Budget::Container, limits.container_bytes));
            }
            if got > limits.zip_ratio_grace_bytes
                && got > compressed.saturating_mul(limits.zip_ratio)
            {
                return Err(ReadError::budget(Budget::ZipRatio, limits.zip_ratio));
            }
            out.extend_from_slice(buf.get(..n).ok_or_else(broken)?);
        }
    }
}
