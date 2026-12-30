//! The PNG chunk walker, seen through `sniff_png`: which source a PNG names and which
//! structural failures and caps refuse it. The draw.io, Excalidraw and `PlantUML` PNG
//! extractors, seen through `extract_bytes`: how each decodes its source chunk and which
//! decode failures refuse it.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fmt::Write as _;
use std::io::Write as _;

use flate2::Compression;
use flate2::Crc;
use flate2::write::ZlibEncoder;
use rstest::rstest;
use slopvac_diagrams::{ExtractionStatus, Format, Role, extract_bytes, sniff_png};

const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const MIB: usize = 1024 * 1024;
/// `encodeURIComponent` of a one-page file whose one cell reads `In a PNG`.
const MXFILE: &[u8] = b"%3Cmxfile%3E%3Cdiagram%20name%3D%22P%22%3E%3CmxGraphModel%3E%3Croot%3E%3CmxCell%20id%3D%222%22%20value%3D%22In%20a%20PNG%22%20vertex%3D%221%22%20parent%3D%221%22%2F%3E%3C%2Froot%3E%3C%2FmxGraphModel%3E%3C%2Fdiagram%3E%3C%2Fmxfile%3E";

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

/// A 2x2 RGB header chunk.
fn ihdr() -> Vec<u8> {
    chunk(*b"IHDR", &[0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0])
}

fn iend() -> Vec<u8> {
    chunk(*b"IEND", &[])
}

fn idat() -> Vec<u8> {
    chunk(*b"IDAT", b"pixels")
}

/// The signature, then the chunks as given.
fn raw(chunks: &[Vec<u8>]) -> Vec<u8> {
    let mut out = SIGNATURE.to_vec();
    for c in chunks {
        out.extend_from_slice(c);
    }
    out
}

/// A PNG of a header, the given chunks, an image chunk and an end chunk.
fn png(chunks: &[Vec<u8>]) -> Vec<u8> {
    let mut all = vec![ihdr()];
    all.extend_from_slice(chunks);
    all.push(idat());
    all.push(iend());
    raw(&all)
}

fn zlib(bytes: &[u8]) -> Vec<u8> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(bytes).unwrap();
    enc.finish().unwrap()
}

fn text(keyword: &str, value: &[u8]) -> Vec<u8> {
    let mut data = keyword.as_bytes().to_vec();
    data.push(0);
    data.extend_from_slice(value);
    chunk(*b"tEXt", &data)
}

fn ztxt(keyword: &str, method: u8, stream: &[u8]) -> Vec<u8> {
    let mut data = keyword.as_bytes().to_vec();
    data.extend_from_slice(&[0, method]);
    data.extend_from_slice(stream);
    chunk(*b"zTXt", &data)
}

fn itxt(keyword: &str, flag: u8, method: u8, value: &[u8]) -> Vec<u8> {
    let mut data = keyword.as_bytes().to_vec();
    data.extend_from_slice(&[0, flag, method]);
    data.extend_from_slice(b"en\0\0");
    data.extend_from_slice(value);
    chunk(*b"iTXt", &data)
}

fn malformed(reason: &'static str) -> Result<Option<Format>, ExtractionStatus> {
    Err(ExtractionStatus::Malformed(reason))
}

fn budget_of(result: Result<Option<Format>, ExtractionStatus>) -> (&'static str, u64) {
    match result {
        Err(ExtractionStatus::BudgetExhausted(hit)) => (hit.cap, hit.limit),
        other => panic!("expected a budget status, got {other:?}"),
    }
}

#[rstest]
#[case::text_mxfile(text("mxfile", b"%3Cmxfile%2F%3E"), Format::DrawioPng)]
#[case::ztxt_mxfile(ztxt("mxfile", 0, &zlib(b"%3Cmxfile%2F%3E")), Format::DrawioPng)]
#[case::itxt_mxfile(itxt("mxfile", 0, 0, b"%3Cmxfile%2F%3E"), Format::DrawioPng)]
#[case::itxt_zlib_mxfile(itxt("mxfile", 1, 0, &zlib(b"%3Cmxfile%2F%3E")), Format::DrawioPng)]
#[case::excalidraw(
    text("application/vnd.excalidraw+json", b"{\"version\":\"1\"}"),
    Format::ExcalidrawPng
)]
#[case::text_plantuml(text("plantuml", b"@startuml\n@enduml"), Format::PlantUmlPng)]
#[case::ztxt_plantuml(ztxt("plantuml", 0, &zlib(b"@startuml\n@enduml")), Format::PlantUmlPng)]
#[case::itxt_plantuml(itxt("plantuml", 1, 0, &zlib(b"@startuml\n@enduml")), Format::PlantUmlPng)]
#[case::itxt_uncompressed_unused_method(
    itxt("mxfile", 0, 8, b"%3Cmxfile%2F%3E"),
    Format::DrawioPng
)]
fn a_source_keyword_names_its_format(#[case] source: Vec<u8>, #[case] want: Format) {
    let bytes = png(&[
        text("copyleft", b"Generated"),
        source,
        chunk(*b"IDAT", b"x"),
    ]);
    assert_eq!(sniff_png(&bytes), Ok(Some(want)));
}

#[rstest]
#[case::no_text(png(&[chunk(*b"IDAT", b"pixels")]))]
#[case::other_keywords(png(&[text("Software", b"an editor"), text("copyleft", b"Generated")]))]
#[case::other_compressed_keyword(png(&[ztxt("Comment", 0, &zlib(b"hello"))]))]
#[case::excalidraw_keyword_in_itxt(png(&[itxt("application/vnd.excalidraw+json", 0, 0, b"{}")]))]
fn a_valid_png_without_a_source_names_none(#[case] bytes: Vec<u8>) {
    assert_eq!(sniff_png(&bytes), Ok(None));
}

#[test]
fn a_compressed_source_is_not_inflated_by_the_sniff() {
    let corrupt = ztxt("mxfile", 0, b"not a zlib stream");
    assert_eq!(sniff_png(&png(&[corrupt])), Ok(Some(Format::DrawioPng)));
}

#[test]
fn input_without_the_signature_is_malformed() {
    assert_eq!(sniff_png(b"not a png"), malformed("not a PNG file"));
    assert_eq!(sniff_png(b""), malformed("not a PNG file"));
    let mut late = b" ".to_vec();
    late.extend_from_slice(&png(&[]));
    assert_eq!(sniff_png(&late), malformed("not a PNG file"));
}

/// Flip one bit of the CRC of the chunk at `index` (0 is the header).
fn break_crc(chunks: &mut [Vec<u8>], index: usize) {
    let last = chunks[index].last_mut().unwrap();
    *last ^= 1;
}

