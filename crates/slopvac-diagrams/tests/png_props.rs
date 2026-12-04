//! No input panics the PNG walker, and `sniff_png` agrees with `extract_bytes` on the
//! structure of the file.
//!
//! Set `PROPTEST_CASES` to change the case count (default 256).
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::io::Write as _;

use flate2::Compression;
use flate2::Crc;
use flate2::write::ZlibEncoder;
use proptest::prelude::*;
use proptest::sample::Index;
use slopvac_diagrams::{ExtractionStatus, Format, extract_bytes, sniff_png};

const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
/// `encodeURIComponent` of a one-page file whose one cell reads `In a PNG`.
const MXFILE: &[u8] = b"%3Cmxfile%3E%3Cdiagram%20name%3D%22P%22%3E%3CmxGraphModel%3E%3Croot%3E%3CmxCell%20id%3D%222%22%20value%3D%22In%20a%20PNG%22%20vertex%3D%221%22%20parent%3D%221%22%2F%3E%3C%2Froot%3E%3C%2FmxGraphModel%3E%3C%2Fdiagram%3E%3C%2Fmxfile%3E";

/// The keyword of an Excalidraw scene chunk, with its NUL.
const EXCALIDRAW: &[u8] = b"application/vnd.excalidraw+json\0";
/// A bare scene whose one text element reads `x`.
const SCENE: &[u8] = br#"{"type":"excalidraw","elements":[{"type":"text","id":"t","text":"x"}]}"#;
/// The same scene in an uncompressed version 2 wrapper.
const WRAPPED_SCENE: &[u8] = br#"{"version":"1","encoding":"bstring","compressed":false,"encoded":"{\"type\":\"excalidraw\",\"elements\":[{\"type\":\"text\",\"id\":\"t\",\"text\":\"x\"}]}"}"#;

fn chunk(kind: [u8; 4], data: &[u8]) -> Vec<u8> {
    let mut crc = Crc::new();
    crc.update(&kind);
    crc.update(data);
    let mut out = u32::try_from(data.len()).unwrap().to_be_bytes().to_vec();
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc.sum().to_be_bytes());
    out
}

fn zlib(bytes: &[u8]) -> Vec<u8> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(bytes).unwrap();
    enc.finish().unwrap()
}

/// The source chunk of a valid PNG: none, `mxfile` in one of the text chunk types,
/// `plantuml`, or an Excalidraw scene, bare or in an uncompressed wrapper.
fn source(choice: u8) -> Option<Vec<u8>> {
    let with = |head: &[u8], tail: &[u8]| [head, tail].concat();
    match choice % 8 {
        0 => None,
        1 => Some(chunk(*b"tEXt", &with(b"mxfile\0", MXFILE))),
        2 => Some(chunk(*b"zTXt", &with(b"mxfile\0\0", &zlib(MXFILE)))),
        3 => Some(chunk(*b"iTXt", &with(b"mxfile\0\0\0en\0\0", MXFILE))),
        4 => Some(chunk(*b"iTXt", &with(b"mxfile\0\x01\0\0\0", &zlib(MXFILE)))),
        5 => Some(chunk(*b"tEXt", &with(EXCALIDRAW, SCENE))),
        6 => Some(chunk(*b"tEXt", &with(EXCALIDRAW, WRAPPED_SCENE))),
        _ => Some(chunk(*b"tEXt", b"plantuml\0@startuml\n@enduml")),
    }
}

/// A valid 2x2 PNG with an optional source chunk before its image chunk.
fn valid_png(choice: u8) -> Vec<u8> {
    let mut out = SIGNATURE.to_vec();
    out.extend_from_slice(&chunk(*b"IHDR", &[0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0]));
    out.extend_from_slice(&chunk(*b"tEXt", b"Software\0editor"));
    if let Some(source) = source(choice) {
        out.extend_from_slice(&source);
    }
    out.extend_from_slice(&chunk(*b"IDAT", b"pixels"));
    out.extend_from_slice(&chunk(*b"IEND", &[]));
    out
}

/// One change to the bytes of a PNG.
#[derive(Debug, Clone)]
enum Mutation {
    Flip(Index, u8),
    Truncate(Index),
    Insert(Index, Vec<u8>),
    Remove(Index, usize),
}

