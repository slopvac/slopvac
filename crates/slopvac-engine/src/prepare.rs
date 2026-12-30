//! The text units a rule reads, cut from a parsed document by the rule's `scope`.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::ops::Range;

use slopvac_model::SourceIndex;
use slopvac_model::Span;
use slopvac_parse::{
    Block, BlockKind, ByteMapper, Document, ParseError, Projection, Token, TokenKind, parse_html,
    parse_html_segments, split_fences,
};
use slopvac_rules::Scope;
use slopvac_text::{Sentence, split_sentences_within};

use crate::directives::Lines;
use crate::exceptions::TextOrigin;
use crate::lint::{EngineError, count_sentence_probe};

/// `doc` with its raw HTML blocks (`<td>`, `<em>`, `<p>`) read as 2.x reads them: the prose
/// of one block is one paragraph of the kind `Paragraph`, in source order. Every consumer of
/// a document then sees the same text: rules of every kind, the counts, the metrics, the
/// context tags and the skip ranges. Sentences span the elements of the block, so a cell
/// without a final period runs into the next one.
///
/// As in 2.x, the paragraph is not a heading, table cell or list item whatever elements it
/// came from, and the lists and quotes of the enclosing Markdown do not hold it. Inline code
/// in the HTML (`<code>`) joins the code spans, and `<pre>` stays a code block. A Markdown
/// fence inside the block is code, not prose: it becomes a code block and is not shown to
/// the HTML parser.
///
/// # Errors
/// Returns a [`ParseError`] when an HTML block is too large or its segments are invalid.
pub(crate) fn with_html_prose(
    source: &str,
    index: &SourceIndex<'_>,
    mut doc: Document,
) -> Result<Document, ParseError> {
    let html_blocks = std::mem::take(&mut doc.html_blocks);
    for block in html_blocks {
        let (segments, fences) = split_fences(source, &block.segments);
        for fence in fences {
            doc.blocks.push(Block {
                kind: BlockKind::CodeBlock {
                    lang: None,
                    info: None,
                    body: fence,
                    fenced: true,
                },
                span: fence,
                projection: None,
                containers: Vec::new(),
            });
        }
        if segments.is_empty() {
            continue;
        }
        let html = parse_html_segments(source, index, &segments)?;
        doc.code_spans.extend(html.code_spans);
        let mut prose = Vec::new();
        for mut inner in html.blocks {
            if has_prose(&inner) {
                prose.push(inner);
            } else {
                inner.containers.clear();
                doc.unindexed_code.push(inner.span);
                doc.blocks.push(inner);
            }
        }
        let (Some(first), Some(end)) = (
            prose.iter().map(|b| b.span.start()).min(),
            prose.iter().map(|b| b.span.end()).max(),
        ) else {
            continue;
        };
        doc.blocks.push(Block {
            kind: BlockKind::Paragraph,
            span: Span::new(first, end).expect("a block ends after it starts"),
            projection: Some(join(prose.iter().filter_map(|b| b.projection.as_ref()))),
            containers: Vec::new(),
        });
    }
    // Stable, so a container keeps its place before the blocks inside it.
    doc.blocks
        .sort_by_key(|b| (b.span.start(), std::cmp::Reverse(b.span.end())));
    doc.code_spans.sort_by_key(Span::start);
    doc.unindexed_code.sort_by_key(Span::start);
    Ok(doc)
}

/// A standalone HTML file read as 2.x reads it (`_parse_html`).
///
/// The visible text of each source line is one paragraph of the kind `Paragraph`, whatever
/// elements it came from, so a heading, list item or table cell is a paragraph too, and a
/// sentence never runs over a line end. The text of all the elements on one line joins into
/// that line's paragraph, except that each table cell is a paragraph of its own, so a sentence
/// never runs over a cell boundary. Inline code (`<code>`, `<kbd>`, `<samp>`) joins the code spans and is
/// left out of the prose, `<pre>` stays a code block, and the hidden elements of
/// [`parse_html`] give nothing. A Markdown fence in the file is plain text. A line ends at LF,
/// CRLF or a lone CR, as everywhere else in the engine.
///
/// # Errors
/// Returns a [`ParseError`] when the file is too large or needs more work than the parse
/// budget allows.
pub(crate) fn html_file(source: &str, body: Span) -> Result<Document, ParseError> {
    let mut doc = parse_html(source, body)?;
    let lines = Lines::new(source);
    let mut cursor = LineCursor::new(&lines);
    let openers = TagOpeners::new(source);
    let mut pieces = Vec::new();
    let cells = std::mem::take(&mut doc.html_cells);
    let mut finder = CellFinder::new(&cells);
    let mut blocks = Vec::new();
    let mut unindexed_code = Vec::new();
    for mut block in std::mem::take(&mut doc.blocks) {
        match &block.projection {
            Some(projection) if !projection.text().is_empty() => {
                let mut on_lines = Vec::new();
                line_pieces(source, &openers, &mut cursor, projection, &mut on_lines);
                let cell = finder.cell_of(block.span);
                pieces.extend(
                    on_lines
                        .into_iter()
                        .map(|(line, piece)| ((line, cell), piece)),
                );
            }
            _ => {
                block.containers.clear();
                unindexed_code.push(block.span);
                blocks.push(block);
            }
        }
    }
    // The blocks come in source order, so the lines of their pieces ascend. Only text that
    // the tree builder moves, such as text fostered out of a table, needs the sort, and a line
    // with such text has its tokens merged back into source order.
    blocks.extend(paragraphs(pieces, &cells, &openers));
    blocks.sort_by_key(|b| (b.span.start(), std::cmp::Reverse(b.span.end())));
    doc.blocks = blocks;
    unindexed_code.sort_by_key(Span::start);
    doc.unindexed_code = unindexed_code;
    Ok(doc)
}

/// The line of each offset, found by stepping on from the line of the offset before.
///
/// An offset on the current line or the next one costs one step. Any other offset, such as
/// one that text the tree builder moves gives, is found by a search of the line table, so
/// offsets out of order never make the cursor walk over many lines.
struct LineCursor<'l, 'a> {
    lines: &'l Lines<'a>,
    /// The one-based line of the last offset.
    line: usize,
}

impl<'l, 'a> LineCursor<'l, 'a> {
    const fn new(lines: &'l Lines<'a>) -> Self {
        Self { lines, line: 1 }
    }

    /// The one-based line that holds `offset`.
    fn line_of(&mut self, offset: usize) -> usize {
        let count = self.lines.len();
        if count == 0 {
            return 1;
        }
        let far = self.line + 2 <= count && self.lines.start(self.line + 2) <= offset;
        if offset < self.lines.start(self.line) || far {
            self.line = self.lines.line_of(offset);
        } else if self.line < count && self.lines.start(self.line + 1) <= offset {
            self.line += 1;
        }
        self.line
    }
}

