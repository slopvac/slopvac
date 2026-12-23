//! Binary hosts through `Engine::lint_binary`: detection, the native extractor adapter, the
//! per-segment lint and the origin of each finding.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

mod common;

use std::fmt::Write as _;
use std::io::{Cursor, Write};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use common::{category, engine, rule, ruleset, settings, tokens};
use rstest::rstest;
use serde_json::json;
use slopvac_diagrams::Format;
use slopvac_engine::{
    BinaryExtractor, BinaryInput, Engine, EngineError, Input, binary_notice_comparisons,
    binary_offset_steps,
};
use slopvac_extract::{
    BinaryFormat, BudgetName, ByteSpan, Clock, Deadline, Extraction, Failure, ReadOutcome, Reply,
    Segment, Unsupported,
};
use slopvac_model::{Document, Edit, FindingError, Fix, Notice, NoticeLevel, Span};
use zip::CompressionMethod;
use zip::write::{SimpleFileOptions, ZipWriter};

const DOCX_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
const XLSX_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";
const PPTX_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml";
const SYNTHETIC_DRAWIO: &[u8] =
    include_bytes!("../../slopvac-diagrams/tests/fixtures/png/synthetic.drawio.png");

/// The bytes the stub extractor tests hand to the engine. Every stub span fits inside.
const BYTES: &[u8] = b"0123456789";

/// An extractor that answers every file with one reply.
struct Stub {
    formats: Vec<BinaryFormat>,
    reply: Reply,
}

impl BinaryExtractor for Stub {
    fn formats(&self) -> &[BinaryFormat] {
        &self.formats
    }

    fn extract(&self, _format: BinaryFormat, _bytes: &[u8]) -> Reply {
        self.reply.clone()
    }
}

fn segment(locator: &str, text: &str) -> Segment {
    Segment::new(
        "word/document.xml",
        locator,
        ByteSpan::new(0, 10),
        text,
        "prose",
        "body",
    )
}

fn extracted(segments: Vec<Segment>) -> Reply {
    Reply::Read(Extraction::new(
        ReadOutcome::Extracted,
        segments,
        Vec::new(),
    ))
}

fn dull() -> serde_json::Value {
    tokens("dull", "leverage", &json!({}))
}

/// An engine with the `leverage` rule and a stub that reads docx with `reply`.
fn docx_engine(reply: Reply) -> Engine {
    engine(&[dull()])
        .with_resolved_binary_extractor(
            BinaryFormat::Docx,
            Box::new(Stub {
                formats: vec![BinaryFormat::Docx],
                reply,
            }),
        )
        .unwrap()
}

fn lint_docx(reply: Reply) -> (Document, Vec<Notice>) {
    docx_engine(reply)
        .lint_binary(&BinaryInput::new("docs/guide.docx", BYTES).with_format(BinaryFormat::Docx))
        .unwrap()
}

/// `(segment id, local start, local end)` of each finding.
fn origins(doc: &Document) -> Vec<(String, usize, usize)> {
    doc.findings
        .iter()
        .map(|f| {
            let o = f.origin().expect("a binary-host finding has an origin");
            (
                o.segment().as_str().to_owned(),
                o.range().start(),
                o.range().end(),
            )
        })
        .collect()
}

fn codes(notices: &[Notice]) -> Vec<(&str, NoticeLevel)> {
    notices.iter().map(|n| (n.code.as_str(), n.level)).collect()
}

/// A function that packs named entries into a ZIP.
type ZipWriterFn = fn(&[(&str, &[u8])]) -> Vec<u8>;

/// A ZIP package of stored entries.
fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        writer.start_file(*name, options).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn content_types(main: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Override PartName=\"/word/document.xml\" ContentType=\"{main}\"/></Types>"
    )
}

fn ooxml(main: &str) -> Vec<u8> {
    zip(&[("[Content_Types].xml", content_types(main).as_bytes())])
}

// --- Per-segment lint (lead ruling Q1) ---

#[test]
fn a_disable_directive_in_one_segment_leaves_the_same_finding_in_another_reported() {
    let (doc, _) = lint_docx(extracted(vec![
        segment("p[1]", "<!-- slopvac-disable -->\n\nPlease leverage it."),
        segment("p[2]", "Please leverage it."),
    ]));
    assert_eq!(origins(&doc), [("s2".to_owned(), 7, 15)]);
}

#[test]
fn each_finding_carries_the_origin_of_its_segment_in_local_coordinates() {
    let (doc, _) = lint_docx(extracted(vec![
        segment("p[1]", "We leverage."),
        segment("p%2", "Then leverage again."),
    ]));
    assert_eq!(
        origins(&doc),
        [("s1".to_owned(), 3, 11), ("s2".to_owned(), 5, 13)]
    );
    let second = doc.findings[1].origin().unwrap();
    assert_eq!(second.locator().as_str(), "p%252");
    assert_eq!(second.label().as_str(), "p%2");
    // Line and column are local to the segment too.
    assert_eq!(
        (
            doc.findings[1].start().line(),
            doc.findings[1].start().column()
        ),
        (1, 6)
    );
    for f in &doc.findings {
        assert!(f.fix().is_none(), "a binary-host finding takes no fix");
    }
}

#[test]
fn the_same_text_in_two_segments_gives_the_same_local_span_and_distinct_origins() {
    let (doc, _) = lint_docx(extracted(vec![
        segment("p[1]", "We leverage."),
        segment("p[2]", "We leverage."),
    ]));
    let [a, b] = [&doc.findings[0], &doc.findings[1]];
    assert_eq!(a.extent(), b.extent());
    let (oa, ob) = (a.origin().unwrap(), b.origin().unwrap());
    assert_eq!(oa.range(), ob.range());
    assert_ne!(oa.segment(), ob.segment());
    assert_ne!(oa.locator(), ob.locator());
}

#[test]
fn a_label_over_256_code_points_is_cut_and_a_line_separator_is_a_space() {
    let long = format!("a\u{2028}{}", "b".repeat(300));
    let (doc, _) = lint_docx(extracted(vec![segment(&long, "We leverage.")]));
    let origin = doc.findings[0].origin().unwrap();
    let want: String = format!("a {}", "b".repeat(254));
    assert_eq!(origin.label().as_str(), want);
    assert_eq!(origin.label().as_str().chars().count(), 256);
    assert!(origin.locator().as_str().starts_with("a%E2%80%A8b"));
}

/// The three bidirectional marks that a locator or label never carries raw.
const MARKS: [char; 3] = ['\u{200E}', '\u{200F}', '\u{61C}'];

/// The report text of a document; a raw mark anywhere in it is a leak.
fn report_text(doc: &Document) -> String {
    serde_json::to_string(doc).unwrap()
}

fn assert_no_raw_mark(doc: &Document) {
    let text = report_text(doc);
    for mark in MARKS {
        assert!(
            !text.contains(mark),
            "U+{:04X} reached the report",
            mark as u32
        );
    }
}

#[rstest]
#[case::lrm('\u{200E}')]
#[case::rlm('\u{200F}')]
#[case::alm('\u{61C}')]
fn a_mark_in_a_segment_locator_or_part_never_reaches_the_report_raw(#[case] mark: char) {
    let locator = format!("p{mark}[1]");
    let marked_part = Segment::new(
        format!("word/d{mark}.xml"),
        "p[1]",
        ByteSpan::new(0, 10),
        "We leverage.",
        "prose",
        "body",
    );
    for segments in [vec![segment(&locator, "We leverage.")], vec![marked_part]] {
        let (doc, _) = lint_docx(extracted(segments));
        assert_no_raw_mark(&doc);
        assert!(
            !doc.findings.is_empty() || !doc.unchecked.is_empty(),
            "the marked segment is neither reported nor refused"
        );
    }
}

// --- One document per container (lead ruling Q3) ---

#[test]
fn findings_are_sorted_by_segment_then_position_and_words_are_summed() {
    let (doc, _) = lint_docx(extracted(vec![
        segment("p[1]", "Leverage this, then leverage that."),
        segment("p[2]", "We leverage."),
    ]));
    assert_eq!(
        origins(&doc),
        [
            ("s1".to_owned(), 0, 8),
            ("s1".to_owned(), 20, 28),
            ("s2".to_owned(), 3, 11)
        ]
    );
    assert_eq!(doc.words, 5 + 2);
    assert_eq!(doc.path.as_str(), "docs/guide.docx");
}

