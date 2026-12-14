//! What a fix may change in a standalone HTML file, and the check that a fixed text kept
//! every part of the file that is not text.
//!
//! [`HtmlView`] reads the same tree as the lint (see `scan` and `dom`), with the same size
//! and work limits. A fix may edit only the source characters of prose text: text outside
//! hidden and code elements that the tokenizer took as written. A character reference is
//! never such text, so an edit cannot cut one. [`HtmlView::keeps_markup`] compares the view
//! of the fixed text with the view of the original: a fix that makes a tag, a comment or a
//! reference, or that changes where the tree builder puts an element or a text node, fails.

use std::ops::Range;
use std::rc::Rc;

use html5ever::{QualName, ns};

use super::dom::{Dom, Kind, PieceKind, Seg, TagKind};
use super::{BOM, BREAKS, HIDDEN, MAX_HTML_BYTES, WORK_BASE, WORK_PER_BYTE, scan};
use crate::ParseError;
use crate::contain::contain;

/// HTML elements whose text HTML shows as written, so a character reference there is not
/// decoded.
const UNDECODED: &[&str] = &["xmp", "iframe", "noembed", "noframes", "plaintext"];

/// HTML elements whose text is code: the lint masks it, and a fix never edits it.
const CODE: &[&str] = &["pre", "code", "kbd", "samp"];

/// The character references that [`HtmlView::keeps_markup`] expects in the text of an edit.
/// They are the ones that `slopvac_sanitize::html_text` writes.
const REFERENCES: [&str; 3] = ["&amp;", "&lt;", "&gt;"];

/// One run of text the tree holds, outside hidden elements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextPiece {
    /// The source bytes it came from.
    pub src: Range<usize>,
    /// The decoded text of a character reference, or `None` when the text is the source
    /// slice itself.
    pub decoded: Option<String>,
    /// Whether the text runs on from the piece before it: no element that ends a line of
    /// text sits between the two, and it starts after the piece before it ends.
    pub joined: bool,
}

/// A node of the tree, without its text.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shape {
    Open(Rc<QualName>),
    Close,
    /// A text node, and whether its decoded text is only white space. The tree builder sees
    /// a stand-in for a character reference, so it may place the node as it places text,
    /// where a browser sees white space and keeps it in a table. A fix that changes this
    /// changes where a browser puts the node.
    Text(bool),
    Other,
}

/// A tag, comment or doctype token, without its source.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Start,
    End(String),
    Comment,
}

/// What a fix may change in one standalone HTML file. See the module documentation.
#[derive(Debug, Clone)]
pub struct HtmlView {
    /// Source bytes of prose text, sorted and merged.
    editable: Vec<Range<usize>>,
    /// The part of `editable` that HTML shows as written, sorted and merged.
    undecoded: Vec<Range<usize>>,
    /// Source bytes of all text that the tokenizer took as written, sorted and merged.
    plain: Vec<Range<usize>>,
    pieces: Vec<TextPiece>,
    tokens: Vec<Token>,
    shape: Vec<Shape>,
}

/// Where the walk is in the flow of text.
struct Flow {
    /// Whether a break is due before the next piece: an element that ends a line of text
    /// opened or closed.
    broken: bool,
    /// Where the last piece ended.
    last_end: usize,
}

#[derive(Debug, Clone, Copy, Default)]
struct Context {
    hidden: bool,
    code: bool,
    undecoded: bool,
}

impl HtmlView {
    /// The view of the standalone HTML file `source`. A leading byte order mark is not
    /// text.
    ///
    /// # Errors
    /// Returns [`ParseError::TooLarge`] and [`ParseError::Budget`] as `parse_html` does, and
    /// [`ParseError::Parser`] when the parser panics.
    pub fn new(source: &str) -> Result<Self, ParseError> {
        contain(|| Self::new_inner(source))
    }

    fn new_inner(source: &str) -> Result<Self, ParseError> {
        #[cfg(test)]
        crate::contain::maybe_panic();
        let base = if source.starts_with(BOM) {
            BOM.len()
        } else {
            0
        };
        let text = &source[base..];
        if text.len() > MAX_HTML_BYTES {
            return Err(ParseError::TooLarge);
        }
        let dom = scan::build(
            text,
            WORK_PER_BYTE
                .saturating_mul(text.len())
                .saturating_add(WORK_BASE),
        );
        if dom.exhausted.get() {
            return Err(ParseError::Budget);
        }
        Ok(Self::read(&dom, text, base))
    }