/// Where a piece of standalone HTML text belongs: its source line and, inside a table, the
/// index of its innermost cell in [`Document::html_cells`]. The text of one line and one cell
/// is one paragraph, so a sentence never crosses a cell as it never crosses one in Markdown.
/// The index tells apart cells that share a row and column, such as those of nested tables,
/// and it holds for a cell whose text is a heading.
type PieceKey = (usize, Option<usize>);

/// The innermost cell that holds each block, for blocks taken in source order.
///
/// The cells come sorted by start and nest, so the cells open at a block form a stack. Each
/// cell is pushed and popped once, so a document of n cells costs O(n) in all.
struct CellFinder<'c> {
    cells: &'c [Span],
    /// The first cell not pushed yet.
    next: usize,
    /// The cells that may still hold a later block, outermost first.
    open: Vec<usize>,
}

impl<'c> CellFinder<'c> {
    const fn new(cells: &'c [Span]) -> Self {
        Self {
            cells,
            next: 0,
            open: Vec::new(),
        }
    }

    /// The index of the innermost cell that holds all of `span`, or `None` when no cell
    /// does, as for text the tree builder fosters out of a table. `span` starts at or after
    /// the start of the span of the call before.
    fn cell_of(&mut self, span: Span) -> Option<usize> {
        while let Some(cell) = self.cells.get(self.next)
            && cell.start() <= span.start()
        {
            self.close_before(cell.start());
            self.open.push(self.next);
            self.next += 1;
        }
        self.close_before(span.start());
        let &top = self.open.last()?;
        (self.cells[top].end() >= span.end()).then_some(top)
    }

    /// Pop the open cells that end at or before `at`.
    fn close_before(&mut self, at: usize) {
        while self.open.last().is_some_and(|&i| self.cells[i].end() <= at) {
            self.open.pop();
        }
    }
}

/// The paragraphs of the text pieces of a standalone HTML file: one for each source line and
/// table cell, cut again where a cell sits in the source between two words.
fn paragraphs(
    mut pieces: Vec<(PieceKey, Projection)>,
    cells: &[Span],
    openers: &TagOpeners,
) -> Vec<Block> {
    let mut blocks = Vec::new();
    if !pieces.is_sorted_by_key(|(key, _)| key.0) {
        pieces.sort_by_key(|(key, _)| key.0);
    }
    for group in pieces.chunk_by(|(a, _), (b, _)| a == b) {
        let projection = if in_source_order(group) {
            join(group.iter().map(|(_, piece)| piece))
        } else {
            merge_in_source_order(openers, group)
        };
        for projection in split_at_cells(projection, cells) {
            let extents = projection.extents();
            let (Some(first), Some(last)) = (
                extents.iter().map(Span::start).min(),
                extents.iter().map(Span::end).max(),
            ) else {
                continue;
            };
            let Ok(span) = Span::new(first, last) else {
                continue;
            };
            blocks.push(Block {
                kind: BlockKind::Paragraph,
                span,
                projection: Some(projection),
                containers: Vec::new(),
            });
        }
    }
    blocks
}

/// `projection` cut wherever a table cell (`cells`, sorted by start) sits in the source between
/// two of its words. The tree builder moves text that sits in a table in front of it, so the
/// text on both sides of a cell can arrive in one piece, and a sentence must not run over the
/// cell. A projection that no cell cuts comes back as it is.
fn split_at_cells(projection: Projection, cells: &[Span]) -> Vec<Projection> {
    if cells.is_empty() {
        return vec![projection];
    }
    let cuts = |end: usize, next: usize| {
        cells
            .get(cells.partition_point(|c| c.start() < end))
            .is_some_and(|c| c.end() <= next)
    };
    let mut parts = vec![Projection::new()];
    let mut pending: Vec<&Token> = Vec::new();
    let mut last_end = None;
    for token in projection.tokens() {
        if !token.kind.is_real() {
            pending.push(token);
            continue;
        }
        let cut = last_end.is_some_and(|end| cuts(end, token.src.start()));
        if cut {
            pending.clear();
            parts.push(Projection::new());
        }
        let current = parts.last_mut().expect("a part exists");
        for held in pending.drain(..) {
            current.push_unordered(held.kind, &held.text, held.src);
        }
        current.push_unordered(token.kind, &token.text, token.src);
        last_end = Some(token.src.end());
    }
    if parts.len() == 1 {
        return vec![projection];
    }
    parts
}

/// Whether the real tokens of a line's pieces, read piece by piece, ascend in the source.
fn in_source_order(group: &[(PieceKey, Projection)]) -> bool {
    let mut end = 0;
    for token in group
        .iter()
        .flat_map(|(_, piece)| piece.tokens())
        .filter(|t| t.kind.is_real())
    {
        if token.src.start() < end {
            return false;
        }
        end = token.src.end();
    }
    true
}

/// The pieces of one line merged into one projection in source order, as 2.x reads the line.
///
/// The tree builder can move text out of a table to the front of it, so a line's pieces can
/// overlap in the source. The merge drops the synthetic spaces, sorts the tokens by source
/// offset and adds a space again wherever a tag or comment sits between two words. A space
/// between tokens of two different pieces bridges the source between them.
fn merge_in_source_order(openers: &TagOpeners, group: &[(PieceKey, Projection)]) -> Projection {
    let mut tokens: Vec<(usize, &Token)> = group
        .iter()
        .enumerate()
        .flat_map(|(at, (_, piece))| piece.tokens().iter().map(move |t| (at, t)))
        .filter(|(_, t)| !(t.kind == TokenKind::Wrap && t.src.is_empty()))
        .collect();
    tokens.sort_by_key(|(_, t)| (t.src.start(), t.src.end()));
    let mut merged = Projection::new();
    let mut last: Option<(usize, &Token)> = None;
    for (piece, token) in tokens {
        if let Some((before, previous)) = last
            && tag_between(openers, previous, token)
        {
            let at = Span::empty(previous.src.end());
            if before == piece {
                merged.push_unordered(TokenKind::Wrap, " ", at);
            } else {
                merged.push_bridge(TokenKind::Wrap, " ", at);
            }
        }
        merged.push_unordered(token.kind, &token.text, token.src);
        last = Some((piece, token));
    }
    merged
}

