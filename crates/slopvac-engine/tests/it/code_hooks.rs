//! Code hooks inside one document's lint: scorers run once per report document, on the text
//! of its segments in order, and the tags of code taggers share the document's tag budget
//! (hook wiring design, sections 1, 2 and 5; `docs/contract/lint-report.md`, `plugin_scores`).
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use std::sync::{Arc, Mutex};

use serde_json::json;
use slopvac_context::Tag;
use slopvac_engine::{
    BinaryExtractor, BinaryInput, CodeScorer, CodeTagger, Engine, ExtractedInput, ExtractedSegment,
    HookFailure, Input,
};
use slopvac_extract::{BinaryFormat, ByteSpan, Extraction, ReadOutcome, Reply, Segment};
use slopvac_model::{Document, Finding, PluginScoreStatus};

/// What a scorer saw: the text, and the span of each finding in it.
type Seen = Arc<Mutex<Vec<(String, Vec<(usize, usize)>)>>>;

/// A scorer that records each request and answers `score`.
struct Recording {
    seen: Seen,
    score: f64,
    min: Option<f64>,
}

impl CodeScorer for Recording {
    fn label(&self) -> &'static str {
        "acme:quality"
    }

    fn min(&self) -> Option<f64> {
        self.min
    }

    fn score(
        &self,
        _path: &str,
        text: &str,
        findings: &[Finding],
    ) -> Result<Option<f64>, HookFailure> {
        let spans = findings
            .iter()
            .filter_map(Finding::extent)
            .map(|e| (e.span.start(), e.span.end()))
            .collect();
        self.seen.lock().unwrap().push((text.to_owned(), spans));
        Ok(Some(self.score))
    }
}

fn scored(engine: Engine, min: Option<f64>) -> (Engine, Seen) {
    let seen = Seen::default();
    let scorer = Recording {
        seen: Arc::clone(&seen),
        score: 1.0,
        min,
    };
    (engine.with_code_scorers(vec![Arc::new(scorer)]), seen)
}

fn engine() -> Engine {
    common::engine(&[common::tokens("dull", "leverage", &json!({}))])
}

/// The document has one scorer entry, `below-min`, and its gate fails on it.
fn assert_below_min(doc: &Document) {
    let scores = doc.plugin_scores.as_ref().expect("plugin_scores");
    assert_eq!(scores.len(), 1);
    assert_eq!(scores[0].status, PluginScoreStatus::BelowMin);
    assert!(!doc.gate.is_passed());
}

struct Stub(Reply);

impl BinaryExtractor for Stub {
    fn formats(&self) -> &[BinaryFormat] {
        &[BinaryFormat::Docx]
    }

    fn extract(&self, _format: BinaryFormat, _bytes: &[u8]) -> Reply {
        self.0.clone()
    }
}

fn lint_docx(outcome: ReadOutcome, texts: &[&str]) -> (Document, Seen) {
    let segments = texts
        .iter()
        .enumerate()
        .map(|(i, text)| {
            Segment::new(
                "word/document.xml",
                format!("p{i}"),
                ByteSpan::new(0, 10),
                *text,
                "prose",
                "body",
            )
        })
        .collect();
    let reply = Reply::Read(Extraction::new(outcome, segments, Vec::new()));
    let (engine, seen) = scored(
        engine()
            .with_resolved_binary_extractor(BinaryFormat::Docx, Box::new(Stub(reply)))
            .unwrap(),
        Some(5.0),
    );
    let input = BinaryInput::new("guide.docx", b"0123456789").with_format(BinaryFormat::Docx);
    (engine.lint_binary(&input).unwrap().0, seen)
}

#[test]
fn a_binary_container_is_scored_once_on_its_segments_in_order() {
    let (doc, seen) = lint_docx(ReadOutcome::Extracted, &["Plain one.", "We leverage it."]);

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "{seen:?}");
    let (text, spans) = &seen[0];
    assert_eq!(text, "Plain one.\n\nWe leverage it.");
    assert_eq!(spans, &[(15, 23)]);
    assert_eq!(&text[15..23], "leverage");
    assert_below_min(&doc);
}

#[test]
fn a_binary_container_read_with_no_text_is_scored_on_empty_text() {
    for outcome in [ReadOutcome::Empty, ReadOutcome::NoSource] {
        let (doc, seen) = lint_docx(outcome, &[]);

        assert_eq!(*seen.lock().unwrap(), [(String::new(), Vec::new())]);
        assert_below_min(&doc);
    }
}

fn lint_extracted(source: &str, segments: Vec<ExtractedSegment>) -> (Document, Seen) {
    let (engine, seen) = scored(engine(), Some(5.0));
    let input = ExtractedInput::new("doc.adoc", source, "acme:asciidoc");
    (engine.lint_extracted(&input, Ok(segments)).unwrap().0, seen)
}

fn verbatim(start: usize, end: usize) -> ExtractedSegment {
    ExtractedSegment {
        span: start..end,
        context: "prose".to_owned(),
        text: None,
    }
}

