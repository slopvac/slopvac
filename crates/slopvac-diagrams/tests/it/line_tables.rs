//! The per-line tables the `PlantUML`, Mermaid and draw.io extractors build from decoded
//! text, measured with the `test-counters` table counter rather than timing or RSS. A
//! line-dense source must not cost a table entry per line of the whole input, so the
//! largest table stays within a small constant per input byte. For a PNG the input is the
//! decoded chunk text, since a small zlib stream inflates to a value near the 32 MiB cap.
#![cfg(feature = "test-counters")]
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::io::Write as _;

use flate2::Compression;
use flate2::Crc;
use flate2::write::ZlibEncoder;
use rstest::rstest;
use slopvac_diagrams::{
    Extraction, ExtractionStatus, Format, extract, extract_bytes, take_line_table_bytes,
};

/// Lines in each line-dense source: enough that a table per line dwarfs the bound.
const LINES: usize = 100_000;
/// Table bytes allowed per input byte. A table entry per line costs 8 to 24 bytes for a
/// line of one to five bytes, well above this.
const PER_BYTE: usize = 2;
/// Table bytes allowed whatever the input length.
const FIXED: usize = 4096;

fn plantuml_lines() -> String {
    format!("@startuml\n{}A -> B : kept\n@enduml\n", "\n".repeat(LINES))
}

fn plantuml_blocks() -> String {
    format!(
        "{}@startuml\nA -> B : kept\n@enduml\n",
        "@startuml\n@enduml\n".repeat(LINES / 2)
    )
}

fn mermaid_lines() -> String {
    format!("graph TD\n{}A[kept]\n", "\n".repeat(LINES))
}

fn mermaid_front_matter() -> String {
    format!("---\n{}title: kept\n---\ngraph TD\n", "\n".repeat(LINES))
}

/// A one-cell draw.io file whose HTML label holds `LINES` line breaks before `kept`.
fn drawio_lines() -> String {
    format!(
        "<mxfile><diagram name=\"P\"><mxGraphModel><root><mxCell id=\"2\" value=\"{}kept\" \
         style=\"html=1;\" vertex=\"1\" parent=\"1\"/></root></mxGraphModel></diagram></mxfile>",
        "&#10;".repeat(LINES)
    )
}

/// One chunk with its length and a CRC computed from its type and data.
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

/// A 2x2 RGB PNG whose one `zTXt` chunk holds `value` under `keyword`.
fn png(keyword: &str, value: &str) -> Vec<u8> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(value.as_bytes()).unwrap();
    let mut data = keyword.as_bytes().to_vec();
    data.extend_from_slice(&[0, 0]);
    data.extend_from_slice(&enc.finish().unwrap());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend_from_slice(&chunk(*b"IHDR", &[0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0]));
    out.extend_from_slice(&chunk(*b"zTXt", &data));
    out.extend_from_slice(&chunk(*b"IDAT", b"pixels"));
    out.extend_from_slice(&chunk(*b"IEND", &[]));
    out
}

/// The text of each fragment: its replacement text, else the source bytes it spans.
fn labels(source: &str, ex: &Extraction) -> Vec<String> {
    ex.fragments
        .iter()
        .map(|f| {
            f.text
                .clone()
                .unwrap_or_else(|| source[f.span.clone()].to_string())
        })
        .collect()
}

/// One extraction, which fails the test when the largest line table it built exceeds the
/// bound for `input_len` bytes of decoded text.
fn bounded(input_len: usize, run: impl FnOnce() -> Extraction) -> Extraction {
    let _ = take_line_table_bytes();
    let ex = run();
    let table = take_line_table_bytes();
    let bound = PER_BYTE * input_len + FIXED;
    assert!(
        table <= bound,
        "a line table of {table} bytes for {input_len} input bytes exceeds {bound}"
    );
    ex
}

#[rstest]
#[case::plantuml_lines(Format::PlantUml, plantuml_lines())]
#[case::plantuml_blocks(Format::PlantUml, plantuml_blocks())]
#[case::mermaid_lines(Format::Mermaid, mermaid_lines())]
#[case::mermaid_front_matter(Format::Mermaid, mermaid_front_matter())]
#[case::drawio_lines(Format::Drawio, drawio_lines())]
fn a_line_dense_text_source_builds_no_table_per_line(
    #[case] format: Format,
    #[case] source: String,
) {
    let ex = bounded(source.len(), || extract(format, &source, 0));
    assert_eq!(ex.status, ExtractionStatus::Ok);
    assert_eq!(labels(&source, &ex), ["kept"]);
}

#[rstest]
#[case::plantuml_lines(Format::PlantUmlPng, "plantuml", plantuml_lines())]
#[case::drawio_lines(Format::DrawioPng, "mxfile", drawio_lines())]
fn a_line_dense_png_source_builds_no_table_per_line(
    #[case] format: Format,
    #[case] keyword: &str,
    #[case] source: String,
) {
    let bytes = png(keyword, &source);
    let ex = bounded(source.len(), || extract_bytes(format, &bytes, 0));
    assert_eq!(ex.status, ExtractionStatus::Ok);
    assert_eq!(labels("", &ex), ["kept"]);
}
