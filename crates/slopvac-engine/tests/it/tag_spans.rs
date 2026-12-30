//! Context tags land on the source the document gives them, seen through `Engine::lint`.
//!
//! Three properties, each checked against what the test builds the document from, never against
//! a second run of the engine's own mapping:
//!
//! - A tag on a sentence sits on the source range of that sentence, however the prose is
//!   written: entities, wide characters, emphasis, code, links and soft line breaks inside it.
//!   The tagger sees the range in the sentences it reads, and a rule gated on the tag fires
//!   exactly on the sentences, not on text the tagger left untagged.
//! - A tag on a wrapped table cell is split into the pieces of the cell's own lines. A match in
//!   the cell beside it, whose lines sit inside the extent of the first cell, does not inherit
//!   the tag.
//! - The sentence a tagger reads from a table cell is the source range of the cell text, whatever
//!   tokens (entities, emphasis, code, links, multi-byte text) sit at its edges.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

use crate::common;

use std::fmt::Write as _;
use std::ops::Range;
use std::sync::{Arc, Mutex};

use common::{rule, wrapped_rst, wrapped_rst_of, wrapped_table, wrapped_table_of};
use proptest::prelude::*;
use serde_json::json;
use slopvac_context::{
    BlockKind, DocumentView, Error, Tag, TagRegistry, Tagger, take_materialised_tags,
};
use slopvac_engine::{Engine, Input};

/// A tagger that tags every sentence of every paragraph with `mark` and keeps the ranges it
/// was given for them.
struct EverySentence {
    seen: Arc<Mutex<Vec<Range<usize>>>>,
}

impl Tagger for EverySentence {
    fn id(&self) -> &'static str {
        "every-sentence"
    }

    fn emitted_tags(&self) -> Vec<&str> {
        vec!["mark"]
    }

    fn tag(&self, doc: &dyn DocumentView) -> Result<Vec<Tag>, Error> {
        let mut tags = Vec::new();
        for block in doc.blocks() {
            if block.kind != BlockKind::Paragraph {
                continue;
            }
            for sentence in doc.sentences(&block)? {
                tags.push(Tag {
                    kind: "mark".to_owned(),
                    span: sentence.span,
                    confidence: 1.0,
                    evidence: Arc::from("every sentence"),
                });
            }
        }
        let mut seen = self.seen.lock().expect("the lock is not poisoned");
        *seen = tags.iter().map(|t| t.span.clone()).collect();
        Ok(tags)
    }
}

/// One piece inside a sentence, written the way the source gives it.
#[derive(Debug, Clone, Copy)]
enum Piece {
    Word,
    Accent,
    Emoji,
    Entity,
    Emphasis,
    Code,
    Link,
    /// The words are two spaces apart.
    Spaces,
    /// The words are a line break apart.
    SoftBreak,
}

impl Piece {
    /// The source text of the piece, with the separator before it.
    fn source(self) -> &'static str {
        match self {
            Self::Word => " plain",
            Self::Accent => " café",
            Self::Emoji => " 😀 ok",
            Self::Entity => " fish &amp; chips &eacute;",
            Self::Emphasis => " *stress* and **more**",
            Self::Code => " `code`",
            Self::Link => " [link](http://a.b/c)",
            Self::Spaces => "  spaced",
            Self::SoftBreak => "\nbroken",
        }
    }
}

fn piece() -> impl Strategy<Value = Piece> {
    prop_oneof![
        Just(Piece::Word),
        Just(Piece::Accent),
        Just(Piece::Emoji),
        Just(Piece::Entity),
        Just(Piece::Emphasis),
        Just(Piece::Code),
        Just(Piece::Link),
        Just(Piece::Spaces),
        Just(Piece::SoftBreak),
    ]
}

/// What stands between a sentence and the next one in a paragraph.
fn gap() -> impl Strategy<Value = &'static str> {
    prop_oneof![Just(" "), Just("  "), Just("\n")]
}

/// Paragraphs of sentences, each sentence the pieces between its first and last word and the
/// gap that follows it.
fn paragraphs() -> impl Strategy<Value = Vec<Vec<(Vec<Piece>, &'static str)>>> {
    let sentence = (prop::collection::vec(piece(), 0..5), gap());
    prop::collection::vec(prop::collection::vec(sentence, 1..5), 1..4)
}