#[rstest]
#[case::header(0)]
#[case::before_the_source(1)]
#[case::the_source(2)]
#[case::after_the_source(3)]
#[case::end(4)]
fn a_bad_crc_anywhere_is_malformed(#[case] index: usize) {
    let mut chunks = vec![
        ihdr(),
        text("Software", b"editor"),
        text("mxfile", b"%3Cmxfile%2F%3E"),
        chunk(*b"IDAT", b"pixels"),
        iend(),
    ];
    break_crc(&mut chunks, index);
    assert_eq!(
        sniff_png(&raw(&chunks)),
        malformed("PNG chunk checksum mismatch")
    );
}

#[test]
fn a_bad_crc_in_the_data_is_malformed() {
    let mut source = text("mxfile", b"%3Cmxfile%2F%3E");
    source[10] ^= 0x20;
    assert_eq!(
        sniff_png(&png(&[source])),
        malformed("PNG chunk checksum mismatch")
    );
}

/// The source chunk is 34 bytes: 4 of length, 4 of type, 22 of data and 4 of CRC.
#[rstest]
#[case::in_the_length(2)]
#[case::in_the_type(6)]
#[case::in_the_data(14)]
#[case::in_the_crc(32)]
fn a_truncated_chunk_is_malformed(#[case] keep: usize) {
    let source = text("mxfile", b"%3Cmxfile%2F%3E");
    assert_eq!(source.len(), 34);
    let mut bytes = raw(&[ihdr()]);
    bytes.extend_from_slice(&source[..keep]);
    assert_eq!(sniff_png(&bytes), malformed("truncated PNG chunk"));
}

#[test]
fn a_length_over_two_to_the_31_is_malformed() {
    let mut bytes = raw(&[ihdr()]);
    bytes.extend_from_slice(&0x8000_0000_u32.to_be_bytes());
    bytes.extend_from_slice(b"tEXt");
    bytes.extend_from_slice(b"mxfile\0abc");
    assert_eq!(
        sniff_png(&bytes),
        malformed("PNG chunk length out of range")
    );
}

#[test]
fn a_png_without_an_end_chunk_is_malformed() {
    let bytes = raw(&[ihdr(), text("mxfile", b"%3Cmxfile%2F%3E")]);
    assert_eq!(sniff_png(&bytes), malformed("PNG has no end chunk"));
    assert_eq!(sniff_png(SIGNATURE), malformed("PNG has no end chunk"));
}

#[test]
fn bytes_after_the_end_chunk_are_ignored() {
    let mut bytes = png(&[text("mxfile", b"%3Cmxfile%2F%3E")]);
    bytes.extend_from_slice(b"trailing garbage that is no chunk");
    assert_eq!(sniff_png(&bytes), Ok(Some(Format::DrawioPng)));
    let mut second = png(&[text("mxfile", b"%3Cmxfile%2F%3E")]);
    second.extend_from_slice(&text("plantuml", b"@startuml"));
    assert_eq!(sniff_png(&second), Ok(Some(Format::DrawioPng)));
}

#[rstest]
#[case::no_header(raw(&[idat(), iend()]), "invalid PNG header chunk")]
#[case::header_after_another_chunk(
    raw(&[text("Software", b"editor"), ihdr(), idat(), iend()]),
    "invalid PNG header chunk"
)]
#[case::short_header(
    raw(&[chunk(*b"IHDR", &[0; 12]), idat(), iend()]),
    "invalid PNG header chunk"
)]
#[case::long_header(
    raw(&[chunk(*b"IHDR", &[0; 14]), idat(), iend()]),
    "invalid PNG header chunk"
)]
#[case::second_header(raw(&[ihdr(), idat(), ihdr(), iend()]), "invalid PNG header chunk")]
#[case::header_then_end(raw(&[ihdr(), iend()]), "PNG has no image data")]
#[case::no_image(
    raw(&[ihdr(), text("mxfile", b"%3Cmxfile%2F%3E"), iend()]),
    "PNG has no image data"
)]
#[case::end_with_data(
    raw(&[ihdr(), idat(), chunk(*b"IEND", b"x")]),
    "PNG end chunk has data"
)]
fn a_png_without_its_header_image_or_empty_end_is_malformed(
    #[case] bytes: Vec<u8>,
    #[case] reason: &'static str,
) {
    assert_eq!(sniff_png(&bytes), malformed(reason));
}

#[rstest]
#[case::text_between(raw(&[ihdr(), idat(), text("Software", b"editor"), idat(), iend()]))]
#[case::source_between(raw(&[ihdr(), idat(), text("mxfile", MXFILE), idat(), iend()]))]
#[case::after_ancillary_chunks(raw(&[
    ihdr(),
    text("mxfile", MXFILE),
    idat(),
    idat(),
    chunk(*b"teST", &[]),
    text("Software", b"editor"),
    idat(),
    iend(),
]))]
fn an_image_chunk_after_the_image_data_ended_is_malformed(#[case] bytes: Vec<u8>) {
    let want = "PNG image data is not consecutive";
    assert_eq!(sniff_png(&bytes), malformed(want));
    let ex = drawio(&bytes, 0);
    assert_eq!(ex.status, ExtractionStatus::Malformed(want));
    assert_eq!(ex.fragments, []);
}

#[test]
fn consecutive_image_chunks_are_one_image() {
    let bytes = raw(&[
        ihdr(),
        text("mxfile", MXFILE),
        idat(),
        idat(),
        idat(),
        text("Software", b"editor"),
        iend(),
    ]);
    assert_eq!(sniff_png(&bytes), Ok(Some(Format::DrawioPng)));
    let ex = drawio(&bytes, 0);
    assert_eq!(ex.status, ExtractionStatus::Ok);
    assert_eq!(ex.fragments.len(), 1);
}

#[rstest]
#[case::same_keyword(text("mxfile", b"a"), text("mxfile", b"b"))]
#[case::same_keyword_other_type(text("mxfile", b"a"), ztxt("mxfile", 0, &zlib(b"b")))]
#[case::different_keywords(text("mxfile", b"a"), itxt("plantuml", 0, 0, b"@startuml"))]
#[case::excalidraw_and_plantuml(
    text("application/vnd.excalidraw+json", b"{}"),
    text("plantuml", b"@startuml")
)]
fn two_source_chunks_are_malformed(#[case] first: Vec<u8>, #[case] second: Vec<u8>) {
    let bytes = png(&[first, chunk(*b"IDAT", b"pixels"), second]);
    assert_eq!(sniff_png(&bytes), malformed("more than one diagram source"));
}

