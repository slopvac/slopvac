//! The ZIP containers of the `office_extract` target and of its unit tests.
//!
//! A mutated ZIP never keeps a valid checksum, so a raw input stops at the first CRC check
//! of the `zip` crate. The target builds its container from the entries of its input with
//! [`stored_zip`], so the XML behind the checksum reaches the extractors. The `zip` crate
//! writes every archive that it can: its `FileOptions::name` takes a name that is not UTF-8
//! (`zip` 9.9.0, `src/write/options.rs:426`, read by `start_file_with_options`,
//! `src/write.rs:1143`). The raw records below are for what the library refuses to write:
//! entries that share a name (`src/write.rs:917`) and the bare end record of [`end_record`]
//! with its lying counts.

use std::io::{Cursor, Write};

use zip::CompressionMethod::Stored;
use zip::write::SimpleFileOptions;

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

/// A ZIP container of `entries`, each a name and its bytes, stored in the given order. The
/// `zip` crate writes it when it can, and [`raw_stored_zip`] otherwise.
#[must_use]
pub fn stored_zip(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    library_stored_zip(entries).unwrap_or_else(|| raw_stored_zip(entries))
}

/// The container as the `zip` crate writes it: `None` when the library refuses it, for
/// example for two entries of one name or a name past 64 KiB.
#[must_use]
pub fn library_stored_zip(entries: &[(&[u8], &[u8])]) -> Option<Vec<u8>> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(Stored);
    for (name, data) in entries {
        writer.start_file_with_options(options.name(name)).ok()?;
        writer.write_all(data).ok()?;
    }
    writer.finish().ok().map(Cursor::into_inner)
}

/// A container written record by record, for what [`library_stored_zip`] refuses: names that
/// repeat or escape (`../x`), and whatever else the library does not write. The container is
/// well formed whenever every name is under 64 KiB and the whole stays under 4 GiB.
#[must_use]
pub fn raw_stored_zip(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut offsets = Vec::with_capacity(entries.len());
    for (name, data) in entries {
        offsets.push(len32(out.len()));
        let crc = crc32fast::hash(data);
        push32(&mut out, LOCAL);
        push16(&mut out, VERSION);
        push16(&mut out, 0); // flags
        push16(&mut out, 0); // method: stored
        push16(&mut out, 0); // time
        push16(&mut out, DOS_DATE);
        push32(&mut out, crc);
        push32(&mut out, len32(data.len()));
        push32(&mut out, len32(data.len()));
        push16(&mut out, len16(name.len()));
        push16(&mut out, 0); // extra length
        out.extend_from_slice(name);
        out.extend_from_slice(data);
    }
    let directory = out.len();
    for ((name, data), offset) in entries.iter().zip(&offsets) {
        push32(&mut out, CENTRAL);
        push16(&mut out, VERSION);
        push16(&mut out, VERSION);
        push16(&mut out, 0); // flags
        push16(&mut out, 0); // method: stored
        push16(&mut out, 0); // time
        push16(&mut out, DOS_DATE);
        push32(&mut out, crc32fast::hash(data));
        push32(&mut out, len32(data.len()));
        push32(&mut out, len32(data.len()));
        push16(&mut out, len16(name.len()));
        push16(&mut out, 0); // extra length
        push16(&mut out, 0); // comment length
        push16(&mut out, 0); // disk number
        push16(&mut out, 0); // internal attributes
        push32(&mut out, 0); // external attributes
        push32(&mut out, *offset);
        out.extend_from_slice(name);
    }
    let size = len32(out.len() - directory);
    push32(&mut out, END);
    push16(&mut out, 0);
    push16(&mut out, 0);
    push16(&mut out, len16(entries.len()));
    push16(&mut out, len16(entries.len()));
    push32(&mut out, size);
    push32(&mut out, len32(directory));
    push16(&mut out, 0); // comment length
    out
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
/// `office_extract` target plugins with [`stored_zip`].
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

/// A valid archive written by the `zip` crate: each entry is a name and its bytes, deflated
/// or stored.
///
/// # Panics
/// When the library cannot write the archive, which is a bug of the caller.
#[cfg(test)]
#[must_use]
pub fn library_zip(entries: &[(&str, &[u8])], method: zip::CompressionMethod) -> Vec<u8> {
    use std::io::Write;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(method);
    for (name, data) in entries {
        writer.start_file(*name, options).expect("start the entry");
        writer.write_all(data).expect("write the entry");
    }
    writer.finish().expect("finish the archive").into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_archive_is_the_end_record_alone() {
        assert_eq!(stored_zip(&[]), end_record(0, 0));
        assert_eq!(stored_zip(&[]).len(), 22);
    }

    // A name that is not UTF-8 is no reason for a raw record: the library writes it, so the
    // archive of unique names is the library's, byte for byte, and keeps the raw name.
    #[test]
    fn unique_names_are_written_by_the_library_even_when_they_are_not_utf8() {
        let entries: [(&[u8], &[u8]); 2] = [(b"\xFF\xFE.xml", b"one"), (b"b/c.xml", b"two")];
        let library = library_stored_zip(&entries).expect("the library writes it");
        assert_eq!(stored_zip(&entries), library);
        assert_ne!(stored_zip(&entries), raw_stored_zip(&entries));
        let archive = zip::ZipArchive::new(Cursor::new(library)).expect("a valid zip");
        assert_eq!(
            archive.file_names_raw().collect::<Vec<_>>(),
            [&b"\xFF\xFE.xml"[..], b"b/c.xml"]
        );
    }

    // The library refuses a second entry of one name, so only that archive is raw.
    #[test]
    fn duplicate_names_fall_back_to_the_raw_records() {
        let entries: [(&[u8], &[u8]); 2] = [(b"a.xml", b"one"), (b"a.xml", b"two")];
        assert!(library_stored_zip(&entries).is_none());
        assert_eq!(stored_zip(&entries), raw_stored_zip(&entries));
        // Two central directory records, though the reader keeps one entry for a name.
        let raw = stored_zip(&entries);
        assert_eq!(raw.windows(4).filter(|w| *w == b"PK\x01\x02").count(), 2);
    }

    // The raw writer and the library agree on what a stored entry is, so the raw one is a
    // faithful stand-in where the library cannot write.
    #[test]
    fn a_raw_stored_archive_reads_back_through_the_zip_crate() {
        use std::io::Read;
        let raw = raw_stored_zip(&[(b"a.txt", b"hello"), (b"dir/b.txt", b"")]);
        let mut archive = zip::ZipArchive::new(Cursor::new(raw)).expect("a valid zip");
        assert_eq!(archive.len(), 2);
        let mut text = String::new();
        archive
            .by_name("a.txt")
            .expect("entry")
            .read_to_string(&mut text)
            .expect("crc holds");
        assert_eq!(text, "hello");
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
