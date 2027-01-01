//! The part-of-speech tags of one document, computed once on first use.
//!
//! The `pos` entries of a pattern rule and the vocabulary sweep read the same tags. The
//! document's prose units are tagged with `slopvac-pos` as the sweep always tagged them: each
//! unit as one block, with each inline code span masked as a run of `*`, so the tags around it
//! see the same word as Vale. A document is tagged only when a rule asks, so a run without a
//! vocabulary rule or a `pos` rule never calls the tagger.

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
    /// An unset group passes; a group that spans no single token fails.
    pub(crate) fn passes(
        &self,
        conditions: &[PosCondition],
        groups: &[Option<Range<usize>>],
        unit: &Unit<'_>,
    ) -> bool {
        conditions.iter().zip(groups).all(|(entry, group)| {
            let Some(range) = group else { return true };
            let Some((u, i)) = self.token_at(unit.span(range)) else {
                return false;
            };
            let tokens = self.unit(u);
            let tag = match entry.token {
                None => tokens[i].tag,
                Some(PosNeighbour::Previous) => neighbour(entry, tokens[..i].iter().rev()),
                Some(PosNeighbour::Next) => neighbour(entry, tokens[i + 1..].iter()),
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

/// The tag of the first token of `tokens` that `entry` does not skip, or `None` when every
/// token is skipped, there is none, or its tag is outside [`PennTag`]: no list names such a
/// tag, so `entry` reads it as it reads a missing token.
fn neighbour<'t>(
    entry: &PosCondition,
    mut tokens: impl Iterator<Item = &'t Token>,
) -> Option<PennTag> {
    tokens
        .find(|t| !t.tag.is_some_and(|tag| entry.skips(tag)))
        .and_then(|t| t.tag)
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