#[rstest]
#[case::empty(chunk(*b"tEXt", b"\0value"))]
#[case::eighty_bytes(text(&"k".repeat(80), b"value"))]
#[case::no_terminator(chunk(*b"tEXt", b"mxfile"))]
#[case::empty_in_ztxt(chunk(*b"zTXt", b"\0\0x"))]
#[case::empty_in_itxt(chunk(*b"iTXt", b"\0\0\0\0\0x"))]
fn a_bad_keyword_is_malformed(#[case] bad: Vec<u8>) {
    assert_eq!(
        sniff_png(&png(&[bad])),
        malformed("invalid PNG text keyword")
    );
}

#[test]
fn a_keyword_of_79_bytes_is_valid() {
    let bytes = png(&[text(&"k".repeat(79), b"value")]);
    assert_eq!(sniff_png(&bytes), Ok(None));
}

#[rstest]
#[case::ztxt_method(ztxt("mxfile", 1, &zlib(b"x")))]
#[case::ztxt_no_method(chunk(*b"zTXt", b"mxfile\0"))]
#[case::itxt_method(itxt("mxfile", 1, 8, &zlib(b"x")))]
#[case::itxt_flag(itxt("mxfile", 2, 0, b"x"))]
#[case::other_keyword(ztxt("Comment", 3, b"x"))]
fn an_unknown_compression_is_malformed(#[case] bad: Vec<u8>) {
    assert_eq!(
        sniff_png(&png(&[bad])),
        malformed("unknown PNG text compression")
    );
}

#[rstest]
#[case::no_flags(chunk(*b"iTXt", b"mxfile\0"))]
#[case::no_language_end(chunk(*b"iTXt", b"mxfile\0\x00\x00en"))]
#[case::no_translated_end(chunk(*b"iTXt", b"mxfile\0\x00\x00en\0keyword"))]
fn an_itxt_without_its_fields_is_malformed(#[case] bad: Vec<u8>) {
    assert_eq!(sniff_png(&png(&[bad])), malformed("invalid PNG text chunk"));
}

/// A PNG of exactly `total` chunks, header, image and end included.
fn with_chunks(total: usize) -> Vec<u8> {
    let filler = chunk(*b"teST", &[]);
    png(&vec![filler; total - 3])
}

#[test]
fn ten_thousand_chunks_pass_and_one_more_is_a_budget_hit() {
    assert_eq!(sniff_png(&with_chunks(10_000)), Ok(None));
    assert_eq!(
        budget_of(sniff_png(&with_chunks(10_001))),
        ("png-chunks", 10_000)
    );
}

#[test]
fn a_flood_of_chunks_stops_at_the_cap() {
    let mut bytes = with_chunks(100_000);
    // A chunk past the cap is never read: a bad CRC there does not change the result.
    let last_before_the_end = bytes.len() - 12 - 4;
    bytes[last_before_the_end] ^= 1;
    assert_eq!(budget_of(sniff_png(&bytes)), ("png-chunks", 10_000));
}

#[test]
fn a_text_chunk_of_16_mib_passes_and_one_byte_more_is_a_budget_hit() {
    let fill = |len: usize| {
        let mut data = b"Comment\0".to_vec();
        data.resize(len, b'a');
        png(&[chunk(*b"tEXt", &data)])
    };
    assert_eq!(sniff_png(&fill(16 * MIB)), Ok(None));
    assert_eq!(
        budget_of(sniff_png(&fill(16 * MIB + 1))),
        ("png-chunk", 16 * 1024 * 1024)
    );
}

#[test]
fn a_large_image_chunk_is_not_a_text_chunk() {
    let bytes = png(&[chunk(*b"IDAT", &vec![0; 16 * MIB + 1])]);
    assert_eq!(sniff_png(&bytes), Ok(None));
}

fn drawio(bytes: &[u8], base: usize) -> slopvac_diagrams::Extraction {
    extract_bytes(Format::DrawioPng, bytes, base)
}

/// The data of the first chunk after the header starts at byte 41: 8 bytes of signature,
/// 25 of header chunk and 8 of length and type.
const FIRST_DATA: usize = 41;

#[rstest]
#[case::text(text("mxfile", MXFILE))]
#[case::ztxt(ztxt("mxfile", 0, &zlib(MXFILE)))]
#[case::itxt(itxt("mxfile", 0, 0, MXFILE))]
#[case::itxt_compressed(itxt("mxfile", 1, 0, &zlib(MXFILE)))]
#[case::itxt_uncompressed_unused_method(itxt("mxfile", 0, 8, MXFILE))]
fn each_text_chunk_type_carries_a_drawio_file(#[case] source: Vec<u8>) {
    let data_len = source.len() - 12;
    let ex = drawio(&png(&[source, chunk(*b"IDAT", b"pixels")]), 100);
    assert_eq!(ex.status, ExtractionStatus::Ok);
    assert_eq!(ex.fragments.len(), 1);
    let f = &ex.fragments[0];
    assert_eq!(f.text.as_deref(), Some("In a PNG"));
    assert_eq!(f.span, 100 + FIRST_DATA..100 + FIRST_DATA + data_len);
    assert_eq!(f.logical, "drawio/P/node[2]");
    assert!(!f.fixable());
}

#[test]
fn text_chunk_bytes_read_as_latin_1() {
    let value = b"%3CmxGraphModel%3E%3Croot%3E%3CmxCell%20id%3D%22a%22%20value%3D%22caf\xe9%22%20vertex%3D%221%22%2F%3E%3C%2Froot%3E%3C%2FmxGraphModel%3E";
    let ex = drawio(&png(&[text("mxfile", value)]), 0);
    assert_eq!(ex.status, ExtractionStatus::Ok);
    assert_eq!(ex.fragments[0].text.as_deref(), Some("caf\u{e9}"));
}

#[test]
fn a_drawio_file_without_labels_is_ok_and_empty() {
    let ex = drawio(&png(&[text("mxfile", b"%3Cmxfile%2F%3E")]), 0);
    assert_eq!(ex.status, ExtractionStatus::Ok);
    assert_eq!(ex.fragments, []);
    assert_eq!(ex.diagram.as_deref(), Some("drawio"));
}

#[rstest]
#[case::no_text(png(&[chunk(*b"IDAT", b"pixels")]))]
#[case::other_keywords(png(&[text("Software", b"an editor")]))]
#[case::another_format(png(&[text("plantuml", b"@startuml\n@enduml")]))]
fn a_valid_png_without_an_mxfile_has_no_source(#[case] bytes: Vec<u8>) {
    let ex = drawio(&bytes, 0);
    assert_eq!(ex.status, ExtractionStatus::NoSource);
    assert_eq!(ex.status.reason(), Some("no diagram source"));
    assert!(ex.status.is_failure());
    assert_eq!(ex.fragments, []);
}

