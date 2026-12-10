//! Finds the end-of-central-directory record and bounds what it declares.
//!
//! `zip::ZipArchive::new` reserves memory for the central headers that this record
//! declares, so the declared entry count and directory size are checked here, before the
//! archive opens (threat model C6). The search follows the `zip` crate's own: the record
//! nearest the end of the input wins. This module then asks more of that record than the
//! crate does: the archive starts at offset 0, the comment ends at the end of the input and
//! the central directory ends where the record (or its ZIP64 form) starts.
//!
//! When the crate rejects the record it finds first, it falls back to an earlier one and
//! reserves memory for the directory that one declares, which this module never checked.
//! Every check the crate makes of a record is made here as well, including the agreement
//! of the ZIP64 locator's disk field with the ZIP64 record, so the crate accepts the
//! record this module accepted. The crate also reads the input through a view that hides
//! every earlier end-record signature ([`crate::view`]), so it has no record to fall back
//! to.

use crate::error::{Budget, Check, ReadError, Result};
use crate::le::{u16_at, u32_at, u64_at};
use crate::limits::Limits;

/// The signature of the end-of-central-directory record.
const EOCD_SIGNATURE: u32 = 0x0605_4b50;
/// The fixed size of that record, without its comment.
const EOCD_LEN: usize = 22;
/// The longest archive comment.
const MAX_COMMENT: usize = u16::MAX as usize;
/// The signature of the ZIP64 end-of-central-directory locator.
const LOCATOR_SIGNATURE: u32 = 0x0706_4b50;
/// The size of that locator.
const LOCATOR_LEN: usize = 20;
/// The signature of the ZIP64 end-of-central-directory record.
const EOCD64_SIGNATURE: u32 = 0x0606_4b50;
/// The fixed size of that record, without its extensible data.
const EOCD64_LEN: usize = 56;
/// The bytes of the ZIP64 record that its size field does not count.
const EOCD64_OVERHEAD: u64 = 12;

/// What the end record declares about the central directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Directory {
    /// The number of central directory headers.
    pub(crate) entries: u64,
    /// The offset of the first header.
    pub(crate) offset: u64,
    /// The size of all headers together.
    pub(crate) size: u64,
    /// The offset of the classic end record.
    pub(crate) record: usize,
}

/// A structural refusal of the end record.
const fn broken() -> ReadError {
    ReadError::malformed(Check::ZipStructure)
}