/// Append to `out` the pieces of `projection` that sit on one source line each, with the
/// line number.
///
/// A whitespace run that holds a line end cuts the text, and so does a token that starts on a
/// later line than the piece. Masked code is left out, as 2.x skips `<code>`, `<kbd>` and
/// `<samp>`: it adds no word and no placeholder, and a line with nothing else is no paragraph.
fn line_pieces(
    source: &str,
    openers: &TagOpeners,
    cursor: &mut LineCursor<'_, '_>,
    projection: &Projection,
    out: &mut Vec<(usize, Projection)>,
) {
    fn finish(out: &mut Vec<(usize, Projection)>, line: usize, mut tokens: Vec<Token>) {
        while tokens
            .last()
            .is_some_and(|t| matches!(t.kind, TokenKind::Collapse | TokenKind::Wrap))
        {
            tokens.pop();
        }
        let mut piece = Projection::new();
        for t in &tokens {
            piece.push_unordered(t.kind, &t.text, t.src);
        }
        out.push((line, piece));
    }

    let mut current: Option<(usize, Vec<Token>)> = None;
    for token in projection.tokens() {
        if token.kind == TokenKind::Masked {
            continue;
        }
        let ends_line = token.kind == TokenKind::Collapse
            && source
                .get(token.src.start()..token.src.end())
                .is_some_and(|run| run.contains(['\n', '\r']));
        if ends_line {
            if let Some((line, tokens)) = current.take() {
                finish(out, line, tokens);
            }
            continue;
        }
        let line = cursor.line_of(token.src.start());
        let spills = token.kind != TokenKind::Wrap
            && current.as_ref().is_some_and(|(open, _)| *open != line);
        if spills && let Some((open, tokens)) = current.take() {
            finish(out, open, tokens);
        }
        match &mut current {
            Some((_, tokens)) => {
                if let Some(last) = tokens.last()
                    && tag_between(openers, last, token)
                {
                    // The space 2.x puts at a tag or comment: no source text of its own, empty
                    // at the end of the word before it, as every synthetic space is.
                    let at = last.src.end();
                    tokens.push(Token {
                        kind: TokenKind::Wrap,
                        text: " ".to_owned(),
                        src: Span::empty(at),
                    });
                }
                tokens.push(token.clone());
            }
            // A piece starts at a word.
            None if matches!(token.kind, TokenKind::Collapse | TokenKind::Wrap) => {}
            None => current = Some((line, vec![token.clone()])),
        }
    }
    if let Some((line, tokens)) = current {
        finish(out, line, tokens);
    }
}

/// The byte offsets of the tag openers of a source, in ascending order: each `<` followed by
/// an ASCII letter, `/` or `!`.
///
/// One pass over the source builds them, so a question about a gap costs a binary search and
/// never a scan of the gap, whatever order the tokens come in.
struct TagOpeners {
    at: Vec<usize>,
    /// The length of the source.
    len: usize,
}

impl TagOpeners {
    fn new(source: &str) -> Self {
        let at = source
            .as_bytes()
            .windows(2)
            .enumerate()
            .filter(|(_, w)| matches!(w, [b'<', b'a'..=b'z' | b'A'..=b'Z' | b'/' | b'!']))
            .map(|(at, _)| at)
            .collect();
        Self {
            at,
            len: source.len(),
        }
    }

    /// Whether a tag opener lies wholly inside `end..start`, with `start` no later than
    /// the end of the source. A descending, empty or one-byte gap holds none, and costs no probe.
    ///
    /// `on_probe` runs once per step of the binary search, so a test can count the work.
    fn within(&self, end: usize, start: usize, mut on_probe: impl FnMut()) -> bool {
        // An opener is two bytes: `<` and the byte after it.
        if start > self.len || start.checked_sub(end).is_none_or(|gap| gap < 2) {
            return false;
        }
        let first = self.at.partition_point(|&at| {
            on_probe();
            at < end
        });
        self.at.get(first).is_some_and(|&at| at + 2 <= start)
    }
}

/// Whether 2.x puts a space between the adjacent tokens `before` and `after` of one line.
///
/// `_HtmlTextExtractor` flags a boundary at every start tag, end tag and comment, and adds a
/// space at the next character when neither side is white space. An entity is no boundary.
///
/// The gap between the tokens is asked of the precomputed [`TagOpeners`], so a pair costs
/// O(log n) and a line O(n log n) in all, whatever order the tokens come in: a gap is never
/// scanned, so a line of tokens that alternate between ascending and descending cannot make
/// the work grow with the length of the gaps.
fn tag_between(openers: &TagOpeners, before: &Token, after: &Token) -> bool {
    tag_between_probing(openers, before, after, || {})
}

fn tag_between_probing(
    openers: &TagOpeners,
    before: &Token,
    after: &Token,
    on_probe: impl FnMut(),
) -> bool {
    let spaced = |c: Option<char>| c.is_none_or(char::is_whitespace);
    if spaced(before.text.chars().next_back()) || spaced(after.text.chars().next()) {
        return false;
    }
    openers.within(before.src.end(), after.src.start(), on_probe)
}

fn has_prose(block: &Block) -> bool {
    block
        .projection
        .as_ref()
        .is_some_and(|p| !p.text().is_empty())
}

/// `projections` as one text, with a synthetic space between them.
fn join<'p>(projections: impl Iterator<Item = &'p Projection>) -> Projection {
    let mut joined = Projection::new();
    let mut end = 0;
    let mut first = true;
    for projection in projections {
        let tokens = projection.tokens();
        if tokens.is_empty() {
            continue;
        }
        if !first {
            // The space between blocks bridges the source between them.
            joined.push_bridge(TokenKind::Wrap, " ", Span::empty(end));
        }
        first = false;
        for (i, token) in tokens.iter().enumerate() {
            if projection.is_bridge(i) {
                joined.push_bridge(token.kind, &token.text, token.src);
            } else {
                joined.push_unordered(token.kind, &token.text, token.src);
            }
            end = token.src.end();
        }
    }
    joined
}

/// The span `a..b` of a run, whose bounds are a token's start and a later token's end.
#[expect(
    clippy::expect_used,
    reason = "every call passes a token's start and end, and a token ends after it starts"
)]
fn span_of(a: usize, b: usize) -> Span {
    Span::new(a, b).expect("a run ends after it starts")
}

