//! Context tags land on the source the document gives them, seen through `Engine::lint`.
//!
//! Two properties, each checked against what the test builds the document from, never against
//! a second run of the engine's own mapping:
//!
//! - A tag on a sentence sits on the source range of that sentence, however the prose is
//!   written: entities, wide characters, emphasis, code, links and soft line breaks inside it.
//!   The tagger sees the range in the sentences it reads, and a rule gated on the tag fires
//!   exactly on the sentences, not on text the tagger left untagged.
//! - A tag on a wrapped table cell is split into the pieces of the cell's own lines. A match in
//!   the cell beside it, whose lines sit inside the extent of the first cell, does not inherit
//!   the tag.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

mod common;

use std::fmt::Write as _;
use std::ops::Range;
use std::sync::{Arc, Mutex};

use common::{rule, wrapped_rst, wrapped_table};
use proptest::prelude::*;
use serde_json::json;
use slopvac_context::{
    BlockKind, DocumentView, Error, Tag, TagRegistry, Tagger, TaggerSpec, take_materialised_tags,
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
    fn a_sentence_tag_sits_on_the_source_range_of_its_sentence(paragraphs in paragraphs()) {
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

/// `kinds` taggers, each tagging a table cell that holds `Must` with a kind of its own.
fn cell_taggers(kinds: usize) -> TagRegistry {
    let mut registry = TagRegistry::new();
    for i in 0..kinds {
        let yaml = format!(
            "schema_version: 3\nid: t{i}\ntag: k{i}\nunit: table-cell\nmatch:\n  - pattern: 'Must'\n"
        );
        let tagger = TaggerSpec::from_yaml(&yaml).unwrap().compile().unwrap();
        registry.register(Box::new(tagger)).unwrap();
    }
    registry
}

fn wrapped_engine(kinds: usize, lines: usize, rules: &[serde_json::Value]) -> Engine {
    common::engine(rules)
        .with_rst(wrapped_rst(lines))
        .with_taggers(cell_taggers(kinds))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn a_tag_on_a_wrapped_cell_is_split_into_the_pieces_of_its_own_lines(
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
        let engine = wrapped_engine(kinds, lines, &rules);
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