#[test]
fn a_one_segment_container_matches_the_text_path_for_the_same_text() {
    let text = "Please leverage it.\n\nWe leverage the leverage.\n";
    let (binary, _) = lint_docx(extracted(vec![segment("p[1]", text)]));
    let plain = engine(&[dull()])
        .lint(&Input::markdown("docs/guide.docx", text))
        .unwrap();
    let key = |d: &Document| {
        d.findings
            .iter()
            .map(|f| {
                (
                    f.rule_id().clone(),
                    f.severity(),
                    f.message().clone(),
                    f.start(),
                    f.extent().map(|e| e.end),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(key(&binary), key(&plain));
    assert_ne!(binary.findings.len(), 0);
    // The match range of the text path is the segment-local range of the origin, and the
    // span of a binary finding is the segment's physical span in the container.
    for (b, p) in binary.findings.iter().zip(&plain.findings) {
        let range = b.origin().unwrap().range();
        let local = p.extent().unwrap().span;
        assert_eq!((range.start(), range.end()), (local.start(), local.end()));
        assert_eq!(b.extent().unwrap().span, Span::new(0, 10).unwrap());
    }
    assert_eq!(binary.words, plain.words);
    assert_eq!(binary.score, plain.score);
    assert_eq!(binary.gate, plain.gate);
    assert_eq!(binary.per_100_words, plain.per_100_words);
}

#[test]
fn an_empty_container_is_a_document_with_no_words_and_no_findings() {
    let (doc, notices) = lint_docx(Reply::Read(Extraction::new(
        ReadOutcome::Empty,
        Vec::new(),
        Vec::new(),
    )));
    assert_eq!((doc.words, doc.findings.len()), (0, 0));
    assert_eq!(doc.unchecked.len(), 0);
    assert_eq!(notices.len(), 0);
}

#[test]
fn a_no_source_container_is_empty_with_its_notice_decided_by_the_name() {
    let no_source = || Reply::Read(Extraction::new(ReadOutcome::NoSource, vec![], vec![]));
    // A docx name promises no source, so the notice is info and the run stays complete.
    let (doc, notices) = lint_docx(no_source());
    assert_eq!((doc.words, doc.findings.len()), (0, 0));
    assert_eq!(doc.unchecked.len(), 0);
    assert_eq!(codes(&notices), [("binary-no-source", NoticeLevel::Info)]);
    // A .drawio.png promises one, so the document is unchecked.
    let doc = Engine::new(vec![ruleset(vec![category("cat", &[dull()])])], settings())
        .unwrap()
        .lint_binary(&BinaryInput::new("flow.drawio.png", &png_without_source()))
        .unwrap()
        .0;
    assert_eq!(
        codes(&doc.unchecked),
        [("binary-no-source", NoticeLevel::Warning)]
    );
    assert_eq!(doc.words, 0);
}

/// The synthetic draw.io PNG with the keyword of its source chunk changed, so it is a valid
/// PNG that holds no known source. The CRC covers the keyword, so it is recomputed.
fn png_without_source() -> Vec<u8> {
    let mut bytes = SYNTHETIC_DRAWIO.to_vec();
    // The `mxfile` chunk: length at 33, type at 37, data from 41.
    assert_eq!(&bytes[37..41], b"tEXt");
    assert_eq!(&bytes[41..47], b"mxfile");
    bytes[41..47].copy_from_slice(b"Mxfile");
    let len = u32::from_be_bytes(bytes[33..37].try_into().unwrap()) as usize;
    let crc = crc32(&bytes[37..41 + len]);
    bytes[41 + len..45 + len].copy_from_slice(&crc.to_be_bytes());
    bytes
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[test]
fn skipped_parts_are_info_notices_naming_the_part() {
    let reply = Reply::Read(Extraction::new(
        ReadOutcome::Extracted,
        vec![segment("p[1]", "We leverage.")],
        vec![Unsupported::new("word/embeddings/oleObject1.bin")],
    ));
    let (doc, notices) = lint_docx(reply);
    assert_eq!(doc.unchecked.len(), 0);
    assert_eq!(
        codes(&notices),
        [("extract-unsupported", NoticeLevel::Info)]
    );
    assert_eq!(notices[0].data["document"], json!("docs/guide.docx"));
    assert_eq!(
        notices[0].data["kind"],
        json!("word/embeddings/oleObject1.bin")
    );
    assert!(
        notices[0]
            .message
            .as_str()
            .contains("word/embeddings/oleObject1.bin")
    );
}

// --- Positions and notices of a container (lint-report.md, plugin-protocol.md 5.5.4) ---

#[test]
fn a_finding_span_is_the_segment_span_in_the_container_and_its_range_is_local() {
    let (doc, _) = lint_docx(extracted(vec![Segment::new(
        "word/document.xml",
        "p[1]",
        ByteSpan::new(2, 9),
        "We leverage.",
        "prose",
        "body",
    )]));
    assert_eq!(origins(&doc), [("s1".to_owned(), 3, 11)]);
    let f = &doc.findings[0];
    let extent = f.extent().expect("a token finding has a range");
    assert_eq!(extent.span, Span::new(2, 9).unwrap());
    // Line and column still count in the segment text.
    assert_eq!((f.start().line(), f.start().column()), (1, 4));
    assert_eq!((extent.end.line(), extent.end.column()), (1, 12));
}

#[test]
fn line_findings_in_a_many_line_segment_find_their_line_starts_in_linear_work() {
    const LINES: usize = 2000;
    let line = "One two three.\n";
    let text = line.repeat(LINES);
    let long = rule(
        "long",
        &json!({"kind": "metric", "metric": "sentence_words", "threshold": 2.0, "comparison": "gt"}),
        &json!({"scope": "sentence", "message": "Long sentence."}),
    );
    let engine = engine(&[long])
        .with_resolved_binary_extractor(
            BinaryFormat::Docx,
            Box::new(Stub {
                formats: vec![BinaryFormat::Docx],
                reply: extracted(vec![segment("p[1]", &text)]),
            }),
        )
        .unwrap();
    let before = binary_offset_steps();
    let (doc, _) = engine
        .lint_binary(&BinaryInput::new("docs/guide.docx", BYTES).with_format(BinaryFormat::Docx))
        .unwrap();
    let steps = binary_offset_steps() - before;
    let want: Vec<_> = (0..LINES)
        .map(|i| ("s1".to_owned(), i * line.len(), i * line.len()))
        .collect();
    assert_eq!(origins(&doc), want);
    assert!(doc.findings.iter().all(|f| f.extent().is_none()));
    assert!(
        steps <= 2 * LINES,
        "{steps} steps for {LINES} line findings"
    );
}

#[test]
fn two_skipped_entries_that_render_the_same_give_two_notices() {
    let reply = Reply::Read(Extraction::new(
        ReadOutcome::Extracted,
        vec![segment("p[1]", "We leverage.")],
        vec![
            Unsupported::new("word/media/image1.emf").with_locator("a"),
            Unsupported::new("word/media/image1.emf").with_locator("b"),
        ],
    ));
    let (_, notices) = lint_docx(reply);
    assert_eq!(
        codes(&notices),
        [
            ("extract-unsupported", NoticeLevel::Info),
            ("extract-unsupported", NoticeLevel::Info)
        ]
    );
    assert_eq!(notices[0], notices[1]);
}

#[test]
fn many_skipped_entries_are_reported_without_comparing_notices_pairwise() {
    const ENTRIES: usize = 2000;
    let skipped = (0..ENTRIES)
        .map(|i| Unsupported::new(format!("word/media/image{i}.emf")))
        .collect();
    let reply = Reply::Read(Extraction::new(
        ReadOutcome::Extracted,
        vec![segment("p[1]", "We leverage.")],
        skipped,
    ));
    let before = binary_notice_comparisons();
    let (_, notices) = lint_docx(reply);
    let compared = binary_notice_comparisons() - before;
    assert_eq!(notices.len(), ENTRIES);
    assert!(
        compared <= ENTRIES,
        "{compared} notice comparisons for {ENTRIES} entries"
    );
}

// --- Genre (lead ruling Q2) ---

#[test]
fn the_declared_genre_holds_for_every_segment() {
    let mut per_document = settings();
    per_document.genre_assignments = Some(Vec::new());
    let only = json!({"contexts": {"only": ["security"]}});
    let rules = [tokens("gated", "leverage", &only)];
    let engine = Engine::new(vec![ruleset(vec![category("cat", &rules)])], per_document)
        .unwrap()
        .with_resolved_binary_extractor(
            BinaryFormat::Docx,
            Box::new(Stub {
                formats: vec![BinaryFormat::Docx],
                reply: extracted(vec![
                    segment("p[1]", "We leverage."),
                    segment("p[2]", "They leverage."),
                ]),
            }),
        )
        .unwrap();
    let input = BinaryInput::new("a.docx", BYTES)
        .with_format(BinaryFormat::Docx)
        .with_declared_genre("security");
    let (doc, _) = engine.lint_binary(&input).unwrap();
    assert_eq!(doc.genre.id.as_str(), "security");
    assert_eq!(origins(&doc).len(), 2);
}

// --- Segment context (plugin-protocol.md section 5.5, the BinarySegment table) ---

fn in_context(locator: &str, text: &str, context: &str) -> Segment {
    Segment::new(
        "word/document.xml",
        locator,
        ByteSpan::new(0, 10),
        text,
        context,
        "body",
    )
}

/// The locators of the segments that carry a finding, in report order.
fn locators(doc: &Document) -> Vec<String> {
    doc.findings
        .iter()
        .map(|f| {
            let o = f.origin().expect("a binary-host finding has an origin");
            o.locator().as_str().to_owned()
        })
        .collect()
}

fn lint_gated(gate: &serde_json::Value, segments: Vec<Segment>) -> Document {
    let rules = [tokens("gated", "leverage", gate)];
    let engine = Engine::new(vec![ruleset(vec![category("cat", &rules)])], settings())
        .unwrap()
        .with_resolved_binary_extractor(
            BinaryFormat::Docx,
            Box::new(Stub {
                formats: vec![BinaryFormat::Docx],
                reply: extracted(segments),
            }),
        )
        .unwrap();
    let input = BinaryInput::new("a.docx", BYTES).with_format(BinaryFormat::Docx);
    engine.lint_binary(&input).unwrap().0
}

#[test]
fn a_segment_context_lets_a_rule_gated_on_it_fire_in_that_segment_only() {
    let only = json!({"contexts": {"only": ["security"]}});
    let doc = lint_gated(
        &only,
        vec![
            in_context("p[1]", "We leverage.", "security"),
            in_context("p[2]", "They leverage.", "prose"),
        ],
    );
    assert_eq!(locators(&doc), ["p[1]"]);
    assert!(
        doc.contexts_seen
            .as_slice()
            .iter()
            .any(|t| t.as_str() == "security")
    );
}

#[test]
fn a_segment_context_silences_a_rule_that_skips_it_in_that_segment_only() {
    let skip = json!({"contexts": {"skip": ["security"]}});
    let doc = lint_gated(
        &skip,
        vec![
            in_context("p[1]", "We leverage.", "security"),
            in_context("p[2]", "They leverage.", "prose"),
        ],
    );
    assert_eq!(locators(&doc), ["p[2]"]);
}

#[test]
fn an_unregistered_segment_context_is_a_tag_that_adds_to_the_genre_tags() {
    let mut per_document = settings();
    per_document.genre_assignments = Some(Vec::new());
    let rules = [
        tokens(
            "on",
            "leverage",
            &json!({"contexts": {"only": ["invented-tag"]}}),
        ),
        tokens(
            "off",
            "leverage",
            &json!({"contexts": {"skip": ["invented-tag"]}}),
        ),
        tokens(
            "genre",
            "leverage",
            &json!({"contexts": {"only": ["security"]}}),
        ),
    ];
    let engine = Engine::new(vec![ruleset(vec![category("cat", &rules)])], per_document)
        .unwrap()
        .with_resolved_binary_extractor(
            BinaryFormat::Docx,
            Box::new(Stub {
                formats: vec![BinaryFormat::Docx],
                reply: extracted(vec![
                    in_context("p[1]", "We leverage.", "invented-tag"),
                    in_context("p[2]", "They leverage.", "prose"),
                ]),
            }),
        )
        .unwrap();
    let input = BinaryInput::new("a.docx", BYTES)
        .with_format(BinaryFormat::Docx)
        .with_declared_genre("security");
    let (doc, _) = engine.lint_binary(&input).unwrap();
    let by_rule = |id: &str| -> Vec<String> {
        doc.findings
            .iter()
            .filter(|f| f.rule_id().as_str().ends_with(id))
            .map(|f| f.origin().unwrap().locator().as_str().to_owned())
            .collect()
    };
    assert_eq!(by_rule(".on"), ["p[1]"]);
    assert_eq!(by_rule(".off"), ["p[2]"]);
    // The genre's own tag still holds in both segments.
    assert_eq!(by_rule(".genre"), ["p[1]", "p[2]"]);
}

#[test]
fn a_rule_that_only_names_a_segment_tag_as_an_exception_detector_is_not_exempted_by_it() {
    let mut per_document = settings();
    per_document.genre_assignments = Some(Vec::new());
    let rules = [tokens(
        "exc",
        "leverage",
        &json!({"exceptions": [{"name": "invented-tag", "detector": "invented-tag"}]}),
    )];
    let engine = Engine::new(vec![ruleset(vec![category("cat", &rules)])], per_document)
        .unwrap()
        .with_resolved_binary_extractor(
            BinaryFormat::Docx,
            Box::new(Stub {
                formats: vec![BinaryFormat::Docx],
                reply: extracted(vec![
                    in_context("p[1]", "We leverage.", "invented-tag"),
                    in_context("p[2]", "They leverage.", "prose"),
                ]),
            }),
        )
        .unwrap();
    let input = BinaryInput::new("a.docx", BYTES)
        .with_format(BinaryFormat::Docx)
        .with_declared_genre("security");
    let (doc, _) = engine.lint_binary(&input).unwrap();
    assert_eq!(locators(&doc), ["p[1]", "p[2]"]);
}

// --- Extractor outcomes and the validator ---

#[test]
fn output_the_validator_refuses_leaves_the_document_unchecked() {
    let (doc, _) = lint_docx(extracted(vec![
        segment("p[1]", "One."),
        segment("p[1]", "Two."),
    ]));
    assert_eq!(
        codes(&doc.unchecked),
        [("extract-output-invalid", NoticeLevel::Warning)]
    );
    assert_eq!(doc.findings.len(), 0);
}

#[test]
fn an_extractor_budget_failure_names_the_budget_and_limit() {
    let (doc, _) = lint_docx(Reply::Failed(Failure::Budget {
        budget: BudgetName::Segments,
        limit: 1_000_000,
    }));
    assert_eq!(
        codes(&doc.unchecked),
        [("extract-budget", NoticeLevel::Warning)]
    );
    assert_eq!(doc.unchecked[0].data["budget"], json!("segments"));
    assert_eq!(doc.unchecked[0].data["limit"], json!(1_000_000));
}

/// A clock that stands still for its first `still` readings, then jumps one hour ahead.
#[derive(Debug)]
struct Jumping {
    still: u32,
    reads: AtomicU32,
    base: OnceLock<Instant>,
}

impl Clock for Jumping {
    fn now(&self) -> Instant {
        let base = *self.base.get_or_init(Instant::now);
        if self.reads.fetch_add(1, Ordering::Relaxed) < self.still {
            base
        } else {
            base + Duration::from_secs(3600)
        }
    }
}

/// An extractor that fails with the `deadline` budget when the deadline it gets has passed,
/// and otherwise reads one segment.
struct DeadlineCheck;

impl BinaryExtractor for DeadlineCheck {
    fn formats(&self) -> &[BinaryFormat] {
        &[BinaryFormat::Docx]
    }

    fn extract(&self, _format: BinaryFormat, _bytes: &[u8]) -> Reply {
        extracted(Vec::new())
    }

    fn extract_until(&self, _format: BinaryFormat, _bytes: &[u8], deadline: Deadline) -> Reply {
        if deadline.passed() {
            Reply::Failed(Failure::Budget {
                budget: BudgetName::parse("deadline"),
                limit: deadline.limit_ms(),
            })
        } else {
            extracted(vec![segment("p[1]", "Body.")])
        }
    }
}

/// Detection and extraction share one deadline (threat model C9, TM-74). The clock is read
/// once to start the deadline and once before detection reads `[Content_Types].xml`; the
/// extractor's check is the next reading. With `still` at 2 the clock jumps after
/// detection, so the extractor gets a deadline that detection spent.
#[rstest]
#[case::detection_spent_the_deadline(2, &[("extract-budget", NoticeLevel::Warning)])]
#[case::detection_left_time(3, &[])]
fn detection_and_extraction_share_one_deadline(
    #[case] still: u32,
    #[case] unchecked: &[(&str, NoticeLevel)],
) {
    let clock: &'static Jumping = Box::leak(Box::new(Jumping {
        still,
        reads: AtomicU32::new(0),
        base: OnceLock::new(),
    }));
    let bytes = ooxml(DOCX_MAIN);
    let (doc, _) = engine(&[dull()])
        .with_resolved_binary_extractor(BinaryFormat::Docx, Box::new(DeadlineCheck))
        .unwrap()
        .lint_binary(&BinaryInput::new("docs/guide.docx", &bytes).with_clock(clock))
        .unwrap();
    assert_eq!(codes(&doc.unchecked), unchecked);
    assert_eq!(clock.reads.load(Ordering::Relaxed), 3);
}

#[test]
fn an_extractor_failure_keeps_its_code() {
    for (failure, code) in [
        (Failure::Encrypted, "binary-encrypted"),
        (Failure::Malformed, "extract-malformed"),
        (
            Failure::Declined(slopvac_extract::DeclineReason::VariantUnsupported),
            "binary-input-declined",
        ),
    ] {
        let (doc, _) = lint_docx(Reply::Failed(failure));
        assert_eq!(codes(&doc.unchecked), [(code, NoticeLevel::Warning)]);
        assert_eq!(doc.unchecked[0].path.as_deref(), Some("docs/guide.docx"));
    }
}

#[test]
fn an_extractor_for_a_format_the_builtin_reads_is_refused() {
    let builtin = engine(&[dull()]).with_binary_extractors(vec![Box::new(Stub {
        formats: vec![BinaryFormat::DrawioPng],
        reply: extracted(Vec::new()),
    })]);
    assert!(builtin.is_err(), "the built-in extractor reads drawio-png");
}

/// TM-66: a built-in format never goes to a plugin unless the host resolved the hook, so a
/// first-party read sends nothing out of process.
#[test]
fn an_unresolved_extractor_for_an_office_format_is_refused() {
    // The H43 shape: a hook claims docx, which the built-in extractor reads, and the host
    // resolved nothing.
    let err = engine(&[dull()])
        .with_binary_extractors(vec![stub_of(&[BinaryFormat::Docx], "leverage")])
        .err()
        .expect("the built-in extractor reads docx");
    assert!(matches!(err, EngineError::Internal(_)), "{err:?}");
}

/// A stub that reads `formats` and answers with one segment of `text`.
fn stub_of(formats: &[BinaryFormat], text: &str) -> Box<dyn BinaryExtractor> {
    Box::new(Stub {
        formats: formats.to_vec(),
        reply: extracted(vec![segment("replacement/label", text)]),
    })
}

#[test]
fn a_host_resolved_extractor_replaces_the_builtin_for_its_format() {
    let rules = [tokens("greet", "hello", &json!({}))];
    let (doc, _) = engine(&rules)
        .with_resolved_binary_extractor(
            BinaryFormat::DrawioPng,
            stub_of(&[BinaryFormat::DrawioPng], "hello from the plugin"),
        )
        .unwrap()
        .lint_binary(&BinaryInput::new("flow.drawio.png", SYNTHETIC_DRAWIO))
        .unwrap();
    assert_eq!(doc.unchecked.len(), 0, "{:?}", doc.unchecked);
    assert_eq!(doc.findings.len(), 1);
    let origin = doc.findings[0].origin().unwrap();
    assert_eq!(origin.locator().as_str(), "replacement/label");
}

#[test]
fn two_unresolved_extractors_for_one_format_stay_refused_after_a_resolution() {
    let engine = engine(&[dull()])
        .with_resolved_binary_extractor(
            BinaryFormat::DrawioPng,
            stub_of(&[BinaryFormat::DrawioPng], "x"),
        )
        .unwrap();
    let err = engine
        .with_binary_extractors(vec![stub_of(&[BinaryFormat::DrawioPng], "y")])
        .err()
        .expect("an unresolved second reader is refused");
    assert!(matches!(err, EngineError::Internal(_)), "{err:?}");
}

#[test]
fn a_resolved_extractor_does_not_take_over_its_other_formats() {
    let engine = engine(&[dull()])
        .with_resolved_binary_extractor(
            BinaryFormat::DrawioPng,
            stub_of(&[BinaryFormat::DrawioPng, BinaryFormat::Docx], "leverage"),
        )
        .unwrap();
    let locator = |engine: &Engine| {
        let (doc, _) = engine
            .lint_binary(&BinaryInput::new("a.docx", &docx_with_leverage()))
            .unwrap();
        assert_eq!(doc.findings.len(), 1);
        doc.findings[0]
            .origin()
            .unwrap()
            .locator()
            .as_str()
            .to_owned()
    };
    // Docx was not resolved to the extractor, so the built-in Office extractor reads it.
    assert_eq!(locator(&engine), "word/document.xml#w:p[1]");
    // A host extractor for docx is still refused without a resolution, since the built-in
    // one reads docx.
    let err = engine
        .with_binary_extractors(vec![stub_of(&[BinaryFormat::Docx], "leverage")])
        .err()
        .expect("the built-in extractor reads docx");
    assert!(matches!(err, EngineError::Internal(_)), "{err:?}");
}

#[test]
fn a_resolution_leaves_the_other_formats_of_the_old_reader() {
    // The built-in Office extractor reads docx and pptx. Resolving docx takes docx from it
    // and leaves pptx.
    let engine = engine(&[dull()])
        .with_resolved_binary_extractor(
            BinaryFormat::Docx,
            stub_of(&[BinaryFormat::Docx], "leverage"),
        )
        .unwrap();
    let locator = |path: &str, bytes: &[u8]| {
        let (doc, _) = engine.lint_binary(&BinaryInput::new(path, bytes)).unwrap();
        assert_eq!(doc.findings.len(), 1, "{path}");
        doc.findings[0]
            .origin()
            .unwrap()
            .locator()
            .as_str()
            .to_owned()
    };
    assert_eq!(
        locator("a.pptx", &pptx_with_leverage()),
        "ppt/slides/slide1.xml#p:sp[@id=2]/a:p[1]"
    );
    assert_eq!(
        locator("a.docx", &docx_with_leverage()),
        "replacement/label"
    );
}

#[test]
fn a_resolved_extractor_that_does_not_read_the_format_is_refused() {
    let err = engine(&[dull()])
        .with_resolved_binary_extractor(
            BinaryFormat::DrawioPng,
            stub_of(&[BinaryFormat::Docx], "leverage"),
        )
        .err()
        .expect("an extractor that does not list the format is refused");
    assert!(
        matches!(
            err,
            EngineError::ResolvedExtractorNotRead {
                format: "drawio-png"
            }
        ),
        "{err:?}"
    );
}

// --- Detection ---

fn detect(path: &str, bytes: &[u8]) -> Result<(Document, Vec<Notice>), EngineError> {
    engine(&[dull()]).lint_binary(&BinaryInput::new(path, bytes))
}

#[test]
fn an_odf_template_maps_to_the_document_format() {
    let ott = zip(&[(
        "mimetype",
        b"application/vnd.oasis.opendocument.text-template",
    )]);
    // A resolved odt stub takes the format over, so its segment proves the format.
    let (doc, _) = engine(&[dull()])
        .with_resolved_binary_extractor(
            BinaryFormat::Odt,
            stub_of(&[BinaryFormat::Odt], "We leverage."),
        )
        .unwrap()
        .lint_binary(&BinaryInput::new("letter.ott", &ott))
        .unwrap();
    assert_eq!(origins(&doc), [("s1".to_owned(), 3, 11)]);
}

#[test]
fn a_stored_epub_mimetype_wins_over_content_types_and_the_name() {
    let both = zip(&[
        ("mimetype", b"application/epub+zip"),
        ("[Content_Types].xml", content_types(DOCX_MAIN).as_bytes()),
    ]);
    let err = detect("book.docx", &both).unwrap_err();
    assert_eq!(
        err,
        EngineError::Unsupported {
            format: Some("epub")
        }
    );
}

/// A genre whose one text signal backtracks past the match limit even on empty text. Each
/// of the 64 groups matches the empty string by either branch, and `\\b` never matches.
const EXHAUSTING_GENRE: &str = "- schema_version: 3
  id: exhausting
  detect:
    min_score: 1
    signals:
      - { kind: text, pattern: '(?:|){64}\\b', weight: 5 }
";

/// When genre selection fails for a file in a format that no extractor reads, the read
/// reports the format as unsupported, so a walk can still pass the file over.
#[test]
fn a_failed_genre_does_not_hide_an_unsupported_format() {
    let mut per_document = settings();
    per_document.genre_assignments = Some(Vec::new());
    let registry = slopvac_context::GenreRegistry::new(
        slopvac_context::parse_genres(EXHAUSTING_GENRE).unwrap(),
        "exhausting",
    )
    .unwrap();
    let engine = Engine::new(Vec::new(), per_document)
        .unwrap()
        .with_genres(registry)
        .unwrap();
    let empty = Input::new("empty.md", "");
    let pre = engine.preparse(&empty).unwrap();
    assert!(
        engine.detect_genre(&empty, &pre).is_err(),
        "genre selection fails on empty text"
    );
    let epub = zip(&[("mimetype", b"application/epub+zip")]);

    let err = engine
        .read_binary(&BinaryInput::new("book.docx", &epub))
        .unwrap_err();

    assert_eq!(
        err,
        EngineError::Unsupported {
            format: Some("epub")
        }
    );
}

#[test]
fn a_stored_epub_mimetype_wins_when_content_types_do_not_parse() {
    let broken = zip(&[
        ("mimetype", b"application/epub+zip"),
        ("[Content_Types].xml", b"<Types"),
    ]);
    let err = detect("book.docx", &broken).unwrap_err();
    assert_eq!(
        err,
        EngineError::Unsupported {
            format: Some("epub")
        }
    );
}

#[test]
fn a_name_outside_the_format_table_is_not_a_binary_input() {
    let err = detect("notes.txt", &ooxml(DOCX_MAIN)).unwrap_err();
    assert_eq!(err, EngineError::Unsupported { format: None });
}

#[test]
fn bytes_that_disagree_with_the_name_are_a_format_mismatch() {
    let cases: [(&str, Vec<u8>); 4] = [
        ("a.docx", ooxml(PPTX_MAIN)),
        ("a.docx", zip(&[("word/document.xml", b"<w/>")])),
        ("a.docx", b"plain text".to_vec()),
        (
            "a.odt",
            zip(&[(
                "mimetype",
                b"application/vnd.oasis.opendocument.spreadsheet",
            )]),
        ),
    ];
    for (path, bytes) in cases {
        let (doc, notices) = detect(path, &bytes).unwrap();
        assert_eq!(
            codes(&doc.unchecked),
            [("binary-format-mismatch", NoticeLevel::Warning)],
            "{path}"
        );
        assert_eq!(notices.len(), 0);
        assert_eq!((doc.words, doc.findings.len()), (0, 0));
    }
}

/// A package that the reader refuses under a name outside the OOXML and ODF families is
/// still a format mismatch (plugin-protocol.md section 5.5.1), not a broken package.
#[test]
fn a_refused_zip_under_a_name_outside_the_zip_families_is_a_format_mismatch() {
    let broken = zip(&[("[Content_Types].xml", b"<Types")]);
    for path in ["a.pdf", "a.png", "a.drawio.png", "a.epub"] {
        let (doc, _) = detect(path, &broken).unwrap();
        assert_eq!(
            codes(&doc.unchecked),
            [("binary-format-mismatch", NoticeLevel::Warning)],
            "{path}"
        );
    }
}

/// A `[Content_Types].xml` that does not parse is a package the reader refuses, so the
/// document is `extract-malformed` (plugin-protocol.md section 5.5.4), not a format mismatch.
#[test]
fn a_content_types_part_that_does_not_parse_is_malformed() {
    let broken = zip(&[("[Content_Types].xml", b"<Types")]);
    let (doc, _) = detect("a.docx", &broken).unwrap();
    assert_eq!(
        codes(&doc.unchecked),
        [("extract-malformed", NoticeLevel::Warning)]
    );
}

#[test]
fn an_office_name_on_a_compound_file_is_encrypted() {
    let (doc, _) = detect("a.docx", b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest").unwrap();
    assert_eq!(
        codes(&doc.unchecked),
        [("binary-encrypted", NoticeLevel::Warning)]
    );
}

#[test]
fn a_plain_png_without_a_source_is_an_info_notice() {
    let (doc, notices) = detect("figure.PNG", &png_without_source()).unwrap();
    assert_eq!(doc.unchecked.len(), 0);
    assert_eq!(codes(&notices), [("binary-no-source", NoticeLevel::Info)]);
    assert_eq!(notices[0].path.as_deref(), Some("figure.PNG"));
}

#[test]
fn a_malformed_plain_png_leaves_the_document_unchecked() {
    let mut bytes = SYNTHETIC_DRAWIO.to_vec();
    bytes[45] ^= 0xFF;
    let (doc, notices) = detect("figure.png", &bytes).unwrap();
    assert_eq!(
        codes(&doc.unchecked),
        [("extract-malformed", NoticeLevel::Warning)]
    );
    assert_eq!(notices.len(), 0);
}

// --- The built-in PNG adapter, on a real draw.io file ---

#[test]
fn a_drawio_png_lints_each_label_with_its_origin() {
    let rules = [tokens("greet", "hello", &json!({}))];
    for path in ["flow.drawio.png", "figure.png"] {
        let (doc, _) = engine(&rules)
            .lint_binary(&BinaryInput::new(path, SYNTHETIC_DRAWIO))
            .unwrap();
        assert_eq!(doc.unchecked.len(), 0, "{path}: {:?}", doc.unchecked);
        assert_eq!(origins(&doc), [("s3".to_owned(), 0, 5)], "{path}");
        let origin = doc.findings[0].origin().unwrap();
        assert_eq!(origin.locator().as_str(), "drawio/Page-1/edge[4]");
        assert_eq!(doc.findings[0].matched_text(), "hello");
        assert_eq!(doc.words, 4, "Alice, Bob & Co, hello");
    }
}

/// A host that names the file by another name, such as a symlink's, has the engine detect the
/// format by that name while the document keeps the path.
#[test]
fn the_name_picks_the_format_of_an_extensionless_path() {
    let rules = [tokens("greet", "hello", &json!({}))];
    let input = BinaryInput::new("blob", SYNTHETIC_DRAWIO).with_name("flow.drawio.png");
    let (doc, _) = engine(&rules).lint_binary(&input).unwrap();
    assert_eq!(
        (doc.path.as_str(), origins(&doc)),
        ("blob", vec![("s3".to_owned(), 0, 5)])
    );
}

#[test]
fn a_drawio_png_finding_matches_the_text_path_for_its_label() {
    let rules = [tokens("greet", "hello", &json!({}))];
    let engine = engine(&rules);
    let (binary, _) = engine
        .lint_binary(&BinaryInput::new("flow.drawio.png", SYNTHETIC_DRAWIO))
        .unwrap();
    let plain = engine
        .lint(&Input::markdown("flow.drawio.png", "hello"))
        .unwrap();
    let key = |d: &Document| {
        d.findings
            .iter()
            .map(|f| (f.rule_id().clone(), f.severity(), f.message().clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(key(&binary), key(&plain));
}

/// The synthetic draw.io PNG with its `mxfile` chunk replaced by one whose only labelled
/// cell has the id `id` and the label `hello`.
fn drawio_png_with_cell_id(id: &str) -> Vec<u8> {
    let xml = format!(
        r#"<mxfile><diagram id="d1" name="Page-1"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/><mxCell id="{id}" value="hello" vertex="1" parent="1"/></root></mxGraphModel></diagram></mxfile>"#
    );
    let mut data = b"mxfile\0".to_vec();
    for b in xml.bytes() {
        if b.is_ascii_alphanumeric() {
            data.push(b);
        } else {
            data.extend_from_slice(format!("%{b:02X}").as_bytes());
        }
    }
    let mut chunk = Vec::new();
    chunk.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
    let typed: Vec<u8> = [b"tEXt".as_slice(), &data].concat();
    chunk.extend_from_slice(&typed);
    chunk.extend_from_slice(&crc32(&typed).to_be_bytes());
    // The signature and `IHDR` end at 33; the `tEXt` chunk holds 976 bytes of data; the image
    // data and `IEND` follow it.
    let tail = 33 + 12 + 976;
    [&SYNTHETIC_DRAWIO[..33], &chunk, &SYNTHETIC_DRAWIO[tail..]].concat()
}

#[rstest]
#[case::lrm('\u{200E}')]
#[case::rlm('\u{200F}')]
#[case::alm('\u{61C}')]
fn a_mark_in_a_drawio_png_cell_id_never_reaches_the_report_raw(#[case] mark: char) {
    let rules = [tokens("greet", "hello", &json!({}))];
    let png = drawio_png_with_cell_id(&format!("a{mark}b"));
    let (doc, _) = engine(&rules)
        .lint_binary(&BinaryInput::new("flow.drawio.png", &png))
        .unwrap();
    assert_no_raw_mark(&doc);
    assert!(
        !doc.findings.is_empty() || !doc.unchecked.is_empty(),
        "the marked cell is neither reported nor refused"
    );
}

/// Invariant, not a regression: the text path never gives a finding an origin, so a mark in a
/// cell id has no locator to reach. This passes on `main` too; the red-first regressions are
/// the binary tests above.
#[rstest]
#[case::lrm('\u{200E}')]
#[case::rlm('\u{200F}')]
#[case::alm('\u{61C}')]
fn a_mark_in_a_drawio_text_cell_id_yields_a_finding_without_an_origin(#[case] mark: char) {
    let rules = [rule(
        "run-on",
        &json!({"kind": "structure", "check": "diagram-label-run-on"}),
        &json!({"scope": "diagram-label"}),
    )];
    let source = format!(
        "<mxfile><diagram id=\"d1\" name=\"Page-1\"><mxGraphModel><root>\
         <mxCell id=\"0\"/><mxCell id=\"1\" parent=\"0\"/>\
         <mxCell id=\"a{mark}b\" value=\"send the request to the remote service now\" vertex=\"1\" parent=\"1\"/>\
         </root></mxGraphModel></diagram></mxfile>"
    );
    let doc = engine(&rules)
        .lint(&Input::diagram("flow.drawio", &source, Format::Drawio))
        .unwrap();
    assert_eq!(doc.findings.len(), 1, "{:?}", doc.findings);
    assert!(doc.findings[0].origin().is_none());
    assert_no_raw_mark(&doc);
}

#[test]
fn the_drawio_png_builder_reads_back_an_unmarked_id() {
    let rules = [tokens("greet", "hello", &json!({}))];
    let png = drawio_png_with_cell_id("a");
    let (doc, _) = engine(&rules)
        .lint_binary(&BinaryInput::new("flow.drawio.png", &png))
        .unwrap();
    assert_eq!(doc.unchecked.len(), 0, "{:?}", doc.unchecked);
    assert_eq!(
        doc.findings[0].origin().unwrap().locator().as_str(),
        "drawio/Page-1/node[a]"
    );
}

const EXCALIDRAW_SMILEY: &[u8] =
    include_bytes!("../../slopvac-diagrams/tests/fixtures/png/excalidraw-smiley_embedded_v2.png");
const PLANTUML_ITXT: &[u8] =
    include_bytes!("../../slopvac-diagrams/tests/fixtures/png/plantuml-1.2026.10-itxt-hello.png");
const PLANTUML_ZTXT: &[u8] =
    include_bytes!("../../slopvac-diagrams/tests/fixtures/png/plantuml-1.2018.8-ztxt-hello.png");
const EXCALIDRAW_KEYWORD: &str = "application/vnd.excalidraw+json";

/// The `(label, segment, start, end)` of each finding of a diagram PNG.
fn labelled(doc: &Document) -> Vec<(String, String, usize, usize)> {
    doc.findings
        .iter()
        .map(|f| {
            let o = f.origin().expect("a diagram finding has an origin");
            (
                o.label().as_str().to_owned(),
                o.segment().as_str().to_owned(),
                o.range().start(),
                o.range().end(),
            )
        })
        .collect()
}

fn png_chunk(kind: [u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(data.len()).unwrap().to_be_bytes().to_vec();
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let mut checked = kind.to_vec();
    checked.extend_from_slice(data);
    out.extend_from_slice(&crc32(&checked).to_be_bytes());
    out
}

/// A PNG with one `tEXt` chunk of `keyword` and `value`.
fn png_with_text(keyword: &str, value: &str) -> Vec<u8> {
    let mut text = keyword.as_bytes().to_vec();
    text.push(0);
    text.extend_from_slice(value.as_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend(png_chunk(
        *b"IHDR",
        &[0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0],
    ));
    out.extend(png_chunk(*b"tEXt", &text));
    out.extend(png_chunk(*b"IDAT", b"pixels"));
    out.extend(png_chunk(*b"IEND", &[]));
    out
}

#[test]
fn an_excalidraw_png_lints_its_text_element_with_its_origin() {
    let rules = [tokens("smile", "\u{1f600}", &json!({}))];
    let (doc, _) = engine(&rules)
        .lint_binary(&BinaryInput::new("board.excalidraw.png", EXCALIDRAW_SMILEY))
        .unwrap();
    assert_eq!(doc.unchecked.len(), 0, "{:?}", doc.unchecked);
    assert_eq!(doc.findings.len(), 1);
    let origin = doc.findings[0].origin().unwrap();
    assert_eq!(
        origin.label().as_str(),
        "excalidraw/text[cNkxk0RfgJPpJRdvC2LDL]"
    );
    assert_eq!(
        origin.locator().as_str(),
        "excalidraw/text[cNkxk0RfgJPpJRdvC2LDL]"
    );
    assert_eq!((origin.range().start(), origin.range().end()), (0, 4));
}

/// A pattern rule that matches only a label whose whole text is `text`, which has no
/// pattern syntax.
fn whole_label(id: &str, text: &str) -> serde_json::Value {
    rule(
        id,
        &json!({"kind": "pattern", "pattern": format!(r"\A{text}\z")}),
        &json!({}),
    )
}

#[rstest]
#[case::itxt(PLANTUML_ITXT)]
#[case::ztxt(PLANTUML_ZTXT)]
fn a_plantuml_png_lints_its_message_and_note_whatever_its_chunk_type(#[case] bytes: &[u8]) {
    let rules = [
        whole_label("greet", "Hello there"),
        whole_label("note", "A note"),
    ];
    let (doc, _) = engine(&rules)
        .lint_binary(&BinaryInput::new("figure.png", bytes))
        .unwrap();
    assert_eq!(doc.unchecked.len(), 0, "{:?}", doc.unchecked);
    assert_eq!(
        labelled(&doc),
        [
            (
                "plantuml.sequence/message[Alice -> Bob]".to_owned(),
                "s1".to_owned(),
                0,
                11
            ),
            (
                "plantuml.sequence/note[note]".to_owned(),
                "s2".to_owned(),
                0,
                6
            ),
        ]
    );
    let matched: Vec<_> = doc
        .findings
        .iter()
        .map(slopvac_model::Finding::matched_text)
        .collect();
    assert_eq!(matched, ["Hello there", "A note"]);
    assert_eq!(doc.words, 4, "Hello there, A note");
}

#[rstest]
#[case::excalidraw_by_suffix(
    "board.excalidraw.png",
    EXCALIDRAW_SMILEY,
    BinaryFormat::ExcalidrawPng
)]
#[case::excalidraw_by_sniffing("figure.png", EXCALIDRAW_SMILEY, BinaryFormat::ExcalidrawPng)]
#[case::plantuml_itxt("figure.png", PLANTUML_ITXT, BinaryFormat::PlantumlPng)]
#[case::plantuml_ztxt("figure.png", PLANTUML_ZTXT, BinaryFormat::PlantumlPng)]
fn detection_names_each_diagram_png_by_suffix_or_by_sniffing(
    #[case] path: &str,
    #[case] bytes: &[u8],
    #[case] format: BinaryFormat,
) {
    // A resolved stub takes the format over, so its segment proves the format.
    let engine = engine(&[dull()])
        .with_resolved_binary_extractor(format, stub_of(&[format], "We leverage."))
        .unwrap();
    let (doc, _) = engine.lint_binary(&BinaryInput::new(path, bytes)).unwrap();
    assert_eq!(origins(&doc), [("s1".to_owned(), 3, 11)]);
}

/// `leverage` is the word of the `dull` rule, so a linted label shows as a finding.
const PLANTUML_ONCE: &str = "@startuml\nA -> B : leverage\n@enduml\n";
const PLANTUML_TWICE: &str = "@startuml\nA -> B : leverage\nA -> B : leverage\n@enduml\n";
const EXCALIDRAW_ONCE: &str =
    r#"{"type":"excalidraw","version":2,"elements":[{"id":"a","type":"text","text":"leverage"}]}"#;
const EXCALIDRAW_TWICE: &str = r#"{"type":"excalidraw","version":2,"elements":[{"id":"a","type":"text","text":"leverage"},{"id":"a","type":"text","text":"leverage"}]}"#;

fn lint_dull(path: &str, bytes: &[u8]) -> Document {
    detect(path, bytes).unwrap().0
}

/// A one-page draw.io file with a node for each entry of `ids`, each with the word of the
/// `dull` rule as its label. A `None` entry has no id.
fn drawio_nodes(ids: &[Option<&str>]) -> String {
    let cells = ids
        .iter()
        .map(|id| {
            let id = id.map_or_else(String::new, |id| format!(r#" id="{id}""#));
            format!(r#"<mxCell{id} value="leverage" vertex="1"/>"#)
        })
        .collect::<Vec<_>>()
        .concat();
    format!(
        r#"<mxfile><diagram name="P"><mxGraphModel><root>{cells}</root></mxGraphModel></diagram></mxfile>"#
    )
}

#[rstest]
#[case::drawio(
    "twice.drawio.png",
    "mxfile",
    &drawio_nodes(&[Some("n")]),
    &drawio_nodes(&[Some("n"), Some("n"), None]),
    &["drawio/P/node[n]", "drawio/P/node[n][2]", "drawio/P/node[?]"],
)]
#[case::plantuml(
    "twice.png",
    "plantuml",
    PLANTUML_ONCE,
    PLANTUML_TWICE,
    &["plantuml.sequence/message[A -> B]", "plantuml.sequence/message[A -> B][2]"],
)]
#[case::excalidraw(
    "twice.excalidraw.png",
    EXCALIDRAW_KEYWORD,
    EXCALIDRAW_ONCE,
    EXCALIDRAW_TWICE,
    &["excalidraw/text[a]", "excalidraw/text[a][2]"],
)]
fn a_repeated_logical_name_lints_each_label_with_an_occurrence_suffix(
    #[case] path: &str,
    #[case] keyword: &str,
    #[case] once: &str,
    #[case] twice: &str,
    #[case] want: &[&str],
) {
    let doc = lint_dull(path, &png_with_text(keyword, twice));
    assert_eq!(doc.unchecked.len(), 0, "{:?}", doc.unchecked);
    assert_eq!(locators(&doc), want);
    assert!(doc.findings.iter().all(|f| f.matched_text() == "leverage"));

    // The first label keeps its locator with or without a repeat after it.
    let control = lint_dull(path, &png_with_text(keyword, once));
    assert_eq!(control.unchecked.len(), 0, "{:?}", control.unchecked);
    assert_eq!(locators(&control), want[..1]);
}

#[rstest]
#[case::suffix_last(
    &["a", "a", "a][2"],
    &["drawio/P/node[a]", "drawio/P/node[a][3]", "drawio/P/node[a][2]"],
)]
#[case::suffix_first(
    &["a][2", "a", "a"],
    &["drawio/P/node[a][2]", "drawio/P/node[a]", "drawio/P/node[a][3]"],
)]
#[case::suffix_between(
    &["a", "a][2", "a"],
    &["drawio/P/node[a]", "drawio/P/node[a][2]", "drawio/P/node[a][3]"],
)]
fn an_id_that_spells_a_suffix_takes_or_leaves_the_next_free_ordinal(
    #[case] ids: &[&str],
    #[case] want: &[&str],
) {
    let ids: Vec<_> = ids.iter().copied().map(Some).collect();
    let bytes = png_with_text("mxfile", &drawio_nodes(&ids));
    let first = lint_dull("hostile.drawio.png", &bytes);
    assert_eq!(first.unchecked.len(), 0, "{:?}", first.unchecked);
    assert_eq!(locators(&first), want);
    let again = lint_dull("hostile.drawio.png", &bytes);
    assert_eq!(locators(&again), locators(&first));
}

