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

#[cfg(test)]
thread_local! {
    /// The bytes added to paragraph buffers so far, for the tests that bound the work and
    /// the memory of text that is built but not given.
    pub(crate) static STAGED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The most bytes of storage that held white space has taken so far, for the tests that
    /// bound the memory of white space that is held before the text of a line.
    pub(crate) static DEFERRED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Count `n` bytes added to a paragraph buffer. A no-op outside tests.
#[cfg_attr(
    not(test),
    expect(
        clippy::missing_const_for_fn,
        reason = "the test build updates a thread-local counter"
    )
)]
fn staged(n: usize) {
    #[cfg(test)]
    STAGED.with(|c| c.set(c.get().saturating_add(u64::try_from(n).unwrap_or(u64::MAX))));
    #[cfg(not(test))]
    let _ = n;
}

/// Record that held white space takes `n` bytes of storage. A no-op outside tests.
#[cfg_attr(
    not(test),
    expect(
        clippy::missing_const_for_fn,
        reason = "the test build updates a thread-local counter"
    )
)]
fn deferred(n: usize) {
    #[cfg(test)]
    DEFERRED.with(|c| c.set(c.get().max(u64::try_from(n).unwrap_or(u64::MAX))));
    #[cfg(not(test))]
    let _ = n;
}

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
///
/// The white space kept before the first other character, from text runs, space elements
/// and paragraph breaks, is held as runs, and copied into the text only when such a
/// character follows. White space is any `char::is_whitespace` character, so `text` is
/// empty exactly when the paragraph is blank: a blank paragraph gives no segment, and it
/// builds no text.
pub(super) struct Line {
    /// The text, empty until it holds a character that is not white space.
    pub(super) text: String,
    /// The white space kept before the text.
    blank: Blank,
    /// The bytes held in other buffers that are built with this one, which every growth
    /// check counts.
    beside: usize,
    space: Space,
    bytes: Option<Range<usize>>,
    /// Whether the line reads no text, for the value paragraphs of a cell that is not a
    /// text cell, whose nested content is still read.
    muted: bool,
}

/// White space held before the text of a line, as runs of one character. Each run takes
/// [`RUN`] bytes of storage, which a growth check charges before the run is added, so the
/// storage held is bounded by the text budget however the white space alternates.
#[derive(Default)]
struct Blank {
    runs: Vec<(char, usize)>,
    /// The bytes of the runs.
    len: usize,
}

/// The bytes of storage that one run of held white space takes.
const RUN: usize = size_of::<(char, usize)>();

impl Blank {
    /// The bytes of storage that the runs take.
    const fn stored(&self) -> usize {
        self.runs.len().saturating_mul(RUN)
    }

    /// Hold `n` copies of the white-space character `c`. A new run is charged first, with
    /// the `beside` bytes held in other buffers.
    fn push(&mut self, c: char, n: usize, beside: usize, out: &Output) -> Result<(), Failure> {
        match self.runs.last_mut() {
            Some((last, count)) if *last == c => *count = count.saturating_add(n),
            _ => {
                out.room(beside.saturating_add(self.stored()), RUN)?;
                self.runs.push((c, n));
            }
        }
        self.len = self.len.saturating_add(n.saturating_mul(c.len_utf8()));
        deferred(self.stored());
        Ok(())
    }
}

impl Line {
    pub(super) fn new() -> Self {
        Self {
            text: String::new(),
            blank: Blank::default(),
            beside: 0,
            space: Space::Start,
            bytes: None,
            muted: false,
        }
    }

    /// A line that reads no text, so it stays blank.
    pub(super) fn muted() -> Self {
        Self {
            muted: true,
            ..Self::new()
        }
    }

    /// Count `bytes` held in other buffers in each growth check, such as the annotation of
    /// the cell whose text this is.
    pub(super) const fn beside(&mut self, bytes: usize) {
        self.beside = bytes;
    }

    /// The bytes that a growth check counts as held.
    const fn held(&self) -> usize {
        self.beside.saturating_add(self.retained())
    }

