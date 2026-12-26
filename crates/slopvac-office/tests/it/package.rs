//! The ZIP reader: ordinary containers open, and each hostile layout is refused with its
//! contract outcome (threat model C3, C6, TM-68 and TM-71).
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use crate::fixture;

use fixture::{Item, build, central_header, eocd, local_record, written, zero_bomb, zip64_claim};
use rstest::rstest;
use slopvac_office::{Budget, Check, Limits, Package, ReadError};
use zip::CompressionMethod;

fn budget(budget: Budget, limit: u64) -> ReadError {
    ReadError::Budget { budget, limit }
}

fn malformed(check: Check) -> ReadError {
    ReadError::Malformed { check }
}

fn open_err(bytes: &[u8], limits: &Limits) -> ReadError {
    Package::open(bytes, limits).expect_err("open must refuse")
}

fn read_err(bytes: &[u8], limits: &Limits, name: &[u8]) -> ReadError {
    let mut package = Package::open(bytes, limits).expect("open");
    package.read(name).expect_err("read must refuse")
}

#[test]
fn a_normal_package_lists_and_reads_its_entries() {
    let doc = b"<w:document/>".repeat(50);
    let bytes = written(&[
        (
            "[Content_Types].xml",
            b"<Types/>",
            CompressionMethod::Stored,
        ),
        ("word/document.xml", &doc, CompressionMethod::Deflated),
    ]);
    let mut package = Package::open(&bytes, &Limits::default()).expect("open");

    let names: Vec<&[u8]> = package.names().collect();
    assert_eq!(names, [&b"[Content_Types].xml"[..], b"word/document.xml"]);
    assert_eq!(
        package.read(b"word/document.xml").expect("read"),
        Some(doc.clone())
    );
    assert_eq!(
        package.read(b"[Content_Types].xml").expect("read"),
        Some(b"<Types/>".to_vec())
    );
    assert_eq!(package.bytes_read(), 8 + 650);
}

#[test]
fn a_missing_entry_reads_as_none() {
    let bytes = written(&[("a.xml", b"<a/>", CompressionMethod::Stored)]);
    let mut package = Package::open(&bytes, &Limits::default()).expect("open");
    assert_eq!(package.read(b"b.xml").expect("read"), None);
    assert_eq!(package.read(b"A.XML").expect("read"), None);
}

#[test]
fn a_hand_built_container_opens_and_reads() {
    let bytes = build(&[
        Item::stored(b"a.xml", b"<a/>"),
        Item::stored(b"b.xml", b"<b/>"),
    ]);
    let mut package = Package::open(&bytes, &Limits::default()).expect("open");
    assert_eq!(
        package.read(b"b.xml").expect("read"),
        Some(b"<b/>".to_vec())
    );
}

#[test]
fn an_input_over_the_cap_is_refused_before_parsing() {
    let bytes = written(&[("a.xml", b"<a/>", CompressionMethod::Stored)]);
    let limits = Limits {
        input_bytes: 64,
        ..Limits::default()
    };
    let err = open_err(&bytes, &limits);
    assert_eq!(err, budget(Budget::Input, 64));
    assert_eq!(err.budget_name(), Some("input"));
}

#[test]
fn a_deflate_bomb_is_refused_on_its_ratio() {
    // 8 MiB of zeros deflate to a few KiB, far past 100 to 1.
    let bytes = zero_bomb("bomb.xml", 8 << 20);
    let err = read_err(&bytes, &Limits::default(), b"bomb.xml");
    assert_eq!(err, budget(Budget::ZipRatio, 100));
    assert_eq!(err.budget_name(), Some("zip-ratio"));
}

/// A deflate bomb whose compressed span is padded after the end of its stream, so the
/// compressed size in its headers keeps the declared ratio under 100 to 1. The ratio counts
/// the compressed bytes the decoder consumed, so the padding does not hide the bomb.
#[test]
fn padding_after_a_deflate_stream_does_not_hide_its_ratio() {
    let raw = vec![0u8; 2 << 20];
    let mut item = Item::deflated(b"bomb.bin", &raw);
    let span = raw.len() / 100 + 1;
    item.data.resize(span.max(item.data.len()), 0);
    assert!(
        raw.len() / item.data.len() < 100,
        "the headers declare a low ratio"
    );
    let err = read_err(&build(&[item]), &Limits::default(), b"bomb.bin");
    assert_eq!(err, budget(Budget::ZipRatio, 100));
}

