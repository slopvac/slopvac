//! Real and derived PNG files from draw.io, Excalidraw and `PlantUML`, read through
//! `sniff_png` and `extract_bytes`. `fixtures/png/README.md` gives the source of each file.
#![allow(clippy::panic, reason = "test code: a panic is a failed test")]

use rstest::rstest;
use slopvac_diagrams::{ExtractionStatus, Format, Role, extract_bytes, sniff_png};

const OCHRE: &[u8] = include_bytes!("../fixtures/png/ochre-chunk.drawio.png");
const SYNTHETIC: &[u8] = include_bytes!("../fixtures/png/synthetic.drawio.png");
const EXCALIDRAW: &[u8] = include_bytes!("../fixtures/png/excalidraw-smiley_embedded_v2.png");
const EXCALIDRAW_UNCOMPRESSED: &[u8] =
    include_bytes!("../fixtures/png/excalidraw-smiley_embedded_v2-uncompressed-derived.png");
const EXCALIDRAW_LEGACY: &[u8] = include_bytes!("../fixtures/png/excalidraw-test_embedded_v1.png");
const PLANTUML_ITXT: &[u8] = include_bytes!("../fixtures/png/plantuml-1.2026.10-itxt-hello.png");
const PLANTUML_ZTXT: &[u8] = include_bytes!("../fixtures/png/plantuml-1.2018.8-ztxt-hello.png");

/// Both draw.io files hold the `mxfile` chunk right after the 2x2 header: its data starts
/// at byte 41, after 8 bytes of signature, 25 of header chunk and 8 of length and type.
const MXFILE_DATA_START: usize = 41;

#[rstest]
#[case::drawio_real_chunk(OCHRE, Format::DrawioPng)]
#[case::drawio_synthetic(SYNTHETIC, Format::DrawioPng)]
#[case::excalidraw(EXCALIDRAW, Format::ExcalidrawPng)]
#[case::excalidraw_uncompressed(EXCALIDRAW_UNCOMPRESSED, Format::ExcalidrawPng)]
#[case::excalidraw_legacy(EXCALIDRAW_LEGACY, Format::ExcalidrawPng)]
#[case::plantuml_itxt(PLANTUML_ITXT, Format::PlantUmlPng)]
#[case::plantuml_ztxt(PLANTUML_ZTXT, Format::PlantUmlPng)]
fn each_fixture_names_its_format(#[case] bytes: &[u8], #[case] want: Format) {
    assert_eq!(sniff_png(bytes), Ok(Some(want)));
}

// Extraction only: `a_drawio_png_lints_each_label_with_its_origin` in the engine's
// tests/binary.rs lints this file and checks each finding's origin.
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

// Extraction only: `a_drawio_png_lints_each_label_with_its_origin` in the engine's
// tests/binary.rs checks the origin of a draw.io PNG finding through `Engine::lint_binary`.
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

/// The `(role, logical, text, span)` of each fragment `extract_bytes` finds with `format`,
/// after checking the status is `Ok` and that no fragment is fixable.
fn fragments_of(
    format: Format,
    bytes: &[u8],
    base: usize,
) -> Vec<(Role, String, Option<String>, std::ops::Range<usize>)> {
    let ex = extract_bytes(format, bytes, base);
    assert_eq!(ex.status, ExtractionStatus::Ok);
    assert_eq!(ex.diagram.as_deref(), Some("excalidraw"));
    assert!(ex.fragments.iter().all(|f| !f.fixable()));
    ex.fragments
        .into_iter()
        .map(|f| (f.role, f.logical, f.text, f.span))
        .collect()
}

/// The smiley scene holds one free text element.
const SMILEY_ID: &str = "excalidraw/text[cNkxk0RfgJPpJRdvC2LDL]";
/// Both smiley files hold the scene chunk after a palette and the image data: its data
/// starts at byte 1,251.
const SMILEY_DATA_START: usize = 1_251;