/// The parts of `span` that are the source of the text of `projection`, ascending.
///
/// The runs are `span` cut where the text does not continue in the source: at a bridge, where
/// the next token starts before the end of the last one, and where the source between two
/// tokens holds a `<` or a code block of `holes`. In HTML every tag, comment, hidden element
/// and `<pre>` starts with `<`, and an entity is a token, so what a cut leaves out is markup.
/// A block of Markdown, reStructuredText or MDX that has none of these is one run, `span`.
/// A block whose text is white space only has no run.
fn raw_runs(source: &str, span: Span, projection: &Projection, holes: &[Span]) -> Vec<Span> {
    // Whether `a..b` of the source is free of markup and of code blocks.
    let clean = |a: usize, b: usize| {
        let covers_hole = holes
            .get(holes.partition_point(|h| h.start() < b).saturating_sub(1))
            .is_some_and(|h| h.start() < b && h.end() > a);
        !covers_hole && source.get(a..b).is_some_and(|gap| !gap.contains('<'))
    };
    let mut runs = Vec::new();
    let mut start = None;
    let mut last_end = 0;
    let mut cut = false;
    for (i, token) in projection.tokens().iter().enumerate() {
        if projection.is_bridge(i) {
            cut = true;
            continue;
        }
        if !token.kind.is_real() || token.kind == TokenKind::Collapse {
            continue;
        }
        let (s, e) = (token.src.start(), token.src.end());
        match start {
            None => {
                start = Some(if clean(span.start(), s) {
                    span.start()
                } else {
                    s
                });
            }
            Some(from) if cut || s < last_end || !clean(last_end, s) => {
                runs.push(span_of(from, last_end.max(from)));
                start = Some(s);
            }
            Some(_) => {}
        }
        cut = false;
        last_end = e;
    }
    if let Some(from) = start {
        let end = if clean(last_end, span.end()) {
            span.end()
        } else {
            last_end
        };
        runs.push(span_of(from, end.max(from)));
    }
    runs.sort_by_key(Span::start);
    runs
}

/// Whether the range `r` lies inside one of the `runs`, ascending by start.
fn run_holds(runs: &[Span], r: &Range<usize>) -> bool {
    runs.partition_point(|run| run.start() <= r.start)
        .checked_sub(1)
        .is_some_and(|i| runs[i].end() >= r.end)
}

/// How a unit's offsets map to source bytes.
#[derive(Clone, Copy)]
enum Map<'p> {
    /// The unit is projected prose.
    Projected(&'p Projection),
    /// The unit is a slice of the source.
    Source,
}

/// The text a unit is cut from, in whose offsets the unit's `base` counts.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Frame {
    /// The source, for a `raw` line.
    Source,
    /// The joined text of the document scope.
    Document,
    /// The projection of the prose block at this index.
    Block(usize),
}

/// The text that a `find` of [`Prepared::block_ranges`] reads.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BlockText {
    /// The projection of the prose block at this index, in its own offsets.
    Projection(usize),
    /// A slice of the source, for `raw` lines.
    Source,
}

/// One text a lexical rule matches in.
pub(crate) struct Unit<'p> {
    /// The text to match.
    pub(crate) text: &'p str,
    /// Where `text` starts: in the projection, or in the source for a `raw` unit.
    base: usize,
    map: Map<'p>,
    frame: Frame,
    /// The sentences of the text `text` is cut from, in the offsets of that text.
    pub(crate) sentences: Option<Sentences<'p>>,
}

impl<'p> Unit<'p> {
    /// Where `text` starts in the projection `sentences` was cut from.
    pub(crate) const fn base(&self) -> usize {
        self.base
    }

    /// The text this unit is cut from.
    pub(crate) const fn frame(&self) -> Frame {
        self.frame
    }

    /// Where `text` sits in the projection it was cut from, for a detector that reads the
    /// text before a match. A source slice has no projection.
    pub(crate) const fn origin(&self) -> Option<TextOrigin<'p>> {
        match self.map {
            Map::Projected(projection) => Some(TextOrigin {
                projection,
                base: self.base,
            }),
            Map::Source => None,
        }
    }

    /// The source ranges a match is made of, given in bytes of `text`: one for each run of
    /// source text its tokens cover. Text that reads in the source order has one, the span.
    #[allow(clippy::single_range_in_vec_init)]
    pub(crate) fn ranges(&self, range: &Range<usize>) -> Vec<Range<usize>> {
        let (start, end) = (self.base + range.start, self.base + range.end);
        match self.map {
            Map::Projected(p) => {
                // The projection keeps one index of its tokens for every unit, scope and rule,
                // so each match finds its tokens by binary search, not by a walk from the
                // block start.
                let extents = ByteMapper::new(p).extents(start, end);
                if extents.is_empty() {
                    let span = self.span(range);
                    vec![span.start()..span.end()]
                } else {
                    extents.iter().map(|s| s.start()..s.end()).collect()
                }
            }
            Map::Source => vec![start..end],
        }
    }

    /// The source span of a match, given in bytes of `text`.
    pub(crate) fn span(&self, range: &Range<usize>) -> Span {
        let (start, end) = (self.base + range.start, self.base + range.end);
        match self.map {
            // The mapper refuses an offset off a character boundary, where the walk panics.
            Map::Projected(p) => ByteMapper::new(p)
                .span(start, end)
                .unwrap_or_else(|| p.span_for_bytes(start, end)),
            Map::Source => Span::new(start, end).expect("a match ends after it starts"),
        }
    }
}

/// A block with prose.
pub(crate) struct ProseBlock<'a> {
    pub(crate) kind: &'a BlockKind,
    /// Whether a list item or a block quote holds the block.
    pub(crate) contained: bool,
    /// The source extent of the block.
    span: Span,
    /// The parts of `span` that are the source of the block's text, ascending: the extent cut
    /// at markup, at bridges and at code blocks that sit inside it. A `raw` unit exempts an
    /// occurrence only inside one run.
    runs: Vec<Span>,
    pub(crate) projection: &'a Projection,
    pub(crate) sentences: Vec<Sentence>,
}

impl ProseBlock<'_> {
    /// The source extent of the block.
    pub(crate) const fn span(&self) -> Span {
        self.span
    }
}

/// The whole document as one text, and where the sentences of each block it joins are.
pub(crate) struct Composite {
    projection: Projection,
    /// One part for each block the text joins, in the order of the text.
    parts: Vec<Part>,
}

/// One block of the document text: where its text starts, and the index of the prose block
/// whose sentences, as [`Prepared::new`] split them, it reads.
struct Part {
    at: usize,
    block: usize,
}

