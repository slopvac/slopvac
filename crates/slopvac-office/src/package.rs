//! The hardened ZIP container: open, list and read entries under the limits.

use std::ops::Range;

use flate2::{Crc, Decompress, FlushDecompress, Status};
use zip::ZipArchive;

use crate::central::{self, Entry, STORED};
use crate::eocd;
use crate::error::{Budget, Check, ReadError, Result};
use crate::limits::Limits;
use crate::view::View;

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

/// Widen a byte count. No supported target has a `usize` wider than 64 bits.
fn wide(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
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
        if wide(bytes.len()) > limits.input_bytes {
            return Err(ReadError::budget(Budget::Input, limits.input_bytes));
        }
        let dir = eocd::directory(bytes, limits)?;
        let entries = central::entries(bytes, dir)?;
        let view = View::new(bytes, dir.record);
        let mut archive = ZipArchive::new(view).map_err(|_| broken())?;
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

    /// The checked entry whose raw name is `name`.
    fn find(&self, name: &[u8]) -> Option<&Entry> {
        let bytes = self.bytes;
        self.entries
            .iter()
            .find(|e| bytes.get(e.name.clone()) == Some(name))
    }

    /// The compression method and declared size of the entry whose raw name is `name`.
    pub(crate) fn shape(&self, name: &[u8]) -> Option<(u16, u64)> {
        self.find(name).map(|e| (e.method, e.declared))
    }

    /// Where the stored or compressed data of the entry whose raw name is `name` sits in
    /// the input, and whether it is stored.
    pub(crate) fn data_span(&self, name: &[u8]) -> Option<(Range<usize>, bool)> {
        self.find(name)
            .map(|e| (e.data.clone(), e.method == STORED))
    }

    /// Read the entry whose raw name is `name`. `None` when no entry has that name.
    ///
    /// The read stops with a budget refusal as soon as the entry passes
    /// [`Limits::entry_bytes`], all reads together pass [`Limits::container_bytes`], or the
    /// entry passes [`Limits::zip_ratio`] times the compressed bytes the decoder has
    /// consumed, after [`Limits::zip_ratio_grace_bytes`]. The bytes read before a refusal
    /// still count toward the container total.
    ///
    /// An entry is refused as a broken structure when it yields a size or a checksum other
    /// than its central header declares, or when its deflate stream ends before the
    /// compressed size its headers declare: bytes after the stream would hide the true
    /// ratio.
    pub fn read(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>> {
        let Some(entry) = self.find(name).cloned() else {
            return Ok(None);
        };
        let limits = self.limits;
        if entry.declared > limits.entry_bytes {
            return Err(ReadError::budget(Budget::Entry, limits.entry_bytes));
        }
        if self.read.saturating_add(entry.declared) > limits.container_bytes {
            return Err(ReadError::budget(Budget::Container, limits.container_bytes));
        }
        let data = self.bytes.get(entry.data.clone()).ok_or_else(broken)?;
        let out = if entry.method == STORED {
            if wide(data.len()) != entry.declared {
                return Err(broken());
            }
            self.read = self.read.saturating_add(wide(data.len()));
            data.to_vec()
        } else {
            self.inflate(&entry, data)?
        };
        let mut crc = Crc::new();
        crc.update(&out);
        if crc.sum() != entry.crc {
            return Err(broken());
        }
        Ok(Some(out))
    }

    /// Inflate the compressed `data` of `entry` under the read limits.
    ///
    /// The decoder runs directly, not through a `Read` adapter, so the end of the stream is
    /// its own status: the stream must report its end, having consumed exactly `data`.
    fn inflate(&mut self, entry: &Entry, data: &[u8]) -> Result<Vec<u8>> {
        let limits = self.limits;
        let mut inflater = Decompress::new(false);
        let capacity = usize::try_from(entry.declared.min(RESERVE)).unwrap_or(0);
        let mut out = Vec::with_capacity(capacity);
        let mut buf = [0u8; CHUNK];
        let mut got: u64 = 0;
        loop {
            // Ask for at most one byte past the declared size, which is enough to see that
            // an entry yields more than it declares.
            let room = entry.declared.saturating_add(1).saturating_sub(got);
            let want = usize::try_from(room).map_or(CHUNK, |room| room.min(CHUNK));
            let window = buf.get_mut(..want).ok_or_else(broken)?;
            let consumed = usize::try_from(inflater.total_in()).map_err(|_| broken())?;
            let input = data.get(consumed..).ok_or_else(broken)?;
            let before = inflater.total_out();
            let status = inflater
                .decompress(input, window, FlushDecompress::None)
                .map_err(|_| broken())?;
            let step = inflater.total_out() - before;
            let n = usize::try_from(step).map_err(|_| broken())?;
            got = got.saturating_add(step);
            self.read = self.read.saturating_add(step);
            if got > limits.entry_bytes {
                return Err(ReadError::budget(Budget::Entry, limits.entry_bytes));
            }
            if self.read > limits.container_bytes {
                return Err(ReadError::budget(Budget::Container, limits.container_bytes));
            }
            if got > limits.zip_ratio_grace_bytes
                && got > inflater.total_in().saturating_mul(limits.zip_ratio)
            {
                return Err(ReadError::budget(Budget::ZipRatio, limits.zip_ratio));
            }
            if got > entry.declared {
                return Err(broken());
            }
            out.extend_from_slice(window.get(..n).ok_or_else(broken)?);
            match status {
                Status::StreamEnd => break,
                // No output and no input taken: the stream needs bytes that `data` lacks.
                Status::Ok | Status::BufError
                    if n == 0 && inflater.total_in() == wide(consumed) =>
                {
                    return Err(broken());
                }
                Status::Ok | Status::BufError => {}
            }
        }
        if inflater.total_in() != wide(data.len()) || got != entry.declared {
            return Err(broken());
        }
        Ok(out)
    }
}