#[rstest]
#[case::percent(text("mxfile", b"%3Cmxfile%zz"), "invalid percent encoding")]
#[case::percent_cut(text("mxfile", b"%3Cmxfile%3"), "invalid percent encoding")]
#[case::xml(text("mxfile", b"%3Cmxfile"), "invalid XML")]
#[case::zlib(ztxt("mxfile", 0, b"not a zlib stream"), "invalid compressed PNG text")]
#[case::zlib_cut(
    ztxt("mxfile", 0, &zlib(MXFILE)[..20]),
    "invalid compressed PNG text"
)]
#[case::itxt_utf8(
    itxt("mxfile", 0, 0, b"%3Cmxfile%2F%3E\xff"),
    "input is not valid UTF-8"
)]
#[case::ztxt_trailing_bytes(
    ztxt("mxfile", 0, &[zlib(MXFILE), b"trailing".to_vec()].concat()),
    "invalid compressed PNG text"
)]
#[case::ztxt_second_stream(
    ztxt("mxfile", 0, &[zlib(MXFILE), zlib(MXFILE)].concat()),
    "invalid compressed PNG text"
)]
#[case::itxt_trailing_bytes(
    itxt("mxfile", 1, 0, &[zlib(MXFILE), b"trailing".to_vec()].concat()),
    "invalid compressed PNG text"
)]
fn a_corrupt_payload_is_malformed(#[case] source: Vec<u8>, #[case] reason: &'static str) {
    let ex = drawio(&png(&[source]), 0);
    assert_eq!(ex.status, ExtractionStatus::Malformed(reason));
    assert_eq!(ex.fragments, []);
}

/// `encodeURIComponent` of `xml`, the way draw.io stores it in a text chunk.
fn percent(xml: &str) -> Vec<u8> {
    xml.bytes()
        .flat_map(|b| {
            if b.is_ascii_alphanumeric() {
                vec![b]
            } else {
                format!("%{b:02X}").into_bytes()
            }
        })
        .collect()
}

/// One page whose only label is the internal entity `&e;`, declared as `Expanded`.
const ENTITY_FILE: &str = "<!DOCTYPE mxfile [<!ENTITY e \"Expanded\">]><mxfile><diagram name=\"P\"><mxGraphModel><root><mxCell id=\"2\" value=\"&e;\" vertex=\"1\"/></root></mxGraphModel></diagram></mxfile>";
/// The page of `ENTITY_FILE`, with an external identifier before the internal subset.
const EXTERNAL_ENTITY_FILE: &str = "<!DOCTYPE mxfile SYSTEM \"mxfile.dtd\" [<!ENTITY e \"Expanded\">]><mxfile><diagram name=\"P\"><mxGraphModel><root><mxCell id=\"2\" value=\"&e;\" vertex=\"1\"/></root></mxGraphModel></diagram></mxfile>";
/// A DOCTYPE that declares nothing, before a page whose one label is `Kept`.
const DOCTYPE_FILE: &str = "<!DOCTYPE mxfile><mxfile><diagram name=\"P\"><mxGraphModel><root><mxCell id=\"2\" value=\"Kept\" vertex=\"1\"/></root></mxGraphModel></diagram></mxfile>";
/// A DOCTYPE with only an external identifier, before the page of `DOCTYPE_FILE`.
const EXTERNAL_DOCTYPE_FILE: &str = "<?xml version=\"1.0\"?>\n<!DOCTYPE mxfile PUBLIC \"-//X//DTD mxfile//EN\" \"http://192.0.2.1/mxfile[1].dtd\">\n<mxfile><diagram name=\"P\"><mxGraphModel><root><mxCell id=\"2\" value=\"Kept\" vertex=\"1\"/></root></mxGraphModel></diagram></mxfile>";

#[rstest]
#[case::text_entity(text("mxfile", &percent(ENTITY_FILE)))]
#[case::text_external_entity(text("mxfile", &percent(EXTERNAL_ENTITY_FILE)))]
#[case::ztxt_entity(ztxt("mxfile", 0, &zlib(&percent(ENTITY_FILE))))]
#[case::ztxt_external_entity(ztxt("mxfile", 0, &zlib(&percent(EXTERNAL_ENTITY_FILE))))]
#[case::itxt_entity(itxt("mxfile", 0, 0, &percent(ENTITY_FILE)))]
#[case::itxt_compressed_entity(itxt("mxfile", 1, 0, &zlib(&percent(ENTITY_FILE))))]
#[case::itxt_compressed_external_entity(itxt("mxfile", 1, 0, &zlib(&percent(EXTERNAL_ENTITY_FILE))))]
fn an_mxfile_with_an_internal_subset_is_refused(#[case] source: Vec<u8>) {
    let ex = drawio(&png(&[source]), 0);
    assert_eq!(ex.status, ExtractionStatus::Malformed("invalid XML"));
    assert_eq!(ex.fragments, []);
}

#[rstest]
#[case::text_bare(text("mxfile", &percent(DOCTYPE_FILE)))]
#[case::text_external(text("mxfile", &percent(EXTERNAL_DOCTYPE_FILE)))]
#[case::ztxt_external(ztxt("mxfile", 0, &zlib(&percent(EXTERNAL_DOCTYPE_FILE))))]
#[case::itxt_compressed_external(itxt("mxfile", 1, 0, &zlib(&percent(EXTERNAL_DOCTYPE_FILE))))]
fn an_mxfile_with_a_doctype_without_an_internal_subset_is_read(#[case] source: Vec<u8>) {
    let ex = drawio(&png(&[source]), 0);
    assert_eq!(ex.status, ExtractionStatus::Ok);
    let texts: Vec<_> = ex.fragments.iter().map(|f| f.text.as_deref()).collect();
    assert_eq!(texts, [Some("Kept")]);
}

fn idat_with_bad_crc() -> Vec<u8> {
    let mut idat = chunk(*b"IDAT", b"pixels");
    *idat.last_mut().unwrap() ^= 1;
    idat
}

/// A whole `mxfile` chunk, then an image chunk cut inside its data.
fn truncated_after_the_source() -> Vec<u8> {
    let mut bytes = raw(&[ihdr(), text("mxfile", MXFILE)]);
    bytes.extend_from_slice(&chunk(*b"IDAT", b"pixels")[..10]);
    bytes
}

/// A PNG of exactly `total` chunks whose second chunk is the `mxfile` source.
fn with_chunks_and_source(total: usize) -> Vec<u8> {
    let mut chunks = vec![text("mxfile", MXFILE)];
    chunks.extend(std::iter::repeat_n(chunk(*b"teST", &[]), total - 4));
    png(&chunks)
}