/// The sentences of the text a unit is cut from.
#[derive(Clone, Copy)]
pub(crate) enum Sentences<'p> {
    /// The sentences of one block, in the offsets of its projection.
    Block(&'p [Sentence]),
    /// The sentences of the joined document text, read from the blocks it joins.
    Document(&'p Composite, &'p [ProseBlock<'p>]),
}

impl<'p> Sentences<'p> {
    /// The sentence that holds the offset `at` of the text. A sentence of the document text
    /// keeps the offsets of its block, so read its text and type, not its offsets.
    pub(crate) fn at(self, at: usize) -> Option<&'p Sentence> {
        match self {
            Self::Block(sentences) => sentence_at(sentences, at),
            Self::Document(composite, blocks) => {
                let parts = &composite.parts;
                let index = parts
                    .partition_point(|p| {
                        count_sentence_probe();
                        p.at <= at
                    })
                    .checked_sub(1)?;
                let part = &parts[index];
                let sentences = blocks.get(part.block)?.sentences.as_slice();
                sentence_at(sentences, at - part.at)
            }
        }
    }
}

/// The sentence of `sentences` that holds the offset `at`. The sentences are in order and do
/// not overlap, so a binary search finds it in the log of their number.
fn sentence_at(sentences: &[Sentence], at: usize) -> Option<&Sentence> {
    let index = sentences.partition_point(|s| {
        count_sentence_probe();
        s.end <= at
    });
    sentences.get(index).filter(|s| s.start <= at)
}

/// The sentences that a document of `source_len` bytes may hold: the budget that
/// `slopvac-context` gives every document view.
pub(crate) fn sentence_budget(source_len: usize) -> usize {
    slopvac_context::sentence_budget(source_len)
}

/// Bytes of the document for each table cell it may hold.
///
/// A cell's first sentence is charged here, not to the sentence budget, so it gets a looser
/// divisor than prose. A table of cells of one character, `|a|a|a|`, has one for every 2 bytes and is no real
/// table: a table in the repository's own docs holds one for every 30 bytes. One for every
/// 4 bytes leaves that table a margin of 7 times.
const BYTES_PER_CELL: usize = 4;

/// Cells allowed whatever the size of the document.
const CELL_HEADROOM: usize = 65_536;

/// The table cells that a document of `source_len` bytes may hold.
pub(crate) fn cell_budget(source_len: usize) -> usize {
    (source_len / BYTES_PER_CELL).saturating_add(CELL_HEADROOM)
}

/// The sentences a document may still hold, shared by every phase that keeps a split: the
/// prose blocks, the composite text a document rule reads, and the code blocks a tagger reads.
pub(crate) struct SentenceBalance {
    left: Cell<usize>,
    limit: usize,
    /// The sentences of each code block of the document a tagger read, by the index of the
    /// block among the blocks taggers read. A block is split and charged once, however many
    /// taggers read it.
    code_splits: RefCell<HashMap<usize, Vec<CodeSentence>>>,
}

/// One sentence of a code block: its span, and the offset and length of its text inside the
/// block.
pub(crate) type CodeSentence = (Range<usize>, usize, usize);

impl SentenceBalance {
    fn new(limit: usize) -> Self {
        Self {
            left: Cell::new(limit),
            limit,
            code_splits: RefCell::new(HashMap::new()),
        }
    }

    /// The sentences the document may still hold. A split may build this many and no more.
    pub(crate) fn left(&self) -> usize {
        self.left.get()
    }

    /// The whole budget the document had.
    pub(crate) const fn limit(&self) -> usize {
        self.limit
    }

    /// The sentences of the code block at index `key`, when a split already built them.
    pub(crate) fn code_split(&self, key: usize) -> Option<Vec<CodeSentence>> {
        self.code_splits.borrow().get(&key).cloned()
    }

    /// Keep the sentences a split built for the code block at index `key`.
    pub(crate) fn keep_code_split(&self, key: usize, sentences: Vec<CodeSentence>) {
        self.code_splits.borrow_mut().insert(key, sentences);
    }

    /// Charge `count` sentences that a split built. `None` when fewer are left, and then
    /// nothing is charged.
    pub(crate) fn spend(&self, count: usize) -> Option<()> {
        let rest = self.left.get().checked_sub(count)?;
        self.left.set(rest);
        Some(())
    }
}

/// A parsed document with its sentences split.
pub(crate) struct Prepared<'a> {
    source: &'a str,
    blocks: Vec<ProseBlock<'a>>,
    /// The source extents of the Markdown and reStructuredText code blocks. A `raw` unit reads
    /// them, so term exemption covers them too. HTML `<pre>`, front matter and HTML elements
    /// that leave no block are in no extent.
    unprojected: Vec<Span>,
    composite: OnceCell<Result<Composite, EngineError>>,
    /// The sentences the document may still hold, after those of the blocks, of the composite
    /// text and of the code blocks a tagger read.
    balance: SentenceBalance,
}

impl<'a> Prepared<'a> {
    /// Split the sentences of every prose block, holding at most [`sentence_budget`] of them
    /// for the whole document, and at most [`cell_budget`] table cells.
    ///
    /// # Errors
    /// Returns [`EngineError::SentenceBudget`] or [`EngineError::CellBudget`] when the document
    /// has more sentences or table cells than its size allows, before the rest are built, and a
    /// text error when a split fails.
    pub(crate) fn new(source: &'a str, doc: &'a Document) -> Result<Self, EngineError> {
        let balance = SentenceBalance::new(sentence_budget(source.len()));
        let limit = balance.limit();
        let cell_limit = cell_budget(source.len());
        let mut cells_left = cell_limit;
        let mut blocks = Vec::new();
        let mut unprojected = Vec::new();
        let holes: Vec<Span> = doc
            .blocks
            .iter()
            .filter(|b| {
                matches!(b.kind, BlockKind::CodeBlock { .. })
                    && b.projection.as_ref().is_none_or(|p| p.text().is_empty())
            })
            .map(|b| b.span)
            .collect();
        for block in &doc.blocks {
            let Some(projection) = block.projection.as_ref().filter(|p| !p.text().is_empty())
            else {
                // A table or an admonition holds other blocks, so an occurrence in one is never
                // exempt. A `<pre>` is markup, not Markdown or reStructuredText code.
                let holds_more = matches!(block.kind, BlockKind::Table | BlockKind::Admonition(_))
                    || doc
                        .unindexed_code
                        .binary_search_by_key(&block.span.start(), Span::start)
                        .is_ok();
                if !holds_more {
                    unprojected.push(block.span);
                }
                continue;
            };
            // A table cell is split as prose, but its first sentence is charged to the cell
            // budget, before any record is built, and only the rest to the sentence budget.
            let free = if matches!(block.kind, BlockKind::TableCell { .. }) {
                cells_left = cells_left
                    .checked_sub(1)
                    .ok_or(EngineError::CellBudget { limit: cell_limit })?;
                1
            } else {
                0
            };
            let found = split_sentences_within(projection.text(), balance.left() + free)?
                .ok_or(EngineError::SentenceBudget { limit })?;
            balance
                .spend(found.len().saturating_sub(free))
                .ok_or(EngineError::SentenceBudget { limit })?;
            let sentences = found;
            blocks.push(ProseBlock {
                kind: &block.kind,
                contained: !block.containers.is_empty(),
                span: block.span,
                runs: raw_runs(source, block.span, projection, &holes),
                projection,
                sentences,
            });
        }
        Ok(Self {
            source,
            blocks,
            unprojected,
            composite: OnceCell::new(),
            balance,
        })
    }