/// Widen a `usize` offset. No supported target has a `usize` wider than 64 bits.
fn wide(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

/// Refuse a declared value over its limit.
const fn bound(value: u64, limit: u64, budget: Budget) -> Result<()> {
    if value > limit {
        return Err(ReadError::budget(budget, limit));
    }
    Ok(())
}

/// The position of the last end-record signature that leaves room for the fixed record.
fn find_signature(bytes: &[u8]) -> Option<usize> {
    let last = bytes.len().checked_sub(EOCD_LEN)?;
    let first = last.saturating_sub(MAX_COMMENT);
    (first..=last)
        .rev()
        .find(|&at| u32_at(bytes, at) == Some(EOCD_SIGNATURE))
}

/// The fields of the classic end record.
struct Classic {
    disk: u16,
    directory_disk: u16,
    disk_entries: u16,
    entries: u16,
    size: u32,
    offset: u32,
}

impl Classic {
    /// Whether a field holds the ZIP64 sentinel, so the `zip` crate looks for a ZIP64
    /// record (`may_be_zip64`).
    const fn may_be_zip64(&self) -> bool {
        self.entries == u16::MAX || self.size == u32::MAX || self.offset == u32::MAX
    }
}

/// Read the classic end record at `at`.
fn classic(bytes: &[u8], at: usize) -> Option<Classic> {
    Some(Classic {
        disk: u16_at(bytes, at + 4)?,
        directory_disk: u16_at(bytes, at + 6)?,
        disk_entries: u16_at(bytes, at + 8)?,
        entries: u16_at(bytes, at + 10)?,
        size: u32_at(bytes, at + 12)?,
        offset: u32_at(bytes, at + 16)?,
    })
}

/// Find the end record, bound what it declares, and check that it describes a central
/// directory that ends where the record starts.
pub(crate) fn directory(bytes: &[u8], limits: &Limits) -> Result<Directory> {
    let at = find_signature(bytes).ok_or_else(broken)?;
    let comment = usize::from(u16_at(bytes, at + 20).ok_or_else(broken)?);
    let record = classic(bytes, at).ok_or_else(broken)?;
    // The declared values are bounded first, so a forged record is a budget refusal
    // whatever else is wrong with it.
    let zip64 = if record.may_be_zip64() {
        zip64(bytes, at)?
    } else {
        None
    };
    let (dir, end) = if let Some((dir64, at64)) = zip64 {
        bound_zip64(&record, dir64, limits)?;
        (dir64, at64)
    } else {
        bound(
            u64::from(record.entries),
            limits.zip_entries,
            Budget::ZipEntries,
        )?;
        bound(
            u64::from(record.size),
            limits.zip_directory_bytes,
            Budget::ZipDirectory,
        )?;
        if record.disk != 0 || record.directory_disk != 0 || record.disk_entries != record.entries {
            return Err(broken());
        }
        let dir = Directory {
            entries: u64::from(record.entries),
            offset: u64::from(record.offset),
            size: u64::from(record.size),
            record: at,
        };
        (dir, at)
    };
    // The comment ends the input, and the directory ends where its end record starts.
    if at.checked_add(EOCD_LEN + comment) != Some(bytes.len())
        || dir.offset.checked_add(dir.size) != Some(wide(end))
    {
        return Err(broken());
    }
    Ok(dir)
}

/// Bound what the ZIP64 record `dir64` declares, and the classic `record` fields that do
/// not hold the sentinel, and check that the two agree.
fn bound_zip64(record: &Classic, dir64: Directory, limits: &Limits) -> Result<()> {
    if record.entries != u16::MAX {
        bound(
            u64::from(record.entries),
            limits.zip_entries,
            Budget::ZipEntries,
        )?;
    }
    if record.size != u32::MAX {
        bound(
            u64::from(record.size),
            limits.zip_directory_bytes,
            Budget::ZipDirectory,
        )?;
    }
    bound(dir64.entries, limits.zip_entries, Budget::ZipEntries)?;
    bound(dir64.size, limits.zip_directory_bytes, Budget::ZipDirectory)?;
    let agrees = (record.entries == u16::MAX || u64::from(record.entries) == dir64.entries)
        && (record.size == u32::MAX || u64::from(record.size) == dir64.size)
        && (record.offset == u32::MAX || u64::from(record.offset) == dir64.offset);
    if !agrees {
        return Err(broken());
    }
    Ok(())
}

/// Read the ZIP64 locator before `at` and the ZIP64 record it names. `None` when no locator
/// is there, as the `zip` crate then reads the classic record alone.
fn zip64(bytes: &[u8], at: usize) -> Result<Option<(Directory, usize)>> {
    let Some(locator) = at.checked_sub(LOCATOR_LEN) else {
        return Ok(None);
    };
    if u32_at(bytes, locator) != Some(LOCATOR_SIGNATURE) {
        return Ok(None);
    }
    let record_disk = u32_at(bytes, locator + 4).ok_or_else(broken)?;
    let disks = u32_at(bytes, locator + 16).ok_or_else(broken)?;
    let record = u64_at(bytes, locator + 8).ok_or_else(broken)?;
    let record = usize::try_from(record).map_err(|_| broken())?;
    // The `zip` crate rejects a record whose disk differs from the locator's, and then
    // falls back to an earlier end record, so the disk must be 0 in both.
    if record_disk != 0
        || disks > 1
        || record
            .checked_add(EOCD64_LEN)
            .is_none_or(|end| end > locator)
    {
        return Err(broken());
    }
    let field = |offset: usize| u64_at(bytes, record + offset).ok_or_else(broken);
    // The record must end at the locator and hold no extensible data sector. The `zip`
    // crate copies a sector when it opens the archive, and Office packages never use one,
    // so a non-empty sector is refused rather than charged to a budget.
    if u32_at(bytes, record) != Some(EOCD64_SIGNATURE)
        || locator - record != EOCD64_LEN
        || field(4)?.checked_add(EOCD64_OVERHEAD) != Some(wide(EOCD64_LEN))
    {
        return Err(broken());
    }
    let disk = u32_at(bytes, record + 16).ok_or_else(broken)?;
    let directory_disk = u32_at(bytes, record + 20).ok_or_else(broken)?;
    let disk_entries = field(24)?;
    let dir = Directory {
        entries: field(32)?,
        size: field(40)?,
        offset: field(48)?,
        record: at,
    };
    if disk != 0 || directory_disk != 0 || disk_entries != dir.entries {
        return Err(broken());
    }
    Ok(Some((dir, record)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty archive that is only a ZIP64 end record, its locator and a classic end
    /// record whose fields hold the sentinel. `disk` is the locator's disk field.
    fn zip64_empty(disk: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&EOCD64_SIGNATURE.to_le_bytes());
        out.extend_from_slice(&44u64.to_le_bytes());
        out.extend_from_slice(&[45, 0, 45, 0]);
        out.extend_from_slice(&[0; 40]);
        out.extend_from_slice(&LOCATOR_SIGNATURE.to_le_bytes());
        out.extend_from_slice(&disk.to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&EOCD_SIGNATURE.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&[0xFF; 12]);
        out.extend_from_slice(&[0; 2]);
        out
    }

    /// The preflight itself refuses a locator that names another disk, before the `zip`
    /// crate or the view takes part.
    #[test]
    fn a_locator_that_names_another_disk_is_refused_by_the_preflight() {
        let limits = Limits::default();
        let found = directory(&zip64_empty(0), &limits);
        assert_eq!(found.map(|dir| (dir.entries, dir.size)), Ok((0, 0)));
        assert_eq!(directory(&zip64_empty(1), &limits), Err(broken()));
    }
}