/// An `mxfile` chunk one byte over the 16 MiB text chunk cap.
fn oversized_source() -> Vec<u8> {
    let mut data = b"mxfile\0".to_vec();
    data.extend_from_slice(MXFILE);
    data.resize(16 * MIB + 1, b' ');
    png(&[chunk(*b"tEXt", &data)])
}

#[rstest]
#[case::signature(b"not a png".to_vec())]
#[case::crc_before_the_source(png(&[idat_with_bad_crc(), text("mxfile", MXFILE)]))]
#[case::crc_after_the_source(png(&[text("mxfile", MXFILE), idat_with_bad_crc()]))]
#[case::truncated(truncated_after_the_source())]
#[case::no_end(raw(&[ihdr(), text("mxfile", MXFILE)]))]
#[case::two_sources(png(&[text("mxfile", MXFILE), text("mxfile", MXFILE)]))]
#[case::keyword(png(&[text("mxfile", MXFILE), chunk(*b"tEXt", b"\0x")]))]
#[case::chunk_count(with_chunks_and_source(10_001))]
#[case::oversized_source(oversized_source())]
#[case::no_header(raw(&[text("mxfile", MXFILE), idat(), iend()]))]
#[case::no_image(raw(&[ihdr(), text("mxfile", MXFILE), iend()]))]
#[case::end_with_data(raw(&[ihdr(), text("mxfile", MXFILE), idat(), chunk(*b"IEND", b"x")]))]
fn extraction_reports_what_the_sniff_reports(#[case] bytes: Vec<u8>) {
    let sniffed = sniff_png(&bytes).unwrap_err();
    let ex = drawio(&bytes, 0);
    assert_eq!(ex.status, sniffed);
    assert_eq!(ex.fragments, []);
}

#[test]
fn a_text_bomb_stops_at_the_inflation_cap() {
    let bomb = ztxt("mxfile", 0, &zlib(&vec![b'a'; 32 * MIB + 1]));
    assert!(bomb.len() < 256 * 1024, "the bomb is {} bytes", bomb.len());
    let ex = drawio(&png(&[bomb]), 0);
    match ex.status {
        ExtractionStatus::BudgetExhausted(hit) => {
            assert_eq!((hit.cap, hit.limit), ("png-inflated", 32 * 1024 * 1024));
        }
        other => panic!("expected a budget status, got {other:?}"),
    }
    assert_eq!(ex.fragments, []);
}

#[test]
fn a_binary_format_given_as_text_needs_byte_input() {
    for binary in [Format::ExcalidrawPng, Format::PlantUmlPng] {
        assert_eq!(
            slopvac_diagrams::extract(binary, "\u{89}PNG", 0).status,
            ExtractionStatus::Unsupported("binary format needs byte input")
        );
    }
}

const EXCALIDRAW: &str = "application/vnd.excalidraw+json";
/// A scene with one free text element that reads `Hello`.
const SCENE: &[u8] =
    br#"{"type":"excalidraw","version":2,"elements":[{"type":"text","id":"t1","text":"Hello"}]}"#;

/// A JSON string of `bytes` as Excalidraw writes it: one character per byte, with the quote,
/// the backslash and the control bytes escaped, so bytes 0x80 to 0xFF stay raw Latin-1.
fn bstring(bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![b'"'];
    for &b in bytes {
        match b {
            b'"' | b'\\' => out.extend_from_slice(&[b'\\', b]),
            0..=0x1f => out.extend_from_slice(format!("\\u{b:04x}").as_bytes()),
            _ => out.push(b),
        }
    }
    out.push(b'"');
    out
}

/// A version 2 wrapper with the given fields before `encoded`.
fn wrapper(fields: &str, encoded: &[u8]) -> Vec<u8> {
    let mut out = format!(r#"{{"version":"1",{fields},"encoded":"#).into_bytes();
    out.extend_from_slice(&bstring(encoded));
    out.push(b'}');
    out
}

const COMPRESSED: &str = r#""encoding":"bstring","compressed":true"#;
const UNCOMPRESSED: &str = r#""encoding":"bstring","compressed":false"#;

fn excalidraw(value: &[u8]) -> slopvac_diagrams::Extraction {
    extract_bytes(Format::ExcalidrawPng, &png(&[text(EXCALIDRAW, value)]), 0)
}

#[rstest]
#[case::compressed(wrapper(COMPRESSED, &zlib(SCENE)))]
#[case::uncompressed(wrapper(UNCOMPRESSED, SCENE))]
#[case::no_compressed_flag(wrapper(r#""encoding":"bstring""#, SCENE))]
#[case::legacy_bare_scene(SCENE.to_vec())]
fn an_excalidraw_wrapper_yields_the_scene_text_at_the_chunk_span(#[case] value: Vec<u8>) {
    let ex = excalidraw(&value);
    assert_eq!(ex.status, ExtractionStatus::Ok);
    assert_eq!(ex.diagram.as_deref(), Some("excalidraw"));
    let [f] = ex.fragments.as_slice() else {
        panic!("expected one fragment, got {:?}", ex.fragments);
    };
    assert_eq!(f.text.as_deref(), Some("Hello"));
    assert_eq!(f.logical, "excalidraw/text[t1]");
    let data = EXCALIDRAW.len() + 1 + value.len();
    assert_eq!(f.span, FIRST_DATA..FIRST_DATA + data);
    assert!(!f.fixable());
}

#[rstest]
#[case::not_json(b"{not json".to_vec(), "Excalidraw PNG text is not JSON")]
#[case::missing_encoded(
    br#"{"version":"1","encoding":"bstring","compressed":false}"#.to_vec(),
    "Excalidraw PNG text is not a scene"
)]
#[case::legacy_other_type(
    br#"{"type":"other","elements":[]}"#.to_vec(),
    "Excalidraw PNG text is not a scene"
)]
#[case::legacy_array(b"[]".to_vec(), "Excalidraw PNG text is not a scene")]
#[case::encoded_not_a_string(
    br#"{"version":"1","encoding":"bstring","compressed":false,"encoded":5}"#.to_vec(),
    "Excalidraw PNG encoded data is not a string"
)]
#[case::unknown_encoding(
    wrapper(r#""encoding":"base64","compressed":false"#, SCENE),
    "unknown Excalidraw PNG encoding"
)]
#[case::no_encoding(
    wrapper(r#""compressed":false"#, SCENE),
    "unknown Excalidraw PNG encoding"
)]
#[case::compressed_not_a_boolean(
    wrapper(r#""encoding":"bstring","compressed":"yes""#, SCENE),
    "Excalidraw PNG compressed flag is not a boolean"
)]
#[case::char_above_latin1(
    br#"{"version":"1","encoding":"bstring","compressed":false,"encoded":"\u0100"}"#.to_vec(),
    "Excalidraw PNG encoded data is not a byte string"
)]
#[case::bad_zlib_stream(
    wrapper(COMPRESSED, b"not a zlib stream"),
    "invalid compressed PNG text"
)]
#[case::bad_zlib_trailer(
    wrapper(COMPRESSED, &{
        let mut z = zlib(SCENE);
        *z.last_mut().unwrap() ^= 1;
        z
    }),
    "invalid compressed PNG text"
)]
#[case::bytes_after_the_zlib_stream(
    wrapper(COMPRESSED, &[zlib(SCENE), b"tail".to_vec()].concat()),
    "invalid compressed PNG text"
)]
#[case::inflated_not_utf8(wrapper(COMPRESSED, &zlib(b"{\xff}")), "input is not valid UTF-8")]
#[case::uncompressed_not_utf8(wrapper(UNCOMPRESSED, b"{\xff}"), "input is not valid UTF-8")]
#[case::scene_not_json(wrapper(COMPRESSED, &zlib(b"{oops")), "invalid JSON")]
#[case::bare_token_in_an_ignored_wrapper_field(
    wrapper(r#""encoding":"bstring","compressed":false,"extra":oops"#, SCENE),
    "Excalidraw PNG text is not JSON"
)]
#[case::bare_token_in_an_ignored_scene_field(
    wrapper(
        COMPRESSED,
        &zlib(br#"{"type":"excalidraw","appState":oops,"elements":[{"type":"text","id":"t1","text":"Hello"}]}"#)
    ),
    "invalid JSON"
)]
#[case::bad_number_in_an_ignored_legacy_field(
    br#"{"type":"excalidraw","version":1.2.3,"elements":[]}"#.to_vec(),
    "Excalidraw PNG text is not JSON"
)]
fn a_bad_excalidraw_wrapper_is_malformed(#[case] value: Vec<u8>, #[case] reason: &'static str) {
    let ex = excalidraw(&value);
    assert_eq!(ex.status, ExtractionStatus::Malformed(reason));
    assert_eq!(ex.fragments, []);
}

