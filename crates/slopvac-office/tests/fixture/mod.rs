//! Builders for ZIP fixtures: the `zip` writer for ordinary containers, and a byte-level
//! builder for layouts that no writer produces.
#![allow(
    dead_code,
    unreachable_pub,
    reason = "test-support module shared by several test binaries; each uses a subset"
)]

use std::io::{Cursor, Write};

use flate2::Compression;
use flate2::write::DeflateEncoder;
use slopvac_extract::{BinaryFormat, BudgetName, Failure, Reply};
use slopvac_office::{Limits, Package, extract_with, parse_xml};
use zip::CompressionMethod;
use zip::write::{SimpleFileOptions, ZipWriter};

pub mod docx;
pub mod odf;
pub mod pptx;
pub mod xlsx;

/// The XML nodes of the largest XML part of the container in `bytes`, and of all its XML
/// parts together: for each part, the lowest [`Limits::xml_nodes`] that parses it.
pub fn xml_nodes(bytes: &[u8]) -> (u32, u32) {
    let mut package = Package::open(bytes, &Limits::default()).expect("open container");
    let names: Vec<Vec<u8>> = package.names().map(<[u8]>::to_vec).collect();
    let (mut largest, mut total) = (0, 0);
    for name in names {
        let part = package.read(&name).expect("read entry").expect("entry");
        if parse_xml(&part, &Limits::default()).is_err() {
            continue;
        }
        let nodes = (1..=Limits::default().xml_nodes)
            .find(|&xml_nodes| {
                let limits = Limits {
                    xml_nodes,
                    ..Limits::default()
                };
                parse_xml(&part, &limits).is_ok()
            })
            .expect("a node limit that parses the part");
        largest = largest.max(nodes);
        total += nodes;
    }
    (largest, total)
}

/// C5: the XML parts of the container `bytes` share one `xml-nodes` budget that its total
/// node count meets exactly: the read succeeds at the total and fails one node below it,
/// so a part that goes uncharged is caught. A part charged twice fails the first check.
pub fn assert_tight_node_budget(format: BinaryFormat, bytes: &[u8]) {
    let (_, total) = xml_nodes(bytes);
    let at = |xml_nodes| {
        let limits = Limits {
            xml_nodes,
            ..Limits::default()
        };
        extract_with(format, bytes, &limits)
    };
    assert!(matches!(at(total), Reply::Read(_)), "{:?}", at(total));
    assert_eq!(
        at(total - 1),
        Reply::Failed(Failure::Budget {
            budget: BudgetName::parse("xml-nodes"),
            limit: u64::from(total - 1),
        })
    );
}

/// A container that the `zip` writer builds, one `(name, data, method)` per entry.
pub fn written(entries: &[(&str, &[u8], CompressionMethod)]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data, method) in entries {
        let options = SimpleFileOptions::default().compression_method(*method);
        writer.start_file(*name, options).expect("start entry");
        writer.write_all(data).expect("write entry");
    }
    writer.finish().expect("finish container").into_inner()
}

/// A container with one deflated entry of `len` zero bytes, written in chunks so the
/// uncompressed bytes are never held at once.
pub fn zero_bomb(name: &str, len: usize) -> Vec<u8> {
    zero_bomb_beside(name, len, &[])
}

/// The entries of `others`, then a deflated entry `name` of `len` zero bytes.
pub fn zero_bomb_beside(
    name: &str,
    len: usize,
    others: &[(&str, &[u8], CompressionMethod)],
) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (other, data, method) in others {
        let options = SimpleFileOptions::default().compression_method(*method);
        writer.start_file(*other, options).expect("start entry");
        writer.write_all(data).expect("write entry");
    }
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(9))
        .large_file(len > u32::MAX as usize);
    writer.start_file(name, options).expect("start entry");
    let chunk = vec![0u8; 1 << 20];
    let mut left = len;
    while left > 0 {
        let n = left.min(chunk.len());
        writer.write_all(&chunk[..n]).expect("write entry");
        left -= n;
    }
    writer.finish().expect("finish container").into_inner()
}