    fn read(dom: &Dom, text: &str, base: usize) -> Self {
        let cdata: Vec<Range<usize>> = dom
            .cdata
            .borrow()
            .iter()
            .map(|r| r.start..r.end.min(text.len()))
            .collect();
        let mut view = Self {
            editable: Vec::new(),
            undecoded: Vec::new(),
            plain: Vec::new(),
            pieces: Vec::new(),
            tokens: dom
                .tags
                .borrow()
                .iter()
                .map(|t| match &t.kind {
                    TagKind::Start => Token::Start,
                    TagKind::End(name) => Token::End(name.clone()),
                    TagKind::Comment => Token::Comment,
                })
                .collect(),
            shape: Vec::new(),
        };
        let nodes = dom.nodes.borrow();
        let mut flow = Flow {
            broken: true,
            last_end: 0,
        };
        let mut stack = vec![(dom.document, Context::default(), true)];
        while let Some((id, ctx, entering)) = stack.pop() {
            let node = &nodes[id];
            if !entering {
                view.shape.push(Shape::Close);
                if let Kind::Element(e) = &node.kind
                    && e.name.ns == ns!(html)
                    && BREAKS.contains(&&*e.name.local)
                {
                    flow.broken = true;
                }
                continue;
            }
            let mut inner = ctx;
            match &node.kind {
                Kind::Root => {}
                Kind::Other => {
                    view.shape.push(Shape::Other);
                    continue;
                }
                Kind::Text(segs) => {
                    view.shape.push(Shape::Text(blank(segs, text)));
                    view.read_text(segs, ctx, &cdata, base, &mut flow);
                    continue;
                }
                Kind::Element(e) => {
                    view.shape.push(Shape::Open(Rc::clone(&e.name)));
                    let html = e.name.ns == ns!(html);
                    let local: &str = &e.name.local;
                    inner.hidden |= HIDDEN.contains(&local)
                        && (html || matches!(local, "script" | "style" | "title"));
                    inner.code |= html && CODE.contains(&local);
                    inner.undecoded |= html && UNDECODED.contains(&local);
                    if html && BREAKS.contains(&local) {
                        flow.broken = true;
                    }
                    stack.push((id, ctx, false));
                    if let Some(template) = e.template {
                        stack.push((template, inner, true));
                    }
                }
            }
            let mut child = node.last;
            while let Some(c) = child {
                stack.push((c, inner, true));
                child = nodes[c].prev;
            }
        }
        for ranges in [&mut view.editable, &mut view.undecoded, &mut view.plain] {
            *ranges = merged(std::mem::take(ranges));
        }
        // No fix edits text in table context: see `Dom::table_text`.
        let table: Vec<Range<usize>> = dom
            .table_text
            .borrow()
            .iter()
            .map(|r| r.start + base..r.end + base)
            .collect();
        let table = merged(table);
        view.editable = without(&view.editable, &table);
        view.undecoded = without(&view.undecoded, &table);
        view
    }

    /// Read the segments of one text node in context `ctx`.
    fn read_text(
        &mut self,
        segs: &[Seg],
        ctx: Context,
        cdata: &[Range<usize>],
        base: usize,
        flow: &mut Flow,
    ) {
        for seg in segs {
            let src = seg.src.start + base..seg.src.end + base;
            match seg.kind {
                PieceKind::Plain => {
                    push(&mut self.plain, src.clone());
                    if !ctx.hidden && !ctx.code {
                        push(&mut self.editable, src.clone());
                        let in_cdata = overlaps(cdata, &seg.src, crate::counters::count_cdata);
                        if ctx.undecoded || in_cdata {
                            push(&mut self.undecoded, src.clone());
                        }
                    }
                }
                PieceKind::Entity => {}
                PieceKind::Opaque => continue,
            }
            if ctx.hidden || src.is_empty() {
                continue;
            }
            let joined = !flow.broken && src.start >= flow.last_end;
            flow.broken = false;
            flow.last_end = src.end;
            self.pieces.push(TextPiece {
                decoded: (seg.kind == PieceKind::Entity).then(|| seg.text.clone()),
                src,
                joined,
            });
        }
    }

    /// The source bytes a fix may edit, sorted and merged. Each is prose text that the
    /// tokenizer took as written.
    #[must_use]
    pub fn editable(&self) -> &[Range<usize>] {
        &self.editable
    }

    /// The part of [`HtmlView::editable`] that HTML shows as written, in `<xmp>`,
    /// `<iframe>`, `<noembed>`, `<noframes>`, `<plaintext>` or a CDATA section. A character
    /// reference written there shows as the reference, not the character.
    #[must_use]
    pub fn undecoded(&self) -> &[Range<usize>] {
        &self.undecoded
    }

    /// The text outside hidden elements, in tree order, with code included.
    #[must_use]
    pub fn pieces(&self) -> &[TextPiece] {
        &self.pieces
    }

    /// Whether a fix may edit `range`: it lies in one range of [`HtmlView::editable`].
    #[must_use]
    pub fn allows(&self, range: &Range<usize>) -> bool {
        let after = self.editable.partition_point(|r| r.start <= range.start);
        after
            .checked_sub(1)
            .and_then(|i| self.editable.get(i))
            .is_some_and(|r| range.start <= range.end && range.end <= r.end)
    }