/// Bytes after the end of a deflate stream, inside the compressed span its headers
/// declare, are refused even when the ratio stays low.
#[test]
fn padding_after_a_deflate_stream_is_malformed() {
    let raw = b"<a>text</a>".repeat(100);
    let mut item = Item::deflated(b"a.xml", &raw);
    item.data.extend_from_slice(&[0; 16]);
    assert_eq!(
        read_err(&build(&[item]), &Limits::default(), b"a.xml"),
        malformed(Check::ZipStructure)
    );
}

/// A deflate stream that never ends is refused. The decoder needs more input, whether the
/// stream lacks its final block after a sync flush (so the size and checksum match) or is
/// cut inside it.
#[rstest]
#[case::no_final_block(false)]
#[case::cut_short(true)]
fn a_deflate_stream_without_its_end_is_malformed(#[case] cut: bool) {
    let raw = b"<a>text</a>".repeat(100);
    let data = if cut {
        let mut whole = fixture::deflate(&raw);
        whole.pop();
        whole
    } else {
        fixture::deflate_unterminated(&raw)
    };
    let item = Item {
        data,
        ..Item::deflated(b"a.xml", &raw)
    };
    assert_eq!(
        read_err(&build(&[item]), &Limits::default(), b"a.xml"),
        malformed(Check::ZipStructure)
    );
}

#[rstest]
#[case::stored(Item { crc: Some(0x1234_5678), ..Item::stored(b"a.xml", b"<a/>") })]
#[case::deflated(Item { crc: Some(0x1234_5678), ..Item::deflated(b"a.xml", b"<a/>") })]
fn an_entry_whose_checksum_differs_is_malformed_on_read(#[case] item: Item) {
    assert_eq!(
        read_err(&build(&[item]), &Limits::default(), b"a.xml"),
        malformed(Check::ZipStructure)
    );
}

#[test]
fn a_hand_built_deflated_entry_reads() {
    let raw = b"<a>text</a>".repeat(100);
    let bytes = build(&[Item::deflated(b"a.xml", &raw)]);
    let mut package = Package::open(&bytes, &Limits::default()).expect("open");
    assert_eq!(package.read(b"a.xml").expect("read"), Some(raw));
}

#[test]
fn a_ratio_within_the_grace_size_is_read() {
    let data = vec![0u8; 50 * 1024];
    let bytes = written(&[("zeros.bin", &data, CompressionMethod::Deflated)]);
    let mut package = Package::open(&bytes, &Limits::default()).expect("open");
    assert_eq!(package.read(b"zeros.bin").expect("read"), Some(data));
}

#[test]
fn an_entry_that_declares_more_than_the_cap_is_refused() {
    let bytes = written(&[("big.bin", &[7u8; 2048], CompressionMethod::Stored)]);
    let limits = Limits {
        entry_bytes: 1024,
        ..Limits::default()
    };
    let err = read_err(&bytes, &limits, b"big.bin");
    assert_eq!(err, budget(Budget::Entry, 1024));
    assert_eq!(err.budget_name(), Some("entry"));
}

/// The `zip` crate stops a stored or deflated entry at the size its central header
/// declares, so an entry that understates its size never yields its real bytes.
#[test]
fn an_entry_that_understates_its_size_is_malformed() {
    let mut item = Item::stored(b"big.bin", &[7u8; 2048]);
    item.declared = Some(100);
    let bytes = build(&[item]);
    let mut package = Package::open(&bytes, &Limits::default()).expect("open");
    assert_eq!(
        package.read(b"big.bin").expect_err("read must refuse"),
        malformed(Check::ZipStructure)
    );
    assert!(
        package.bytes_read() <= 101,
        "read {} bytes of an entry that declares 100",
        package.bytes_read()
    );
}

#[test]
fn reads_past_the_container_total_are_refused() {
    let bytes = written(&[
        ("a.bin", &[1u8; 600], CompressionMethod::Stored),
        ("b.bin", &[2u8; 600], CompressionMethod::Stored),
    ]);
    let limits = Limits {
        container_bytes: 1000,
        ..Limits::default()
    };
    let mut package = Package::open(&bytes, &limits).expect("open");
    assert!(package.read(b"a.bin").expect("first read").is_some());
    let err = package.read(b"b.bin").expect_err("second read must refuse");
    assert_eq!(err, budget(Budget::Container, 1000));
    assert_eq!(err.budget_name(), Some("container"));
}

