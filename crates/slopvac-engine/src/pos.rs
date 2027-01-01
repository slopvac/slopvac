//! The part-of-speech tags of one document, computed once on first use.
//!
//! The `pos` entries of a pattern rule and the vocabulary sweep read the same tags. The
//! document's prose units are tagged with `slopvac-pos` as the sweep always tagged them: each
//! unit as one block, with each inline code span masked as a run of `*`, so the tags around it
//! see the same word as Vale. A document is tagged only when a rule asks, so a run without a
//! vocabulary rule or a `pos` rule never calls the tagger.

use std::collections::HashMap;
use std::ops::Range;

use slopvac_model::Span;
use slopvac_pos::Tagger;
use slopvac_rules::{PennTag, PosCondition, PosNeighbour, Scope};

use crate::lint::EngineError;
use crate::prepare::{Prepared, Unit};

/// One tagged token.
pub(crate) struct Token {
    /// Byte offsets of the token in the text of its prose unit.
    pub(crate) range: Range<usize>,
    /// The token's span in the source.
    pub(crate) span: Span,
    /// The tag, or `None` for a tag outside [`PennTag`], which no list names.
    pub(crate) tag: Option<PennTag>,
}

/// The tagged tokens of every prose unit of a document.
pub(crate) struct DocumentTags {
    /// The tokens of each prose unit, in the order `Prepared::units(Scope::Prose)` gives the
    /// units, each list in text order.
    units: Vec<Vec<Token>>,
    /// `(source start, source end, unit, token)` of every token, sorted, to find the token a
    /// match group spans.
    by_span: Vec<(usize, usize, usize, usize)>,
}

impl DocumentTags {
    /// Tag the prose units of `prepared`, whose inline code spans read from `source`.
    pub(crate) fn build(prepared: &Prepared<'_>, source: &str) -> Result<Self, EngineError> {
        count_tag_pass();
        let tagger = Tagger::english();
        let mut units = Vec::new();
        for unit in prepared.units(Scope::Prose)? {
            let text = unit.text;
            let masks = crate::lint::vocabulary_masks(text, source, |r| unit.span(&r));
            let tokens = tagger
                .tag_blocks_masked(text, std::slice::from_ref(&(0..text.len())), &masks)
                .into_iter()
                .map(|t| Token {
                    span: unit.span(&t.span),
                    range: t.span,
                    tag: PennTag::from_penn(t.tag),
                })
                .collect();
            units.push(tokens);
        }
        let mut by_span: Vec<(usize, usize, usize, usize)> = units
            .iter()
            .enumerate()
            .flat_map(|(u, tokens): (usize, &Vec<Token>)| {
                tokens
                    .iter()
                    .enumerate()
                    .map(move |(i, t)| (t.span.start(), t.span.end(), u, i))
            })
            .collect();
        by_span.sort_unstable();
        Ok(Self { units, by_span })
    }

    /// The tokens of the prose unit at `index`, in text order.
    pub(crate) fn unit(&self, index: usize) -> &[Token] {
        self.units.get(index).map_or(&[], Vec::as_slice)
    }

    /// The unit and index of the token whose source span is `span`, if one is.
    fn token_at(&self, span: Span) -> Option<(usize, usize)> {
        let key = (span.start(), span.end());
        self.by_span
            .binary_search_by(|&(start, end, _, _)| (start, end).cmp(&key))
            .ok()
            .map(|at| {
                let (_, _, unit, token) = self.by_span[at];
                (unit, token)
            })
    }

    /// Whether every entry of `conditions` passes for a match whose entry groups span
    /// `groups` in `unit`: a group's token has a tag the entry accepts, or its neighbour has.
    /// An unset group passes; a group that spans no single token fails. `neighbours` keeps the
    /// neighbour tags of each prose unit across the rules and match units of one document.
    pub(crate) fn passes(
        &self,
        conditions: &[PosCondition],
        groups: &[Option<Range<usize>>],
        unit: &Unit<'_>,
        neighbours: &mut Neighbours,
    ) -> bool {
        conditions.iter().zip(groups).all(|(entry, group)| {
            let Some(range) = group else { return true };
            let Some((u, i)) = self.token_at(unit.span(range)) else {
                return false;
            };
            let tokens = self.unit(u);
            let tag = match entry.token {
                None => tokens[i].tag,
                Some(direction @ (PosNeighbour::Previous | PosNeighbour::Next)) => {
                    neighbours.of(entry, direction, u, tokens)[i]
                }
                // A neighbour this engine does not know cannot be read, so the entry fails.
                Some(_) => return false,
            };
            match tag {
                Some(tag) => entry.accepts(tag),
                // No token, or a tag no list names: none of the listed tags.
                None => entry.accepts_none(),
            }
        })
    }
}