/// The CRC-32 (IEEE) of `data`, as ZIP headers store it.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// One entry of a hand-built container. The `local_*` and `central_*` fields let a test
/// make the two headers disagree.
#[derive(Clone)]
pub struct Item {
    pub name: Vec<u8>,
    /// The stored bytes, written as they are whatever `method` says.
    pub data: Vec<u8>,
    pub method: u16,
    pub flags: u16,
    /// The uncompressed size both headers declare; the data length when `None`.
    pub declared: Option<u32>,
    pub local_name: Option<Vec<u8>>,
    pub local_method: Option<u16>,
    pub local_crc: Option<u32>,
    /// The checksum both headers declare; the checksum of `data` when `None`.
    pub crc: Option<u32>,
    /// Bytes written after the data, such as a data descriptor.
    pub trailer: Vec<u8>,
    /// Write no local header and data for this entry; point the central header at
    /// `central_offset` instead.
    pub central_only: bool,
    pub central_offset: Option<u32>,
}

impl Item {
    /// A stored entry.
    pub fn stored(name: &[u8], data: &[u8]) -> Self {
        Self {
            name: name.to_vec(),
            data: data.to_vec(),
            method: 0,
            flags: 0,
            declared: None,
            local_name: None,
            local_method: None,
            local_crc: None,
            crc: None,
            trailer: Vec::new(),
            central_only: false,
            central_offset: None,
        }
    }

    /// A deflated entry whose content is `raw`.
    pub fn deflated(name: &[u8], raw: &[u8]) -> Self {
        Self {
            method: 8,
            declared: Some(u32::try_from(raw.len()).expect("small data")),
            crc: Some(crc32(raw)),
            ..Self::stored(name, &deflate(raw))
        }
    }

    /// The checksum both headers declare.
    pub fn checksum(&self) -> u32 {
        self.crc.unwrap_or_else(|| crc32(&self.data))
    }

    /// The entry with general-purpose flag bit 3 set and `trailer` written after its data.
    pub fn with_descriptor(self, trailer: Vec<u8>) -> Self {
        Self {
            flags: self.flags | 8,
            trailer,
            ..self
        }
    }

    /// The 32-bit data descriptor of the entry, with or without its signature.
    pub fn descriptor(&self, signature: bool) -> Vec<u8> {
        let size = u32::try_from(self.data.len()).expect("small data");
        let mut out = Vec::new();
        if signature {
            out.extend_from_slice(&0x0807_4b50u32.to_le_bytes());
        }
        out.extend_from_slice(&self.checksum().to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&self.declared.unwrap_or(size).to_le_bytes());
        out
    }
}

/// The raw deflate stream of `raw`.
pub fn deflate(raw: &[u8]) -> Vec<u8> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(raw).expect("deflate");
    encoder.finish().expect("deflate")
}

/// The raw deflate stream of `raw` without its final block: the data is all there, after a
/// sync flush, but the stream never ends.
pub fn deflate_unterminated(raw: &[u8]) -> Vec<u8> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(raw).expect("deflate");
    encoder.flush().expect("deflate");
    let out = encoder.get_ref().clone();
    // Dropping the encoder would write the final block into its own buffer, not `out`.
    drop(encoder);
    out
}

/// The local header and data of `item`.
pub fn local_record(item: &Item) -> Vec<u8> {
    let name = item.local_name.as_ref().unwrap_or(&item.name);
    let size = u32::try_from(item.data.len()).expect("small data");
    let mut out = Vec::new();
    out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&item.flags.to_le_bytes());
    out.extend_from_slice(&item.local_method.unwrap_or(item.method).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&item.local_crc.unwrap_or(item.checksum()).to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&item.declared.unwrap_or(size).to_le_bytes());
    out.extend_from_slice(&u16::try_from(name.len()).expect("short name").to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(name);
    out.extend_from_slice(&item.data);
    out.extend_from_slice(&item.trailer);
    out
}

/// A container of `items`: their local records, the central directory, and the end
/// record.
pub fn build(items: &[Item]) -> Vec<u8> {
    let order: Vec<usize> = (0..items.len()).collect();
    build_listed(items, &order)
}

