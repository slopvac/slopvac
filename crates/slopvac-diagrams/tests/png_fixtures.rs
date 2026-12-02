//! Real and derived PNG files from draw.io, Excalidraw and `PlantUML`, read through
//! `sniff_png` and `extract_bytes`. `fixtures/png/README.md` gives the source of each file.
#![allow(clippy::panic, reason = "test code: a panic is a failed test")]

use rstest::rstest;
use slopvac_diagrams::{ExtractionStatus, Format, Role, extract_bytes, sniff_png};

const OCHRE: &[u8] = include_bytes!("fixtures/png/ochre-chunk.drawio.png");
const SYNTHETIC: &[u8] = include_bytes!("fixtures/png/synthetic.drawio.png");
const EXCALIDRAW: &[u8] = include_bytes!("fixtures/png/excalidraw-smiley_embedded_v2.png");
const PLANTUML_ITXT: &[u8] = include_bytes!("fixtures/png/plantuml-1.2026.10-itxt-hello.png");
const PLANTUML_ZTXT: &[u8] = include_bytes!("fixtures/png/plantuml-1.2018.8-ztxt-hello.png");

/// Both draw.io files hold the `mxfile` chunk right after the 2x2 header: its data starts
/// at byte 41, after 8 bytes of signature, 25 of header chunk and 8 of length and type.
const MXFILE_DATA_START: usize = 41;

#[rstest]
#[case::drawio_real_chunk(OCHRE, Format::DrawioPng)]
#[case::drawio_synthetic(SYNTHETIC, Format::DrawioPng)]
#[case::excalidraw(EXCALIDRAW, Format::ExcalidrawPng)]
#[case::plantuml_itxt(PLANTUML_ITXT, Format::PlantUmlPng)]
#[case::plantuml_ztxt(PLANTUML_ZTXT, Format::PlantUmlPng)]
fn each_fixture_names_its_format(#[case] bytes: &[u8], #[case] want: Format) {
    assert_eq!(sniff_png(bytes), Ok(Some(want)));
}

// STUB(slopvac-8l4.20.diagram-png-extractors.implement.1): asserts extraction only; the engine-level Finding.origin check lands when Engine::lint_binary exists.
#[test]
fn the_synthetic_drawio_png_extracts_its_three_labels() {
    let base = 7;
    let ex = extract_bytes(Format::DrawioPng, SYNTHETIC, base);
    assert_eq!(ex.status, ExtractionStatus::Ok);
    let got: Vec<_> = ex
        .fragments
        .iter()
        .map(|f| (f.role, f.logical.as_str(), f.text.as_deref()))
        .collect();
    assert_eq!(
        got,
        [
            (Role::Node, "drawio/Page-1/node[2]", Some("Alice")),
            (Role::Node, "drawio/Page-1/node[3]", Some("Bob & Co")),
            (Role::Edge, "drawio/Page-1/edge[4]", Some("hello")),
        ]
    );
    // The chunk data is 976 bytes: the keyword, its NUL and the percent-encoded file.
    let span = base + MXFILE_DATA_START..base + MXFILE_DATA_START + 976;
    for f in &ex.fragments {
        assert_eq!(f.span, span, "{}", f.logical);
        assert!(!f.fixable(), "{}", f.logical);
    }
}

// STUB(slopvac-8l4.20.diagram-png-extractors.implement.1): asserts extraction only; the engine-level Finding.origin check lands when Engine::lint_binary exists.
#[test]
fn the_real_drawio_chunk_extracts_its_compressed_page() {
    let ex = extract_bytes(Format::DrawioPng, OCHRE, 0);
    assert_eq!(ex.status, ExtractionStatus::Ok);
    // The chunk data is 15,514 bytes; its one page is compressed inside the chunk.
    let span = MXFILE_DATA_START..MXFILE_DATA_START + 15_514;
    for f in &ex.fragments {
        assert_eq!(f.span, span, "{}", f.logical);
        assert!(
            f.logical.starts_with("drawio/From Ochre to Online/"),
            "{}",
            f.logical
        );
    }
    let texts: Vec<_> = ex
        .fragments
        .iter()
        .filter_map(|f| f.text.as_deref())
        .collect();
    assert_eq!(
        texts.first(),
        Some(&"500,000 YEARS OF INFORMATION TRANSFER")
    );
    assert!(texts.contains(&"From Ochre Lines to Diagrams"), "{texts:?}");
}
