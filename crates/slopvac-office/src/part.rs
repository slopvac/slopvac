//! One part read from a container, with the mapping of its bytes onto container spans.
//!
//! The Office Open XML and `OpenDocument` readers both read their parts through
//! [`Part::read`], so a segment span means the same thing in every format.

use std::ops::Range;

use slopvac_extract::ByteSpan;

use crate::error::{Check, ReadError, Result};
use crate::package::Package;

/// One part a format read.
pub(crate) struct Part {
    /// The entry name as the container stores it.
    pub(crate) name: String,
    /// The part bytes.
    pub(crate) bytes: Vec<u8>,
    /// Where the entry data sits in the container.
    data: Range<usize>,
    /// Whether the entry is stored, so part offsets map onto container offsets.
    stored: bool,
}

impl Part {
    /// Read the entry at `index` of `package` in central directory order, under the read
    /// limits of [`Package::read`].
    pub(crate) fn read(package: &mut Package<'_>, index: usize) -> Result<Self> {
        let bytes = package.read_at(index)?;
        let broken = || ReadError::malformed(Check::ZipStructure);
        let name = package.name(index).ok_or_else(broken)?;
        let (data, stored) = package.data_span(index).ok_or_else(broken)?;
        Ok(Self {
            name: String::from_utf8_lossy(name).into_owned(),
            bytes,
            data,
            stored,
        })
    }

    /// The container span of the part bytes `range`: the same bytes for a stored entry,
    /// the whole compressed data for a deflated one (plugin-protocol.md section 5.5.3).
    pub(crate) fn span(&self, range: Range<usize>) -> ByteSpan {
        let (start, end) = if self.stored {
            (
                self.data.start.saturating_add(range.start),
                self.data.start.saturating_add(range.end),
            )
        } else {
            (self.data.start, self.data.end)
        };
        let wide = |n: usize| u64::try_from(n).unwrap_or(u64::MAX);
        ByteSpan::new(wide(start), wide(end))
    }
}