/// A container of `items`, with their local records in the order given and their central
/// headers in the order `listed`, a list of indexes into `items`.
pub fn build_listed(items: &[Item], listed: &[usize]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut offsets = Vec::new();
    for item in items {
        offsets.push(u32::try_from(out.len()).expect("small container"));
        if !item.central_only {
            out.extend_from_slice(&local_record(item));
        }
    }
    let directory = u32::try_from(out.len()).expect("small container");
    for &at in listed {
        let item = &items[at];
        out.extend_from_slice(&central_header(
            item,
            item.central_offset.unwrap_or(offsets[at]),
        ));
    }
    let size = u32::try_from(out.len()).expect("small container") - directory;
    let count = u16::try_from(listed.len()).expect("few entries");
    out.extend_from_slice(&eocd(count, size, directory));
    out
}

/// The central directory header of `item`, pointing at a local header at `offset`.
pub fn central_header(item: &Item, offset: u32) -> Vec<u8> {
    let size = u32::try_from(item.data.len()).expect("small data");
    let mut out = Vec::new();
    out.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&item.flags.to_le_bytes());
    out.extend_from_slice(&item.method.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&item.checksum().to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&item.declared.unwrap_or(size).to_le_bytes());
    out.extend_from_slice(
        &u16::try_from(item.name.len())
            .expect("short name")
            .to_le_bytes(),
    );
    out.extend_from_slice(&[0; 12]);
    out.extend_from_slice(&offset.to_le_bytes());
    out.extend_from_slice(&item.name);
    out
}

/// A classic end-of-central-directory record with no comment.
pub fn eocd(entries: u16, size: u32, offset: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&entries.to_le_bytes());
    out.extend_from_slice(&entries.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// A ZIP64 end record with an empty central directory, whose locator names disk 1 as the
/// disk of the record. Before it sits a classic end record over a forged directory of
/// 65,534 entries, with one central header signature where that directory starts, at an
/// offset no smaller than its entry count. A reader that rejects the ZIP64 record for the
/// disk mismatch and falls back to the earlier record reserves storage for every entry the
/// forged directory declares.
pub fn zip64_locator_fallback() -> Vec<u8> {
    const FORGED: u16 = u16::MAX - 1;
    let mut out = vec![0u8; usize::from(FORGED)];
    // A central header signature with an all-zero header behind it.
    out.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 42]);
    // The forged classic end record: 65,534 entries of 46 bytes each, from offset 65,534.
    out.extend_from_slice(&eocd(FORGED, u32::from(FORGED) * 46, u32::from(FORGED)));
    let record = u64::try_from(out.len()).expect("small file");
    // The ZIP64 end record: no entries, and a directory of 0 bytes that ends at the record.
    out.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
    out.extend_from_slice(&44u64.to_le_bytes());
    out.extend_from_slice(&45u16.to_le_bytes());
    out.extend_from_slice(&45u16.to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&record.to_le_bytes());
    // The locator: the record is on disk 1, of 1 disk.
    out.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&record.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&eocd(u16::MAX, u32::MAX, u32::MAX));
    out
}

/// A tiny file that is only a ZIP64 end record, its locator and a classic end record whose
/// fields all point at the ZIP64 one. The ZIP64 record declares `entries` entries and a
/// central directory of `size` bytes that ends where the record starts.
pub fn zip64_claim(entries: u64, size: u64) -> Vec<u8> {
    zip64_claim_with_sector(entries, size, 0)
}

/// [`zip64_claim`] with an extensible data sector of `sector` zero bytes in the ZIP64 end
/// record, between its fixed fields and the locator.
pub fn zip64_claim_with_sector(entries: u64, size: u64, sector: usize) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
    let record_size = 44 + u64::try_from(sector).expect("small sector");
    out.extend_from_slice(&record_size.to_le_bytes());
    out.extend_from_slice(&45u16.to_le_bytes());
    out.extend_from_slice(&45u16.to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    out.extend_from_slice(&entries.to_le_bytes());
    out.extend_from_slice(&entries.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());
    out.resize(out.len() + sector, 0);
    out.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&eocd(u16::MAX, u32::MAX, u32::MAX));
    out
}