// --- Fix ---

#[test]
fn a_fix_cannot_be_put_on_a_finding_of_a_binary_host() {
    let (doc, _) = lint_docx(extracted(vec![segment("p[1]", "We leverage.")]));
    let fix = Fix::new(vec![Edit {
        span: Span::new(3, 11).unwrap(),
        text: "use".to_owned(),
    }])
    .unwrap();
    assert_eq!(
        doc.findings[0].clone().with_fix(Some(fix)),
        Err(FindingError::OriginWithFix)
    );
}

// --- The built-in Office adapter, on real packages ---

const PACKAGE_RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const OFFICE_DOCUMENT: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
const WORD_NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
const PRESENTATION_NS: &str = concat!(
    r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" "#,
    r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" "#,
    r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#,
);
const SHEET_NS: &str = concat!(
    r#"xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" "#,
    r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#,
);
const ODF_NS: &str = concat!(
    r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" "#,
    r#"xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" "#,
    r#"xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" "#,
    r#"xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0""#,
);

/// An OOXML package: `main` of content type `main_type`, related from the package root, and
/// the other `parts`, each with its content type and XML.
fn package(main: &str, main_type: &str, parts: &[(&str, &str, String)]) -> Vec<u8> {
    package_with(main, main_type, parts, zip)
}