#[test]
fn an_excalidraw_bomb_stops_at_the_inflation_cap() {
    let stream = zlib(&vec![b'a'; 32 * MIB + 1]);
    assert!(
        stream.len() < 256 * 1024,
        "the bomb is {} bytes",
        stream.len()
    );
    let ex = excalidraw(&wrapper(COMPRESSED, &stream));
    match ex.status {
        ExtractionStatus::BudgetExhausted(hit) => {
            assert_eq!((hit.cap, hit.limit), ("png-inflated", 32 * 1024 * 1024));
        }
        other => panic!("expected a budget status, got {other:?}"),
    }
    assert_eq!(ex.fragments, []);
}

#[rstest]
#[case::no_source(png(&[]))]
#[case::drawio_source(png(&[text("mxfile", MXFILE)]))]
#[case::keyword_in_ztxt(png(&[ztxt(EXCALIDRAW, 0, &zlib(SCENE))]))]
fn a_png_without_an_excalidraw_source_has_no_source(#[case] bytes: Vec<u8>) {
    let ex = extract_bytes(Format::ExcalidrawPng, &bytes, 0);
    assert_eq!(ex.status, ExtractionStatus::NoSource);
    assert_eq!(ex.fragments, []);
}

/// `sniff_png` and `extract_bytes` report the same status for a structural failure of an
/// Excalidraw PNG, whatever its scene holds.
#[rstest]
#[case::bad_source_crc({
    let mut chunks = vec![ihdr(), text(EXCALIDRAW, &wrapper(COMPRESSED, &zlib(SCENE))), idat(), iend()];
    break_crc(&mut chunks, 1);
    raw(&chunks)
})]
#[case::truncated({
    let mut bytes = png(&[text(EXCALIDRAW, SCENE)]);
    bytes.truncate(bytes.len() - 20);
    bytes
})]
#[case::two_sources(png(&[text(EXCALIDRAW, SCENE), text(EXCALIDRAW, SCENE)]))]
#[case::no_image(raw(&[ihdr(), text(EXCALIDRAW, SCENE), iend()]))]
fn an_excalidraw_png_structural_failure_matches_sniff_png(#[case] bytes: Vec<u8>) {
    let Err(sniffed) = sniff_png(&bytes) else {
        panic!("expected a structural failure, got {:?}", sniff_png(&bytes));
    };
    let ex = extract_bytes(Format::ExcalidrawPng, &bytes, 0);
    assert_eq!(ex.status, sniffed);
    assert!(
        matches!(sniffed, ExtractionStatus::Malformed(_)),
        "{sniffed:?}"
    );
    assert_eq!(ex.fragments, []);
}

const PLANTUML: &str = "plantuml";
/// A sequence diagram as `PlantUML` 1.2026.10 stores it: the source, a blank line and the
/// version string.
const HELLO: &[u8] =
    b"@startuml\nAlice -> Bob : Hello there\nnote right: A note\n@enduml\n\n1.2026.10";
/// A class diagram with a title, a member, an edge label and a note.
const CLASSES: &str = "@startuml\ntitle Orders\nclass Order {\n  +id : int\n}\nOrder --> Line : holds\nnote left of Order : kept\n@enduml\n";

/// A sequence diagram whose one note runs over two lines.
const NOTE_LINES: &[u8] =
    b"@startuml\nparticipant A\nnote over A\n  keys rotate\n  every night\nend note\n@enduml\n";
/// A sequence diagram with a block note of one line.
const NOTE_LINE: &[u8] =
    b"@startuml\nparticipant A\nnote over A\n  keys rotate\nend note\n@enduml\n";

fn plantuml(bytes: &[u8]) -> slopvac_diagrams::Extraction {
    extract_bytes(Format::PlantUmlPng, bytes, 0)
}

/// The data span of a chunk that a `png` holds right after its header.
fn first_data(chunk: &[u8]) -> std::ops::Range<usize> {
    FIRST_DATA..FIRST_DATA + chunk.len() - 12
}

