//! Source ranges that a rule must not report in.
//!
//! A rule names the block kinds it must not look inside (`exclude_blocks`). Inline code is
//! never prose, so it is always skipped. [`skip_ranges`] turns both into source byte
//! ranges. The engine uses them to drop matches, and other crates, such as the term
//! casing check, take them as their skip input.

use std::ops::Range;

use slopvac_model::Span;
use slopvac_parse::{Block, BlockKind, Container, Document};
use slopvac_rules::BlockKind as ExcludeKind;

/// Sorted, merged source ranges.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkipRanges {
    /// Blocks and code spans together.
    ranges: Vec<Span>,
    /// The excluded blocks alone.
    blocks: Vec<Span>,
    /// The code spans alone.
    code: Vec<Span>,
}

impl SkipRanges {
    /// The ranges in source order. They do not overlap.
    #[must_use]
    pub fn as_slice(&self) -> &[Span] {
        &self.ranges
    }

    /// The ranges as `Range<usize>`, the input shape of the term checks.
    #[must_use]
    pub fn to_ranges(&self) -> Vec<Range<usize>> {
        self.ranges.iter().map(|s| s.start()..s.end()).collect()
    }

    /// Whether `span` touches a skipped range. An empty span counts when it sits inside one.
    #[must_use]
    pub fn overlaps(&self, span: Span) -> bool {
        touches(&self.ranges, span)
    }

    /// Whether a rule must not report a match at `span`: it touches an excluded block, or
    /// lies wholly inside inline code. A match that only reaches into inline code stays,
    /// because the projection masks the code and the rest of the match is prose.
    ///
    /// The code spans are sorted and do not overlap, so only the last one that starts at or
    /// before `span` can hold it, and a binary search finds that one.
    pub(crate) fn hides(&self, span: Span) -> bool {
        touches(&self.blocks, span) || self.code_holds(span)
    }

    /// Whether `span` lies wholly inside one code span.
    fn code_holds(&self, span: Span) -> bool {
        let before = self.code.partition_point(|c| {
            count_code_probe();
            c.start() <= span.start()
        });
        before
            .checked_sub(1)
            .and_then(|i| self.code.get(i))
            .is_some_and(|c| span.end() <= c.end())
    }
}

#[cfg(feature = "test-counters")]
thread_local! {
    /// Inline code spans compared on this thread to decide whether a match lies inside one.
    static CODE_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The inline code spans compared so far on this thread to decide whether a match lies wholly
/// inside one. A test that lints many matches in a document with many code spans and reads the
/// difference shows whether each lookup grows with the number of spans or with its logarithm.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn inline_code_probes() -> usize {
    CODE_PROBES.get()
}

#[cfg(feature = "test-counters")]
fn count_code_probe() {
    CODE_PROBES.set(CODE_PROBES.get() + 1);
}

#[cfg(not(feature = "test-counters"))]
const fn count_code_probe() {}

fn touches(ranges: &[Span], span: Span) -> bool {
    let end = span.end().max(span.start() + 1);
    let first = ranges.partition_point(|r| r.end() <= span.start());
    ranges.get(first).is_some_and(|r| r.start() < end)
}

/// The source ranges a rule with these `exclude_blocks` skips in `doc`: the excluded
/// blocks and every inline code span.
///
/// `front_matter` is the span of the front matter, when the file has one. The parser reads
/// only the body, so it cannot tell. A `list-item` or `quote` exclusion covers every block
/// that the parser reports inside such a container. A parser that leaves
/// [`Block::containers`](slopvac_parse::Block::containers) empty hides nothing for those two.
#[must_use]
pub fn skip_ranges(
    doc: &Document,
    exclude: &[ExcludeKind],
    front_matter: Option<Span>,
) -> SkipRanges {
    build(doc, exclude, front_matter, true)
}