/// The document, and the source range of each of its sentences: `Q<n>` opens sentence `n` and
/// `.` closes it. A heading holds a `Q99` that no sentence tag covers.
fn document(paragraphs: &[Vec<(Vec<Piece>, &'static str)>]) -> (String, Vec<Range<usize>>) {
    let mut source = String::from("# Q99 title\n\n");
    let mut ranges = Vec::new();
    let mut number = 0;
    for (n, paragraph) in paragraphs.iter().enumerate() {
        if n > 0 {
            source.push_str("\n\n");
        }
        for (k, (pieces, gap)) in paragraph.iter().enumerate() {
            if k > 0 {
                source.push_str(gap);
            }
            let start = source.len();
            write!(source, "Q{number}").unwrap();
            for piece in pieces {
                source.push_str(piece.source());
            }
            source.push_str(" end.");
            ranges.push(start..source.len());
            number += 1;
        }
    }
    source.push('\n');
    (source, ranges)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn nightly_a_sentence_tag_sits_on_the_source_range_of_its_sentence(paragraphs in paragraphs()) {
        let (source, want) = document(&paragraphs);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut registry = TagRegistry::new();
        registry
            .register(Box::new(EverySentence { seen: Arc::clone(&seen) }))
            .unwrap();
        let gated = rule(
            "marker",
            &json!({"kind": "pattern", "pattern": r"\bQ\d+\b"}),
            &json!({"contexts": {"only": ["mark"]}}),
        );
        let doc = common::engine(&[gated])
            .with_taggers(registry)
            .lint(&Input::markdown("a.md", &source))
            .unwrap();

        // The ranges the tagger read are the source ranges of the sentences.
        let got = seen.lock().unwrap().clone();
        prop_assert_eq!(&got, &want, "{:?}", source);
        // The tag made a context of the document.
        prop_assert!(doc.contexts_seen.iter().any(|c| c.as_str() == "mark"));
        // The gate takes a marker only inside a tagged sentence: each sentence's own, and not
        // the one in the heading.
        let markers: Vec<String> = (0..want.len()).map(|n| format!("Q{n}")).collect();
        prop_assert_eq!(common::matched(&doc), markers.iter().map(String::as_str).collect::<Vec<_>>());
        // And each finding sits on the line where its sentence starts.
        let lines: Vec<usize> = want
            .iter()
            .map(|r| 1 + source[..r.start].matches('\n').count())
            .collect();
        let found: Vec<usize> = doc.findings.iter().map(|f| f.start().line()).collect();
        prop_assert_eq!(found, lines);
    }
}

fn wrapped_engine(
    kinds: usize,
    lines: usize,
    rules: &[serde_json::Value],
) -> (Engine, common::WrappedDir) {
    let (rst, dir) = wrapped_rst(lines);
    let engine = common::engine(rules)
        .with_rst(rst)
        .with_taggers(common::cell_taggers(kinds));
    (engine, dir)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn heavy_a_tag_on_a_wrapped_cell_is_split_into_the_pieces_of_its_own_lines(
        lines in 2usize..12,
        kinds in 1usize..4,
    ) {
        let source = wrapped_table(lines);
        // For each kind, one rule on the left cell's text and one on the right cell's `x`,
        // each gated on that kind alone.
        let mut rules = Vec::new();
        for k in 0..kinds {
            let gate = json!({"contexts": {"only": [format!("k{k}")]}});
            rules.push(common::tokens(&format!("left{k}"), "Must", &gate));
            rules.push(common::tokens(&format!("right{k}"), "x", &gate));
        }
        // The same rule without a gate: the right cell does hold the text.
        rules.push(common::tokens("free", "x", &json!({})));
        let (engine, _dir) = wrapped_engine(kinds, lines, &rules);
        let _ = take_materialised_tags();
        let doc = engine.lint(&Input::rst("t.rst", &source)).unwrap();
        let built = take_materialised_tags();

        // Each kind's rule on the left cell fires once on each line of that cell, at its first
        // word after the border and the `| `.
        for k in 0..kinds {
            let id = format!("core:cat.left{k}");
            let at: Vec<_> = common::places(&doc)
                .into_iter()
                .filter(|(rule, ..)| *rule == id)
                .map(|(_, line, column)| (line, column))
                .collect();
            let want: Vec<_> = (0..lines).map(|line| (2 + line, 3)).collect();
            prop_assert_eq!(at, want, "kind k{}", k);
            // The right cell's `x` gets none of the tag, though its line sits inside the extent
            // of the left cell.
            let inherited = doc
                .findings
                .iter()
                .filter(|f| f.rule_id().as_str() == format!("core:cat.right{k}"))
                .count();
            prop_assert_eq!(inherited, 0, "kind k{} reached the other cell", k);
        }
        let free = doc
            .findings
            .iter()
            .filter(|f| f.rule_id().as_str() == "core:cat.free")
            .count();
        prop_assert_eq!(free, 1);
        // One tag for each kind, then one piece of it for each line of the cell, and no piece
        // for the other cell's line.
        prop_assert_eq!(built, kinds + kinds * lines);
    }
}

/// The pieces of text in a table cell, written as the source gives them. Inline code is opaque:
/// it contributes no text to the sentence, and a cell of nothing else has none.
#[derive(Debug, Clone, Copy)]
enum Part {
    Plain,
    Accent,
    Emoji,
    Entity,
    Emphasis,
    Code,
    Link,
}

impl Part {
    /// The source of the part, and the byte range of it that contributes text.
    fn source(self) -> (&'static str, Option<Range<usize>>) {
        match self {
            Self::Plain => ("plain", Some(0..5)),
            Self::Accent => ("café", Some(0..5)),
            Self::Emoji => ("😀 ok", Some(0..7)),
            Self::Entity => ("&eacute;", Some(0..8)),
            Self::Emphasis => ("*stress*", Some(1..7)),
            Self::Code => ("`code`", Some(0..6)),
            Self::Link => ("[link](http://a.b/c)", Some(1..5)),
        }
    }

    /// The text the part reads as.
    fn text(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Accent => "café",
            Self::Emoji => "😀 ok",
            Self::Entity => "é",
            Self::Emphasis => "stress",
            Self::Code => "\0",
            Self::Link => "link",
        }
    }
}

fn part() -> impl Strategy<Value = Part> {
    prop_oneof![
        Just(Part::Plain),
        Just(Part::Accent),
        Just(Part::Emoji),
        Just(Part::Entity),
        Just(Part::Emphasis),
        Just(Part::Code),
        Just(Part::Link),
    ]
}

/// A sentence a tagger read: its source range and its text.
type Sentence = (Range<usize>, String);

/// A tagger that records the sentences of every table cell as the document view gives them.
struct Capture {
    seen: Arc<Mutex<Vec<Sentence>>>,
}

impl Tagger for Capture {
    fn id(&self) -> &'static str {
        "capture"
    }

    fn tag(&self, doc: &dyn DocumentView) -> Result<Vec<Tag>, Error> {
        let mut seen = self.seen.lock().unwrap();
        for block in doc.blocks() {
            if block.kind == BlockKind::TableRow {
                for sentence in doc.sentences(&block)? {
                    seen.push((sentence.span, sentence.text.to_owned()));
                }
            }
        }
        Ok(Vec::new())
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn nightly_the_sentence_of_a_table_cell_is_the_source_range_of_its_text(
        rows in prop::collection::vec(prop::collection::vec(prop::collection::vec(part(), 1..4), 1..3), 1..4),
    ) {
        // Every row has the width of the first, so the table is well formed.
        let width = rows[0].len();
        let mut source = String::new();
        let mut want = Vec::new();
        let row_source = |source: &mut String, cells: Vec<Vec<Part>>, want: &mut Vec<Sentence>| {
            source.push('|');
            for cell in cells {
                source.push(' ');
                let mut start = None;
                let mut end = 0;
                let mut text = Vec::new();
                for (n, part) in cell.iter().enumerate() {
                    if n > 0 {
                        source.push(' ');
                    }
                    let (written, inner) = part.source();
                    if let Some(inner) = inner {
                        start.get_or_insert(source.len() + inner.start);
                        end = source.len() + inner.end;
                        text.push(part.text());
                    }
                    source.push_str(written);
                }
                if let (Some(start), true) = (start, cell.iter().any(|p| !matches!(p, Part::Code))) {
                    want.push((start..end, text.join(" ")));
                }
                source.push_str(" |");
            }
            source.push('\n');
        };
        row_source(&mut source, vec![vec![Part::Plain]; width], &mut want);
        writeln!(source, "|{}", "---|".repeat(width)).unwrap();
        for row in rows {
            let mut cells = row;
            cells.resize(width, vec![Part::Plain]);
            row_source(&mut source, cells, &mut want);
        }
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut registry = TagRegistry::new();
        registry.register(Box::new(Capture { seen: Arc::clone(&seen) })).unwrap();
        common::engine(&[])
            .with_taggers(registry)
            .lint(&Input::markdown("a.md", &source))
            .unwrap();
        let got = seen.lock().unwrap().clone();
        prop_assert_eq!(got, want, "{:?}", source);
    }
}

/// A tagger that tags each sentence of every wrapped cell, the cell whose text holds `Must`, with `mark`, and keeps the spans `sentences` returned for it.
struct WrappedCell {
    seen: Arc<Mutex<Vec<Range<usize>>>>,
}

impl Tagger for WrappedCell {
    fn id(&self) -> &'static str {
        "wrapped-cell"
    }

    fn emitted_tags(&self) -> Vec<&str> {
        vec!["mark"]
    }

    fn tag(&self, doc: &dyn DocumentView) -> Result<Vec<Tag>, Error> {
        let mut tags = Vec::new();
        for block in doc.blocks().iter().filter(|b| b.text.contains("Must")) {
            for sentence in doc.sentences(block)? {
                self.seen.lock().unwrap().push(sentence.span.clone());
                tags.push(Tag {
                    kind: "mark".to_owned(),
                    span: sentence.span,
                    confidence: 1.0,
                    evidence: Arc::from("wrapped cell"),
                });
            }
        }
        Ok(tags)
    }
}