    /// The bytes that this line holds: its text and the storage of its held white space.
    pub(super) const fn retained(&self) -> usize {
        self.text.len().saturating_add(self.blank.stored())
    }

    /// Copy the held white space into the text, and free its storage. The caller has
    /// charged it.
    fn flush(&mut self) {
        staged(self.blank.len);
        for (c, n) in std::mem::take(&mut self.blank.runs) {
            self.text.extend(std::iter::repeat_n(c, n));
        }
        self.blank.len = 0;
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

    /// Append the text run `run`, charged against the text budget before it is copied. A
    /// run that keeps only white space while the text is empty is held; one that keeps
    /// another character is charged with the held white space, which is copied first.
    fn run(&mut self, run: Text<'_>, out: &Output) -> Result<(), Failure> {
        if self.muted {
            return Ok(());
        }
        let s = run.text();
        let mut add = 0usize;
        let mut solid = false;
        collapse(s, self.space, |c| {
            add = add.saturating_add(c.len_utf8());
            solid |= !c.is_whitespace();
        });
        if add == 0 {
            self.space = collapse(s, self.space, |_| {});
            return Ok(());
        }
        if self.text.is_empty() && !solid {
            let (blank, beside) = (&mut self.blank, self.beside);
            let mut held = Ok(());
            self.space = collapse(s, self.space, |c| {
                if held.is_ok() {
                    held = blank.push(c, 1, beside, out);
                }
            });
            held?;
            self.cover(run.span());
            return Ok(());
        }
        out.room(self.held(), self.blank.len.saturating_add(add))?;
        self.flush();
        staged(add);
        let text = &mut self.text;
        self.space = collapse(s, self.space, |c| text.push(c));
        self.cover(run.span());
        Ok(())
    }

    /// Append `n` copies of `c`, which the white-space rule keeps, for the element at
    /// `span`, charged first.
    fn kept(&mut self, c: char, n: usize, span: Range<usize>, out: &Output) -> Result<(), Failure> {
        if self.muted {
            return Ok(());
        }
        let pending = self.space == Space::Pending;
        if self.text.is_empty() {
            if pending {
                self.blank.push(' ', 1, self.beside, out)?;
            }
            self.blank.push(c, n, self.beside, out)?;
        } else {
            let add = n
                .saturating_mul(c.len_utf8())
                .saturating_add(usize::from(pending));
            out.room(self.held(), add)?;
            staged(add);
            if pending {
                self.text.push(' ');
            }
            self.text.extend(std::iter::repeat_n(c, n));
        }
        self.space = Space::Kept;
        self.cover(span);
        Ok(())
    }

    /// Start a new paragraph of the same text: a line break, unless nothing is kept yet.
    pub(super) fn next_paragraph(&mut self, out: &Output) -> Result<(), Failure> {
        if self.muted {
            return Ok(());
        }
        if !self.text.is_empty() {
            out.room(self.held(), 1)?;
            staged(1);
            self.text.push('\n');
        } else if self.blank.len > 0 {
            self.blank.push('\n', 1, self.beside, out)?;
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
    /// Whether the part holds content that is not read, such as an inline embedded object
    /// or a hidden sheet.
    unread: bool,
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
            unread: false,
        })
    }

    /// Record that the part holds content that is not read.
    pub(super) const fn not_read(&mut self) {
        self.unread = true;
    }

    /// End the walk: when the part held content that is not read, report the part as one
    /// `unsupported` entry.
    pub(super) fn finish(self) -> Result<(), Failure> {
        if self.unread {
            self.out.skip(&self.part.name, None)?;
        }
        Ok(())
    }