#[rstest]
#[case::text(text(PLANTUML, HELLO))]
#[case::ztxt(ztxt(PLANTUML, 0, &zlib(HELLO)))]
#[case::itxt(itxt(PLANTUML, 0, 0, HELLO))]
#[case::itxt_zlib(itxt(PLANTUML, 1, 0, &zlib(HELLO)))]
fn each_text_chunk_type_carries_a_plantuml_source(#[case] source: Vec<u8>) {
    let span = first_data(&source);
    let ex = plantuml(&png(&[source]));
    assert_eq!(ex.status, ExtractionStatus::Ok);
    let got: Vec<_> = ex
        .fragments
        .iter()
        .map(|f| (f.role, f.text.as_deref(), f.span.clone()))
        .collect();
    assert_eq!(
        got,
        [
            (Role::Message, Some("Hello there"), span.clone()),
            (Role::Note, Some("A note"), span),
        ]
    );
}

/// A note over several lines in a PNG chunk is one fragment. Its span is the chunk data,
/// offset by the base, and it carries its lines joined by a newline, for each chunk type.
#[rstest]
#[case::text(text(PLANTUML, NOTE_LINES))]
#[case::ztxt(ztxt(PLANTUML, 0, &zlib(NOTE_LINES)))]
#[case::itxt_zlib(itxt(PLANTUML, 1, 0, &zlib(NOTE_LINES)))]
fn a_multi_line_note_in_a_plantuml_png_reports_the_chunk_span(#[case] source: Vec<u8>) {
    let span = first_data(&source);
    let ex = extract_bytes(Format::PlantUmlPng, &png(&[source]), 100);
    assert_eq!(ex.status, ExtractionStatus::Ok);
    let got: Vec<_> = ex
        .fragments
        .iter()
        .map(|f| {
            (
                f.role,
                f.logical.as_str(),
                f.text.as_deref(),
                f.span.clone(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [(
            Role::Note,
            "plantuml.sequence/note[note]",
            Some("keys rotate\nevery night"),
            span.start + 100..span.end + 100
        )]
    );
}

/// A block note decoded from a PNG chunk sets `joined` only when it holds more than one line.
#[rstest]
#[case::one_line(NOTE_LINE, false)]
#[case::two_lines(NOTE_LINES, true)]
fn a_block_note_in_a_plantuml_png_is_joined_only_over_several_lines(
    #[case] source: &[u8],
    #[case] want: bool,
) {
    let ex = plantuml(&png(&[text(PLANTUML, source)]));
    assert_eq!(ex.status, ExtractionStatus::Ok);
    let got: Vec<_> = ex.fragments.iter().map(|f| (f.role, f.joined)).collect();
    assert_eq!(got, [(Role::Note, want)]);
}

#[test]
fn a_plantuml_chunk_reads_as_the_plain_source() {
    let source = text(PLANTUML, CLASSES.as_bytes());
    let span = first_data(&source);
    let ex = plantuml(&png(&[source]));
    let plain = slopvac_diagrams::extract(Format::PlantUml, CLASSES, 0);
    assert_eq!(ex.status, ExtractionStatus::Ok);
    assert_eq!(ex.diagram, plain.diagram);
    assert_eq!(plain.fragments.len(), 4);
    let got: Vec<_> = ex
        .fragments
        .iter()
        .map(|f| {
            (
                f.role,
                f.logical.as_str(),
                f.text.as_deref(),
                f.span.clone(),
            )
        })
        .collect();
    let want: Vec<_> = plain
        .fragments
        .iter()
        .map(|f| {
            let label = CLASSES.get(f.span.clone());
            (f.role, f.logical.as_str(), label, span.clone())
        })
        .collect();
    assert_eq!(got, want);
}

/// The lines after the last `@end` line are the trailer that `PlantUML` appends. A line
/// there that would be a label, or open a block, is not read.
#[rstest]
#[case::label("@startuml\nA -> B : kept\n@enduml\n\nA -> B : trailer\n")]
#[case::open_block("@startuml\r\nA -> B : kept\r\n@enduml\r\n\n@startuml\nA -> B : trailer\n")]
#[case::commented_marker_first(
    "/'\n@enduml\n'/\n@startuml\nA -> B : kept\n@enduml\n\nA -> B : trailer\n"
)]
fn the_trailer_after_the_last_end_line_is_not_read(#[case] value: &str) {
    let ex = plantuml(&png(&[text(PLANTUML, value.as_bytes())]));
    assert_eq!(ex.status, ExtractionStatus::Ok);
    let texts: Vec<_> = ex.fragments.iter().map(|f| f.text.as_deref()).collect();
    assert_eq!(texts, [Some("kept")]);
}

/// Markers match ASCII case-insensitively, in a `.puml` file and in a PNG alike.
#[test]
fn an_uppercase_end_marker_closes_the_block() {
    let source = "@startuml\nA -> B : kept\n@ENDUML\n";
    let plain = slopvac_diagrams::extract(Format::PlantUml, source, 0);
    let value = format!("{source}\n1.2026.10");
    let ex = plantuml(&png(&[text(PLANTUML, value.as_bytes())]));
    for got in [&plain, &ex] {
        assert_eq!(got.status, ExtractionStatus::Ok);
        assert_eq!(got.fragments.len(), 1);
    }
}

#[rstest]
#[case::no_start(
    text(PLANTUML, b"A -> B : x\n@enduml\n\n1.2026.10"),
    "PlantUML PNG text has no @start line"
)]
#[case::no_end(
    text(PLANTUML, b"@startuml\nA -> B : x\n\n1.2026.10"),
    "PlantUML PNG text has no @end line"
)]
#[case::end_before_start(
    text(PLANTUML, b"@enduml\n@startuml\nA -> B : x\n"),
    "PlantUML PNG text has no @end line"
)]
#[case::mismatched(
    text(PLANTUML, b"@startuml\nA -> B : x\n@endmindmap\n\n1.2026.10"),
    "mismatched terminator"
)]
#[case::nested_start(
    text(PLANTUML, b"@startuml\nA -> B : x\n@startuml\n@enduml\n"),
    "missing @enduml"
)]
#[case::markers_only_in_a_comment(
    text(PLANTUML, b"/'\n@startuml\nA -> B : x\n@enduml\n'/\n\n1.2026.10"),
    "PlantUML PNG text has no @start line"
)]
#[case::end_only_in_a_comment(
    text(PLANTUML, b"@startuml\nA -> B : x\n/'\n@enduml\n'/\n\n1.2026.10"),
    "PlantUML PNG text has no @end line"
)]
#[case::commented_block_before_an_open_one(
    text(
        PLANTUML,
        b"/'\n@startuml\n@enduml\n'/\n@startuml\nA -> B : x\n\n1.2026.10"
    ),
    "PlantUML PNG text has no @end line"
)]
#[case::ztxt_corrupt(ztxt(PLANTUML, 0, b"not zlib"), "invalid compressed PNG text")]
#[case::itxt_corrupt(itxt(PLANTUML, 1, 0, b"not zlib"), "invalid compressed PNG text")]
#[case::itxt_not_utf8(
    itxt(PLANTUML, 0, 0, b"@startuml\nA -> B : \xff\n@enduml\n"),
    "input is not valid UTF-8"
)]
fn a_bad_plantuml_source_is_malformed(#[case] source: Vec<u8>, #[case] reason: &'static str) {
    let ex = plantuml(&png(&[source]));
    assert_eq!(ex.status, ExtractionStatus::Malformed(reason));
    assert_eq!(ex.fragments, []);
}

