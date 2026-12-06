//! The paragraph text model that odt, odp and ods share (`OpenDocument` 1.3 Part 3).
//!
//! Each `text:p` (section 5.1.3) and `text:h` (section 5.1.2) with text is one segment, in
//! document order. Its text is its inline content after the white-space rule of section
//! 6.1.2: each run of spaces, tabs and line ends is one space, and the white space at the
//! start and end of the paragraph is dropped. `text:s` (6.1.3) adds `text:c` spaces, `text:tab`
//! (6.1.4) a tab and `text:line-break` (6.1.5) a line break; `text:soft-page-break` adds
//! nothing. Spans, links and field elements count by the text they hold, so a field counts
//! by its cached display text.
//!
//! A paragraph inside a `text:note` (6.3.2), an `office:annotation` (14.1) or a drawing
//! shape such as `draw:frame` with a `draw:text-box` is its own segment, after the
//! paragraph that holds it, and its text is not part of that paragraph. The note citation,
//! the annotation's author and date, and the bookmark and reference marks hold no text.
//!
//! The `text:tracked-changes` subtree (5.5.1) holds the deleted text and the change
//! metadata, so it is not read; the change marks (5.5.8) hold no text. The inline text
//! of an insertion stays, so the output is the accepted view.
//!
//! A locator is `<part>#text:p[<n>]` or `<part>#text:h[<n>]`, where `n` counts that element
//! name in document order within the part from 1, nested ones included. Each element has
//! its own position, so the locators of a part are unique by construction.

use std::ops::Range;

use slopvac_extract::Failure;

use super::{DRAW, OFFICE, PRESENTATION, TABLE, TEXT, broken};
use crate::extract::Output;
use crate::part::Part;
use crate::xml::{Document, Element, Node, Text, elements};

/// The start offsets of the elements that locators count, each in document order.
struct Starts {
    p: Vec<usize>,
    h: Vec<usize>,
    header_decl: Vec<usize>,
    footer_decl: Vec<usize>,
}

impl Starts {
    fn of(doc: &Document<'_>) -> Self {
        let mut starts = Self {
            p: Vec::new(),
            h: Vec::new(),
            header_decl: Vec::new(),
            footer_decl: Vec::new(),
        };
        for node in doc.nodes() {
            let Node::Element(e) = node else {
                continue;
            };
            let list = match (e.namespace(), e.local_name()) {
                (Some(TEXT), "p") => &mut starts.p,
                (Some(TEXT), "h") => &mut starts.h,
                (Some(PRESENTATION), "header-decl") => &mut starts.header_decl,
                (Some(PRESENTATION), "footer-decl") => &mut starts.footer_decl,
                _ => continue,
            };
            list.push(e.span().start);
        }
        starts
    }
}

/// The 1-based position of the element that starts at `start` among `starts`.
fn ordinal(starts: &[usize], start: usize) -> usize {
    starts.partition_point(|s| *s < start).saturating_add(1)
}

/// Where the text of a paragraph stands under the white-space rule (section 6.1.2).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Space {
    /// Nothing is kept yet, so white space is dropped.
    Start,
    /// A white-space run was seen after kept text: one space, if more text follows.
    Pending,
    /// The last thing kept was not collapsed white space.
    Kept,
}

/// Give each character that `s` keeps from the state `space` to `keep`, and return the
/// state after it.
fn collapse(s: &str, mut space: Space, mut keep: impl FnMut(char)) -> Space {
    for c in s.chars() {
        if matches!(c, ' ' | '\t' | '\n' | '\r') {
            if space == Space::Kept {
                space = Space::Pending;
            }
            continue;
        }
        if space == Space::Pending {
            keep(' ');
        }
        keep(c);
        space = Space::Kept;
    }
    space
}

/// The text of one paragraph as it is built, with the part bytes it came from.
pub(super) struct Line {
    pub(super) text: String,
    space: Space,
    bytes: Option<Range<usize>>,
}

impl Line {
    pub(super) const fn new() -> Self {
        Self {
            text: String::new(),
            space: Space::Start,
            bytes: None,
        }
    }

    /// The part bytes of the text runs and space elements read, else `fallback`.
    pub(super) fn bytes(&self, fallback: Range<usize>) -> Range<usize> {
        self.bytes.clone().unwrap_or(fallback)
    }

    /// Widen the source range of the text to cover the part bytes `span`.
    fn cover(&mut self, span: Range<usize>) {
        self.bytes = Some(self.bytes.take().map_or(span.clone(), |b| {
            b.start.min(span.start)..b.end.max(span.end)
        }));
    }

