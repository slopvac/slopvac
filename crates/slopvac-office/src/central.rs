//! Reads the central directory headers and checks each entry against its local header.
//!
//! The checks here run before the `zip` crate opens the archive, so a refusal names the
//! check that failed (threat model C3): an encrypted entry, an unsupported method, an
//! unsafe name, a duplicate name, a local header or data descriptor that differs from the
//! central header, and two entries that share bytes. A data descriptor counts as part of
//! its entry's bytes, so a missing one, or one that runs into the next record or the
//! central directory, is an overlap.

use std::cmp::Ordering;
use std::ops::Range;

use crate::eocd::Directory;
use crate::error::{Check, ReadError, Result};
use crate::le::{slice_at, u16_at, u32_at, u64_at};

/// The signature of a central directory header.
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
/// The fixed size of a central directory header.
const CENTRAL_LEN: usize = 46;
/// The signature of a local file header.
const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
/// The fixed size of a local file header.
const LOCAL_LEN: usize = 30;
/// The signature that may open a data descriptor.
const DESCRIPTOR_SIGNATURE: u32 = 0x0807_4b50;
/// The id of the ZIP64 extended information extra field.
const ZIP64_EXTRA: u16 = 0x0001;
/// The 32-bit sentinel that moves a size or offset into the ZIP64 extra field.
const SENTINEL: u32 = u32::MAX;

/// General-purpose flag: the entry is encrypted.
const FLAG_ENCRYPTED: u16 = 1 << 0;
/// General-purpose flag: sizes and checksum follow the data in a data descriptor.
const FLAG_DESCRIPTOR: u16 = 1 << 3;
/// General-purpose flag: strong encryption.
const FLAG_STRONG_ENCRYPTION: u16 = 1 << 6;
/// The flags whose meaning a local header must share with its central header.
const FLAGS_COMPARED: u16 = FLAG_ENCRYPTED | FLAG_DESCRIPTOR | FLAG_STRONG_ENCRYPTION;

/// Compression method: stored.
pub(crate) const STORED: u16 = 0;
/// Compression method: deflate.
pub(crate) const DEFLATED: u16 = 8;
/// Compression method: `WinZip` AES, which marks an encrypted entry.
const AES: u16 = 99;

/// One checked entry.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    /// Where the name sits in the input.
    pub(crate) name: Range<usize>,
    /// The uncompressed size the central directory declares.
    pub(crate) declared: u64,
    /// The CRC-32 the central directory declares.
    pub(crate) crc: u32,
    /// The compression method: [`STORED`] or [`DEFLATED`].
    pub(crate) method: u16,
    /// Where the compressed data sits in the input.
    pub(crate) data: Range<usize>,
    /// The bytes of the local header, the compressed data and the data descriptor.
    span: Range<u64>,
    /// Whether the data descriptor, if the entry has one, agrees with the central header.
    descriptor_agrees: bool,
}

impl Entry {
    /// The offset of the local header, where the entry starts in the input.
    pub(crate) const fn local_offset(&self) -> u64 {
        self.span.start
    }
}

/// A structural refusal.
const fn broken() -> ReadError {
    ReadError::malformed(Check::ZipStructure)
}

/// A refusal for a local header that differs from its central header.
const fn mismatch() -> ReadError {
    ReadError::malformed(Check::LocalCentralMismatch)
}

/// Read and check every central header that `dir` declares.
pub(crate) fn entries(bytes: &[u8], dir: Directory) -> Result<Vec<Entry>> {
    let start = usize::try_from(dir.offset).map_err(|_| broken())?;
    let size = usize::try_from(dir.size).map_err(|_| broken())?;
    let count = usize::try_from(dir.entries).map_err(|_| broken())?;
    let region = slice_at(bytes, start, size).ok_or_else(broken)?;
    // The entry count is bounded by the caller, and each header takes at least 46 bytes.
    let mut out = Vec::with_capacity(count.min(size / CENTRAL_LEN));
    let mut at = 0;
    for _ in 0..count {
        let (entry, next) = central(bytes, region, start, at)?;
        out.push(entry);
        at = next;
    }
    if at != size {
        return Err(broken());
    }
    duplicates(bytes, &out)?;
    overlaps(
        &mut out.iter().map(|e| e.span.clone()).collect::<Vec<_>>(),
        dir.offset,
    )?;
    // A descriptor that differs is checked after the overlaps, so a descriptor that is
    // missing, and whose bytes are the next record, reports the overlap.
    if out.iter().any(|e| !e.descriptor_agrees) {
        return Err(mismatch());
    }
    Ok(out)
}