/// Like [`skip_ranges`], with inline code skipped only when the caller asks. A `raw` rule
/// reads code on purpose.
pub(crate) fn build(
    doc: &Document,
    exclude: &[ExcludeKind],
    front_matter: Option<Span>,
    inline_code: bool,
) -> SkipRanges {
    let mut blocks_found: Vec<Span> = Vec::new();
    let code = if inline_code {
        merge(doc.code_spans.clone())
    } else {
        Vec::new()
    };
    for kind in exclude {
        match kind {
            ExcludeKind::Heading => {
                blocks_found.extend(blocks(doc, |k| matches!(k, BlockKind::Heading { .. })));
            }
            ExcludeKind::Code => {
                blocks_found.extend(blocks(doc, |k| matches!(k, BlockKind::CodeBlock { .. })));
            }
            ExcludeKind::Table => {
                // An HTML table has cells but no table block, so the cells count too.
                blocks_found.extend(blocks(doc, |k| {
                    matches!(k, BlockKind::Table | BlockKind::TableCell { .. })
                }));
            }
            ExcludeKind::CodeSpan => blocks_found.extend(doc.code_spans.iter().copied()),
            ExcludeKind::FrontMatter => blocks_found.extend(front_matter),
            ExcludeKind::ListItem => blocks_found.extend(in_container(doc, |c| {
                matches!(c, Container::ListItem { .. })
            })),
            ExcludeKind::Quote => {
                blocks_found.extend(in_container(doc, |c| matches!(c, Container::BlockQuote)));
            }
        }
    }
    let blocks_merged = merge(blocks_found);
    SkipRanges {
        ranges: merge(blocks_merged.iter().chain(&code).copied().collect()),
        blocks: blocks_merged,
        code,
    }
}

/// Blocks held by a container that `wanted` accepts.
fn in_container(doc: &Document, wanted: impl Fn(&Container) -> bool) -> Vec<Span> {
    doc.blocks
        .iter()
        .filter(|b| b.containers.iter().any(&wanted))
        .flat_map(block_ranges)
        .collect()
}

/// The source ranges of a block. Text that reads in another order than the source, such as a
/// wrapped table cell, has one range for each run of its own text, so that the cells beside
/// it are not taken for part of it.
fn block_ranges(block: &Block) -> Vec<Span> {
    match &block.projection {
        Some(p) => {
            let extents = p.extents();
            if extents.is_empty() {
                vec![block.span]
            } else {
                extents
            }
        }
        None => vec![block.span],
    }
}

fn blocks(doc: &Document, wanted: impl Fn(&BlockKind) -> bool) -> Vec<Span> {
    doc.blocks
        .iter()
        .filter(|b| wanted(&b.kind))
        .map(|b| b.span)
        .collect()
}

fn merge(mut ranges: Vec<Span>) -> Vec<Span> {
    ranges.retain(|r| !r.is_empty());
    ranges.sort();
    let mut out: Vec<Span> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match out.last_mut() {
            Some(last) if range.start() <= last.end() => {
                *last = Span::new(last.start(), last.end().max(range.end()))
                    .expect("start does not exceed end");
            }
            _ => out.push(range),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Clippy allows `expect` in tests, so no `#[expect]` fits. The generators bound every start
    // and length, so the end never precedes the start.
    fn span(start: usize, len: usize) -> Span {
        Span::new(start, start + len).expect("start does not exceed end")
    }

    proptest::proptest! {
        /// The binary search answers as a scan of every code span does.
        #[test]
        fn code_holds_a_span_exactly_when_one_code_span_contains_it(
            code in proptest::collection::vec((0usize..200, 0usize..20), 0..30),
            start in 0usize..220,
            len in 0usize..30,
        ) {
            let code = merge(code.into_iter().map(|(s, l)| span(s, l)).collect());
            let skip = SkipRanges { code: code.clone(), ..SkipRanges::default() };
            let probe = span(start, len);
            let scanned = code
                .iter()
                .any(|c| c.start() <= probe.start() && probe.end() <= c.end());
            proptest::prop_assert_eq!(skip.hides(probe), scanned);
        }
    }
}
