//! The hardened ZIP container: open, list and read entries under the limits.

use std::ops::Range;

use flate2::{Crc, Decompress, FlushDecompress, Status};
use slopvac_extract::Deadline;
use zip::ZipArchive;

use crate::central::{self, Entry, STORED};
use crate::eocd;
use crate::error::{Budget, Check, ReadError, Result};
use crate::limits::Limits;
use crate::view::View;
use crate::xml::{Document, parse_xml_charged};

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
    /// The XML nodes stored by every part parsed so far, which [`Limits::xml_nodes`]
    /// bounds.
    nodes: u32,
}

impl std::fmt::Debug for Package<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Package")
            .field("entries", &self.entries.len())
            .field("read", &self.read)
            .field("nodes", &self.nodes)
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

#[cfg(test)]
thread_local! {
    /// The entry name comparisons and index probes made so far, for the tests that bound
    /// the work of finding entries.
    pub(crate) static LOOKUPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Count one entry name comparison or index probe. A no-op outside tests.
#[cfg_attr(
    not(test),
    expect(
        clippy::missing_const_for_fn,
        reason = "the test build updates a thread-local counter"
    )
)]
pub(crate) fn looked() {
    #[cfg(test)]
    LOOKUPS.with(|l| l.set(l.get().saturating_add(1)));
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
            nodes: 0,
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

    /// Parse `bytes`, an XML part of this container, under its limits. The nodes of all
    /// parts parsed through one package count against one [`Limits::xml_nodes`] budget.
    pub(crate) fn parse<'b>(&mut self, bytes: &'b [u8]) -> Result<Document<'b>> {
        parse_xml_charged(bytes, &self.limits, &mut self.nodes)
    }

    /// The index, in central directory order, of the entry whose raw name is `name`. Each
    /// call scans the entries; a reader that looks up many names indexes them once.
    fn find(&self, name: &[u8]) -> Option<usize> {
        let bytes = self.bytes;
        self.entries.iter().position(|e| {
            looked();
            bytes.get(e.name.clone()) == Some(name)
        })
    }

    /// The raw name of the entry at `index` in central directory order.
    pub(crate) fn name(&self, index: usize) -> Option<&'a [u8]> {
        let bytes = self.bytes;
        self.entries
            .get(index)
            .and_then(|e| bytes.get(e.name.clone()))
    }

    /// The compression method and declared size of the entry whose raw name is `name`.
    pub(crate) fn shape(&self, name: &[u8]) -> Option<(u16, u64)> {
        self.find(name)
            .and_then(|i| self.entries.get(i))
            .map(|e| (e.method, e.declared))
    }

    /// The offset of the local header of the entry at `index`: where the entry starts in
    /// the input.
    pub(crate) fn local_offset(&self, index: usize) -> Option<u64> {
        self.entries.get(index).map(Entry::local_offset)
    }

    /// Where the stored or compressed data of the entry at `index` sits in the input, and
    /// whether it is stored.
    pub(crate) fn data_span(&self, index: usize) -> Option<(Range<usize>, bool)> {
        self.entries
            .get(index)
            .map(|e| (e.data.clone(), e.method == STORED))
    }

    /// Read the entry whose raw name is `name`. `None` when no entry has that name.
    ///
    /// The read is refused with the `deadline` budget, before any byte is read, when
    /// [`Limits::deadline`] has passed. It stops with a budget refusal as soon as the entry passes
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
        match self.find(name) {
            Some(index) => self.read_at(index).map(Some),
            None => Ok(None),
        }
    }

    /// Read the entry at `index` in central directory order, under the limits and checks
    /// of [`Package::read`]. An index past the last entry is a broken structure.
    pub(crate) fn read_at(&mut self, index: usize) -> Result<Vec<u8>> {
        let limits = self.limits;
        // The cooperative deadline: checked before each entry, so a read stops between
        // entries and never in the middle of one.
        if let Some(deadline) = limits.deadline.filter(Deadline::passed) {
            return Err(ReadError::budget(Budget::Deadline, deadline.limit_ms()));
        }
        let entry = self.entries.get(index).cloned().ok_or_else(broken)?;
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
        Ok(out)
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