fn mutation() -> impl Strategy<Value = Mutation> {
    prop_oneof![
        (any::<Index>(), 1..=u8::MAX).prop_map(|(at, mask)| Mutation::Flip(at, mask)),
        any::<Index>().prop_map(Mutation::Truncate),
        (any::<Index>(), prop::collection::vec(any::<u8>(), 1..16))
            .prop_map(|(at, bytes)| Mutation::Insert(at, bytes)),
        (any::<Index>(), 1..16_usize).prop_map(|(at, n)| Mutation::Remove(at, n)),
    ]
}

fn apply(bytes: &mut Vec<u8>, mutation: &Mutation) {
    if bytes.is_empty() {
        return;
    }
    match mutation {
        Mutation::Flip(at, mask) => {
            let i = at.index(bytes.len());
            bytes[i] ^= mask;
        }
        Mutation::Truncate(at) => bytes.truncate(at.index(bytes.len())),
        Mutation::Insert(at, extra) => {
            let i = at.index(bytes.len() + 1);
            bytes.splice(i..i, extra.iter().copied());
        }
        Mutation::Remove(at, n) => {
            let i = at.index(bytes.len());
            bytes.drain(i..(i + n).min(bytes.len()));
        }
    }
}

/// Recompute the CRC of every chunk that fits in `bytes`, so a mutation of a length, type
/// or data byte reaches the checks behind the CRC check.
fn repair_crcs(bytes: &mut [u8]) {
    let mut at = SIGNATURE.len();
    while let Some(header) = bytes.get(at..at + 8) {
        let length = u32::from_be_bytes(header[..4].try_into().unwrap());
        let Some(end) = usize::try_from(length)
            .ok()
            .and_then(|n| at.checked_add(8)?.checked_add(n))
        else {
            return;
        };
        let Some(covered) = bytes.get(at + 4..end) else {
            return;
        };
        let mut crc = Crc::new();
        crc.update(covered);
        let Some(slot) = bytes.get_mut(end..end + 4) else {
            return;
        };
        slot.copy_from_slice(&crc.sum().to_be_bytes());
        at = end + 4;
    }
}

/// `extract_bytes` for draw.io and Excalidraw reports what `sniff_png` found about the
/// structure.
fn agrees(bytes: &[u8]) -> Result<(), TestCaseError> {
    let sniffed = sniff_png(bytes);
    for format in [Format::DrawioPng, Format::ExcalidrawPng] {
        let ex = extract_bytes(format, bytes, 0);
        match sniffed {
            Err(status) => {
                prop_assert_eq!(ex.status, status);
                prop_assert!(ex.fragments.is_empty());
            }
            Ok(Some(found)) if found == format => {
                prop_assert_ne!(ex.status, ExtractionStatus::NoSource);
            }
            Ok(_) => {
                prop_assert_eq!(ex.status, ExtractionStatus::NoSource);
                prop_assert!(ex.fragments.is_empty());
            }
        }
    }
    // Only the absence of a panic matters here: PlantUML has no decoder yet.
    let _ = extract_bytes(Format::PlantUmlPng, bytes, 0);
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(
        std::env::var("PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(256)
    ))]

    #[test]
    fn arbitrary_bytes_never_panic_and_agree(
        signed in any::<bool>(),
        tail in prop::collection::vec(any::<u8>(), 0..512),
    ) {
        let mut bytes = if signed { SIGNATURE.to_vec() } else { Vec::new() };
        bytes.extend_from_slice(&tail);
        agrees(&bytes)?;
    }

    #[test]
    fn mutated_pngs_never_panic_and_agree(
        choice in any::<u8>(),
        mutations in prop::collection::vec(mutation(), 1..4),
        repair in any::<bool>(),
    ) {
        let mut bytes = valid_png(choice);
        for m in &mutations {
            apply(&mut bytes, m);
        }
        if repair {
            repair_crcs(&mut bytes);
        }
        agrees(&bytes)?;
    }

    #[test]
    fn a_valid_png_is_read(choice in any::<u8>()) {
        let bytes = valid_png(choice);
        let sniffed = sniff_png(&bytes);
        prop_assert!(sniffed.is_ok(), "{:?}", sniffed);
        if sniffed == Ok(Some(Format::DrawioPng)) {
            let ex = extract_bytes(Format::DrawioPng, &bytes, 0);
            prop_assert_eq!(ex.status, ExtractionStatus::Ok);
            prop_assert_eq!(ex.fragments.len(), 1);
        }
    }
}