/// Read the central header at `at` of `region`, which starts at `base` of `bytes`, and check
/// its entry. Returns the entry and the offset of the next header.
fn central(bytes: &[u8], region: &[u8], base: usize, at: usize) -> Result<(Entry, usize)> {
    if u32_at(region, at) != Some(CENTRAL_SIGNATURE) {
        return Err(broken());
    }
    let u16_field = |offset: usize| u16_at(region, at + offset).ok_or_else(broken);
    let u32_field = |offset: usize| u32_at(region, at + offset).ok_or_else(broken);
    let flags = u16_field(8)?;
    let method = u16_field(10)?;
    let crc = u32_field(16)?;
    let compressed32 = u32_field(20)?;
    let declared32 = u32_field(24)?;
    let name_len = usize::from(u16_field(28)?);
    let extra_len = usize::from(u16_field(30)?);
    let comment_len = usize::from(u16_field(32)?);
    let local32 = u32_field(42)?;
    let name_at = at + CENTRAL_LEN;
    let name = slice_at(region, name_at, name_len).ok_or_else(broken)?;
    let extra = slice_at(region, name_at + name_len, extra_len).ok_or_else(broken)?;
    let next = name_at + name_len + extra_len + comment_len;
    if next > region.len() {
        return Err(broken());
    }
    if flags & (FLAG_ENCRYPTED | FLAG_STRONG_ENCRYPTION) != 0 || method == AES {
        return Err(ReadError::Encrypted);
    }
    if method != STORED && method != DEFLATED {
        return Err(ReadError::UnsupportedMethod { method });
    }
    if !is_safe_name(name) {
        return Err(ReadError::malformed(Check::UnsafePath));
    }
    let sizes = zip64_sizes(extra, declared32, compressed32, local32)?;
    let header = Central {
        flags,
        method,
        crc,
        compressed32,
        declared32,
        name,
        compressed: sizes.compressed,
        declared: sizes.declared,
        local: sizes.local,
    };
    let local = local(bytes, &header)?;
    let name_start = base + name_at;
    let entry = Entry {
        name: name_start..name_start + name_len,
        declared: sizes.declared,
        crc,
        method,
        data: local.data,
        span: local.span,
        descriptor_agrees: local.descriptor_agrees,
    };
    Ok((entry, next))
}

/// The central header fields a local header is compared with.
struct Central<'a> {
    flags: u16,
    method: u16,
    crc: u32,
    compressed32: u32,
    declared32: u32,
    name: &'a [u8],
    compressed: u64,
    declared: u64,
    local: u64,
}

/// The sizes and local header offset of an entry, after the ZIP64 extra field.
struct Sizes {
    declared: u64,
    compressed: u64,
    local: u64,
}

/// Resolve the 32-bit sentinels of a central header from its ZIP64 extra field. The field
/// holds only the values whose 32-bit field is the sentinel, in a fixed order.
fn zip64_sizes(extra: &[u8], declared: u32, compressed: u32, local: u32) -> Result<Sizes> {
    let mut sizes = Sizes {
        declared: u64::from(declared),
        compressed: u64::from(compressed),
        local: u64::from(local),
    };
    if declared != SENTINEL && compressed != SENTINEL && local != SENTINEL {
        return Ok(sizes);
    }
    let data = extra_field(extra, ZIP64_EXTRA).ok_or_else(broken)?;
    let mut at = 0;
    let mut take = |value: u32, slot: &mut u64| -> Result<()> {
        if value == SENTINEL {
            *slot = u64_at(data, at).ok_or_else(broken)?;
            at += 8;
        }
        Ok(())
    };
    take(declared, &mut sizes.declared)?;
    take(compressed, &mut sizes.compressed)?;
    take(local, &mut sizes.local)?;
    Ok(sizes)
}

/// The data of the extra field `id`, if the extra block holds one.
fn extra_field(extra: &[u8], id: u16) -> Option<&[u8]> {
    let mut at = 0;
    while at < extra.len() {
        let field_id = u16_at(extra, at)?;
        let len = usize::from(u16_at(extra, at + 2)?);
        let data = slice_at(extra, at + 4, len)?;
        if field_id == id {
            return Some(data);
        }
        at += 4 + len;
    }
    None
}

/// Where an entry's bytes sit, as its local header gives them.
struct Local {
    /// The compressed data.
    data: Range<usize>,
    /// The local header, the compressed data and the data descriptor.
    span: Range<u64>,
    /// Whether the data descriptor, if any, agrees with the central header.
    descriptor_agrees: bool,
}