#[test]
fn an_extracted_file_is_scored_once_on_its_segments_in_order() {
    let source = "== Title\nPlain one.\n----\nWe leverage it.\n";
    let (doc, seen) = lint_extracted(source, vec![verbatim(9, 19), verbatim(25, 40)]);

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "{seen:?}");
    let (text, spans) = &seen[0];
    assert_eq!(text, "Plain one.\n\nWe leverage it.");
    assert_eq!(&text[spans[0].0..spans[0].1], "leverage");
    assert_below_min(&doc);
}

#[test]
fn an_empty_extraction_is_scored_on_empty_text_so_a_minimum_fails_it() {
    let (doc, seen) = lint_extracted("// only a comment\n", Vec::new());

    assert_eq!(*seen.lock().unwrap(), [(String::new(), Vec::new())]);
    assert_below_min(&doc);
}

/// A tagger that records the room it was offered and answers `reply` tags of `kind`, or
/// `None` when they do not fit.
struct Room {
    label: &'static str,
    kind: &'static str,
    reply: Vec<std::ops::Range<usize>>,
    offered: Arc<Mutex<Vec<(&'static str, usize)>>>,
}

impl CodeTagger for Room {
    fn label(&self) -> &str {
        self.label
    }

    fn tags(&self, _path: &str, _text: &str, room: usize) -> Result<Option<Vec<Tag>>, HookFailure> {
        self.offered.lock().unwrap().push((self.label, room));
        if self.reply.len() > room {
            return Ok(None);
        }
        Ok(Some(
            self.reply
                .iter()
                .map(|span| Tag {
                    kind: self.kind.to_owned(),
                    span: span.clone(),
                    confidence: 1.0,
                    evidence: Arc::from("e"),
                })
                .collect(),
        ))
    }
}

type Offered = Arc<Mutex<Vec<(&'static str, usize)>>>;

fn tagger(
    label: &'static str,
    kind: &'static str,
    reply: Vec<std::ops::Range<usize>>,
    offered: &Offered,
) -> Arc<dyn CodeTagger> {
    Arc::new(Room {
        label,
        kind,
        reply,
        offered: Arc::clone(offered),
    })
}

const TEXT: &str = "We leverage it here.\n";

#[test]
fn code_taggers_share_one_budget_and_a_reply_over_the_room_left_is_a_breach() {
    let offered = Offered::default();
    let first = tagger("acme:a", "acme-a", vec![0..2, 3..11, 12..14], &offered);
    let probe = tagger("acme:b", "acme-b", Vec::new(), &offered);
    let doc = engine()
        .with_code_taggers(vec![first, probe])
        .lint(&Input::markdown("a.md", TEXT));
    assert!(doc.is_ok(), "{doc:?}");
    let rooms = offered.lock().unwrap().clone();
    assert_eq!(rooms[1].1, rooms[0].1 - 3, "{rooms:?}");

    // A reply one tag over the room the first tagger left is the document's breach.
    let left = rooms[1].1;
    let over = tagger(
        "acme:b",
        "acme-b",
        vec![0..1; left + 1],
        &Offered::default(),
    );
    let first = tagger(
        "acme:a",
        "acme-a",
        vec![0..2, 3..11, 12..14],
        &Offered::default(),
    );
    let err = engine()
        .with_code_taggers(vec![first, over])
        .lint(&Input::markdown("a.md", TEXT))
        .expect_err("the second reply is over the room left");
    assert!(err.to_string().contains("context tags"), "{err}");
}

#[test]
fn overlapping_tags_of_one_shared_kind_give_the_same_document_in_either_tagger_order() {
    let gated = common::tokens(
        "gated",
        "leverage",
        &json!({"contexts": {"skip": ["acme-shared"]}}),
    );
    let run = |order: [usize; 2]| {
        let offered = Offered::default();
        let taggers = [
            tagger(
                "acme:a",
                "acme-shared",
                std::iter::once(0..11).collect(),
                &offered,
            ),
            tagger("acme:b", "acme-shared", vec![3..20, 3..11], &offered),
        ];
        let doc = common::engine(&[gated.clone(), common::tokens("dull", "here", &json!({}))])
            .with_code_taggers(order.iter().map(|&i| Arc::clone(&taggers[i])).collect())
            .lint(&Input::markdown("a.md", TEXT))
            .unwrap();
        serde_json::to_value(&doc).unwrap()
    };
    let forward = run([0, 1]);
    assert_eq!(forward, run([1, 0]));
    let rules: Vec<&str> = forward["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["rule_id"].as_str().unwrap())
        .collect();
    assert!(!rules.iter().any(|r| r.ends_with("gated")), "{forward}");
    assert!(rules.iter().any(|r| r.ends_with("dull")), "{forward}");
}

#[test]
fn an_extracted_segment_context_is_charged_to_the_tag_budget() {
    let offered = Offered::default();
    let engine = engine().with_code_taggers(vec![tagger("acme:a", "acme-a", Vec::new(), &offered)]);
    let source = "We leverage it here.";
    engine.lint(&Input::markdown("a.md", source)).unwrap();
    let input = ExtractedInput::new("a.adoc", source, "acme:asciidoc");
    engine
        .lint_extracted(&input, Ok(vec![verbatim(0, source.len())]))
        .unwrap();

    let rooms = offered.lock().unwrap().clone();
    assert_eq!(rooms.len(), 2, "{rooms:?}");
    assert_eq!(rooms[1].1, rooms[0].1 - 1, "{rooms:?}");
}