fn package_with(
    main: &str,
    main_type: &str,
    parts: &[(&str, &str, String)],
    write: ZipWriterFn,
) -> Vec<u8> {
    let mut types = format!(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/{main}" ContentType="{main_type}"/>"#
    );
    for (name, content_type, _) in parts.iter().filter(|(name, _, _)| *name != main) {
        write!(
            types,
            r#"<Override PartName="/{name}" ContentType="{content_type}"/>"#
        )
        .unwrap();
    }
    types.push_str("</Types>");
    let root = format!(
        r#"<Relationships xmlns="{PACKAGE_RELS}"><Relationship Id="rId1" Type="{OFFICE_DOCUMENT}" Target="{main}"/></Relationships>"#
    );
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", root.as_bytes()),
    ];
    entries.extend(parts.iter().map(|(n, _, xml)| (*n, xml.as_bytes())));
    write(&entries)
}

fn relationships(kind: &str, target: &str) -> String {
    format!(
        r#"<Relationships xmlns="{PACKAGE_RELS}"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}" Target="{target}"/></Relationships>"#
    )
}

const SLIDE_TYPE: &str = "application/vnd.openxmlformats-officedocument.presentationml.slide+xml";
const SHEET_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";

fn docx_with_leverage() -> Vec<u8> {
    let document = format!(
        "<w:document {WORD_NS}><w:body><w:p><w:r><w:t>We leverage.</w:t></w:r></w:p></w:body></w:document>"
    );
    package(
        "word/document.xml",
        DOCX_MAIN,
        &[("word/document.xml", DOCX_MAIN, document)],
    )
}