/// TM-71: the end record alone decides the refusal. Each input is only an end record,
/// with no central directory behind it.
#[rstest]
#[case::classic_entries(eocd(u16::MAX - 1, 0, 0), Budget::ZipEntries, 10_000)]
#[case::classic_directory(eocd(1, 0xFFFF_FF00, 0), Budget::ZipDirectory, 16 << 20)]
#[case::zip64_entries(zip64_claim(1_000_000, 0), Budget::ZipEntries, 10_000)]
#[case::zip64_directory(zip64_claim(1, 1 << 40), Budget::ZipDirectory, 16 << 20)]
fn a_forged_end_record_is_refused_from_its_claim(
    #[case] bytes: Vec<u8>,
    #[case] expected: Budget,
    #[case] limit: u64,
) {
    assert!(bytes.len() < 200, "the fixture is a tiny file");
    assert_eq!(
        open_err(&bytes, &Limits::default()),
        budget(expected, limit)
    );
}

/// The `zip` crate rejects a ZIP64 record whose disk differs from the one its locator
/// names, and then looks for an earlier end record, so the preflight refuses it first.
#[test]
fn a_zip64_locator_that_names_another_disk_is_malformed() {
    let empty = zip64_claim(0, 0);
    assert!(Package::open(&empty, &Limits::default()).is_ok());
    let mut other_disk = empty;
    // The locator sits before the 22-byte classic record; its disk field follows its
    // signature.
    let disk = other_disk.len() - 22 - 20 + 4;
    other_disk[disk] = 1;
    assert_eq!(
        open_err(&other_disk, &Limits::default()),
        malformed(Check::ZipStructure)
    );
}

/// A stored entry may hold end-record signature bytes, even a whole end record, near the
/// end of the archive. The `zip` crate sees only the preflighted end record, so the
/// container opens and the entry reads as it is.
#[test]
fn end_record_signature_bytes_in_a_payload_are_data() {
    let stray = [eocd(u16::MAX - 1, 0xFFFF_0000, 0), b"PK\x05\x06".to_vec()].concat();
    let bytes = build(&[
        Item::stored(b"a.bin", &stray),
        Item::stored(b"b.xml", b"<b/>"),
    ]);
    let mut package = Package::open(&bytes, &Limits::default()).expect("open");
    assert_eq!(package.read(b"a.bin").expect("read"), Some(stray));
    assert_eq!(
        package.read(b"b.xml").expect("read"),
        Some(b"<b/>".to_vec())
    );
}

/// A data descriptor follows its entry's data, so it belongs to the entry's bytes. With
/// none there, the bytes the descriptor would take are the next local header.
#[test]
fn a_missing_data_descriptor_is_malformed() {
    let flagged = Item::stored(b"a.xml", b"<a/>").with_descriptor(Vec::new());
    let next = Item::stored(b"b.xml", b"<b/>");
    let err = open_err(&build(&[flagged, next]), &Limits::default());
    assert_eq!(err, malformed(Check::OverlappingEntries));
}

/// A missing descriptor on the last entry would take bytes of the central directory.
#[test]
fn a_missing_data_descriptor_before_the_directory_is_malformed() {
    let flagged = Item::stored(b"a.xml", b"<a/>").with_descriptor(Vec::new());
    let err = open_err(&build(&[flagged]), &Limits::default());
    assert_eq!(err, malformed(Check::OverlappingEntries));
}

/// A descriptor with its signature takes 16 bytes. One cut to 12 bytes runs into the next
/// local header.
#[test]
fn a_data_descriptor_that_overlaps_the_next_record_is_malformed() {
    let item = Item::stored(b"a.xml", b"<a/>");
    let cut = item.descriptor(true)[..12].to_vec();
    let flagged = item.with_descriptor(cut);
    let next = Item::stored(b"b.xml", b"<b/>");
    let err = open_err(&build(&[flagged, next]), &Limits::default());
    assert_eq!(err, malformed(Check::OverlappingEntries));
}

