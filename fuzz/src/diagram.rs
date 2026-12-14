//! The `diagram_extract` target: how it reads its input, and what it asserts.
//!
//! The input is two selector bytes and then the file:
//!
//! - The first byte, modulo 8, picks the [`Format`] in the order of [`FORMATS`].
//! - The second byte holds the base in its high nibble, the offset of the file in its host
//!   (`base = nibble * 16`), and the repair in its low two bits. A value other than 0 makes
//!   [`repair_png`] recompute the CRC of every PNG chunk, so that a mutation of a chunk is
//!   still read by the decoder behind the checksum. Value 0 leaves the bytes as they are.
//!
//! Every check runs on the final bytes, after the repair.
//!
//! The limits are literals of `docs/contract/threat-model.md` section 5.6 (lines 244, 260 and
//! 261) and of the crate docs of `slopvac-diagrams`, not the constants of the crate.

use slopvac_diagrams::{Extraction, ExtractionStatus, Format, extract, extract_bytes, sniff_png};

/// Fragments one extraction keeps: 100,000 (`fragments`), `threat-model.md:244`.
pub const MAX_FRAGMENTS: usize = 100_000;
/// Bytes of `logical` plus `text` one extraction keeps: 16 MiB (`retained-bytes`),
/// `threat-model.md:244`.
pub const MAX_RETAINED_BYTES: usize = 16_777_216;
/// Bytes inflated from one file: 32 MiB (`inflated-bytes` and `png-inflated`),
/// `threat-model.md:244` and `:261`.
pub const MAX_INFLATED_BYTES: u64 = 33_554_432;
/// XML nodes of a draw.io file: 1,000,000 (`xml-nodes`), `threat-model.md:257`.
pub const MAX_XML_NODES: u64 = 1_000_000;
/// Attributes of one draw.io element: 1,024 (`xml-attributes`), `threat-model.md:244`.
pub const MAX_XML_ATTRIBUTES: u64 = 1024;
/// Chunks of one PNG, `IEND` included: 10,000 (`png-chunks`), `threat-model.md:260`.
pub const MAX_PNG_CHUNKS: u64 = 10_000;
/// Data bytes of one PNG text chunk: 16 MiB (`png-chunk`), `threat-model.md:261`.
pub const MAX_PNG_CHUNK_BYTES: u64 = 16_777_216;

/// The caps that a [`BudgetHit`] may name, with the limit of each.
pub const CAPS: &[(&str, u64)] = &[
    ("fragments", MAX_FRAGMENTS as u64),
    ("retained-bytes", MAX_RETAINED_BYTES as u64),
    ("inflated-bytes", MAX_INFLATED_BYTES),
    ("xml-nodes", MAX_XML_NODES),
    ("xml-attributes", MAX_XML_ATTRIBUTES),
    ("png-chunks", MAX_PNG_CHUNKS),
    ("png-chunk", MAX_PNG_CHUNK_BYTES),
    ("png-inflated", MAX_INFLATED_BYTES),
];

/// The formats of the first selector byte, in order.
pub const FORMATS: [Format; 8] = [
    Format::Mermaid,
    Format::PlantUml,
    Format::Excalidraw,
    Format::Drawio,
    Format::DrawioSvg,
    Format::DrawioPng,
    Format::ExcalidrawPng,
    Format::PlantUmlPng,
];

/// The binary formats, which only [`extract_bytes`] reads.
const PNG_FORMATS: [Format; 3] = [
    Format::DrawioPng,
    Format::ExcalidrawPng,
    Format::PlantUmlPng,
];

/// The eight bytes that start every PNG.
pub const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// The cap and limit of a budget failure.
#[must_use]
pub fn budget_of(status: ExtractionStatus) -> Option<(&'static str, u64)> {
    match status {
        ExtractionStatus::BudgetExhausted(hit) => Some((hit.cap, hit.limit)),
        _ => None,
    }
}