fn pptx_with_leverage() -> Vec<u8> {
    let presentation = format!(
        r#"<p:presentation {PRESENTATION_NS}><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#
    );
    let slide = format!(
        r#"<p:sld {PRESENTATION_NS}><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/><p:sp><p:nvSpPr><p:cNvPr id="2" name="S"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:p><a:r><a:t>We leverage.</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
    );
    package(
        "ppt/presentation.xml",
        PPTX_MAIN,
        &[
            ("ppt/presentation.xml", PPTX_MAIN, presentation),
            (
                "ppt/_rels/presentation.xml.rels",
                "application/vnd.openxmlformats-package.relationships+xml",
                relationships("slide", "slides/slide1.xml"),
            ),
            ("ppt/slides/slide1.xml", SLIDE_TYPE, slide),
        ],
    )
}

fn xlsx_with_leverage() -> Vec<u8> {
    let workbook = format!(
        r#"<workbook {SHEET_NS}><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let sheet = format!(
        r#"<worksheet {SHEET_NS}><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>We leverage.</t></is></c></row></sheetData></worksheet>"#
    );
    package(
        "xl/workbook.xml",
        XLSX_MAIN,
        &[
            ("xl/workbook.xml", XLSX_MAIN, workbook),
            (
                "xl/_rels/workbook.xml.rels",
                "application/vnd.openxmlformats-package.relationships+xml",
                relationships("worksheet", "worksheets/sheet1.xml"),
            ),
            ("xl/worksheets/sheet1.xml", SHEET_TYPE, sheet),
        ],
    )
}