    /// The document as genre selection reads it. This checks the cell budget of
    /// [`Prepared::new`] but splits no prose block. Genre selection reads blocks, headings, the
    /// path and the front matter, never sentences, and a split costs time in proportion to the
    /// text: seconds for a document at the size cap, and up to minutes in a debug build.
    ///
    /// # Errors
    /// Returns [`EngineError::CellBudget`] when the document has more table cells than its
    /// size allows.
    pub(crate) fn unsplit(source: &'a str, doc: &'a Document) -> Result<Self, EngineError> {
        let cell_limit = cell_budget(source.len());
        let cells = doc
            .blocks
            .iter()
            .filter(|b| matches!(b.kind, BlockKind::TableCell { .. }))
            .filter(|b| b.projection.as_ref().is_some_and(|p| !p.text().is_empty()))
            .count();
        if cells > cell_limit {
            return Err(EngineError::CellBudget { limit: cell_limit });
        }
        Ok(Self {
            source,
            blocks: Vec::new(),
            unprojected: Vec::new(),
            composite: OnceCell::new(),
            balance: SentenceBalance::new(sentence_budget(source.len())),
        })
    }

    /// The sentence balance of the document. Every phase that keeps a split charges it, so the
    /// phases together stay within the budget.
    pub(crate) const fn balance(&self) -> &SentenceBalance {
        &self.balance
    }

    /// The blocks with prose, in document order.
    pub(crate) fn blocks(&self) -> &[ProseBlock<'a>] {
        &self.blocks
    }

    /// Words in the sentences of every prose block.
    pub(crate) fn words(&self) -> usize {
        self.blocks
            .iter()
            .flat_map(|b| &b.sentences)
            .map(|s| s.word_count)
            .sum()
    }

    pub(crate) fn sentence_count(&self) -> usize {
        self.blocks.iter().map(|b| b.sentences.len()).sum()
    }

    pub(crate) fn paragraph_count(&self) -> usize {
        self.blocks
            .iter()
            .filter(|b| matches!(b.kind, BlockKind::Paragraph) && !b.contained)
            .count()
    }