    /// Whether `range` touches text that HTML shows as written (see
    /// [`HtmlView::undecoded`]).
    #[must_use]
    pub fn shows_as_written(&self, range: &Range<usize>) -> bool {
        let after = self
            .undecoded
            .partition_point(|r| r.start < range.end.max(range.start + 1));
        after
            .checked_sub(1)
            .and_then(|i| self.undecoded.get(i))
            .is_some_and(|r| range.start < r.end)
    }

    /// Whether `fixed`, the view of the text that `edits` make of this view's source, holds
    /// the same markup: the same tag, comment and doctype tokens, the same tree with only the
    /// text of its text nodes changed, and no character reference or markup that the edits
    /// did not write.
    ///
    /// Each edit is a source range and its new text, and the edits ascend without overlap.
    /// An edit must lie in one range of [`HtmlView::editable`], and the only character
    /// references its text may hold are `&amp;`, `&lt;` and `&gt;`. Any other edit fails.
    #[must_use]
    pub fn keeps_markup(&self, fixed: &Self, edits: &[(Range<usize>, &str)]) -> bool {
        if self.tokens != fixed.tokens || self.shape != fixed.shape {
            return false;
        }
        let mut expected = Vec::with_capacity(self.plain.len() + edits.len());
        let mut shift = 0_isize;
        let mut edits = edits.iter().peekable();
        let mut last = 0;
        for range in &self.plain {
            let mut at = range.start;
            while let Some((edit, text)) = edits.next_if(|(e, _)| e.start < range.end) {
                if edit.start < at.max(last) || edit.start > edit.end || !self.allows(edit) {
                    return false;
                }
                push(&mut expected, moved(at..edit.start, shift));
                let parts = if self.shows_as_written(edit) {
                    std::iter::once(0..text.len()).collect()
                } else {
                    plain_parts(text)
                };
                for part in parts {
                    let from = moved(edit.start..edit.start, shift).start;
                    push(&mut expected, from + part.start..from + part.end);
                }
                shift += isize_of(text.len()) - isize_of(edit.end - edit.start);
                at = edit.end;
                last = edit.end;
            }
            push(&mut expected, moved(at..range.end, shift));
        }
        edits.next().is_none() && merged(expected) == fixed.plain
    }
}

/// Whether `range` overlaps one of `sorted`, ranges in order that do not overlap. `count`
/// hears how many ranges the search looked at.
fn overlaps(sorted: &[Range<usize>], range: &Range<usize>, count: fn(usize)) -> bool {
    let mut looked = 0;
    let after = sorted.partition_point(|r| {
        looked += 1;
        r.start < range.end
    });
    count(looked);
    after
        .checked_sub(1)
        .and_then(|i| sorted.get(i))
        .is_some_and(|r| range.start < r.end)
}

/// Whether the decoded text of `segs` is only HTML white space.
fn blank(segs: &[Seg], text: &str) -> bool {
    let white = |s: &str| {
        s.chars()
            .all(|c| matches!(c, ' ' | '\t' | '\n' | '\u{c}' | '\r'))
    };
    segs.iter().all(|seg| match seg.kind {
        PieceKind::Plain => white(&text[seg.src.clone()]),
        PieceKind::Entity | PieceKind::Opaque => white(&seg.text),
    })
}

/// `range` moved by `shift` bytes.
fn moved(range: Range<usize>, shift: isize) -> Range<usize> {
    range.start.saturating_add_signed(shift)..range.end.saturating_add_signed(shift)
}

fn isize_of(n: usize) -> isize {
    isize::try_from(n).unwrap_or(isize::MAX)
}

/// The ranges of `text` outside the character references in [`REFERENCES`].
fn plain_parts(text: &str) -> Vec<Range<usize>> {
    let mut parts = Vec::new();
    let mut at = 0;
    let mut from = 0;
    while let Some(found) = text[at..].find('&') {
        let amp = at + found;
        if let Some(reference) = REFERENCES.iter().find(|r| text[amp..].starts_with(*r)) {
            parts.push(from..amp);
            from = amp + reference.len();
            at = from;
        } else {
            at = amp + 1;
        }
    }
    parts.push(from..text.len());
    parts
}

/// `ranges` less `cut`, both sorted and merged.
fn without(ranges: &[Range<usize>], cut: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut out = Vec::with_capacity(ranges.len());
    let mut next = 0;
    for range in ranges {
        let mut at = range.start;
        while next < cut.len() && cut[next].end <= at {
            next += 1;
        }
        let mut i = next;
        while i < cut.len() && cut[i].start < range.end {
            push(&mut out, at..cut[i].start.max(at));
            at = at.max(cut[i].end);
            i += 1;
        }
        push(&mut out, at..range.end);
    }
    out
}

/// Add `range` to `ranges`, dropping it when it is empty.
fn push(ranges: &mut Vec<Range<usize>>, range: Range<usize>) {
    if !range.is_empty() {
        ranges.push(range);
    }
}

/// `ranges` sorted, with ranges that overlap or touch joined.
fn merged(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_unstable_by_key(|r| (r.start, r.end));
    let mut out: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match out.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => out.push(range),
        }
    }
    out
}