/// One decoded input.
#[derive(Debug)]
pub struct Case {
    /// The format to extract.
    pub format: Format,
    /// The offset of the file in its host.
    pub base: usize,
    /// The file, after the repair.
    pub bytes: Vec<u8>,
}

impl Case {
    /// Read an input. `None` when it has no selector bytes.
    #[must_use]
    pub fn decode(data: &[u8]) -> Option<Self> {
        let [format, flags, rest @ ..] = data else {
            return None;
        };
        let mut bytes = rest.to_vec();
        if flags & 0b11 != 0 {
            repair_png(&mut bytes);
        }
        Some(Self {
            format: FORMATS[usize::from(*format) % FORMATS.len()],
            base: usize::from(flags >> 4) * 16,
            bytes,
        })
    }
}

/// Recompute the CRC of each chunk of a PNG in place, as far as the chunk lengths let the
/// chunks be told apart. Bytes that are no PNG, and chunks cut by the end of the input, stay
/// as they are.
pub fn repair_png(bytes: &mut [u8]) {
    if !bytes.starts_with(PNG_SIGNATURE) {
        return;
    }
    let mut at = PNG_SIGNATURE.len();
    while let Some(head) = bytes.get(at..at + 8) {
        let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let data_end = at + 8 + length;
        let Some(crc_span) = bytes
            .get(data_end..data_end + 4)
            .map(|_| data_end..data_end + 4)
        else {
            return;
        };
        let crc = crc32fast::hash(&bytes[at + 4..data_end]);
        bytes[crc_span].copy_from_slice(&crc.to_be_bytes());
        at = data_end + 4;
    }
}

/// One PNG chunk with its length and CRC.
#[must_use]
pub fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(data.len())
        .unwrap_or(u32::MAX)
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(kind);
    hasher.update(data);
    out.extend_from_slice(&hasher.finalize().to_be_bytes());
    out
}

/// A PNG of `chunks`, each already a [`chunk`].
#[must_use]
pub fn png(chunks: &[Vec<u8>]) -> Vec<u8> {
    let mut out = PNG_SIGNATURE.to_vec();
    for chunk in chunks {
        out.extend_from_slice(chunk);
    }
    out
}

fn is_png_format(format: Format) -> bool {
    PNG_FORMATS.contains(&format)
}

/// The sum of the bytes that an extraction retains, as the crate counts them.
fn retained(extraction: &Extraction) -> usize {
    extraction
        .fragments
        .iter()
        .map(|f| f.logical.len() + f.text.as_ref().map_or(0, String::len))
        .sum()
}

/// What every extraction holds, whatever the input.
///
/// # Panics
/// On the first property that fails.
pub fn assert_extraction_sound(extraction: &Extraction, bytes: &[u8], base: usize) {
    assert!(extraction.fragments.len() <= MAX_FRAGMENTS);
    assert!(retained(extraction) <= MAX_RETAINED_BYTES);
    let end_of_file = base + bytes.len();
    for fragment in &extraction.fragments {
        let span = &fragment.span;
        assert!(
            base <= span.start && span.start <= span.end && span.end <= end_of_file,
            "{fragment:?}"
        );
        if fragment.fixable() {
            // An edit replaces the span byte for byte, so it must be text.
            let own = bytes.get(span.start - base..span.end - base);
            assert!(
                own.is_some_and(|b| std::str::from_utf8(b).is_ok()),
                "{fragment:?}"
            );
        }
    }
    if let Some((cap, limit)) = budget_of(extraction.status) {
        assert!(CAPS.contains(&(cap, limit)), "{cap} {limit}");
        if cap == "fragments" {
            assert_eq!(extraction.fragments.len(), MAX_FRAGMENTS);
        }
    }
}

