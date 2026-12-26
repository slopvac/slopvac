//! Any input is refused or read without a panic.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use crate::fixture;

use proptest::prelude::*;
use slopvac_office::{Limits, Package, parse_xml};
use zip::CompressionMethod;

/// Small limits, so a random input reaches every limit check quickly.
fn small() -> Limits {
    Limits {
        entry_bytes: 4096,
        container_bytes: 8192,
        zip_ratio_grace_bytes: 256,
        xml_depth: 8,
        xml_attributes: 8,
        xml_namespaces: 8,
        xml_nodes: 64,
        ..Limits::default()
    }
}

/// Open `bytes` and read every entry, ignoring refusals.
fn open_and_read(bytes: &[u8]) {
    if let Ok(mut package) = Package::open(bytes, &small()) {
        let names: Vec<Vec<u8>> = package.names().map(<[u8]>::to_vec).collect();
        for name in names {
            let _ = package.read(&name);
        }
    }
}

proptest! {
    #[test]
    fn arbitrary_bytes_never_panic_the_zip_reader(bytes in prop::collection::vec(any::<u8>(), 0..2048)) {
        open_and_read(&bytes);
    }

    #[test]
    fn a_damaged_container_never_panics_the_zip_reader(
        flips in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..8),
    ) {
        let mut bytes = fixture::written(&[
            ("a.xml", b"<a>text</a>".as_slice(), CompressionMethod::Deflated),
            ("b.xml", b"<b/>".as_slice(), CompressionMethod::Stored),
        ]);
        for (at, value) in flips {
            let i = at.index(bytes.len());
            bytes[i] = value;
        }
        open_and_read(&bytes);
    }

    #[test]
    fn arbitrary_bytes_never_panic_the_xml_reader(bytes in prop::collection::vec(any::<u8>(), 0..1024)) {
        let _ = parse_xml(&bytes, &small());
    }

    #[test]
    fn markup_like_text_never_panics_the_xml_reader(text in "[<>/a-c=\"' !\\[\\]CDATA?x:-]{0,512}") {
        let _ = parse_xml(text.as_bytes(), &small());
    }
}