/// The neighbour tag that each token of a prose unit reads, for each direction and skip set
/// that an entry of a rule asks. A table is built for a prose unit on first use and kept for the
/// document, so the sentences or lines a rule's scope cuts from one unit, and every rule with the
/// same direction and skip set, read one table: a block of matches does not rescan the tokens an
/// entry skips for each match or for each match unit.
#[derive(Default)]
pub(crate) struct Neighbours {
    /// By direction, sorted skip tags and prose unit: the neighbour tag of each token.
    tables: HashMap<(PosNeighbour, Vec<PennTag>, usize), Vec<Option<PennTag>>>,
}

impl Neighbours {
    /// The neighbour tag of each token of `tokens`, prose unit `u`, for `entry`, looking in
    /// `direction`.
    fn of(
        &mut self,
        entry: &PosCondition,
        direction: PosNeighbour,
        u: usize,
        tokens: &[Token],
    ) -> &[Option<PennTag>] {
        let mut skip: Vec<PennTag> = entry.skip.iter().flatten().copied().collect();
        skip.sort_unstable();
        self.tables
            .entry((direction, skip, u))
            .or_insert_with(|| neighbour_tags(entry, direction, tokens))
    }
}

/// For each token of `tokens`, the tag of the nearest token in `direction` that `entry` does not
/// skip, or `None` when every token that way is skipped, there is none, or its tag is outside
/// [`PennTag`]: no list names such a tag, so `entry` reads it as it reads a missing token. One
/// pass reads each token once.
fn neighbour_tags(
    entry: &PosCondition,
    direction: PosNeighbour,
    tokens: &[Token],
) -> Vec<Option<PennTag>> {
    count_neighbour_table();
    let mut tags = vec![None; tokens.len()];
    let mut nearest = None;
    let mut visit = |i: usize| {
        count_neighbour_visit();
        tags[i] = nearest;
        let tag = tokens[i].tag;
        if !tag.is_some_and(|tag| entry.skips(tag)) {
            nearest = tag;
        }
    };
    if direction == PosNeighbour::Next {
        (0..tokens.len()).rev().for_each(&mut visit);
    } else {
        (0..tokens.len()).for_each(&mut visit);
    }
    tags
}

#[cfg(feature = "test-counters")]
thread_local! {
    /// Documents tagged on this thread.
    static TAG_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The documents tagged so far on this thread. A test lints a document and reads the
/// difference to see that the tagger ran once for all its tag readers, or not at all.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn pos_tag_passes() -> usize {
    TAG_PASSES.get()
}

#[cfg(feature = "test-counters")]
fn count_tag_pass() {
    TAG_PASSES.set(TAG_PASSES.get() + 1);
}

#[cfg(not(feature = "test-counters"))]
const fn count_tag_pass() {}

#[cfg(feature = "test-counters")]
thread_local! {
    /// Tokens read on this thread to find the neighbour a `pos` entry tests.
    static NEIGHBOUR_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The tokens read so far on this thread to find the neighbour each `pos` entry tests. A test
/// lints a document and reads the difference to see that the reads grow with the tokens, not
/// with the candidates times the tokens an entry skips.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn pos_neighbour_visits() -> usize {
    NEIGHBOUR_VISITS.get()
}

#[cfg(feature = "test-counters")]
fn count_neighbour_visit() {
    NEIGHBOUR_VISITS.set(NEIGHBOUR_VISITS.get() + 1);
}

#[cfg(not(feature = "test-counters"))]
const fn count_neighbour_visit() {}

#[cfg(feature = "test-counters")]
thread_local! {
    /// Neighbour tables built on this thread, one for each `pos` entry test and prose unit.
    static NEIGHBOUR_TABLES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The neighbour tables built so far on this thread. A test lints a document and reads the
/// difference to see that a prose unit's table is built once, not once for each sentence or
/// line of it that a rule reads.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn pos_neighbour_tables() -> usize {
    NEIGHBOUR_TABLES.get()
}

#[cfg(feature = "test-counters")]
fn count_neighbour_table() {
    NEIGHBOUR_TABLES.set(NEIGHBOUR_TABLES.get() + 1);
}

#[cfg(not(feature = "test-counters"))]
const fn count_neighbour_table() {}