#[rstest]
#[case::checksum(0)]
#[case::compressed_size(1)]
#[case::uncompressed_size(2)]
fn a_data_descriptor_that_differs_from_the_central_header_is_malformed(#[case] field: usize) {
    let item = Item::stored(b"a.xml", b"<a/>");
    let mut descriptor = item.descriptor(true);
    descriptor[4 + 4 * field] ^= 0xFF;
    let flagged = item.with_descriptor(descriptor);
    let next = Item::stored(b"b.xml", b"<b/>");
    let err = open_err(&build(&[flagged, next]), &Limits::default());
    assert_eq!(err, malformed(Check::LocalCentralMismatch));
}

#[rstest]
#[case::with_signature(true)]
#[case::without_signature(false)]
fn an_entry_with_a_data_descriptor_reads(#[case] signature: bool) {
    let raw = b"<a>text</a>".repeat(20);
    let item = Item::deflated(b"a.xml", &raw);
    let descriptor = item.descriptor(signature);
    let flagged = item.with_descriptor(descriptor);
    let next = Item::stored(b"b.xml", b"<b/>");
    let bytes = build(&[flagged, next]);
    let mut package = Package::open(&bytes, &Limits::default()).expect("open");
    assert_eq!(package.read(b"a.xml").expect("read"), Some(raw));
    assert_eq!(
        package.read(b"b.xml").expect("read"),
        Some(b"<b/>".to_vec())
    );
}

#[test]
fn the_entry_cap_applies_to_a_real_directory() {
    let items: Vec<Item> = (0..5)
        .map(|i| Item::stored(format!("{i}.xml").as_bytes(), b"<a/>"))
        .collect();
    let limits = Limits {
        zip_entries: 4,
        ..Limits::default()
    };
    let err = open_err(&build(&items), &limits);
    assert_eq!(err, budget(Budget::ZipEntries, 4));
    assert_eq!(err.budget_name(), Some("zip-entries"));
}

#[test]
fn the_directory_cap_applies_to_a_real_directory() {
    let items = [Item::stored(b"a-rather-long-entry-name.xml", b"<a/>")];
    let limits = Limits {
        zip_directory_bytes: 50,
        ..Limits::default()
    };
    let err = open_err(&build(&items), &limits);
    assert_eq!(err, budget(Budget::ZipDirectory, 50));
    assert_eq!(err.budget_name(), Some("zip-directory"));
}

#[rstest]
#[case::exact(b"word/document.xml", b"word/document.xml")]
#[case::ascii_case(b"word/document.xml", b"Word/Document.XML")]
fn duplicate_names_are_refused(#[case] first: &[u8], #[case] second: &[u8]) {
    let bytes = build(&[Item::stored(first, b"<a/>"), Item::stored(second, b"<b/>")]);
    let err = open_err(&bytes, &Limits::default());
    assert_eq!(err, malformed(Check::DuplicateName));
    assert_eq!(err.check(), Some("duplicate-name"));
}

#[test]
fn entries_that_share_bytes_are_refused() {
    // The outer entry's stored data is the inner entry's whole local record, so both
    // central headers are consistent with their local headers, but the bytes overlap.
    let inner = Item::stored(b"inner.xml", b"<i/>");
    let inner_offset = 30 + u32::try_from(b"outer.xml".len()).expect("short");
    let outer = Item::stored(b"outer.xml", &local_record(&inner));
    let mut inner = inner;
    inner.central_only = true;
    inner.central_offset = Some(inner_offset);
    let bytes = build(&[outer, inner]);
    let err = open_err(&bytes, &Limits::default());
    assert_eq!(err, malformed(Check::OverlappingEntries));
    assert_eq!(err.check(), Some("overlapping-entries"));
}

#[rstest]
#[case::name(Item { local_name: Some(b"b.xml".to_vec()), ..Item::stored(b"a.xml", b"<a/>") })]
#[case::method(Item { local_method: Some(8), ..Item::stored(b"a.xml", b"<a/>") })]
#[case::checksum(Item { local_crc: Some(0x1234_5678), ..Item::stored(b"a.xml", b"<a/>") })]
#[case::no_local_header(Item { central_only: true, central_offset: Some(40), ..Item::stored(b"a.xml", b"<a/>") })]
fn a_local_header_that_differs_is_refused(#[case] item: Item) {
    let padded = [Item::stored(b"pad.bin", &[0u8; 64]), item];
    let err = open_err(&build(&padded), &Limits::default());
    assert_eq!(err, malformed(Check::LocalCentralMismatch));
    assert_eq!(err.check(), Some("local-central-mismatch"));
}