    /// Append the text run `run`, charged against the text budget before it is copied.
    fn run(&mut self, run: Text<'_>, out: &Output) -> Result<(), Failure> {
        let s = run.text();
        let mut add = 0usize;
        collapse(s, self.space, |c| add = add.saturating_add(c.len_utf8()));
        out.room(self.text.len(), add)?;
        let text = &mut self.text;
        self.space = collapse(s, self.space, |c| text.push(c));
        if add > 0 {
            self.cover(run.span());
        }
        Ok(())
    }

    /// Append `n` copies of `c`, which the white-space rule keeps, for the element at
    /// `span`, charged first.
    fn kept(&mut self, c: char, n: usize, span: Range<usize>, out: &Output) -> Result<(), Failure> {
        let pending = usize::from(self.space == Space::Pending);
        let add = n.saturating_mul(c.len_utf8()).saturating_add(pending);
        out.room(self.text.len(), add)?;
        if pending == 1 {
            self.text.push(' ');
        }
        self.text.extend(std::iter::repeat_n(c, n));
        self.space = Space::Kept;
        self.cover(span);
        Ok(())
    }

    /// Start a new paragraph of the same text: a line break, unless nothing is kept yet.
    pub(super) fn next_paragraph(&mut self, out: &Output) -> Result<(), Failure> {
        if !self.text.is_empty() {
            out.room(self.text.len(), 1)?;
            self.text.push('\n');
        }
        self.space = Space::Start;
        Ok(())
    }
}

/// Content inside a paragraph that is read after it, with its role.
pub(super) type Nested<'d> = Vec<(Element<'d>, &'static str)>;

/// The walk over one part.
pub(super) struct Walk<'w, 'o> {
    pub(super) part: &'w Part,
    pub(super) out: &'o mut Output,
    starts: Starts,
}

impl<'w, 'o> Walk<'w, 'o> {
    /// A walk over `doc`, the parsed `part`, that gives its segments to `out`.
    pub(super) fn new(
        part: &'w Part,
        doc: &Document<'_>,
        out: &'o mut Output,
    ) -> Result<Self, Failure> {
        Output::check_part(&part.name)?;
        Ok(Self {
            part,
            out,
            starts: Starts::of(doc),
        })
    }

    /// Read the block content of `container` with the role `role`: its paragraphs, and the
    /// elements that wrap them, each with the role it gives its content.
    pub(super) fn block(
        &mut self,
        container: Element<'_>,
        role: &'static str,
    ) -> Result<(), Failure> {
        for child in elements(container) {
            match (child.namespace(), child.local_name()) {
                (Some(TEXT), "p" | "h") => self.paragraph(child, role)?,
                (Some(TEXT), "tracked-changes") => {}
                (Some(PRESENTATION), "header-decl") => self.decl(child, "header")?,
                (Some(PRESENTATION), "footer-decl") => self.decl(child, "footer")?,
                _ => self.block(child, inner(child, role))?,
            }
        }
        Ok(())
    }

    /// Read the paragraph `p` as one segment, then the content nested in it.
    fn paragraph(&mut self, p: Element<'_>, role: &'static str) -> Result<(), Failure> {
        let mut line = Line::new();
        let mut nested = Vec::new();
        let role = if p.local_name() == "h" && matches!(role, "body" | "list-item") {
            "heading"
        } else {
            role
        };
        self.inline(p, role, &mut line, &mut nested)?;
        self.emit(p, role, line)?;
        self.nested(nested)
    }

    /// Read the content that a paragraph held, each part with its role.
    pub(super) fn nested(&mut self, nested: Nested<'_>) -> Result<(), Failure> {
        for (element, role) in nested {
            if element.has_name(Some(TEXT), "p") || element.has_name(Some(TEXT), "h") {
                self.paragraph(element, role)?;
            } else {
                self.block(element, role)?;
            }
        }
        Ok(())
    }