/// A tag that starts and ends inside lines of a wrapped cell is clipped at both ends.
///
/// The cell holds U+001F before `Must` on its first line and after `go.` on its last. The
/// projection keeps them in the extents of the lines, and the sentences of the cell leave them
/// out, so the first tag starts after the first line's extent starts and the last ends before
/// the last one's end. A gated match on the control character lies outside the tag, and `Must` and `go.` just
/// inside it.
#[test]
fn a_tag_that_starts_and_ends_inside_lines_of_a_wrapped_cell_is_clipped_at_both_ends() {
    let left = ["\u{1f}Must go.", "Must go.", "Must go.\u{1f}"];
    let source = wrapped_table_of(&left, 11);
    // The three sentences of the cell, from the source: `Must go.` on each line.
    let spans: Vec<Range<usize>> = source
        .match_indices("Must go.")
        .map(|(at, text)| at..at + text.len())
        .collect();
    let gate = json!({"contexts": {"only": ["mark"]}});
    let rules = [
        common::rule(
            "control",
            &json!({"kind": "pattern", "pattern": "\\x{1f}"}),
            &gate,
        ),
        common::tokens("must", "Must", &gate),
        common::rule(
            "goes",
            &json!({"kind": "pattern", "pattern": r"go\."}),
            &gate,
        ),
    ];
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut registry = TagRegistry::new();
    registry
        .register(Box::new(WrappedCell {
            seen: Arc::clone(&seen),
        }))
        .unwrap();
    let (rst, _dir) = wrapped_rst_of(&left);
    let doc = common::engine(&rules)
        .with_rst(rst)
        .with_taggers(registry)
        .lint(&Input::rst("t.rst", &source))
        .unwrap();
    assert_eq!(*seen.lock().unwrap(), spans);
    // `Must` is at column 3 of each line but the first, where the control character takes it;
    // `go.` is five columns after.
    let mut got: Vec<_> = common::places(&doc);
    got.sort();
    let mut want: Vec<(String, usize, usize)> = vec![
        ("core:cat.must".to_owned(), 2, 4),
        ("core:cat.must".to_owned(), 3, 3),
        ("core:cat.must".to_owned(), 4, 3),
        ("core:cat.goes".to_owned(), 2, 9),
        ("core:cat.goes".to_owned(), 3, 8),
        ("core:cat.goes".to_owned(), 4, 8),
    ];
    want.sort();
    assert_eq!(got, want);
}