    /// The whole document as one projection, with a synthetic space between blocks.
    ///
    /// Blocks read in block order. That is not always source order: the right cell of a
    /// table beside a wrapped left cell starts in the source before the left cell ends. Such
    /// a block still joins the one text, so a document rule sees every block, anchors and
    /// sentence splits work over all of it, and a match that crosses blocks maps to the hull
    /// of the source spans of its tokens.
    ///
    /// A block boundary ends a sentence: the document text reads the sentences of each block,
    /// as the structure rules do, so a heading without a final period does not run into the
    /// next block and take its text type from the merged text. The sentences of a prose block
    /// are the ones [`Prepared::new`] already split and charged, so the document text builds
    /// none of its own for them.
    fn composite(&self) -> Result<&Composite, EngineError> {
        self.composite
            .get_or_init(|| {
                let projection = join(self.blocks.iter().map(|b| b.projection));
                let mut parts = Vec::new();
                let mut at = 0;
                // The same blocks and separators as `join`.
                for (index, block) in self.blocks.iter().enumerate() {
                    if block.projection.tokens().is_empty() {
                        continue;
                    }
                    parts.push(Part { at, block: index });
                    at += block.projection.text().len() + 1;
                }
                Ok(Composite { projection, parts })
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    /// The ranges that `find` gives in the text of `frame`, in its offsets, each found in the
    /// text of one block: a block's projection, its place in the joined document text, or its
    /// source extent for `raw` lines. So a range never crosses from one block into the next,
    /// and a sentence of a block gets the ranges of the whole block, even one that crosses a
    /// sentence split. A block whose text is not where the join puts it gives no range.
    /// `find` also gets which text it reads, so a caller can find the ranges of a block's
    /// projection once for both the `prose` and the `document` scope.
    pub(crate) fn block_ranges(
        &self,
        frame: Frame,
        find: impl Fn(BlockText, &str) -> Vec<Range<usize>>,
    ) -> Vec<Range<usize>> {
        let shifted = |at: usize, which: BlockText, text: &str| {
            find(which, text)
                .into_iter()
                .map(move |r| r.start + at..r.end + at)
        };
        match frame {
            Frame::Block(index) => find(
                BlockText::Projection(index),
                self.blocks[index].projection.text(),
            ),
            Frame::Source => {
                let prose = self.blocks.iter().flat_map(|b| {
                    let (start, end) = (b.span.start(), b.span.end());
                    let text = self.source.get(start..end).unwrap_or_default();
                    shifted(start, BlockText::Source, text).filter(|r| run_holds(&b.runs, r))
                });
                let code = self.unprojected.iter().flat_map(|span| {
                    let (start, end) = (span.start(), span.end());
                    let text = self.source.get(start..end).unwrap_or_default();
                    shifted(start, BlockText::Source, text)
                });
                prose.chain(code).collect()
            }
            Frame::Document => {
                let Ok(composite) = self.composite() else {
                    return Vec::new();
                };
                let joined = composite.projection.text();
                let mut out = Vec::new();
                let mut at = 0;
                // The same blocks and separators as `join`.
                for (index, block) in self
                    .blocks
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| !b.projection.tokens().is_empty())
                {
                    let text = block.projection.text();
                    if joined.get(at..at + text.len()) == Some(text) {
                        out.extend(shifted(at, BlockText::Projection(index), text));
                    }
                    at += text.len() + 1;
                }
                out
            }
        }
    }

    /// The units a rule of `scope` matches in.
    ///
    /// # Errors
    /// As the composite text of the `document` scope, and [`EngineError::Internal`] for the
    /// `diagram-label` scope: diagram label checks read the labels of a diagram, not units of
    /// the document, and the loader refuses that scope for every other rule.
    pub(crate) fn units(&self, scope: Scope) -> Result<Vec<Unit<'_>>, EngineError> {
        let mut units = Vec::new();
        match scope {
            Scope::DiagramLabel => {
                return Err(EngineError::Internal(
                    crate::messages::EnginePhrase::ScopeNoUnits.text(),
                ));
            }
            Scope::Raw => {
                let lines = Lines::new(self.source);
                for (number, text) in lines.iter() {
                    units.push(Unit {
                        text,
                        base: lines.start(number),
                        map: Map::Source,
                        frame: Frame::Source,
                        sentences: None,
                    });
                }
            }
            Scope::Document => {
                let composite = self.composite()?;
                if !composite.projection.text().is_empty() {
                    units.push(Unit {
                        text: composite.projection.text(),
                        base: 0,
                        map: Map::Projected(&composite.projection),
                        frame: Frame::Document,
                        sentences: Some(Sentences::Document(composite, &self.blocks)),
                    });
                }
            }
            Scope::Prose | Scope::Paragraph | Scope::Heading => {
                for (index, block) in self.blocks.iter().enumerate() {
                    if !block_scoped(scope, block.kind) {
                        continue;
                    }
                    units.push(Unit {
                        text: block.projection.text(),
                        base: 0,
                        map: Map::Projected(block.projection),
                        frame: Frame::Block(index),
                        sentences: Some(Sentences::Block(&block.sentences)),
                    });
                }
            }
            Scope::Sentence | Scope::BodySentence => {
                for (index, block) in self.blocks.iter().enumerate() {
                    if scope == Scope::BodySentence
                        && matches!(
                            block.kind,
                            BlockKind::Heading { .. } | BlockKind::TableCell { .. }
                        )
                    {
                        continue;
                    }
                    for s in &block.sentences {
                        units.push(Unit {
                            text: &block.projection.text()[s.start..s.end],
                            base: s.start,
                            map: Map::Projected(block.projection),
                            frame: Frame::Block(index),
                            sentences: Some(Sentences::Block(&block.sentences)),
                        });
                    }
                }
            }
        }
        Ok(units)
    }
}

/// Whether a rule of the block-level `scope` (prose, paragraph or heading) reads a block of
/// `kind`. A heading rule reads only headings, and a table cell is not a paragraph.
fn block_scoped(scope: Scope, kind: &BlockKind) -> bool {
    match scope {
        Scope::Heading => matches!(kind, BlockKind::Heading { .. }),
        Scope::Paragraph => !matches!(kind, BlockKind::TableCell { .. }),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use slopvac_parse::{Block, Container};

    use super::*;

    fn sp(a: usize, b: usize) -> Span {
        Span::new(a, b).unwrap()
    }

    /// A projection of identity tokens and collapses over `source`, each given as its text and
    /// source range.
    fn projected(parts: &[(TokenKind, &str, usize, usize)]) -> Projection {
        let mut projection = Projection::new();
        for &(kind, text, a, b) in parts {
            projection.push_unordered(kind, text, sp(a, b));
        }
        projection
    }

    #[test]
    fn a_plain_paragraph_is_one_run() {
        let source = "Some **bold** text\n";
        let projection = projected(&[
            (TokenKind::Identity, "Some ", 0, 5),
            (TokenKind::Identity, "bold", 7, 11),
            (TokenKind::Identity, " text", 13, 18),
        ]);
        assert_eq!(
            raw_runs(source, sp(0, 18), &projection, &[]),
            vec![sp(0, 18)]
        );
    }

    #[test]
    fn a_bridge_cuts_the_runs() {
        let source = "ab\ncd";
        let mut projection = projected(&[(TokenKind::Identity, "ab", 0, 2)]);
        projection.push_bridge(TokenKind::Wrap, " ", Span::empty(2));
        projection.push_unordered(TokenKind::Identity, "cd", sp(3, 5));
        assert_eq!(
            raw_runs(source, sp(0, 5), &projection, &[]),
            vec![sp(0, 2), sp(3, 5)]
        );
    }

    #[test]
    fn a_collapse_over_a_script_cuts_the_runs() {
        let source = "a <script> HPE </script> b";
        let projection = projected(&[
            (TokenKind::Identity, "a", 0, 1),
            (TokenKind::Collapse, " ", 1, 25),
            (TokenKind::Identity, "b", 25, 26),
        ]);
        assert_eq!(
            raw_runs(source, sp(0, 26), &projection, &[]),
            vec![sp(0, 1), sp(25, 26)]
        );
    }

    #[test]
    fn a_code_block_inside_the_gap_cuts_the_runs() {
        let source = "HPE\n```\nx\n```\nSynergy";
        let projection = projected(&[
            (TokenKind::Identity, "HPE", 0, 3),
            (TokenKind::Collapse, " ", 3, 4),
            (TokenKind::Identity, "Synergy", 14, 21),
        ]);
        assert_eq!(
            raw_runs(source, sp(0, 21), &projection, &[sp(4, 14)]),
            vec![sp(0, 3), sp(14, 21)]
        );
    }

    #[test]
    fn a_block_of_white_space_has_no_run() {
        let projection = projected(&[(TokenKind::Collapse, " ", 0, 1)]);
        assert_eq!(
            raw_runs(" ", sp(0, 1), &projection, &[]),
            Vec::<Span>::new()
        );
    }

    #[test]
    fn a_range_must_lie_inside_one_run() {
        let runs = [sp(0, 3), sp(10, 20)];
        assert!(run_holds(&runs, &(10..20)));
        assert!(run_holds(&runs, &(0..3)));
        assert!(!run_holds(&runs, &(2..11)));
        assert!(!run_holds(&runs, &(4..6)));
    }

    fn block(tokens: &[(TokenKind, &str, usize, usize)]) -> Block {
        let mut projection = Projection::new();
        for &(kind, text, start, end) in tokens {
            projection.push(kind, text, Span::new(start, end).unwrap());
        }
        let start = tokens.iter().map(|t| t.2).min().unwrap();
        let end = tokens.iter().map(|t| t.3).max().unwrap();
        Block {
            kind: BlockKind::Paragraph,
            span: Span::new(start, end).unwrap(),
            projection: Some(projection),
            containers: Vec::<Container>::new(),
        }
    }

    /// A left cell that wraps (source 10..44) and a right cell inside its extent (20..25).
    fn interleaved() -> Document {
        Document {
            blocks: vec![
                block(&[
                    (TokenKind::Identity, "Left", 10, 14),
                    (TokenKind::Collapse, " ", 14, 15),
                    (TokenKind::Identity, "tail.", 39, 44),
                ]),
                block(&[(TokenKind::Identity, "Right", 20, 25)]),
            ],
            code_spans: Vec::new(),
            html_blocks: Vec::new(),
            unindexed_code: Vec::new(),
            html_cells: Vec::new(),
        }
    }

    #[test]
    fn interleaved_blocks_make_one_document_text_in_reading_order() {
        let doc = interleaved();
        let prepared = Prepared::new("", &doc).unwrap();
        let units = prepared.units(Scope::Document).unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].text, "Left tail. Right");
        // Each block is a sentence of the text: one full sentence, then the next one.
        let sentences = units[0].sentences.unwrap();
        let text = |at| sentences.at(at).map(|s| s.text.as_str());
        assert_eq!((text(0), text(11)), (Some("Left tail."), Some("Right")));
    }