/// Extract with every entry point that takes the file, and check the answers agree.
///
/// # Panics
/// On the first property that fails.
pub fn check(format: Format, bytes: &[u8], base: usize) {
    let extraction = extract_bytes(format, bytes, base);
    assert_extraction_sound(&extraction, bytes, base);
    let text = std::str::from_utf8(bytes);
    if is_png_format(format) {
        // `extract` takes no bytes, so it declines a binary format whatever the text.
        if let Ok(text) = text {
            let declined = extract(format, text, base);
            assert!(
                matches!(declined.status, ExtractionStatus::Unsupported(_)),
                "{declined:?}"
            );
            assert!(declined.fragments.is_empty());
        }
    } else {
        match text {
            Ok(text) => assert_eq!(extract(format, text, base), extraction),
            Err(_) => assert!(matches!(extraction.status, ExtractionStatus::Malformed(_))),
        }
    }
    if bytes.starts_with(PNG_SIGNATURE) {
        check_sniff(bytes, base);
    }
}

/// `sniff_png` and the three PNG formats must tell the same story, as the docs of
/// `sniff_png` say: the format it names reads the source, the other two find none, and a
/// PNG with no source or a broken one gives every format the same status.
fn check_sniff(bytes: &[u8], base: usize) {
    let sniffed = sniff_png(bytes);
    for format in PNG_FORMATS {
        let status = extract_bytes(format, bytes, base).status;
        match &sniffed {
            Ok(Some(named)) if *named == format => {
                assert_ne!(status, ExtractionStatus::NoSource, "{format:?}");
            }
            Ok(_) => assert_eq!(status, ExtractionStatus::NoSource, "{format:?}"),
            Err(failure) => assert_eq!(&status, failure, "{format:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DRAWIO_PNG: &[u8] =
        include_bytes!("../../crates/slopvac-diagrams/tests/fixtures/png/synthetic.drawio.png");
    const EXCALIDRAW_PNG: &[u8] = include_bytes!(
        "../../crates/slopvac-diagrams/tests/fixtures/png/excalidraw-test_embedded_v1.png"
    );
    const PLANTUML_PNG: &[u8] = include_bytes!(
        "../../crates/slopvac-diagrams/tests/fixtures/png/plantuml-1.2026.10-itxt-hello.png"
    );

    #[test]
    fn the_selector_bytes_pick_the_format_the_base_and_the_repair() {
        let case = Case::decode(&[5, 0x30, 1, 2]).expect("decodes");
        assert_eq!(
            (case.format, case.base, case.bytes),
            (Format::DrawioPng, 48, vec![1, 2])
        );
        assert_eq!(
            Case::decode(&[8, 0]).expect("decodes").format,
            Format::Mermaid
        );
        assert!(Case::decode(&[1]).is_none());
    }

    #[test]
    fn the_repair_restores_the_crc_of_every_chunk_and_nothing_else() {
        let mut png = DRAWIO_PNG.to_vec();
        let last = png.len() - 1; // inside the CRC of IEND
        png[last] ^= 0xFF;
        assert!(sniff_png(&png).is_err(), "a bad CRC is refused");
        repair_png(&mut png);
        assert_eq!(png, DRAWIO_PNG);
        let mut text = b"flowchart LR\nA-->B\n".to_vec();
        repair_png(&mut text);
        assert_eq!(text, b"flowchart LR\nA-->B\n");
    }

    // One sample of each format reaches the decoder behind its container checks and yields
    // fragments, so the checks above are not run on refusals alone.
    #[test]
    fn a_sample_of_each_format_yields_fragments() {
        let text: [(Format, &str); 5] = [
            (
                Format::Mermaid,
                "flowchart LR\n  A[Start here] --> B[End here]\n",
            ),
            (
                Format::PlantUml,
                "@startuml\nAlice -> Bob : Hello there\n@enduml\n",
            ),
            (
                Format::Excalidraw,
                r#"{"type":"excalidraw","elements":[{"type":"text","id":"a","text":"Hello there","x":0,"y":0}]}"#,
            ),
            (
                Format::Drawio,
                r#"<mxfile><diagram name="P"><mxGraphModel><root><mxCell id="2" value="Kept here" vertex="1"/></root></mxGraphModel></diagram></mxfile>"#,
            ),
            (
                Format::DrawioSvg,
                r#"<svg content="&lt;mxfile&gt;&lt;diagram name=&quot;P&quot;&gt;&lt;mxGraphModel&gt;&lt;root&gt;&lt;mxCell id=&quot;2&quot; value=&quot;Kept here&quot; vertex=&quot;1&quot;/&gt;&lt;/root&gt;&lt;/mxGraphModel&gt;&lt;/diagram&gt;&lt;/mxfile&gt;"/>"#,
            ),
        ];
        for (format, source) in text {
            let extraction = extract_bytes(format, source.as_bytes(), 0);
            assert_eq!(extraction.status, ExtractionStatus::Ok, "{format:?}");
            assert!(!extraction.fragments.is_empty(), "{format:?}");
            check(format, source.as_bytes(), 3);
        }
        for (format, bytes) in [
            (Format::DrawioPng, DRAWIO_PNG),
            (Format::ExcalidrawPng, EXCALIDRAW_PNG),
            (Format::PlantUmlPng, PLANTUML_PNG),
        ] {
            assert_eq!(sniff_png(bytes), Ok(Some(format)));
            let extraction = extract_bytes(format, bytes, 0);
            assert_eq!(extraction.status, ExtractionStatus::Ok, "{format:?}");
            assert!(!extraction.fragments.is_empty(), "{format:?}");
            check(format, bytes, 0);
        }
    }

    fn skeleton(extra: &[Vec<u8>]) -> Vec<u8> {
        let mut chunks = vec![chunk(b"IHDR", &[0; 13]), chunk(b"IDAT", &[0])];
        chunks.extend_from_slice(extra);
        chunks.push(chunk(b"IEND", &[]));
        png(&chunks)
    }

    // `threat-model.md:260`: 10,000 chunks at most, `IEND` included.
    #[test]
    fn a_png_of_10001_chunks_is_a_png_chunks_budget_and_10000_are_read() {
        let filler = chunk(b"tEXt", b"Software\0x");
        let of = |count: usize| skeleton(&vec![filler.clone(); count - 3]);
        assert_eq!(sniff_png(&of(10_000)), Ok(None));
        let over = sniff_png(&of(10_001)).expect_err("over the cap");
        assert_eq!(budget_of(over), Some(("png-chunks", 10_000)));
        check(Format::DrawioPng, &of(10_001), 0);
    }

    // `threat-model.md:261`: 16 MiB of data in one text chunk, before any inflation.
    #[test]
    fn a_text_chunk_over_16_mib_is_a_png_chunk_budget_and_16_mib_is_read() {
        let text = |size: usize| {
            let mut data = b"Software\0".to_vec();
            data.resize(size, b'x');
            skeleton(&[chunk(b"tEXt", &data)])
        };
        assert_eq!(sniff_png(&text(16_777_216)), Ok(None));
        let over = sniff_png(&text(16_777_217)).expect_err("over the cap");
        assert_eq!(budget_of(over), Some(("png-chunk", 16_777_216)));
    }

    // `threat-model.md:244`: 100,000 fragments at most. 100,001 labels stop at the cap.
    #[test]
    fn a_diagram_of_100001_labels_stops_at_the_fragment_cap() {
        let mut source = String::from("flowchart LR\n");
        for n in 0..=MAX_FRAGMENTS {
            source.push_str(&format!("n{n}[l{n}]\n"));
        }
        let extraction = extract(Format::Mermaid, &source, 0);
        assert_eq!(extraction.fragments.len(), MAX_FRAGMENTS);
        assert_eq!(budget_of(extraction.status), Some(("fragments", 100_000)));
        assert_extraction_sound(&extraction, source.as_bytes(), 0);
    }

    // `threat-model.md:244`: 16 MiB of `logical` plus `text` at most. One Excalidraw text
    // element holds a newline, so its fragment keeps converted `text`; it is sized so that the
    // fragment retains exactly 16 MiB, then one byte more.
    #[test]
    fn a_text_retaining_exactly_16_mib_is_read_and_one_byte_more_is_a_retained_bytes_budget() {
        let source = |n: usize| {
            format!(
                r#"{{"type":"excalidraw","elements":[{{"type":"text","id":"a","text":"a\n{}","x":0,"y":0}}]}}"#,
                "x".repeat(n)
            )
        };
        // The retained bytes grow by one for each byte of label, so one probe gives the rest.
        let probe = extract(Format::Excalidraw, &source(1_000), 0);
        assert_eq!(probe.status, ExtractionStatus::Ok);
        let exact = 1_000 + MAX_RETAINED_BYTES - retained(&probe);
        let at = source(exact);
        let extraction = extract(Format::Excalidraw, &at, 0);
        assert_eq!(retained(&extraction), 16_777_216);
        assert_eq!(extraction.status, ExtractionStatus::Ok);
        assert_eq!(extraction.fragments.len(), 1);
        assert_extraction_sound(&extraction, at.as_bytes(), 0);
        let over_source = source(exact + 1);
        let over = extract(Format::Excalidraw, &over_source, 0);
        assert_eq!(budget_of(over.status), Some(("retained-bytes", 16_777_216)));
        assert!(over.fragments.is_empty(), "{:?}", over.fragments.len());
        assert_extraction_sound(&over, over_source.as_bytes(), 0);
    }

    // The shipped limits that the crate's own tests only exercise with smaller budgets
    // (`png.rs:422`, `drawio.rs:964`): each test builds the input at the shipped default
    // budget, through the public entry points, and expects the literal of the contract. No
    // limit here is too large to build: the inflated bytes are 32 MiB of a repeated byte
    // that deflates to about 32 KiB.

    fn drawio(cells: &str) -> String {
        format!(
            "<mxfile><diagram name=\"P\"><mxGraphModel><root>{cells}</root></mxGraphModel></diagram></mxfile>"
        )
    }

    // `threat-model.md:257`, `drawio.rs:39`: 1,000,000 XML nodes in all. The parse counts the
    // document node, and the wrapper has 4 elements (`mxfile`, `diagram`, `mxGraphModel`,
    // `root`), so 999,995 cells are exactly 1,000,000 nodes and one cell more is refused.
    #[test]
    fn a_drawio_file_of_1000000_nodes_is_read_and_one_node_more_is_an_xml_nodes_budget() {
        let at = drawio(&"<c/>".repeat(999_995));
        let extraction = extract(Format::Drawio, &at, 0);
        assert_eq!(extraction.status, ExtractionStatus::Ok);
        assert_extraction_sound(&extraction, at.as_bytes(), 0);
        let over = extract(Format::Drawio, &drawio(&"<c/>".repeat(999_996)), 0);
        assert_eq!(budget_of(over.status), Some(("xml-nodes", 1_000_000)));
    }

    // `threat-model.md:244`, `drawio.rs:42` and `:189`: 1,024 attributes on one element.
    #[test]
    fn a_drawio_element_of_1024_attributes_is_read_and_1025_are_an_xml_attributes_budget() {
        let cell = |n: usize| {
            let attributes: String = (0..n).map(|i| format!(" a{i}=\"\"")).collect();
            drawio(&format!(
                "<mxCell id=\"2\" value=\"Kept here\"{attributes}/>"
            ))
        };
        // `id` and `value` are two of the attributes, so 1,022 more reach 1,024.
        let at = extract(Format::Drawio, &cell(1_022), 0);
        assert_eq!(at.status, ExtractionStatus::Ok);
        assert!(!at.fragments.is_empty());
        let over = extract(Format::Drawio, &cell(1_023), 0);
        assert_eq!(budget_of(over.status), Some(("xml-attributes", 1_024)));
    }

    /// The raw deflate stream of `data`, as the `zip` crate writes an entry of a deflated
    /// archive.
    fn deflate(data: &[u8]) -> Vec<u8> {
        use std::io::Read;
        let archive =
            crate::zipwrite::library_zip(&[("x", data)], zip::CompressionMethod::Deflated);
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(archive)).expect("a zip");
        let mut raw = Vec::new();
        archive
            .by_index_raw(0)
            .expect("the entry")
            .read_to_end(&mut raw)
            .expect("the bytes");
        raw
    }

    /// Standard base64 of `bytes`, with padding.
    fn base64(bytes: &[u8]) -> String {
        const DIGITS: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for group in bytes.chunks(3) {
            let word = group
                .iter()
                .enumerate()
                .fold(0_u32, |w, (i, b)| w | (u32::from(*b) << (16 - 8 * i)));
            for i in 0..4 {
                if i <= group.len() {
                    out.push(char::from(DIGITS[(word >> (18 - 6 * i) & 63) as usize]));
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    /// A zlib stream of `data`: the header `78 9C`, the raw deflate and the Adler-32.
    fn zlib(data: &[u8]) -> Vec<u8> {
        let (mut a, mut b) = (1_u32, 0_u32);
        for byte in data {
            a = (a + u32::from(*byte)) % 65_521;
            b = (b + a) % 65_521;
        }
        let mut out = vec![0x78, 0x9C];
        out.extend(deflate(data));
        out.extend(((b << 16) | a).to_be_bytes());
        out
    }

    // `threat-model.md:244` and `:261`, `png.rs:395-425`, `sink.rs:39`: 32 MiB inflated from
    // one file. A `zTXt` chunk with the key `plantuml` holds a PlantUML source padded with
    // line breaks to exactly 32 MiB, then one byte more.
    #[test]
    fn a_png_inflating_to_32_mib_is_read_and_one_byte_more_is_a_png_inflated_budget() {
        let source = b"@startuml\nAlice -> Bob : Hello there\n@enduml\n";
        let png_of = |inflated: usize| {
            let mut text = source.to_vec();
            text.resize(inflated, b'\n');
            let mut data = b"plantuml\0\0".to_vec();
            data.extend(zlib(&text));
            skeleton(&[chunk(b"zTXt", &data)])
        };
        let at = png_of(33_554_432);
        let extraction = extract_bytes(Format::PlantUmlPng, &at, 0);
        assert_eq!(extraction.status, ExtractionStatus::Ok);
        assert!(!extraction.fragments.is_empty());
        let over = extract_bytes(Format::PlantUmlPng, &png_of(33_554_433), 0);
        assert_eq!(budget_of(over.status), Some(("png-inflated", 33_554_432)));
    }

    // `threat-model.md:244`, `drawio.rs:489-494`, `sink.rs:39`: 32 MiB inflated across the
    // compressed pages of one file. The page is percent-encoded XML, so a space is a space.
    #[test]
    fn a_drawio_page_inflating_to_32_mib_is_read_and_one_byte_more_is_an_inflated_bytes_budget() {
        let model = r#"<mxGraphModel><root><mxCell id="2" value="Kept here" vertex="1"/></root></mxGraphModel>"#;
        let file_of = |inflated: usize| {
            let mut page = model.as_bytes().to_vec();
            page.resize(inflated, b' ');
            let payload = base64(&deflate(&page));
            format!("<mxfile><diagram name=\"P\">{payload}</diagram></mxfile>")
        };
        let at = extract(Format::Drawio, &file_of(33_554_432), 0);
        assert_eq!(at.status, ExtractionStatus::Ok);
        assert!(!at.fragments.is_empty());
        let over = extract(Format::Drawio, &file_of(33_554_433), 0);
        assert_eq!(budget_of(over.status), Some(("inflated-bytes", 33_554_432)));
    }
}