/// An `OpenDocument` package of `mimetype` whose `office:<kind>` body holds `body`.
fn odf(mimetype: &str, kind: &str, body: &str) -> Vec<u8> {
    let content = format!(
        r#"<office:document-content {ODF_NS} office:version="1.3"><office:body><office:{kind}>{body}</office:{kind}></office:body></office:document-content>"#
    );
    let manifest = format!(
        r#"<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.3"><manifest:file-entry manifest:full-path="/" manifest:media-type="{mimetype}"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>"#
    );
    zip(&[
        ("mimetype", mimetype.as_bytes()),
        ("META-INF/manifest.xml", manifest.as_bytes()),
        ("content.xml", content.as_bytes()),
    ])
}

const TEXT_P: &str = "<text:p>We leverage.</text:p>";

fn odt_with_leverage() -> Vec<u8> {
    odf("application/vnd.oasis.opendocument.text", "text", TEXT_P)
}

fn odp_with_leverage() -> Vec<u8> {
    let body = format!("<draw:page><draw:custom-shape>{TEXT_P}</draw:custom-shape></draw:page>");
    odf(
        "application/vnd.oasis.opendocument.presentation",
        "presentation",
        &body,
    )
}

fn ods_with_leverage() -> Vec<u8> {
    let body = format!(
        r#"<table:table table:name="Sheet"><table:table-row><table:table-cell office:value-type="string">{TEXT_P}</table:table-cell></table:table-row></table:table>"#
    );
    odf(
        "application/vnd.oasis.opendocument.spreadsheet",
        "spreadsheet",
        &body,
    )
}