    #[test]
    fn a_heading_ends_a_sentence_of_the_document_text() {
        let source = "# One\n\n### Open the file\n";
        let doc =
            slopvac_parse::parse_markdown(source, Span::new(0, source.len()).unwrap()).unwrap();
        let prepared = Prepared::new(source, &doc).unwrap();
        let units = prepared.units(Scope::Document).unwrap();
        assert_eq!(units[0].text, "One Open the file");
        let sentences = units[0].sentences.unwrap();
        let text = |at| sentences.at(at).map(|s| s.text.as_str());
        // The space between the blocks belongs to no sentence.
        assert_eq!(
            (text(0), text(3), text(4), text(16)),
            (
                Some("One"),
                None,
                Some("Open the file"),
                Some("Open the file")
            )
        );
    }

    #[test]
    fn a_match_over_interleaved_tokens_maps_to_the_hull_of_their_spans() {
        let doc = interleaved();
        let prepared = Prepared::new("", &doc).unwrap();
        let units = prepared.units(Scope::Document).unwrap();
        let from = units[0].text.find("tail").unwrap();
        let to = units[0].text.len();
        // "tail." is at 39..44 and "Right" at 20..25: the hull is 20..44.
        let span = units[0].span(&(from..to));
        assert_eq!((span.start(), span.end()), (20, 44));
        // Inside one token the span stays exact.
        let at = units[0].text.find("Right").unwrap();
        let exact = units[0].span(&(at..at + 5));
        assert_eq!((exact.start(), exact.end()), (20, 25));
    }

    proptest::proptest! {
        /// Text the tree builder moves gives offsets out of source order, so the cursor must
        /// find the right line after a step back or a jump forward.
        #[test]
        fn nightly_the_line_cursor_finds_the_line_of_offsets_in_any_order(
            lines in proptest::collection::vec("[a-z]{0,3}(\n|\r\n|\r)?", 0..20),
            picks in proptest::collection::vec(proptest::arbitrary::any::<proptest::sample::Index>(), 0..40),
        ) {
            let source = lines.concat();
            let table = Lines::new(&source);
            let mut cursor = LineCursor::new(&table);
            for pick in picks {
                let offset = pick.index(source.len() + 1);
                proptest::prop_assert_eq!(cursor.line_of(offset), table.line_of(offset));
            }
        }
    }

    /// The scan `tag_between` used before `TagOpeners`: every window of the gap.
    fn scanned(source: &str, end: usize, start: usize) -> bool {
        source.as_bytes().get(end..start).is_some_and(|between| {
            between
                .windows(2)
                .any(|w| matches!(w, [b'<', b'a'..=b'z' | b'A'..=b'Z' | b'/' | b'!']))
        })
    }

    fn indexed(source: &str, end: usize, start: usize) -> bool {
        TagOpeners::new(source).within(end, start, || {})
    }

    #[test]
    fn the_opener_index_answers_as_the_scan_did() {
        let cases = [
            "a<b>c",
            "a</b>c",
            "a<!--x-->c",
            "a< b",
            "a<1b",
            "ab<",
            "a<",
            "a<<b",
            "<",
            "",
            "a<B",
            "x<y<",
        ];
        for source in cases {
            for end in 0..=source.len() + 1 {
                for start in 0..=source.len() + 2 {
                    assert_eq!(
                        indexed(source, end, start),
                        scanned(source, end, start),
                        "{source:?} gap {end}..{start}"
                    );
                }
            }
        }
    }

    proptest::proptest! {
        #[test]
        fn the_opener_index_answers_as_the_scan_did_on_any_bytes(
            source in "[a-c<>/! 1]{0,24}",
            end in 0usize..28,
            start in 0usize..28,
        ) {
            proptest::prop_assert_eq!(indexed(&source, end, start), scanned(&source, end, start));
        }

        /// Multibyte text before and around openers: the gap endpoints are byte offsets and
        /// often fall inside a code point.
        #[test]
        fn nightly_the_opener_index_answers_as_the_scan_did_on_multibyte_text(
            source in "(<|</|<!|a|é|日|😀| |<日|<é){0,16}",
            end in 0usize..70,
            start in 0usize..70,
        ) {
            proptest::prop_assert_eq!(indexed(&source, end, start), scanned(&source, end, start));
        }
    }

    #[test]
    fn a_gap_too_small_to_hold_an_opener_costs_no_probe() {
        let index = TagOpeners::new("a<b<b<b<b");
        let mut probes = 0_usize;
        // Empty, one-byte and descending gaps, touching and apart.
        for (end, start) in [(2, 2), (2, 3), (3, 2), (6, 1), (0, 0), (0, 1), (4, 3)] {
            let found =
                tag_between_probing(&index, &word((0, end)), &word((start, start + 1)), || {
                    probes += 1;
                });
            assert!(!found, "gap {end}..{start}");
        }
        assert_eq!(probes, 0);
    }

    fn word(src: (usize, usize)) -> Token {
        Token {
            kind: TokenKind::Identity,
            text: "a".to_owned(),
            src: Span::new(src.0, src.1).unwrap(),
        }
    }

    /// One line of `n` pairs that alternate ascending and descending, each ascending pair
    /// with a gap of `n - 1` bytes that holds no opener. The work is counted in search steps.
    #[test]
    fn alternating_tokens_cost_a_search_each_and_no_scan() {
        let n = 10_000_usize;
        let openers_after = 1_000;
        let source = format!("{}{}", "a".repeat(2 * n), "<b".repeat(openers_after));
        let index = TagOpeners::new(&source);
        let tokens: Vec<Token> = (0..n)
            .flat_map(|i| [word((i, i + 1)), word((n + i, n + i + 1))])
            .collect();
        let (mut probes, mut scan_bytes) = (0_usize, 0_usize);
        for pair in tokens.windows(2) {
            let (before, after) = (&pair[0], &pair[1]);
            let found = tag_between_probing(&index, before, after, || probes += 1);
            assert!(!found);
            if before.src.end() <= after.src.start() {
                scan_bytes += after.src.start() - before.src.end();
            }
        }
        let pairs = tokens.len();
        let log = usize::try_from((pairs.ilog2() + 1).max(1)).unwrap();
        assert!(
            probes <= 2 * pairs * log,
            "{probes} probes for {pairs} pairs"
        );
        // The old scan read about n * n bytes on this input: the bound is not a given.
        assert!(scan_bytes >= n * (n - 2), "{scan_bytes} bytes");
    }
}