#[test]
fn an_unsupported_plantuml_type_stays_unsupported() {
    let value = b"@startmindmap\n* root\n@endmindmap\n\n1.2026.10";
    let ex = plantuml(&png(&[text(PLANTUML, value)]));
    assert_eq!(
        ex.status,
        ExtractionStatus::Unsupported("unsupported PlantUML diagram type")
    );
    assert_eq!(ex.fragments, []);
}

#[rstest]
#[case::ztxt(ztxt(PLANTUML, 0, &zlib(&vec![b'a'; 32 * MIB + 1])))]
#[case::itxt(itxt(PLANTUML, 1, 0, &zlib(&vec![b'a'; 32 * MIB + 1])))]
fn a_plantuml_bomb_stops_at_the_inflation_cap(#[case] bomb: Vec<u8>) {
    assert!(bomb.len() < 256 * 1024, "the bomb is {} bytes", bomb.len());
    let ex = plantuml(&png(&[bomb]));
    match ex.status {
        ExtractionStatus::BudgetExhausted(hit) => {
            assert_eq!((hit.cap, hit.limit), ("png-inflated", 32 * 1024 * 1024));
        }
        other => panic!("expected a budget status, got {other:?}"),
    }
    assert_eq!(ex.fragments, []);
}

#[rstest]
#[case::no_source(png(&[]))]
#[case::drawio_source(png(&[text("mxfile", MXFILE)]))]
#[case::excalidraw_source(png(&[text(EXCALIDRAW, SCENE)]))]
#[case::other_keyword(png(&[text("Software", HELLO)]))]
fn a_png_without_a_plantuml_source_has_no_source(#[case] bytes: Vec<u8>) {
    let ex = plantuml(&bytes);
    assert_eq!(ex.status, ExtractionStatus::NoSource);
    assert_eq!(ex.fragments, []);
}

/// `sniff_png` and `extract_bytes` report the same status for a structural failure of a
/// `PlantUML` PNG, whatever its source holds.
#[rstest]
#[case::bad_source_crc({
    let mut chunks = vec![ihdr(), text(PLANTUML, HELLO), idat(), iend()];
    break_crc(&mut chunks, 1);
    raw(&chunks)
})]
#[case::truncated({
    let mut bytes = png(&[text(PLANTUML, HELLO)]);
    bytes.truncate(bytes.len() - 20);
    bytes
})]
#[case::two_sources(png(&[text(PLANTUML, HELLO), ztxt(PLANTUML, 0, &zlib(HELLO))]))]
#[case::with_a_drawio_source(png(&[text(PLANTUML, HELLO), text("mxfile", MXFILE)]))]
#[case::no_image(raw(&[ihdr(), text(PLANTUML, HELLO), iend()]))]
fn a_plantuml_png_structural_failure_matches_sniff_png(#[case] bytes: Vec<u8>) {
    let Err(sniffed) = sniff_png(&bytes) else {
        panic!("expected a structural failure, got {:?}", sniff_png(&bytes));
    };
    let ex = plantuml(&bytes);
    assert_eq!(ex.status, sniffed);
    assert!(
        matches!(sniffed, ExtractionStatus::Malformed(_)),
        "{sniffed:?}"
    );
    assert_eq!(ex.fragments, []);
}

/// Each fragment of a `PlantUML` PNG carries its label, so the label counts toward the
/// 16 MiB retained-bytes cap. The source holds 17,000 messages of 1,000 bytes. A fragment
/// retains its logical name `plantuml.sequence/message[A -> B]` (33 bytes) and, from the
/// PNG, its text (1,000 bytes). The plain source retains 33 bytes a fragment and passes.
#[test]
fn nightly_the_carried_plantuml_text_counts_toward_the_retained_byte_budget() {
    let label = "x".repeat(1_000);
    let mut src = String::from("@startuml\n");
    for _ in 0..17_000 {
        src.push_str("A -> B : ");
        src.push_str(&label);
        src.push('\n');
    }
    src.push_str("@enduml\n");
    let plain = slopvac_diagrams::extract(Format::PlantUml, &src, 0);
    assert_eq!(plain.status, ExtractionStatus::Ok);
    assert_eq!(plain.fragments.len(), 17_000);
    let ex = plantuml(&png(&[ztxt(PLANTUML, 0, &zlib(src.as_bytes()))]));
    match ex.status {
        ExtractionStatus::BudgetExhausted(hit) => {
            assert_eq!((hit.cap, hit.limit), ("retained-bytes", 16 * 1024 * 1024));
        }
        other => panic!("expected a budget status, got {other:?}"),
    }
    // 16,241 fragments of 1,033 bytes fit in 16,777,216 bytes, and one more does not.
    assert_eq!(ex.fragments.len(), 16_241);
}

/// A draw.io PNG whose `mxfile` chunk holds one cell, labelled `Wide`, with `attributes`
/// attributes. The XML needs no percent-encoding: the decoder keeps bytes other than `%`.
fn wide_drawio_png(attributes: usize) -> Vec<u8> {
    let extra = (3..attributes).fold(String::new(), |mut out, i| {
        write!(out, " a{i}=\"\"").unwrap();
        out
    });
    let xml = format!(
        "<mxfile><diagram name=\"P\"><mxGraphModel><root><mxCell id=\"w\" value=\"Wide\" vertex=\"1\"{extra}/></root></mxGraphModel></diagram></mxfile>"
    );
    png(&[text("mxfile", xml.as_bytes())])
}

#[test]
fn a_drawio_png_element_with_more_than_1024_attributes_is_refused() {
    let ex = extract_bytes(Format::DrawioPng, &wide_drawio_png(1025), 0);
    match ex.status {
        ExtractionStatus::BudgetExhausted(hit) => {
            assert_eq!((hit.cap, hit.limit), ("xml-attributes", 1024));
        }
        other => panic!("expected a budget status, got {other:?}"),
    }
    assert_eq!(ex.fragments, []);
    let ex = extract_bytes(Format::DrawioPng, &wide_drawio_png(1024), 0);
    assert_eq!(ex.status, ExtractionStatus::Ok);
    assert_eq!(ex.fragments.len(), 1);
}
