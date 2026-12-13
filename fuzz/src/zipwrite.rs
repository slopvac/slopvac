//! A writer of ZIP containers whose entries are stored, not compressed.
//!
//! A mutated ZIP never keeps a valid checksum, so a raw input stops at the first CRC check
//! of the `zip` crate. The `office_extract` target builds its container from the entries of
//! its input with this writer, so the XML behind the checksum reaches the extractors. The
//! unit tests use it for deterministic over-cap containers.

use crate::crc::crc32;

/// The local file header signature, `PK\x03\x04`.
const LOCAL: u32 = 0x0403_4B50;
/// The central directory header signature, `PK\x01\x02`.
const CENTRAL: u32 = 0x0201_4B50;
/// The end-of-central-directory signature, `PK\x05\x06`.
const END: u32 = 0x0605_4B50;
/// Version 2.0, which stored entries need.
const VERSION: u16 = 20;
/// 1980-01-01, the first date a ZIP can hold.
const DOS_DATE: u16 = 0x0021;

fn push16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn len32(len: usize) -> u32 {
    u32::try_from(len).unwrap_or(u32::MAX)
}

fn len16(len: usize) -> u16 {
    u16::try_from(len).unwrap_or(u16::MAX)
}

/// One entry as the container holds it.
#[derive(Debug, Clone, Copy)]
pub struct Member<'a> {
    /// The entry name, as stored.
    pub name: &'a [u8],
    /// The compression method: 0 for stored, 8 for deflate.
    pub method: u16,
    /// The CRC-32 of the uncompressed bytes.
    pub crc: u32,
    /// The bytes as stored in the container.
    pub packed: &'a [u8],
    /// The length of the uncompressed bytes.
    pub size: u32,
}

/// A ZIP container of `entries`, each a name and its bytes, stored in the given order.
///
/// The container is well formed whenever every name is under 64 KiB and the whole stays
/// under 4 GiB. Names and bytes are written as given, so an unsafe name such as `../x` or a
/// duplicate name is possible, which the extractors must refuse.
#[must_use]
pub fn stored_zip(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let members: Vec<Member<'_>> = entries
        .iter()
        .map(|(name, data)| Member {
            name,
            method: 0,
            crc: crc32(&[data]),
            packed: data,
            size: len32(data.len()),
        })
        .collect();
    zip(&members)
}