    /// Append the inline text of `element`, in a paragraph of `role`, to `line`, and
    /// collect the content nested in it.
    pub(super) fn inline<'d>(
        &mut self,
        element: Element<'d>,
        role: &'static str,
        line: &mut Line,
        nested: &mut Nested<'d>,
    ) -> Result<(), Failure> {
        for node in element.children() {
            let child = match node {
                Node::Text(run) => {
                    line.run(run, self.out)?;
                    continue;
                }
                Node::Element(child) => child,
            };
            match (child.namespace(), child.local_name()) {
                (Some(TEXT), "s") => {
                    let count = match child.attribute(Some(TEXT), "c") {
                        None => 1,
                        Some(c) => spaces(c)?,
                    };
                    line.kept(' ', count, child.span(), self.out)?;
                }
                (Some(TEXT), "tab") => line.kept('\t', 1, child.span(), self.out)?,
                (Some(TEXT), "line-break") => line.kept('\n', 1, child.span(), self.out)?,
                (Some(TEXT), "note") => {
                    let class = child.attribute(Some(TEXT), "note-class");
                    let role = if class == Some("endnote") {
                        "endnote"
                    } else {
                        "footnote"
                    };
                    for body in elements(child).filter(|e| e.has_name(Some(TEXT), "note-body")) {
                        nested.push((body, role));
                    }
                }
                (Some(TEXT), "p" | "h") => nested.push((child, role)),
                (Some(TEXT), local) if marker(local) => {}
                (Some(OFFICE), "annotation") => nested.push((child, "comment")),
                (Some(OFFICE), "annotation-end") => {}
                (Some(DRAW), _) => nested.push((child, inner(child, role))),
                _ => self.inline(child, role, line, nested)?,
            }
        }
        Ok(())
    }

    /// Give `line`, the text of the element `e` of the part, to the output as one segment
    /// with `role`, unless it is blank. The span covers the text it read.
    fn emit(&mut self, e: Element<'_>, role: &'static str, line: Line) -> Result<(), Failure> {
        if line.text.trim().is_empty() {
            return Ok(());
        }
        let (name, starts) = match (e.namespace(), e.local_name()) {
            (Some(TEXT), "h") => ("text:h", &self.starts.h),
            (Some(PRESENTATION), "header-decl") => {
                ("presentation:header-decl", &self.starts.header_decl)
            }
            (Some(PRESENTATION), "footer-decl") => {
                ("presentation:footer-decl", &self.starts.footer_decl)
            }
            _ => ("text:p", &self.starts.p),
        };
        let suffix = format!("#{name}[{}]", ordinal(starts, e.span().start));
        let span = self.part.span(line.bytes(e.span()));
        self.out
            .push(&self.part.name, &suffix, span, line.text, role)
    }

    /// Read an odp header or footer declaration (Part 3, section 10.9.3), whose text is
    /// its character content.
    fn decl(&mut self, decl: Element<'_>, role: &'static str) -> Result<(), Failure> {
        let mut line = Line::new();
        for node in decl.children() {
            if let Node::Text(run) = node {
                line.run(run, self.out)?;
            }
        }
        self.emit(decl, role, line)
    }
}

/// The `text:c` count of a `text:s`: a positive integer. Any
/// other value is malformed. A count past the text budget fails on the budget when its
/// spaces are charged.
fn spaces(c: &str) -> Result<usize, Failure> {
    if c.is_empty() || !c.bytes().all(|b| b.is_ascii_digit()) {
        return Err(broken());
    }
    match c.parse::<usize>() {
        Ok(0) => Err(broken()),
        Ok(n) => Ok(n),
        // All digits, so the only failure is a count past `usize`, which no budget fits.
        Err(_) => Ok(usize::MAX),
    }
}

/// Whether the text element `local` is a mark that holds no text: the bookmark and
/// reference marks (sections 6.2.1 and 6.2.2), the change marks (5.5.8), the soft page
/// break (5.6) and the note citation, which the note element numbers itself.
fn marker(local: &str) -> bool {
    matches!(
        local,
        "bookmark"
            | "bookmark-start"
            | "bookmark-end"
            | "reference-mark"
            | "reference-mark-start"
            | "reference-mark-end"
            | "change"
            | "change-start"
            | "change-end"
            | "soft-page-break"
            | "note-citation"
    )
}

/// The role that the element `e`, inside content of `role`, gives its own content.
pub(super) fn inner(e: Element<'_>, role: &'static str) -> &'static str {
    match (e.namespace(), e.local_name()) {
        (Some(TABLE), "table-cell" | "covered-table-cell")
            if matches!(role, "body" | "text-box") =>
        {
            "table-cell"
        }
        (Some(TEXT), "list-item" | "list-header") if role == "body" => "list-item",
        (Some(OFFICE), "annotation") => "comment",
        (Some(PRESENTATION), "notes") => "notes",
        // A group, a link around a shape, and the text box of a frame keep the role that
        // their frame or container gives.
        (Some(DRAW), "g" | "a" | "text-box") => role,
        (Some(DRAW), _) if role == "notes" => role,
        // In a presentation, a frame with a presentation class is a placeholder of the
        // layout, whose text is the slide's body. Any other
        // shape is a free text box.
        (Some(DRAW), "frame") if e.attribute(Some(PRESENTATION), "class").is_some() => "body",
        (Some(DRAW), _) => "text-box",
        _ => role,
    }
}