/// Check the local header of `header` and return where its entry's bytes sit.
fn local(bytes: &[u8], header: &Central<'_>) -> Result<Local> {
    let at = usize::try_from(header.local).map_err(|_| broken())?;
    if u32_at(bytes, at) != Some(LOCAL_SIGNATURE) {
        return Err(mismatch());
    }
    let u16_field = |offset: usize| u16_at(bytes, at + offset).ok_or_else(broken);
    let u32_field = |offset: usize| u32_at(bytes, at + offset).ok_or_else(broken);
    let flags = u16_field(6)?;
    let method = u16_field(8)?;
    let crc = u32_field(14)?;
    let compressed = u32_field(18)?;
    let declared = u32_field(22)?;
    let name_len = usize::from(u16_field(26)?);
    let extra_len = usize::from(u16_field(28)?);
    let name = slice_at(bytes, at + LOCAL_LEN, name_len).ok_or_else(broken)?;
    if flags & FLAGS_COMPARED != header.flags & FLAGS_COMPARED
        || method != header.method
        || name != header.name
    {
        return Err(mismatch());
    }
    // With a data descriptor, the local header may leave the checksum and sizes at zero.
    if header.flags & FLAG_DESCRIPTOR == 0 {
        let same = |local: u32, central: u32| local == SENTINEL || local == central;
        if crc != header.crc
            || !same(compressed, header.compressed32)
            || !same(declared, header.declared32)
        {
            return Err(mismatch());
        }
    }
    let start = at + LOCAL_LEN + name_len + extra_len;
    let len = usize::try_from(header.compressed).map_err(|_| broken())?;
    let end = start.checked_add(len).ok_or_else(broken)?;
    let (descriptor_len, descriptor_agrees) = if header.flags & FLAG_DESCRIPTOR == 0 {
        (0, true)
    } else {
        let extra = slice_at(bytes, at + LOCAL_LEN + name_len, extra_len).ok_or_else(broken)?;
        descriptor(
            bytes,
            end,
            extra_field(extra, ZIP64_EXTRA).is_some(),
            header,
        )
    };
    let occupied = end.checked_add(descriptor_len).ok_or_else(broken)?;
    Ok(Local {
        data: start..end,
        span: header.local..u64::try_from(occupied).map_err(|_| broken())?,
        descriptor_agrees,
    })
}

/// The length of the data descriptor at `at`, and whether it agrees with `header`.
///
/// The descriptor holds the CRC-32 and the compressed and uncompressed sizes, with 8-byte
/// sizes when the local header has a ZIP64 extra field (`zip64`), and may open with a
/// signature. When the first four bytes are the signature, the descriptor is read with it
/// first and then, should that not agree, without it, since a CRC-32 can equal the
/// signature. A descriptor that agrees in neither form takes the length its first four
/// bytes suggest, so a missing or cut one still covers the bytes it would need.
fn descriptor(bytes: &[u8], at: usize, zip64: bool, header: &Central<'_>) -> (usize, bool) {
    let body = if zip64 { 20 } else { 12 };
    let fields = |from: usize| -> Option<(u32, u64, u64)> {
        let crc = u32_at(bytes, from)?;
        if zip64 {
            Some((crc, u64_at(bytes, from + 4)?, u64_at(bytes, from + 12)?))
        } else {
            let compressed = u64::from(u32_at(bytes, from + 4)?);
            Some((crc, compressed, u64::from(u32_at(bytes, from + 8)?)))
        }
    };
    let expected = Some((header.crc, header.compressed, header.declared));
    let signed = u32_at(bytes, at) == Some(DESCRIPTOR_SIGNATURE);
    if signed && fields(at + 4) == expected {
        return (4 + body, true);
    }
    if fields(at) == expected {
        return (body, true);
    }
    (if signed { 4 + body } else { body }, false)
}

/// Whether an entry name is a relative path that stays inside the container.
fn is_safe_name(name: &[u8]) -> bool {
    let drive = matches!(name, [letter, b':', ..] if letter.is_ascii_alphabetic());
    !(name.first() == Some(&b'/')
        || drive
        || name.contains(&b'\\')
        || name.contains(&0)
        || name.split(|&b| b == b'/').any(|part| part == b".."))
}

/// Order two names byte by byte without ASCII case.
fn fold_order(a: &[u8], b: &[u8]) -> Ordering {
    a.iter()
        .map(u8::to_ascii_lowercase)
        .cmp(b.iter().map(u8::to_ascii_lowercase))
}

/// Refuse two entries whose names are equal without ASCII case. OPC part names compare
/// that way, so two such names would name one part.
fn duplicates(bytes: &[u8], entries: &[Entry]) -> Result<()> {
    let name = |e: &Entry| bytes.get(e.name.clone()).unwrap_or_default();
    let mut order: Vec<&Entry> = entries.iter().collect();
    order.sort_unstable_by(|a, b| fold_order(name(a), name(b)));
    if order
        .windows(2)
        .any(|pair| matches!(pair, [a, b] if fold_order(name(a), name(b)).is_eq()))
    {
        return Err(ReadError::malformed(Check::DuplicateName));
    }
    Ok(())
}

/// Refuse two entries that share bytes, or an entry that reaches into the central
/// directory at `directory`.
fn overlaps(spans: &mut [Range<u64>], directory: u64) -> Result<()> {
    spans.sort_unstable_by_key(|span| span.start);
    let crossed = spans
        .windows(2)
        .any(|pair| matches!(pair, [a, b] if b.start < a.end));
    if crossed || spans.last().is_some_and(|span| span.end > directory) {
        return Err(ReadError::malformed(Check::OverlappingEntries));
    }
    Ok(())
}