/// With no extractor registered by the test, the engine reads each Office and ODF package
/// itself: one finding at the matched word, with the origin of its paragraph, shape, cell or
/// text block and no fix.
#[rstest]
#[case::docx("guide.docx", docx_with_leverage(), "word/document.xml#w:p[1]")]
#[case::pptx(
    "deck.pptx",
    pptx_with_leverage(),
    "ppt/slides/slide1.xml#p:sp[@id=2]/a:p[1]"
)]
#[case::xlsx("sheet.xlsx", xlsx_with_leverage(), "xl/worksheets/sheet1.xml#A1")]
#[case::odt("letter.odt", odt_with_leverage(), "content.xml#text:p[1]")]
#[case::odp("deck.odp", odp_with_leverage(), "content.xml#text:p[1]")]
#[case::ods("sheet.ods", ods_with_leverage(), "content.xml#table[1]/A1")]
fn the_builtin_office_extractor_lints_a_real_package_with_its_origin(
    #[case] path: &str,
    #[case] bytes: Vec<u8>,
    #[case] locator: &str,
) {
    let (doc, _) = engine(&[dull()])
        .lint_binary(&BinaryInput::new(path, &bytes))
        .unwrap();
    assert_eq!(doc.unchecked.len(), 0, "{path}: {:?}", doc.unchecked);
    assert_eq!(doc.findings.len(), 1, "{path}");
    let finding = &doc.findings[0];
    let origin = finding.origin().expect("an origin");
    assert_eq!(origin.locator().as_str(), locator, "{path}");
    assert_eq!(origin.segment().as_str(), "s1", "{path}");
    assert_eq!((origin.range().start(), origin.range().end()), (3, 11));
    assert_eq!(finding.matched_text(), "leverage");
    assert!(finding.fix().is_none(), "{path}");
}