/// A ZIP container of `members`, in the given order.
#[must_use]
pub fn zip(members: &[Member<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut offsets = Vec::with_capacity(members.len());
    for m in members {
        offsets.push(len32(out.len()));
        push32(&mut out, LOCAL);
        push16(&mut out, VERSION);
        push16(&mut out, 0); // flags
        push16(&mut out, m.method);
        push16(&mut out, 0); // time
        push16(&mut out, DOS_DATE);
        push32(&mut out, m.crc);
        push32(&mut out, len32(m.packed.len()));
        push32(&mut out, m.size);
        push16(&mut out, len16(m.name.len()));
        push16(&mut out, 0); // extra length
        out.extend_from_slice(m.name);
        out.extend_from_slice(m.packed);
    }
    let directory = out.len();
    for (m, offset) in members.iter().zip(&offsets) {
        push32(&mut out, CENTRAL);
        push16(&mut out, VERSION);
        push16(&mut out, VERSION);
        push16(&mut out, 0); // flags
        push16(&mut out, m.method);
        push16(&mut out, 0); // time
        push16(&mut out, DOS_DATE);
        push32(&mut out, m.crc);
        push32(&mut out, len32(m.packed.len()));
        push32(&mut out, m.size);
        push16(&mut out, len16(m.name.len()));
        push16(&mut out, 0); // extra length
        push16(&mut out, 0); // comment length
        push16(&mut out, 0); // disk number
        push16(&mut out, 0); // internal attributes
        push32(&mut out, 0); // external attributes
        push32(&mut out, *offset);
        out.extend_from_slice(m.name);
    }
    let size = len32(out.len() - directory);
    push32(&mut out, END);
    push16(&mut out, 0);
    push16(&mut out, 0);
    push16(&mut out, len16(members.len()));
    push16(&mut out, len16(members.len()));
    push32(&mut out, size);
    push32(&mut out, len32(directory));
    push16(&mut out, 0); // comment length
    out
}

/// A raw deflate stream (RFC 1951) that inflates to `1 + 258 * runs` zero bytes.
///
/// It is one block with fixed Huffman codes: a literal zero, then `runs` copies of the
/// longest match (258 bytes at distance 1), then the end of block. Each match takes 13 bits,
/// so the stream is about 158 times smaller than its output.
#[must_use]
pub fn deflate_zeros(runs: usize) -> Vec<u8> {
    struct Bits {
        out: Vec<u8>,
        used: u32,
    }
    impl Bits {
        /// Write `count` bits of `value`, least significant first (header fields).
        fn low_first(&mut self, value: u32, count: u32) {
            for i in 0..count {
                self.bit((value >> i) & 1 == 1);
            }
        }
        /// Write a Huffman code, most significant bit first.
        fn code(&mut self, value: u32, count: u32) {
            for i in (0..count).rev() {
                self.bit((value >> i) & 1 == 1);
            }
        }
        fn bit(&mut self, set: bool) {
            if self.used == 0 {
                self.out.push(0);
            }
            if set && let Some(last) = self.out.last_mut() {
                *last |= 1 << self.used;
            }
            self.used = (self.used + 1) % 8;
        }
    }
    let mut bits = Bits {
        out: Vec::new(),
        used: 0,
    };
    bits.low_first(1, 1); // BFINAL
    bits.low_first(1, 2); // BTYPE 01: fixed Huffman codes
    bits.code(0x30, 8); // literal 0: RFC 1951 3.2.6, codes 0 to 143 are 00110000 to 10111111
    for _ in 0..runs {
        bits.code(0xC5, 8); // length symbol 285 (258): codes 280 to 287 are 11000000 to 11000111
        bits.code(0, 5); // distance symbol 0 (1)
    }
    bits.code(0, 7); // end of block, symbol 256: codes 256 to 279 are 0000000 to 0010111
    bits.out
}

/// An end-of-central-directory record alone, which declares `entries` entries in a central
/// directory of `size` bytes at offset 0. A reader that checks the declared count against
/// its cap refuses it before it reads any entry.
#[must_use]
pub fn end_record(entries: u16, size: u32) -> Vec<u8> {
    let mut out = Vec::new();
    push32(&mut out, END);
    push16(&mut out, 0);
    push16(&mut out, 0);
    push16(&mut out, entries);
    push16(&mut out, entries);
    push32(&mut out, size);
    push32(&mut out, 0);
    push16(&mut out, 0);
    out
}

/// The entries of an input as `name NUL data NUL name NUL data ...`, which the
/// `office_extract` target packs with [`stored_zip`].
///
/// A name without data at the end of the input is dropped, and so is a part that is empty
/// at both ends of the input.
#[must_use]
pub fn split_entries(bytes: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut parts = bytes.split(|b| *b == 0);
    let mut entries = Vec::new();
    while let (Some(name), Some(data)) = (parts.next(), parts.next()) {
        entries.push((name, data));
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_archive_is_the_end_record_alone() {
        assert_eq!(stored_zip(&[]), end_record(0, 0));
        assert_eq!(stored_zip(&[]).len(), 22);
    }

    #[test]
    fn a_stored_entry_keeps_its_bytes_and_a_correct_crc() {
        let zip = stored_zip(&[(b"a.txt", b"hello")]);
        // One local header of 30 bytes, the name, the data; then the central directory.
        assert_eq!(&zip[..4], b"PK\x03\x04");
        assert_eq!(&zip[30..35], b"a.txt");
        assert_eq!(&zip[35..40], b"hello");
        assert_eq!(
            zip[14..18],
            0x3610_A686_u32.to_le_bytes(),
            "CRC-32 of hello"
        );
    }

    #[test]
    fn the_deflate_stream_of_zeros_is_small_and_well_formed() {
        // 2 + 13 * 3 + 7 + 8 + 2 bits, rounded up to whole bytes.
        let packed = deflate_zeros(3);
        assert_eq!(packed.len(), 8);
        assert_eq!(
            packed[0] & 0b111,
            0b011,
            "BFINAL then BTYPE 01, low bit first"
        );
        assert!(deflate_zeros(16_000).len() < 32_768);
    }

    #[test]
    fn splits_pairs_and_drops_a_name_without_data() {
        let entries = split_entries(b"a\0one\0b\0two\0c");
        assert_eq!(
            entries,
            [(&b"a"[..], &b"one"[..]), (&b"b"[..], &b"two"[..])]
        );
        assert!(split_entries(b"").is_empty());
        assert!(split_entries(b"only").is_empty());
    }
}