#[test]
fn a_local_header_missing_from_the_directory_fails_header_consistency() {
    // An orphan local record sits between the listed entry and the central directory.
    // Only the `zip` crate's consistency scan sees it.
    let listed = Item::stored(b"a.xml", b"<a/>");
    let mut bytes = local_record(&listed);
    bytes.extend_from_slice(&local_record(&Item::stored(b"hidden.xml", b"<h/>")));
    let directory = u32::try_from(bytes.len()).expect("short");
    let central = central_header(&listed, 0);
    bytes.extend_from_slice(&central);
    let size = u32::try_from(central.len()).expect("short");
    bytes.extend_from_slice(&eocd(1, size, directory));
    let err = open_err(&bytes, &Limits::default());
    assert_eq!(err, malformed(Check::HeaderConsistency));
    assert_eq!(err.check(), Some("header-consistency"));
}

#[rstest]
#[case::parent(b"../evil.xml")]
#[case::inner_parent(b"word/../../evil.xml")]
#[case::trailing_parent(b"word/..")]
#[case::absolute(b"/etc/passwd")]
#[case::drive_letter(b"C:/evil.xml")]
#[case::drive_relative(b"c:evil.xml")]
#[case::backslash(b"word\\..\\evil.xml")]
#[case::nul(b"a.xml\0.png")]
fn an_unsafe_name_is_refused(#[case] name: &[u8]) {
    let bytes = build(&[Item::stored(name, b"<a/>")]);
    let err = open_err(&bytes, &Limits::default());
    assert_eq!(err, malformed(Check::UnsafePath));
    assert_eq!(err.check(), Some("unsafe-path"));
}

#[rstest]
#[case::dots_in_a_name(b"word/..document.xml")]
#[case::dot_component(b"word/./document.xml")]
#[case::colon_later(b"word/a:b.xml")]
fn a_safe_name_with_dots_or_colons_opens(#[case] name: &[u8]) {
    let bytes = build(&[Item::stored(name, b"<a/>")]);
    assert!(Package::open(&bytes, &Limits::default()).is_ok());
}

#[rstest]
#[case::traditional(Item { flags: 1, ..Item::stored(b"a.xml", b"<a/>") })]
#[case::strong(Item { flags: 1 << 6, ..Item::stored(b"a.xml", b"<a/>") })]
#[case::aes(Item { method: 99, ..Item::stored(b"a.xml", b"<a/>") })]
fn an_encrypted_entry_is_refused(#[case] item: Item) {
    let err = open_err(&build(&[item]), &Limits::default());
    assert_eq!(err, ReadError::Encrypted);
    assert_eq!(err.check(), None);
}

#[test]
fn an_unsupported_compression_method_is_refused() {
    let item = Item {
        method: 12,
        ..Item::stored(b"a.xml", b"BZh9")
    };
    assert_eq!(
        open_err(&build(&[item]), &Limits::default()),
        ReadError::UnsupportedMethod { method: 12 }
    );
}

#[rstest]
#[case::empty(Vec::new())]
#[case::not_a_zip(b"<w:document/>".repeat(10))]
#[case::directory_past_its_end(eocd(1, 46, 0))]
fn a_broken_structure_is_malformed(#[case] bytes: Vec<u8>) {
    let err = open_err(&bytes, &Limits::default());
    assert_eq!(err, malformed(Check::ZipStructure));
    assert_eq!(err.check(), Some("zip-structure"));
    assert!(!Check::ZipStructure.is_contract());
}

#[test]
fn a_damaged_deflate_stream_is_malformed_on_read() {
    let mut bytes = written(&[(
        "a.xml",
        &b"<a>text</a>".repeat(100),
        CompressionMethod::Deflated,
    )]);
    // The compressed data starts after the 30-byte local header and the 5-byte name.
    for byte in &mut bytes[35..45] {
        *byte ^= 0xFF;
    }
    assert_eq!(
        read_err(&bytes, &Limits::default(), b"a.xml"),
        malformed(Check::ZipStructure)
    );
}