#[test]
fn the_real_excalidraw_png_extracts_its_text_element() {
    let base = 3;
    // The chunk data is 830 bytes: the keyword, its NUL and the compressed wrapper.
    let span = base + SMILEY_DATA_START..base + SMILEY_DATA_START + 830;
    let want = [(
        Role::Text,
        SMILEY_ID.to_string(),
        Some("\u{1f600}".to_string()),
        span,
    )];
    assert_eq!(fragments_of(Format::ExcalidrawPng, EXCALIDRAW, base), want);
    let sniffed = sniff_png(EXCALIDRAW).unwrap_or_else(|s| panic!("{s:?}"));
    let format = sniffed.unwrap_or_else(|| panic!("no source found"));
    assert_eq!(fragments_of(format, EXCALIDRAW, base), want);
}

#[test]
fn the_uncompressed_excalidraw_png_gives_the_same_fragments() {
    let got = fragments_of(Format::ExcalidrawPng, EXCALIDRAW_UNCOMPRESSED, 0);
    // Only the span differs: this chunk holds 1,154 bytes of data.
    let span = SMILEY_DATA_START..SMILEY_DATA_START + 1_154;
    let want = fragments_of(Format::ExcalidrawPng, EXCALIDRAW, 0)
        .into_iter()
        .map(|(role, logical, text, _)| (role, logical, text, span.clone()))
        .collect::<Vec<_>>();
    assert_eq!(got, want);
}

#[test]
fn the_legacy_excalidraw_png_extracts_its_text_element() {
    // The chunk data starts at byte 814 and holds 938 bytes: the keyword, its NUL and a bare
    // scene.
    assert_eq!(
        fragments_of(Format::ExcalidrawPng, EXCALIDRAW_LEGACY, 0),
        [(
            Role::Text,
            "excalidraw/text[tZmQpkG2BVvK3qOMbpuWz]".to_string(),
            Some("test".to_string()),
            814..814 + 938,
        )]
    );
}

/// The `(role, logical, text, span)` of each fragment of a `PlantUML` PNG, after checking the
/// status, the diagram type and that no fragment is fixable.
fn plantuml_fragments(
    bytes: &[u8],
    format: Format,
    base: usize,
) -> Vec<(Role, String, Option<String>, std::ops::Range<usize>)> {
    let ex = extract_bytes(format, bytes, base);
    assert_eq!(ex.status, ExtractionStatus::Ok);
    assert_eq!(ex.diagram.as_deref(), Some("plantuml.sequence"));
    assert!(ex.fragments.iter().all(|f| !f.fixable()));
    ex.fragments
        .into_iter()
        .map(|f| (f.role, f.logical, f.text, f.span))
        .collect()
}

/// Both files hold `Alice -> Bob : Hello there` and `note right: A note`. The 1.2026.10
/// file keeps its `iTXt` chunk data at bytes 467 to 557, after a `copyleft` chunk. The
/// 1.2018.8 file keeps its `zTXt` chunk data at bytes 94 to 365, and its source has CRLF
/// line ends.
#[rstest]
#[case::itxt(PLANTUML_ITXT, 467..557)]
#[case::ztxt(PLANTUML_ZTXT, 94..365)]
fn each_real_plantuml_png_extracts_its_message_and_note(
    #[case] bytes: &[u8],
    #[case] data: std::ops::Range<usize>,
) {
    let base = 5;
    let span = base + data.start..base + data.end;
    let want = [
        (
            Role::Message,
            "plantuml.sequence/message[Alice -> Bob]".to_string(),
            Some("Hello there".to_string()),
            span.clone(),
        ),
        (
            Role::Note,
            "plantuml.sequence/note[note]".to_string(),
            Some("A note".to_string()),
            span,
        ),
    ];
    assert_eq!(plantuml_fragments(bytes, Format::PlantUmlPng, base), want);
    let sniffed = sniff_png(bytes).unwrap_or_else(|s| panic!("{s:?}"));
    let format = sniffed.unwrap_or_else(|| panic!("no source found"));
    assert_eq!(plantuml_fragments(bytes, format, base), want);
}