// --- Container offsets of Office entries ---

const PARAGRAPHS: [&str; 2] = ["Café résumé — leverage it.", "Naïve 日本語 leverage too."];

fn two_paragraph_docx(write: ZipWriterFn) -> Vec<u8> {
    let mut body = String::new();
    for t in PARAGRAPHS {
        write!(body, "<w:p><w:r><w:t>{t}</w:t></w:r></w:p>").unwrap();
    }
    let document = format!("<w:document {WORD_NS}><w:body>{body}</w:body></w:document>");
    package_with(
        "word/document.xml",
        DOCX_MAIN,
        &[("word/document.xml", DOCX_MAIN, document)],
        write,
    )
}

/// Per finding: the segment text range, the matched text and the container span.
type Offsets = ((usize, usize), String, (usize, usize));

fn container_offsets(bytes: &[u8]) -> Vec<Offsets> {
    let (doc, _) = engine(&[dull()])
        .lint_binary(&BinaryInput::new("a.docx", bytes))
        .unwrap();
    doc.findings
        .iter()
        .map(|f| {
            let range = f.origin().unwrap().range();
            let span = f.extent().unwrap().span;
            (
                (range.start(), range.end()),
                f.matched_text().to_owned(),
                (span.start(), span.end()),
            )
        })
        .collect()
}

fn find(haystack: &[u8], needle: &str) -> usize {
    haystack
        .windows(needle.len())
        .position(|w| w == needle.as_bytes())
        .unwrap()
}

#[test]
fn a_stored_entry_reports_the_container_bytes_of_its_paragraph() {
    let bytes = two_paragraph_docx(zip);
    let found = container_offsets(&bytes);
    assert_eq!(found.len(), 2);
    for (text, (range, matched, span)) in PARAGRAPHS.iter().zip(found) {
        let at = text.find("leverage").unwrap();
        assert_eq!(range, (at, at + "leverage".len()), "{text}");
        assert_eq!(matched, "leverage");
        let start = find(&bytes, text);
        assert_eq!(span, (start, start + text.len()), "{text}");
    }
}

#[test]
fn a_deflated_entry_reports_its_whole_compressed_data() {
    let bytes = two_paragraph_docx(deflated_zip);
    let found = container_offsets(&bytes);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].2, found[1].2, "both findings share the entry data");
    let (start, end) = found[0].2;
    assert!(start < end && end <= bytes.len());
    // The span is the data of the `word/document.xml` entry: a stored deflate block of
    // 5 header bytes and the whole part.
    let part = &bytes[start + 5..end];
    assert_eq!(bytes[start], 1);
    assert!(part.starts_with(b"<w:document"), "{start}..{end}");
    assert!(part.ends_with(b"</w:document>"), "{start}..{end}");
    for (text, (range, ..)) in PARAGRAPHS.iter().zip(&found) {
        let at = text.find("leverage").unwrap();
        assert_eq!(*range, (at, at + "leverage".len()));
    }
}

/// A ZIP package whose entries are deflated, written as one stored deflate block each, so
/// the test needs no compressor.
fn deflated_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0_u32;
        for byte in data {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & 0_u32.wrapping_sub(crc & 1));
            }
        }
        !crc
    }
    let le32 = |n: usize| u32::try_from(n).unwrap().to_le_bytes();
    let le16 = |n: usize| u16::try_from(n).unwrap().to_le_bytes();
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let len = le16(data.len());
        let mut block = vec![1, len[0], len[1], !len[0], !len[1]];
        block.extend_from_slice(data);
        let crc = crc32(data).to_le_bytes();
        let local = out.len();
        let fixed = |mut v: Vec<u8>| {
            v.extend_from_slice(&crc);
            v.extend_from_slice(&le32(block.len()));
            v.extend_from_slice(&le32(data.len()));
            v.extend_from_slice(&le16(name.len()));
            v
        };
        let mut header = fixed(vec![b'P', b'K', 3, 4, 20, 0, 0, 0, 8, 0, 0, 0, 0, 0]);
        header.extend_from_slice(&[0, 0]);
        header.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&header);
        out.extend_from_slice(&block);
        let mut entry = fixed(vec![b'P', b'K', 1, 2, 20, 0, 20, 0, 0, 0, 8, 0, 0, 0, 0, 0]);
        entry.extend_from_slice(&[0; 12]);
        entry.extend_from_slice(&le32(local));
        entry.extend_from_slice(name.as_bytes());
        central.extend_from_slice(&entry);
    }
    let directory = out.len();
    out.extend_from_slice(&central);
    out.extend_from_slice(&[b'P', b'K', 5, 6, 0, 0, 0, 0]);
    out.extend_from_slice(&le16(entries.len()));
    out.extend_from_slice(&le16(entries.len()));
    out.extend_from_slice(&le32(central.len()));
    out.extend_from_slice(&le32(directory));
    out.extend_from_slice(&[0, 0]);
    out
}