    /// Skip a `draw:object` or `draw:object-ole` (Part 3, sections 10.4.6.2 and 10.4.6.3).
    /// One that links to a package entry has no content here, and the entry is reported on
    /// its own. One whose content is inline, such as an `office:document` or a `math:math`,
    /// is an embedded object of this part, which is not read.
    fn object(&mut self, object: Element<'_>) {
        if elements(object).next().is_some() {
            self.not_read();
        }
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
                (Some(DRAW), "object" | "object-ole") => self.object(child),
                (Some(PRESENTATION), "header-decl") => self.decl(child, "header")?,
                (Some(PRESENTATION), "footer-decl") => self.decl(child, "footer")?,
                _ => self.block(child, inner(child, role))?,
            }
        }
        Ok(())
    }

    /// Read the paragraph `p` as one segment, then the content nested in it. A heading
    /// keeps its role in every container, such as a table cell or a text box, and the
    /// content nested in it takes the role of the container.
    fn paragraph(&mut self, p: Element<'_>, role: &'static str) -> Result<(), Failure> {
        let mut line = Line::new();
        let mut nested = Vec::new();
        self.inline(p, role, &mut line, &mut nested)?;
        let own = if p.local_name() == "h" {
            "heading"
        } else {
            role
        };
        self.emit(p, own, line)?;
        self.nested(nested)
    }

    /// Read the content that a paragraph held, each part with its role.
    pub(super) fn nested(&mut self, nested: Nested<'_>) -> Result<(), Failure> {
        for (element, role) in nested {
            if element.has_name(Some(TEXT), "p") || element.has_name(Some(TEXT), "h") {
                self.paragraph(element, role)?;
            } else if element.has_name(Some(DRAW), "object")
                || element.has_name(Some(DRAW), "object-ole")
            {
                self.object(element);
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
                // A muted line reads no text, so the count of its spaces is not parsed.
                (Some(TEXT), "s") if !line.muted => {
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
        if line.text.is_empty() {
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

#[cfg(test)]
mod tests {
    use slopvac_extract::{BinaryFormat, BudgetName, Failure, MAX_TEXT_BYTES};

    use super::super::testkit::{checked, package};
    use super::{DEFERRED, STAGED};

    /// A paragraph of alternating white space holds one run for each character before its
    /// text. The storage of the runs is charged against the text budget, so it never grows
    /// past it: a run of a few MiB fails on the budget, with the storage held within it.
    #[test]
    fn held_white_space_is_stored_within_the_text_budget() {
        // A space and an em space: the white-space rule keeps both, as two runs.
        let pairs = usize::try_from(MAX_TEXT_BYTES / 16).expect("fits");
        let bytes = package(
            BinaryFormat::Odt,
            &format!("<text:p>{}</text:p>", " \u{2003}".repeat(pairs)),
        );
        DEFERRED.with(|c| c.set(0));
        let result = checked(BinaryFormat::Odt, &bytes).map(|e| e.segments.len());
        let held = DEFERRED.with(std::cell::Cell::get);
        assert!(held <= MAX_TEXT_BYTES, "held white space took {held} bytes");
        assert_eq!(
            result,
            Err(Failure::Budget {
                budget: BudgetName::Text,
                limit: MAX_TEXT_BYTES,
            })
        );
    }

    /// Paragraphs that hold only white space give no segment and build no text, however many
    /// spaces their `text:s` elements add, and whatever Unicode white space their text runs
    /// hold.
    #[test]
    fn blank_paragraphs_build_no_text() {
        let blank = concat!(
            r#"<text:p><text:s text:c="100000"/><text:tab/><text:s text:c="100000"/></text:p>"#,
            "<text:p><text:s text:c=\"100000\"/>\u{a0}<text:s text:c=\"100000\"/>\u{2003} \u{3000}</text:p>",
        );
        let bytes = package(
            BinaryFormat::Odt,
            &format!("{}<text:p>Text.</text:p>", blank.repeat(100)),
        );
        STAGED.with(|c| c.set(0));
        let result = checked(BinaryFormat::Odt, &bytes);
        let texts: Vec<String> = result
            .expect("read")
            .segments
            .into_iter()
            .map(|s| s.text)
            .collect();
        assert_eq!(texts, ["Text."]);
        assert_eq!(STAGED.with(std::cell::Cell::get), 5);
    }
}
