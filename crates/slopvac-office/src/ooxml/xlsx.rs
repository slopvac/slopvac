//! The xlsx extractor, which also reads xlsm, xltx and xltm.
//!
//! The main part, `xl/workbook.xml` in practice, lists the sheets in `sheets`. The sheets
//! are read in the order of that list, by their `r:id`, not of the relationships or file
//! names. A sheet whose `state` is `hidden` or `veryHidden` is not read, and neither are
//! chartsheets, dialog sheets and macro sheets: each part is reported as unsupported
//! (threat model C11). A worksheet relationship that the list does not name is left
//! unread, so it is reported too.
//!
//! Each worksheet gives its text cells, then its headers and footers, then its comments,
//! then the prompt and error text of its data validations, then its drawing and the charts
//! of that drawing. A text cell holds a shared string (`t="s"`) or an inline string (`t="inlineStr"`). A
//! cell with a formula (`f`) is skipped whatever its type, and so are cached formula
//! strings (`t="str"`), numbers, booleans, errors and dates. The text of a string is its
//! `t` and the `t` of its rich-text runs (`r`), joined; phonetic runs (`rPh`) and phonetic
//! properties are dropped. The `ST_Xstring` escapes `_xHHHH_` of that text, and of comments,
//! headers and footers, are decoded before its length is charged (ECMA-376 part 1, section
//! 22.9.2.19), also when a character reference inside an escape splits it across XML text
//! runs; a span still covers the text as written. `sharedStrings.xml` is never read
//! on its own: each cell that references a shared string is one segment, charged to the
//! output budgets before its text is copied, so one string referenced by millions of cells
//! fails on the budget instead of allocating each copy first. Whether a shared string is
//! blank is worked out once, when the index is built. Its span is the text of the `si` in
//! the shared-strings part, which many cells may share (plugin-protocol.md section 5.5.3).
//!
//! Headers and footers are the six elements of `headerFooter`, one segment each, with the
//! roles `header` and `footer`. Their format codes are dropped (ECMA-376 part 1, section
//! 18.3.1.39): the section codes `&L`, `&C` and `&R`, which split the text into its left,
//! center and right sections, joined by line breaks; the fields `&P`, `&N`, `&D`, `&T`,
//! `&F`, `&A`, `&Z` and `&G`; the font codes `&"font,style"`, `&nn`, `&K` with its colour;
//! and the style codes `&B`, `&I`, `&U`, `&E`, `&S`, `&X`, `&Y`, `&O` and `&H`. `&&` is a
//! literal `&`. The joined, trimmed length is charged before the text is built.
//!
//! Comments are the threaded comments of MS-XLSX section 2.3.7, replies included, when the
//! sheet has them; then the legacy comments of ECMA-376 part 1, section 18.7, except the
//! placeholders that are proven to mirror a threaded comment that is output, one that is
//! not blank, of the same sheet: a legacy comment whose author is `tc={uid}` with the id of
//! that thread (MS-XLSX, "Legacy Comment Placeholders"), or whose text starts with
//! `[Threaded comment]` on a cell that the thread covers. Every other legacy comment is
//! read, also on a threaded cell. Each author is decoded for that proof once per comments
//! part, and none on a sheet without threads, so the work does not grow with the notes
//! that name one author. A VML drawing that holds only the markup Excel writes for comment
//! notes, each with an empty textbox, is counted as read once the sheet's comments are
//! read, because the note text comes from the comments part. Any element or attribute
//! outside that allow-list, such as a `v:textpath` or an `alt` text, leaves the drawing
//! unread. Any other VML drawing is reported as unsupported, and so is one that is not
//! well-formed XML. A broken XML limit or a DOCTYPE that the XML reader refuses fails the
//! read, as in every other part. That covers an internal subset, a DOCTYPE that does not
//! parse and one out of place.
//!
//! A data validation (ECMA-376 part 1, section 18.3.1.32) gives each of its attributes
//! `promptTitle`, `prompt`, `errorTitle` and `error` that is not blank as one body segment,
//! in that order, with its `_xHHHH_` escapes decoded.
//!
//! The drawing is the part that the sheet's `<drawing r:id>` names, read once however many
//! sheets name it. Its shapes (`xdr:sp`), text boxes included, under every anchor, inside
//! groups and in the first `mc:Choice` of a `mc:AlternateContent`, give one body segment
//! per paragraph through the `DrawingML` text walker. A shape whose text links to a cell
//! (`textlink`) holds a cached copy of that cell, which may sit on a sheet the reader does
//! not read: its text is not read, and text in it leaves the drawing reported. A
//! graphic frame that holds a chart names the chart part, read once however many frames
//! name it: the title of the chart is a heading and the title of each axis is body text,
//! one segment per paragraph of rich text (`c:tx/c:rich`). A title given as a cell
//! reference (`c:tx/c:strRef`) is formula-backed and skipped. The rest of a chart, such as
//! its data labels and literal series names, is not read. A chart part counts as read when
//! its only other text is the cell references of its titles and of the data of its series
//! (`c:ser`), each with a formula (`c:f`) that is not blank, in their formula and cache; text
//! anywhere else, a `c:extLst` or a reference without a formula included, leaves it reported as
//! unsupported. An external drawing or chart is never followed. A drawing counts as read
//! only when it holds nothing else. Text outside what the reader reads, such as a linked
//! shape's cached text, alternate text (`descr`, `title`) or a tooltip, a graphic frame
//! that is not a followed chart, such as `SmartArt`, or a chart whose target is external,
//! leaves the drawing reported as unsupported, though the text it reads is still given.
//!
//! Table parts, pivot tables and caches and external links are not read. Each part of
//! those is reported as unsupported. Defined names are not read either: one with a prose
//! attribute, such as a `comment`, is reported with the part `xl/workbook.xml` and the
//! locator `definedName[<n>]`.
//!
//! A locator is `<sheet part>#<ref>`, such as `xl/worksheets/sheet1.xml#B4`, for a cell,
//! also when its text sits in the shared-strings part. A cell without `r` takes the column
//! after the cell before it, in the row of the `row` element: its `r`, else the row after
//! the one before it. A reference outside `A1:XFD1048576`, not in A1 form, or used before
//! in the part gives the position `#c[<n>]`, where `n` counts every `c` of the part from 1.
//! A header or footer is `<sheet part>#headerFooter/<element>`. A threaded comment is
//! `<part>#threadedComment[@id=<id>]` for an id in GUID form that no earlier locator of the
//! part used, else `<part>#threadedComment[<n>]`; a legacy comment is `<part>#<ref>`, else
//! `<part>#comment[<n>]`.
//!
//! A data validation is `<sheet part>#dataValidation[sqref=<sqref>]@<attribute>` for a
//! non-empty `sqref` of cell ranges, at most 256 bytes, that no earlier validation of the
//! part with text used, else `<sheet part>#dataValidation[<n>]@<attribute>`, where `n` counts every
//! `dataValidation` of the part from 1. A drawing shape is
//! `<drawing part>#xdr:sp[@id=<id>]/a:p[<k>]`, with the `cNvPr` id when it is a plain
//! decimal number that no earlier locator of the part used, else `xdr:sp[<n>]`, where `n`
//! counts every `xdr:sp` of the part from 1. A chart title is
//! `<chart part>#c:title/a:p[<k>]` and an axis title `<chart part>#c:<axis>[<n>]/c:title/a:p[<k>]`,
//! where `n` counts the axes of that kind in the plot area from 1.

use std::collections::{HashMap, HashSet};
use std::iter::Peekable;
use std::ops::Range;
use std::str::CharIndices;

use slopvac_extract::{BinaryFormat, Failure};

use super::drawingml::{self, A};
use super::ids::IdSet;
use super::opc::{Opc, REL, Relationships, broken, named};
use crate::a1::{MAX_COLUMN, MAX_ROW, a1};
use crate::error::{Check, ReadError};
use crate::extract::Output;
use crate::limits::Limits;
use crate::part::Part;
use crate::xml::{Document, Element, Node, elements};

/// The `SpreadsheetML` namespace.
const S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
/// The relationships namespace, which holds `r:id`.
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
/// The namespace of a threaded comments part (MS-XLSX section 2.4.86).
const TC: &str = "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments";
/// The relationship type of a threaded comments part (MS-XLSX, Threaded Comments part).
const THREADED_REL: &str =
    "http://schemas.microsoft.com/office/2017/10/relationships/threadedComment";
/// The content type of a threaded comments part (MS-XLSX, Threaded Comments part).
const THREADED_TYPE: &str = "application/vnd.ms-excel.threadedcomments+xml";
/// The relationship type of a macro sheet (MS-OI29500).
const MACRO_SHEET_REL: &str = "http://schemas.microsoft.com/office/2006/relationships/xlMacrosheet";
/// The relationship type of an international macro sheet (MS-OI29500).
const INTL_MACRO_SHEET_REL: &str =
    "http://schemas.microsoft.com/office/2006/relationships/xlIntlMacrosheet";
/// The content type of a VML drawing part.
const VML_TYPE: &str = "application/vnd.openxmlformats-officedocument.vmlDrawing";
/// The VML namespace.
const V: &str = "urn:schemas-microsoft-com:vml";
/// The Office namespace of VML.
const O: &str = "urn:schemas-microsoft-com:office:office";
/// The VML Excel namespace, which holds `x:ClientData`.
const X: &str = "urn:schemas-microsoft-com:office:excel";
/// The `DrawingML` spreadsheet drawing namespace, `xdr`.
const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
/// The `DrawingML` chart namespace, `c`, which is also the `graphicData` URI of a chart.
const C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
/// The markup compatibility namespace.
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
/// The content type of a drawing part.
const DRAWING_TYPE: &str = "application/vnd.openxmlformats-officedocument.drawing+xml";
/// The content type of a chart part.
const CHART_TYPE: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";

/// The content types of `SpreadsheetML` parts that hold no prose.
const QUIET: &[&str] = &[
    // Cell, number and table styles: formatting, with no text.
    "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml",
    // The calculation chain: the order of formula cells, as references.
    "application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml",
    // Binary printer settings.
    "application/vnd.openxmlformats-officedocument.spreadsheetml.printerSettings",
    // The threaded comment author list: names and identity provider ids, which the
    // comments cite by id (MS-XLSX, Persons part).
    "application/vnd.ms-excel.person+xml",
    // Cell and value metadata: type flags for dynamic arrays and rich values, by index.
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheetMetadata+xml",
];

/// The content type of the `SpreadsheetML` part `kind`.
fn part_type(kind: &str) -> String {
    format!("application/vnd.openxmlformats-officedocument.spreadsheetml.{kind}+xml")
}

#[cfg(test)]
thread_local! {
    /// The segment texts copied so far, for the tests that bound shared-string fan-out.
    pub(crate) static COPIES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The text bytes classified as blank or not so far, for the test that bounds the
    /// classification work of a shared string that many cells reference.
    pub(crate) static SCANNED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The most scratch bytes that one header or footer text held at once, for the test
    /// that bounds the scratch of many empty sections.
    pub(crate) static SCRATCH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The children of legacy comment authors visited so far, for the test that bounds the
    /// author matching of many notes by one author.
    pub(crate) static AUTHOR_VISITS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The chart relationship ids cached so far, for the test that bounds the cache by the
    /// relationships of a drawing.
    pub(crate) static CACHED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Count one child of a legacy comment author visited. A no-op outside tests.
#[cfg_attr(
    not(test),
    expect(
        clippy::missing_const_for_fn,
        reason = "the test build updates a thread-local counter"
    )
)]
fn author_visit() {
    #[cfg(test)]
    AUTHOR_VISITS.with(|c| c.set(c.get().saturating_add(1)));
}

/// Record that a header or footer text holds `bytes` of scratch. A no-op outside tests.
#[cfg_attr(
    not(test),
    expect(
        clippy::missing_const_for_fn,
        reason = "the test build updates a thread-local counter"
    )
)]
fn scratch(bytes: usize) {
    #[cfg(test)]
    SCRATCH.with(|c| c.set(c.get().max(bytes)));
    #[cfg(not(test))]
    let _ = bytes;
}

/// Count `n` text bytes classified. A no-op outside tests.
#[cfg_attr(
    not(test),
    expect(
        clippy::missing_const_for_fn,
        reason = "the test build updates a thread-local counter"
    )
)]
fn scanned(n: usize) {
    #[cfg(test)]
    SCANNED.with(|c| c.set(c.get().saturating_add(u64::try_from(n).unwrap_or(u64::MAX))));
    #[cfg(not(test))]
    let _ = n;
}

/// Count one segment text copy. A no-op outside tests.
#[cfg_attr(
    not(test),
    expect(
        clippy::missing_const_for_fn,
        reason = "the test build updates a thread-local counter"
    )
)]
fn copied() {
    #[cfg(test)]
    COPIES.with(|c| c.set(c.get().saturating_add(1)));
}

/// Read a workbook package of `format` into `out`.
pub(crate) fn read(
    format: BinaryFormat,
    bytes: &[u8],
    limits: &Limits,
    out: &mut Output,
) -> Result<(), Failure> {
    let main_type = format.main_content_type().ok_or(Failure::Malformed)?;
    let mut opc = Opc::open(bytes, limits)?;
    let (main, part) = opc.main_part(main_type)?;
    let worksheet = format!("{REL}worksheet");
    let strings_kind = format!("{REL}sharedStrings");
    let unread = [
        format!("{REL}chartsheet"),
        format!("{REL}dialogsheet"),
        MACRO_SHEET_REL.to_owned(),
        INTL_MACRO_SHEET_REL.to_owned(),
    ];
    let mut kinds = vec![worksheet.as_str(), strings_kind.as_str()];
    kinds.extend(unread.iter().map(String::as_str));
    let rels = opc.relationships(&main, &kinds)?;
    let doc = opc.parse(&part.bytes)?;
    if !doc.root().has_name(Some(S), "workbook") {
        return Err(broken().into());
    }
    defined_names(doc.root(), &part.name, out)?;
    let sheet_type = part_type("worksheet");
    check_sheets(&opc, &rels, &worksheet, &sheet_type)?;
    let strings_part = shared_strings(&mut opc, &rels, &strings_kind)?;
    let strings_doc = match &strings_part {
        Some(part) => Some(opc.parse(&part.bytes)?),
        None => None,
    };
    let strings = Strings::of(strings_part.as_ref(), strings_doc.as_ref())?;
    let mut done = HashSet::from([main.to_ascii_lowercase()]);
    let sheet_kinds = [
        format!("{REL}comments"),
        THREADED_REL.to_owned(),
        format!("{REL}vmlDrawing"),
        format!("{REL}drawing"),
    ];
    let sheet_kinds: Vec<&str> = sheet_kinds.iter().map(String::as_str).collect();
    let list = elements(doc.root()).find(|e| e.has_name(Some(S), "sheets"));
    for sheet in list
        .into_iter()
        .flat_map(elements)
        .filter(|e| e.has_name(Some(S), "sheet"))
    {
        let rid = sheet.attribute(Some(R), "id").ok_or_else(broken)?;
        let rel = rels
            .by_id(rid)
            .filter(|rel| rel.kind != strings_kind)
            .ok_or_else(broken)?;
        if rel.kind != worksheet {
            // A chartsheet, dialog sheet or macro sheet stays unread, so it is reported.
            continue;
        }
        let name = named(&opc, &rels, rel, &sheet_type)?.ok_or_else(broken)?;
        if matches!(
            sheet.attribute(None, "state"),
            Some("hidden" | "veryHidden")
        ) {
            continue;
        }
        if !done.insert(name.to_ascii_lowercase()) {
            continue;
        }
        let part = opc.part(&name, &sheet_type)?;
        Output::check_part(&part.name)?;
        let sheet_doc = opc.parse(&part.bytes)?;
        read_sheet(&part, &sheet_doc, &strings, out)?;
        let sheet_rels = opc.relationships(&name, &sheet_kinds)?;
        comments(&mut opc, &sheet_rels, &mut done, out)?;
        validations(&part, sheet_doc.root(), out)?;
        drawing(&mut opc, &sheet_rels, sheet_doc.root(), &mut done, out)?;
    }
    opc.unread(QUIET, out)
}

/// The attributes of a defined name that hold prose (ECMA-376 part 1, section 18.2.5): a
/// comment, a custom menu text, a description, a help topic and a status bar text.
const NAME_TEXT: &[&str] = &["comment", "customMenu", "description", "help", "statusBar"];

/// Report each defined name of `workbook` with a non-empty prose attribute ([`NAME_TEXT`])
/// as unsupported, with the part `part` and the locator `definedName[<n>]`, where `n`
/// counts every `definedName` from 1. Defined names are not read (threat model C11).
fn defined_names(workbook: Element<'_>, part: &str, out: &mut Output) -> Result<(), Failure> {
    let names = elements(workbook)
        .find(|e| e.has_name(Some(S), "definedNames"))
        .into_iter()
        .flat_map(elements)
        .filter(|e| e.has_name(Some(S), "definedName"));
    for (n, name) in names.enumerate() {
        let prose = NAME_TEXT
            .iter()
            .any(|a| name.attribute(None, a).is_some_and(|v| !v.is_empty()));
        if prose {
            out.skip_at(part, format_args!("definedName[{}]", n.saturating_add(1)))?;
        }
    }
    Ok(())
}

/// Require every worksheet relationship of `rels` to name an existing internal part of
/// the worksheet type, whether or not the sheet list names it. The part is not read here,
/// and an external target is malformed: a worksheet is never outside the package.
fn check_sheets(
    opc: &Opc<'_>,
    rels: &Relationships,
    worksheet: &str,
    sheet_type: &str,
) -> Result<(), Failure> {
    for rel in rels.of(worksheet) {
        match named(opc, rels, rel, sheet_type)? {
            Some(name) if opc.contains(&name) => {}
            _ => return Err(broken().into()),
        }
    }
    Ok(())
}

/// The shared-strings part that the workbook relates, if any. An external target is
/// never followed, so the workbook then has no shared strings.
fn shared_strings(
    opc: &mut Opc<'_>,
    rels: &Relationships,
    kind: &str,
) -> Result<Option<Part>, Failure> {
    let Some(rel) = rels.of(kind).next() else {
        return Ok(None);
    };
    let content_type = part_type("sharedStrings");
    let Some(name) = named(opc, rels, rel, &content_type)? else {
        return Ok(None);
    };
    Ok(Some(opc.part(&name, &content_type)?))
}

/// Widen `range` to cover `span`.
fn cover(range: &mut Option<Range<usize>>, span: Range<usize>) {
    *range = Some(range.take().map_or(span.clone(), |r| {
        r.start.min(span.start)..r.end.max(span.end)
    }));
}

/// The text of one string, borrowed from its part: no text is copied until a segment that
/// fits the budgets needs it. The string is a list of string elements, such as the `t` of
/// each rich-text run, and its text is the text runs of each element with their
/// `ST_Xstring` escapes decoded ([`unescaped`]); its length and whether it is blank are
/// worked out once, when the string is built, so a shared string that many cells
/// reference is classified once.
struct Rich<'d> {
    elements: Vec<Element<'d>>,
    /// The length of the decoded text, in bytes.
    len: usize,
    /// Whether the decoded text holds a character that is not white space.
    has_text: bool,
    bytes: Option<Range<usize>>,
}

impl<'d> Rich<'d> {
    /// The text of a rich string (`CT_Rst`): its `t` and the `t` of its runs, without the
    /// phonetic runs and properties.
    fn of(e: Element<'d>) -> Self {
        let mut rich = Self::empty();
        for child in elements(e) {
            if child.has_name(Some(S), "t") {
                rich.add(child);
            } else if child.has_name(Some(S), "r") {
                for t in elements(child).filter(|t| t.has_name(Some(S), "t")) {
                    rich.add(t);
                }
            }
        }
        rich
    }

    /// The text of an element that holds plain text.
    fn plain(e: Element<'d>) -> Self {
        let mut rich = Self::empty();
        rich.add(e);
        rich
    }

    const fn empty() -> Self {
        Self {
            elements: Vec::new(),
            len: 0,
            has_text: false,
            bytes: None,
        }
    }

    /// Add the string element `e`.
    fn add(&mut self, e: Element<'d>) {
        for node in e.children() {
            if let Node::Text(run) = node {
                scanned(run.text().len());
                cover(&mut self.bytes, run.span());
            }
        }
        for c in unescaped(text_runs(e)) {
            self.len = self.len.saturating_add(c.len_utf8());
            self.has_text |= !c.is_whitespace();
        }
        self.elements.push(e);
    }

    /// Whether the text is empty or only white space.
    const fn blank(&self) -> bool {
        !self.has_text
    }

    /// The decoded characters of the text.
    fn chars(&self) -> impl Iterator<Item = char> + '_ {
        self.elements.iter().flat_map(|e| unescaped(text_runs(*e)))
    }

    /// Whether the text starts with `prefix`. The work is bounded by the prefix.
    fn starts_with(&self, prefix: &str) -> bool {
        let mut chars = self.chars();
        prefix.chars().all(|p| chars.next() == Some(p))
    }

    /// The text, copied once `out` has room for one more segment of its length.
    fn text(&self, out: &Output) -> Result<String, Failure> {
        out.reserve(self.len)?;
        copied();
        let mut text = String::with_capacity(self.len);
        text.extend(self.chars());
        Ok(text)
    }
}

/// The text of the text run `node`, if it is one.
fn run_text(node: Node<'_>) -> Option<&str> {
    match node {
        Node::Text(run) => Some(run.text()),
        Node::Element(_) => None,
    }
}

/// The texts of the text runs of `e`, in order. A character reference is a run of its own
/// ([`crate::xml`]), so one string element may hold several.
fn text_runs(e: Element<'_>) -> impl Iterator<Item = &str> + Clone {
    e.children().filter_map(run_text)
}

/// The characters of the text `runs`, one string element's text runs in order, with the
/// escapes of `ST_Xstring` decoded (ECMA-376 part 1, section 22.9.2.19): `_xHHHH_`, with
/// four hexadecimal digits, is the UTF-16 code unit `HHHH`, and the escapes of a surrogate
/// pair are one character. `_x005F_` is an underscore, so `_x005F_x000D_` is the text
/// `_x000D_`. An escape of a lone surrogate, and any `_x` that does not start an escape,
/// stays as written. An escape may run across the runs, as it does when a character
/// reference sits inside it, so equal text decodes the same however its XML spells it.
fn unescaped<'a, I>(runs: I) -> Unescaped<'a, I>
where
    I: Iterator<Item = &'a str> + Clone,
{
    Unescaped { rest: "", runs }
}

/// The iterator of [`unescaped`].
struct Unescaped<'a, I> {
    /// The rest of the current run.
    rest: &'a str,
    /// The runs after it.
    runs: I,
}

/// The longest escape, a surrogate pair, in bytes.
const ESCAPE_MAX: usize = 14;

/// The code unit of the escape `_xHHHH_` at the start of `s`, if one starts there.
fn code_unit(s: &[u8]) -> Option<u16> {
    let escape = s.get(..7)?;
    let digits = escape.strip_prefix(b"_x")?.strip_suffix(b"_")?;
    if !digits.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    u16::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
}

/// The character that the escape at the start of `s` stands for, with the escape's length
/// in bytes: one escape, or two for a surrogate pair.
fn escape(s: &[u8]) -> Option<(char, usize)> {
    let unit = code_unit(s)?;
    if let Some(c) = char::from_u32(u32::from(unit)) {
        return Some((c, 7));
    }
    let low = code_unit(s.get(7..)?)?;
    let c = char::decode_utf16([unit, low]).next()?.ok()?;
    Some((c, ESCAPE_MAX))
}

impl<'a, I> Unescaped<'a, I>
where
    I: Iterator<Item = &'a str> + Clone,
{
    /// Copy up to [`ESCAPE_MAX`] bytes of the text from here, across runs, into `ahead`,
    /// and return how many. Each run holds a byte at least, so the work is bounded.
    fn look_ahead(&self, ahead: &mut [u8; ESCAPE_MAX]) -> usize {
        let mut n = 0usize;
        for run in std::iter::once(self.rest).chain(self.runs.clone()) {
            let Some(free) = ahead.get_mut(n..) else {
                break;
            };
            let take = run.len().min(free.len());
            if let (Some(to), Some(from)) = (free.get_mut(..take), run.as_bytes().get(..take)) {
                to.copy_from_slice(from);
            }
            n = n.saturating_add(take);
            if n == ESCAPE_MAX {
                break;
            }
        }
        n
    }

    /// Move past `used` bytes of the text, across runs.
    fn skip(&mut self, mut used: usize) {
        while used > 0 {
            if let Some(rest) = self.rest.get(used..) {
                self.rest = rest;
                return;
            }
            used = used.saturating_sub(self.rest.len());
            let Some(next) = self.runs.next() else {
                self.rest = "";
                return;
            };
            self.rest = next;
        }
    }
}

impl<'a, I> Iterator for Unescaped<'a, I>
where
    I: Iterator<Item = &'a str> + Clone,
{
    type Item = char;

    fn next(&mut self) -> Option<char> {
        while self.rest.is_empty() {
            self.rest = self.runs.next()?;
        }
        if self.rest.starts_with('_') {
            let mut ahead = [0u8; ESCAPE_MAX];
            let n = self.look_ahead(&mut ahead);
            if let Some((c, used)) = ahead.get(..n).and_then(escape) {
                self.skip(used);
                return Some(c);
            }
        }
        let c = self.rest.chars().next()?;
        self.rest = self.rest.get(c.len_utf8()..).unwrap_or_default();
        Some(c)
    }
}

/// The shared strings of a workbook, by index, with the part that holds them.
struct Strings<'p> {
    part: Option<&'p Part>,
    list: Vec<Rich<'p>>,
}

impl<'p> Strings<'p> {
    /// The index of the shared-strings `doc` of `part`. Its root must be `sst`. The index
    /// holds the text runs of each `si`, borrowed from the part, so its size follows the
    /// part's node count, which the XML limits bound.
    fn of(part: Option<&'p Part>, doc: Option<&'p Document<'p>>) -> Result<Self, Failure> {
        let Some(doc) = doc else {
            return Ok(Self {
                part,
                list: Vec::new(),
            });
        };
        if !doc.root().has_name(Some(S), "sst") {
            return Err(broken().into());
        }
        if let Some(part) = part {
            Output::check_part(&part.name)?;
        }
        let list = elements(doc.root())
            .filter(|e| e.has_name(Some(S), "si"))
            .map(Rich::of)
            .collect();
        Ok(Self { part, list })
    }

    /// The string of the cell value `v`, which must be a decimal index into the list.
    fn get(&self, v: Element<'_>) -> Result<(&Rich<'p>, &'p Part), Failure> {
        let mut index = String::new();
        for node in v.children() {
            if let Node::Text(run) = node {
                index.push_str(run.text());
                if index.len() > 10 {
                    return Err(broken().into());
                }
            }
        }
        let index = Some(index.as_str())
            .filter(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|i| i.parse::<usize>().ok())
            .ok_or_else(broken)?;
        let rich = self.list.get(index).ok_or_else(broken)?;
        let part = self.part.ok_or_else(broken)?;
        Ok((rich, part))
    }
}

/// The column and row of the A1 reference `reference` within `A1:XFD1048576`.
fn cell_ref(reference: &str) -> Option<(u32, u32)> {
    let letters = reference.bytes().take_while(u8::is_ascii_uppercase).count();
    if !(1..=3).contains(&letters) {
        return None;
    }
    let (column, row) = reference.split_at_checked(letters)?;
    let column = column.bytes().try_fold(0u32, |n, b| {
        n.checked_mul(26)?.checked_add(u32::from(b - b'A') + 1)
    })?;
    Some((column, row_number(row)?)).filter(|(c, _)| *c <= MAX_COLUMN)
}

/// The row number `row`: a decimal of 1 to [`MAX_ROW`] without a leading zero.
fn row_number(row: &str) -> Option<u32> {
    if row.is_empty() || row.len() > 7 || row.starts_with('0') {
        return None;
    }
    if !row.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    row.parse().ok().filter(|r| (1..=MAX_ROW).contains(r))
}

/// Read the cells and the headers and footers of the worksheet `doc` of `part`, whose name
/// was checked.
fn read_sheet(
    part: &Part,
    doc: &Document<'_>,
    strings: &Strings<'_>,
    out: &mut Output,
) -> Result<(), Failure> {
    let root = doc.root();
    if !root.has_name(Some(S), "worksheet") {
        return Err(broken().into());
    }
    let mut sheet = Sheet {
        part,
        out,
        ids: IdSet::default(),
        cells: 0,
    };
    if let Some(data) = elements(root).find(|e| e.has_name(Some(S), "sheetData")) {
        sheet.data(data, strings)?;
    }
    if let Some(hf) = elements(root).find(|e| e.has_name(Some(S), "headerFooter")) {
        sheet.header_footer(hf)?;
    }
    Ok(())
}

/// The walk over one worksheet.
struct Sheet<'w> {
    part: &'w Part,
    out: &'w mut Output,
    /// The cell references this part has used in a locator.
    ids: IdSet,
    /// The `c` elements seen so far.
    cells: usize,
}

impl Sheet<'_> {
    /// Read the rows of `data`, deriving each reference that a cell leaves out.
    fn data(&mut self, data: Element<'_>, strings: &Strings<'_>) -> Result<(), Failure> {
        let mut row = 0u32;
        for r in elements(data).filter(|e| e.has_name(Some(S), "row")) {
            row = r
                .attribute(None, "r")
                .and_then(row_number)
                .unwrap_or_else(|| row.saturating_add(1));
            let mut column = 0u32;
            for c in elements(r).filter(|e| e.has_name(Some(S), "c")) {
                self.cells = self.cells.saturating_add(1);
                let at = match c.attribute(None, "r") {
                    Some(reference) => cell_ref(reference),
                    None => Some((column.saturating_add(1), row)),
                };
                column = at.map_or_else(|| column.saturating_add(1), |(col, _)| col);
                // Every cell claims its reference, whatever it holds, so a later cell that
                // repeats it gets its position.
                let reference = at
                    .and_then(|(column, row)| a1(column, row))
                    .filter(|r| self.ids.claim(r));
                self.cell(c, reference, strings)?;
            }
        }
        Ok(())
    }

    /// Read the cell `c`, whose claimed reference is `reference`, when it holds a shared or
    /// inline string and no formula.
    fn cell(
        &mut self,
        c: Element<'_>,
        reference: Option<String>,
        strings: &Strings<'_>,
    ) -> Result<(), Failure> {
        if elements(c).any(|e| e.has_name(Some(S), "f")) {
            return Ok(());
        }
        let inline;
        let (rich, holder) = match c.attribute(None, "t") {
            Some("s") => {
                let Some(v) = elements(c).find(|e| e.has_name(Some(S), "v")) else {
                    return Ok(());
                };
                strings.get(v)?
            }
            Some("inlineStr") => {
                let Some(is) = elements(c).find(|e| e.has_name(Some(S), "is")) else {
                    return Ok(());
                };
                inline = Rich::of(is);
                (&inline, self.part)
            }
            _ => return Ok(()),
        };
        if rich.blank() {
            return Ok(());
        }
        let suffix = reference.map_or_else(|| format!("#c[{}]", self.cells), |r| format!("#{r}"));
        let text = rich.text(self.out)?;
        let span = holder.span(rich.bytes.clone().unwrap_or_else(|| c.span()));
        self.out
            .push_in(&holder.name, &self.part.name, &suffix, span, text, "cell")
    }

    /// Read the six header and footer elements of `hf`, in schema order. Each one may
    /// appear once.
    fn header_footer(&mut self, hf: Element<'_>) -> Result<(), Failure> {
        for (name, role) in [
            ("oddHeader", "header"),
            ("oddFooter", "footer"),
            ("evenHeader", "header"),
            ("evenFooter", "footer"),
            ("firstHeader", "header"),
            ("firstFooter", "footer"),
        ] {
            let mut found = elements(hf).filter(|e| e.has_name(Some(S), name));
            let Some(e) = found.next() else {
                continue;
            };
            if found.next().is_some() {
                return Err(broken().into());
            }
            let mut bytes = None;
            for node in e.children() {
                if let Node::Text(run) = node {
                    cover(&mut bytes, run.span());
                }
            }
            let raw: String = unescaped(text_runs(e)).collect();
            let Some(text) = strip_codes(&raw, self.out)? else {
                continue;
            };
            let span = self.part.span(bytes.unwrap_or_else(|| e.span()));
            let suffix = format!("#headerFooter/{name}");
            self.out.push(&self.part.name, &suffix, span, text, role)?;
        }
        Ok(())
    }
}

/// One step of a header or footer text with its format codes read.
enum Code {
    /// A character of the text.
    Char(char),
    /// `&L`, `&C` or `&R`: the start of the next section, at this byte offset of the text.
    Section(usize),
}

/// The format codes of the header or footer text `raw`, read in order: each character of
/// text and each section start. A section code leaves no code open, so reading from the
/// offset of a section start gives the same steps as reading on from it.
fn format_codes(raw: &str) -> Codes<'_> {
    Codes {
        chars: raw.char_indices().peekable(),
        len: raw.len(),
    }
}

/// The iterator of [`format_codes`].
struct Codes<'a> {
    chars: Peekable<CharIndices<'a>>,
    len: usize,
}

impl Iterator for Codes<'_> {
    type Item = Code;

    fn next(&mut self) -> Option<Code> {
        loop {
            let (_, c) = self.chars.next()?;
            if c != '&' {
                return Some(Code::Char(c));
            }
            match self.chars.next().map(|(_, c)| c) {
                // Fields, then font styles: neither leaves text.
                None
                | Some(
                    'N' | 'D' | 'T' | 'F' | 'A' | 'Z' | 'G' | 'B' | 'I' | 'U' | 'E' | 'S' | 'X'
                    | 'Y' | 'O' | 'H',
                ) => {}
                Some('&') => return Some(Code::Char('&')),
                Some('L' | 'C' | 'R') => {
                    let at = self.chars.peek().map_or(self.len, |(at, _)| *at);
                    return Some(Code::Section(at));
                }
                Some('"') => {
                    for (_, q) in self.chars.by_ref() {
                        if q == '"' {
                            break;
                        }
                    }
                }
                Some('K') => {
                    for _ in 0..6 {
                        self.chars.next();
                    }
                }
                Some('P') => {
                    // A page number may carry an offset, as in `&P+1`.
                    if self
                        .chars
                        .next_if(|(_, n)| matches!(n, '+' | '-'))
                        .is_some()
                    {
                        while self.chars.next_if(|(_, n)| n.is_ascii_digit()).is_some() {}
                    }
                }
                Some(d) if d.is_ascii_digit() => {
                    while self.chars.next_if(|(_, n)| n.is_ascii_digit()).is_some() {}
                }
                Some(other) => return Some(Code::Char(other)),
            }
        }
    }
}

/// Where the trimmed text of one header or footer section lies in its kept characters.
#[derive(Default)]
struct Trimmed {
    /// The bytes of text kept so far.
    kept: usize,
    /// The offset of the first character that is not white space, if any.
    start: Option<usize>,
    /// The offset after the last character that is not white space.
    end: usize,
}

impl Trimmed {
    /// The trimmed text of the section that `raw` starts with, and the offset in `raw` of
    /// the section after it, if any. The work is bounded by the section.
    fn of(raw: &str) -> (Self, Option<usize>) {
        scratch(size_of::<Self>());
        let mut s = Self::default();
        for code in format_codes(raw) {
            let c = match code {
                Code::Section(at) => return (s, Some(at)),
                Code::Char(c) => c,
            };
            let next = s.kept.saturating_add(c.len_utf8());
            if !c.is_whitespace() {
                s.start.get_or_insert(s.kept);
                s.end = next;
            }
            s.kept = next;
        }
        (s, None)
    }

    /// The length of the trimmed text, or `None` when the section has no text.
    fn len(&self) -> Option<usize> {
        self.start.map(|start| self.end.saturating_sub(start))
    }
}

/// The sections of the header or footer text `raw`, each with its offset in `raw`. One
/// section is worked out at a time, so the scratch does not grow with the sections.
fn sections(raw: &str) -> impl Iterator<Item = (usize, Trimmed)> + '_ {
    let mut next = Some(0usize);
    std::iter::from_fn(move || {
        let from = next?;
        let (section, after) = Trimmed::of(raw.get(from..)?);
        next = after.map(|at| from.saturating_add(at));
        Some((from, section))
    })
}

/// The text of a header or footer `raw` without its format codes: its sections, trimmed,
/// joined by line breaks, or `None` when no section has text. The length of the joined
/// text is worked out first and charged to `out`, and only then is the text built, so
/// the padding that trimming drops is never charged and every line break is. Both walks
/// hold one section at a time.
fn strip_codes(raw: &str, out: &Output) -> Result<Option<String>, Failure> {
    let len = sections(raw)
        .filter_map(|(_, section)| section.len())
        .reduce(|len, n| len.saturating_add(1).saturating_add(n));
    let Some(len) = len else {
        return Ok(None);
    };
    out.reserve(len)?;
    let mut text = String::with_capacity(len);
    for (from, section) in sections(raw) {
        let Some(start) = section.start else {
            continue;
        };
        if !text.is_empty() {
            text.push('\n');
        }
        let mut at = 0usize;
        for code in format_codes(raw.get(from..).unwrap_or_default()) {
            let Code::Char(c) = code else {
                break;
            };
            if (start..section.end).contains(&at) {
                text.push(c);
            }
            at = at.saturating_add(c.len_utf8());
        }
    }
    Ok(Some(text))
}

/// The part names that the relationships of `kind` in `rels` name, checked to have
/// `content_type`. External targets are left out.
fn targets(
    opc: &Opc<'_>,
    rels: &Relationships,
    kind: &str,
    content_type: &str,
) -> Result<Vec<String>, Failure> {
    let mut names = Vec::new();
    for rel in rels.of(kind) {
        if let Some(name) = named(opc, rels, rel, content_type)? {
            names.push(name);
        }
    }
    Ok(names)
}

/// Read the comments of a worksheet whose relationships are `rels`: its threaded comments,
/// then the legacy comments that are not proven to mirror one of them ([`Notes::legacy`]).
/// Then count each VML drawing that only backs those comments as read.
fn comments(
    opc: &mut Opc<'_>,
    rels: &Relationships,
    done: &mut HashSet<String>,
    out: &mut Output,
) -> Result<(), Failure> {
    let legacy_kind = format!("{REL}comments");
    let vml_kind = format!("{REL}vmlDrawing");
    let threaded = targets(opc, rels, THREADED_REL, THREADED_TYPE)?;
    let legacy_type = part_type("comments");
    let legacy = targets(opc, rels, &legacy_kind, &legacy_type)?;
    let mut threads = Threads::default();
    for name in &threaded {
        if done.insert(name.to_ascii_lowercase()) {
            let part = opc.part(name, THREADED_TYPE)?;
            let doc = opc.parse(&part.bytes)?;
            Notes::new(&part, out)?.threaded(&doc, &mut threads)?;
        }
    }
    for name in &legacy {
        if done.insert(name.to_ascii_lowercase()) {
            let part = opc.part(name, &legacy_type)?;
            let doc = opc.parse(&part.bytes)?;
            Notes::new(&part, out)?.legacy(&doc, &threads)?;
        }
    }
    if threaded.is_empty() && legacy.is_empty() {
        return Ok(());
    }
    for rel in rels.of(&vml_kind) {
        let Some(name) = named(opc, rels, rel, VML_TYPE)? else {
            continue;
        };
        // Recorded before the parse, so a drawing that two relationships target is charged
        // to the node budget once, whether or not it is only notes.
        if !done.insert(name.to_ascii_lowercase()) {
            continue;
        }
        let part = opc.peek(&name, VML_TYPE)?;
        let doc = match opc.parse(&part.bytes) {
            Ok(doc) => doc,
            // VML that is not well-formed XML stays unread, so it is reported. Every DOCTYPE
            // refusal (`XmlDtd`) and a broken XML limit fail the read as in every other part
            // (threat model C7).
            Err(ReadError::Malformed {
                check: Check::XmlSyntax,
            }) => continue,
            Err(error) => return Err(error.into()),
        };
        if notes_only(&doc) {
            opc.mark(&name);
        }
    }
    Ok(())
}

/// Whether the VML drawing `doc` holds only the markup Excel writes for comment notes, each
/// part on an allow-list: the shape layout (`o:shapelayout` with its `o:idmap`), shape
/// types, the templates of shapes, with their stroke and path, and note shapes. A note
/// shape is a `v:shape` whose `x:ClientData` has `ObjectType="Note"` and holds only the
/// note's anchor, position and switches ([`NOTE_DATA`]); beside it the shape holds only its
/// fill, shadow, path, stroke and a `v:textbox` with no text. Excel writes the textbox of a
/// note empty, as `<div style='text-align:left'></div>`, because the note text sits in the
/// comments part (ECMA-376 part 4, "VML - `SpreadsheetML` Drawing", the example comment
/// shape). Every attribute is one of [`NOTE_ATTRIBUTES`], none of which holds prose. Any
/// other element or attribute, such as a group, an image, a form control, a `v:textpath`
/// or an `alt` text, and text anywhere but in the client data, may hold content that no
/// reader reads, so the drawing is not note-only.
fn notes_only(doc: &Document<'_>) -> bool {
    let root = doc.root();
    known(root)
        && elements(root).all(|e| match (e.namespace(), e.local_name()) {
            (Some(O), "shapelayout") => {
                known(e) && elements(e).all(|c| c.has_name(Some(O), "idmap") && bare(c))
            }
            (Some(V), "shapetype") => {
                known(e)
                    && elements(e).all(|c| {
                        c.namespace() == Some(V)
                            && matches!(c.local_name(), "stroke" | "path")
                            && bare(c)
                    })
            }
            (Some(V), "shape") => note_shape(e),
            _ => false,
        })
}

/// The attributes, by local name in no namespace or the VML or Office namespace, that the
/// markup of a note is known to carry: ids, a shape type, geometry, colours, style and
/// switches. None holds prose.
const NOTE_ATTRIBUTES: &[&str] = &[
    "id",
    "type",
    "style",
    "coordsize",
    "coordorigin",
    "path",
    "spt",
    "spid",
    "ext",
    "data",
    "connecttype",
    "insetmode",
    "fillcolor",
    "strokecolor",
    "strokeweight",
    "filled",
    "stroked",
    "color",
    "color2",
    "on",
    "obscured",
    "opacity",
    "joinstyle",
    "gradientshapeok",
    "extrusionok",
    "inset",
    "singleclick",
];

/// The children of the client data of a note (ECMA-376 part 4, `x:ClientData`): its anchor,
/// its row and column, and switches. Each holds a value, not prose; the children that may
/// hold prose, such as `x:ListItem` or `x:ScriptText`, belong to other objects.
const NOTE_DATA: &[&str] = &[
    "MoveWithCells",
    "SizeWithCells",
    "Anchor",
    "Locked",
    "LockText",
    "DefaultSize",
    "PrintObject",
    "Disabled",
    "AutoFill",
    "AutoLine",
    "TextHAlign",
    "TextVAlign",
    "Row",
    "Column",
    "Visible",
    "RowHidden",
    "ColHidden",
];

/// Whether the own text of `e`, without that of its child elements, is blank.
fn blank_text(e: Element<'_>) -> bool {
    text_runs(e).all(|run| run.trim().is_empty())
}

/// Whether every attribute of `e` is one of [`NOTE_ATTRIBUTES`] and its own text is blank.
fn known(e: Element<'_>) -> bool {
    e.attributes().all(|a| {
        matches!(a.namespace(), None | Some(V | O)) && NOTE_ATTRIBUTES.contains(&a.local_name())
    }) && blank_text(e)
}

/// Whether `e` is [`known`] and has no child elements.
fn bare(e: Element<'_>) -> bool {
    known(e) && elements(e).next().is_none()
}

/// Whether the VML `shape` is a note shape, as [`notes_only`] gives it.
fn note_shape(shape: Element<'_>) -> bool {
    known(shape)
        && elements(shape).any(|e| e.has_name(Some(X), "ClientData"))
        && elements(shape).all(|e| match (e.namespace(), e.local_name()) {
            (Some(V), "textbox") => known(e) && empty_textbox(e),
            (Some(X), "ClientData") => note_data(e),
            (Some(V), "fill" | "shadow" | "path" | "stroke") => bare(e),
            _ => false,
        })
}

/// Whether the `v:textbox` `textbox` holds no text: only the empty HTML that Excel writes
/// in it, `div`, `font`, `span` and `br` elements with style attributes.
fn empty_textbox(textbox: Element<'_>) -> bool {
    textbox.descendants().all(|n| match n {
        Node::Text(run) => run.text().trim().is_empty(),
        Node::Element(d) => {
            d.namespace().is_none()
                && matches!(d.local_name(), "div" | "font" | "span" | "br")
                && d.attributes().all(|a| {
                    a.namespace().is_none()
                        && matches!(a.local_name(), "style" | "face" | "size" | "color")
                })
        }
    })
}

/// Whether the `x:ClientData` `data` is that of a note: its only attribute is
/// `ObjectType="Note"` and its children are [`NOTE_DATA`] values without attributes.
fn note_data(data: Element<'_>) -> bool {
    data.attributes().all(|a| a.has_name(None, "ObjectType"))
        && data.attribute(None, "ObjectType") == Some("Note")
        && blank_text(data)
        && elements(data).all(|d| {
            d.namespace() == Some(X)
                && NOTE_DATA.contains(&d.local_name())
                && d.attributes().next().is_none()
                && elements(d).next().is_none()
        })
}

/// The threaded comments of one sheet that a legacy placeholder may mirror: the ids and the
/// cells of those that are output, that is, that are not blank. Each is collected once,
/// while the threaded part is read, so the set is bounded by that part.
#[derive(Default)]
struct Threads {
    /// The ids in GUID form, in ASCII lowercase: a GUID is the same in either case.
    ids: HashSet<String>,
    /// The column and row of each `ref` in A1 form.
    cells: HashSet<(u32, u32)>,
}

/// The walk over one comments part.
struct Notes<'w> {
    part: &'w Part,
    out: &'w mut Output,
    ids: IdSet,
}

/// `id` when it is a GUID in braces, as threaded comments write it.
fn guid(id: Option<&str>) -> Option<&str> {
    let id = id?;
    let inner = id.strip_prefix('{')?.strip_suffix('}')?;
    let groups: Vec<&str> = inner.split('-').collect();
    let shape = groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12]);
    (shape
        && groups
            .iter()
            .all(|g| g.bytes().all(|b| b.is_ascii_hexdigit())))
    .then_some(id)
}

impl<'w> Notes<'w> {
    fn new(part: &'w Part, out: &'w mut Output) -> Result<Self, Failure> {
        Output::check_part(&part.name)?;
        Ok(Self {
            part,
            out,
            ids: IdSet::default(),
        })
    }

    fn emit(&mut self, rich: &Rich<'_>, e: Element<'_>, suffix: &str) -> Result<(), Failure> {
        let text = rich.text(self.out)?;
        let span = self
            .part
            .span(rich.bytes.clone().unwrap_or_else(|| e.span()));
        self.out
            .push(&self.part.name, suffix, span, text, "comment")
    }

    /// Read a threaded comments part: each `threadedComment`, replies included, in
    /// document order. Add the id and cell of each one that is not blank to `threads`.
    fn threaded(&mut self, doc: &Document<'_>, threads: &mut Threads) -> Result<(), Failure> {
        if !doc.root().has_name(Some(TC), "ThreadedComments") {
            return Err(broken().into());
        }
        let list = elements(doc.root()).filter(|e| e.has_name(Some(TC), "threadedComment"));
        for (n, comment) in list.enumerate() {
            let Some(text) = elements(comment).find(|e| e.has_name(Some(TC), "text")) else {
                continue;
            };
            let rich = Rich::plain(text);
            if rich.blank() {
                continue;
            }
            let raw_id = guid(comment.attribute(None, "id"));
            if let Some(id) = raw_id {
                threads.ids.insert(id.to_ascii_lowercase());
            }
            if let Some(at) = comment.attribute(None, "ref").and_then(cell_ref) {
                threads.cells.insert(at);
            }
            let id = raw_id.filter(|id| self.ids.claim(id));
            let suffix = id.map_or_else(
                || format!("#threadedComment[{}]", n.saturating_add(1)),
                |id| format!("#threadedComment[@id={id}]"),
            );
            self.emit(&rich, comment, &suffix)?;
        }
        Ok(())
    }

    /// Read a legacy comments part: each `comment` of its `commentList`, except the
    /// placeholders that are proven to mirror a threaded comment of `threads`, which is
    /// read instead. A placeholder is proven by its author, `tc={uid}` with the id of its
    /// thread, which MS-XLSX requires ("Legacy Comment Placeholders"), or by its text,
    /// which Excel starts with `[Threaded comment]`, on a cell that a thread covers. Its
    /// `ref` only SHOULD match the thread's, so the author needs no cell, and the text alone,
    /// which anyone may type, is no proof. Every other comment is read, also on a cell that
    /// a thread covers.
    fn legacy(&mut self, doc: &Document<'_>, threads: &Threads) -> Result<(), Failure> {
        if !doc.root().has_name(Some(S), "comments") {
            return Err(broken().into());
        }
        let mirrors = thread_authors(doc, threads);
        let list = elements(doc.root()).find(|e| e.has_name(Some(S), "commentList"));
        let comments = list
            .into_iter()
            .flat_map(elements)
            .filter(|e| e.has_name(Some(S), "comment"));
        for (n, comment) in comments.enumerate() {
            let Some(text) = elements(comment).find(|e| e.has_name(Some(S), "text")) else {
                continue;
            };
            let rich = Rich::of(text);
            if rich.blank() {
                continue;
            }
            let cell = comment.attribute(None, "ref").and_then(cell_ref);
            let by_text = rich.starts_with(MIRROR_MARK)
                && cell.is_some_and(|cell| threads.cells.contains(&cell));
            if by_text || by_thread_author(&mirrors, comment) {
                continue;
            }
            let at = cell
                .and_then(|(column, row)| a1(column, row))
                .filter(|r| self.ids.claim(r));
            let suffix = at.map_or_else(
                || format!("#comment[{}]", n.saturating_add(1)),
                |r| format!("#{r}"),
            );
            self.emit(&rich, comment, &suffix)?;
        }
        Ok(())
    }
}

/// The text Excel starts the legacy placeholder of a threaded comment with.
const MIRROR_MARK: &str = "[Threaded comment]";

/// For each author of the legacy comments part `doc`, by its index, whether it is
/// `tc={uid}` with the id of a thread of `threads`, the author MS-XLSX requires of a
/// threaded comment placeholder. Each author is decoded once, so the work is bounded by
/// the authors and not by the comments that name them. A sheet without threads has no
/// placeholder to prove, so no author is decoded and the list is empty.
fn thread_authors(doc: &Document<'_>, threads: &Threads) -> Vec<bool> {
    const LEN: usize = "tc={00000000-0000-0000-0000-000000000000}".len();
    if threads.ids.is_empty() {
        return Vec::new();
    }
    elements(doc.root())
        .find(|e| e.has_name(Some(S), "authors"))
        .into_iter()
        .flat_map(elements)
        .filter(|e| e.has_name(Some(S), "author"))
        .map(|author| {
            let runs = author
                .children()
                .inspect(|_| author_visit())
                .filter_map(run_text);
            let name: String = unescaped(runs).take(LEN.saturating_add(1)).collect();
            name.len() == LEN
                && guid(name.strip_prefix("tc="))
                    .is_some_and(|id| threads.ids.contains(&id.to_ascii_lowercase()))
        })
        .collect()
}

/// Whether the author of the legacy `comment`, by its `authorId`, is one that `mirrors`
/// ([`thread_authors`]) marks as naming a thread.
fn by_thread_author(mirrors: &[bool], comment: Element<'_>) -> bool {
    comment
        .attribute(None, "authorId")
        .filter(|id| id.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|id| id.parse::<usize>().ok())
        .and_then(|id| mirrors.get(id).copied())
        .unwrap_or(false)
}

/// The attributes of a data validation that hold prose (ECMA-376 part 1, section
/// 18.3.1.32), in the order they are read.
const VALIDATION_TEXT: &[&str] = &["promptTitle", "prompt", "errorTitle", "error"];

/// The longest `sqref` that a data validation locator names, in bytes. A locator names a
/// validation with a longer one by its position, so a long range list stays within the
/// locator budget.
const SQREF_MAX: usize = 256;

/// Read the prompt and error text of each `dataValidation` of the worksheet `root` of
/// `part`: each non-blank attribute of [`VALIDATION_TEXT`] is one body segment, with its
/// `ST_Xstring` escapes decoded, charged before it is copied. The locator is
/// `#dataValidation[sqref=<sqref>]@<attribute>` for an `sqref` of cell ranges that no
/// earlier validation of the part used, else `#dataValidation[<n>]@<attribute>`, where `n`
/// counts every `dataValidation` from 1. The span is the validation's start tag.
fn validations(part: &Part, root: Element<'_>, out: &mut Output) -> Result<(), Failure> {
    let mut ids = IdSet::default();
    let list = elements(root)
        .find(|e| e.has_name(Some(S), "dataValidations"))
        .into_iter()
        .flat_map(elements)
        .filter(|e| e.has_name(Some(S), "dataValidation"));
    for (n, validation) in list.enumerate() {
        let mut step: Option<String> = None;
        for name in VALIDATION_TEXT {
            let Some(value) = validation.attribute(None, name) else {
                continue;
            };
            let runs = std::iter::once(value);
            let (len, has_text) = unescaped(runs.clone()).fold((0usize, false), |(len, has), c| {
                (len.saturating_add(c.len_utf8()), has || !c.is_whitespace())
            });
            if !has_text {
                continue;
            }
            let step = step.get_or_insert_with(|| {
                validation
                    .attribute(None, "sqref")
                    .filter(|s| {
                        !s.is_empty()
                            && s.len() <= SQREF_MAX
                            && s.bytes().all(|b| {
                                b.is_ascii_uppercase()
                                    || b.is_ascii_digit()
                                    || b == b':'
                                    || b == b' '
                            })
                    })
                    .filter(|s| ids.claim(s))
                    .map_or_else(
                        || format!("dataValidation[{}]", n.saturating_add(1)),
                        |s| format!("dataValidation[sqref={s}]"),
                    )
            });
            out.reserve(len)?;
            copied();
            let mut text = String::with_capacity(len);
            text.extend(unescaped(runs));
            let span = part.span(validation.span());
            out.push(&part.name, &format!("#{step}@{name}"), span, text, "body")?;
        }
    }
    Ok(())
}

/// The attributes, by local name, that hold prose on any element of a drawing:
/// the alternate text of an object (`descr` and `title` of its `cNvPr`) and the tooltip of
/// a hyperlink. The reader reads none of them.
const PROSE_ATTRIBUTES: &[&str] = &["descr", "title", "tooltip"];

/// Where an element of a drawing sits, for [`whole`]: the path of a text body that
/// the reader read, down to its text, or a place whose text is a value, not prose.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Anywhere else: text here is not read.
    Other,
    /// A text body that the reader read.
    Body,
    /// An `a:p` of such a body.
    Para,
    /// An `a:r` or `a:fld` of such a paragraph.
    Run,
    /// The `a:t` of such a run, whose text the reader read.
    Text,
    /// An element whose text is a value: an anchor position.
    Value,
    /// The root `c:chartSpace` of a chart part.
    ChartSpace,
    /// The `c:chart` that the reader read.
    Chart,
    /// The `c:plotArea` that the reader read.
    Plot,
    /// An axis that the reader read.
    Axis,
    /// A `c:title` that the reader read.
    Title,
    /// The `c:tx` of such a title.
    TitleText,
    /// A chart type element of the plot area, such as `c:barChart`.
    Family,
    /// A `c:ser` of a chart type element.
    Series,
    /// A child of a series that holds data: `c:tx`, `c:cat`, `c:val` and the like.
    SeriesData,
    /// A reference to cells (`c:strRef`, `c:numRef`, `c:multiLvlStrRef`) in a title or series,
    /// with a formula (`c:f`) that is not blank. Only its formula and its cache hold a value.
    Reference,
    /// The cache of such a reference (`c:strCache`, `c:numCache`, `c:multiLvlStrCache`) or a
    /// `c:lvl` of a multi-level cache.
    Cache,
    /// A `c:pt` of such a cache, whose `c:v` holds a copy of a cell. The reader reads that cell,
    /// or skips it as it skips a formula cell, so the copy is a value, not prose.
    Point,
}

/// The place of the `DrawingML` text element `e` inside `at`, on the path that
/// [`drawingml::text`] reads, else `None`.
fn text_path(at: Place, e: Element<'_>) -> Option<Place> {
    match (at, e.namespace(), e.local_name()) {
        (Place::Body, Some(A), "p") => Some(Place::Para),
        (Place::Para, Some(A), "r" | "fld") => Some(Place::Run),
        (Place::Run, Some(A), "t") => Some(Place::Text),
        _ => None,
    }
}

/// Whether the drawing `root` holds only what the reader read: every text run that
/// is not blank sits in an element whose place, as `step` gives it from its parent's, is
/// [`Place::Text`] or [`Place::Value`], no element holds a non-blank attribute of
/// [`PROSE_ATTRIBUTES`], and `step` refuses no element (`None`). The walk keeps its own
/// stack, so it visits each node once and does not recurse.
fn whole(root: Element<'_>, step: impl Fn(Place, Element<'_>) -> Option<Place>) -> bool {
    let Some(start) = step(Place::Other, root) else {
        return false;
    };
    let mut stack = vec![(root, start)];
    while let Some((e, at)) = stack.pop() {
        let prose = e
            .attributes()
            .any(|a| PROSE_ATTRIBUTES.contains(&a.local_name()) && !a.value().trim().is_empty());
        if prose {
            return false;
        }
        for node in e.children() {
            match node {
                Node::Text(run) => {
                    if !matches!(at, Place::Text | Place::Value) && !run.text().trim().is_empty() {
                        return false;
                    }
                }
                Node::Element(child) => match step(at, child) {
                    Some(place) => stack.push((child, place)),
                    None => return false,
                },
            }
        }
    }
    true
}

/// Read the drawing that the worksheet `root` names with `<drawing r:id>`, through the
/// sheet's relationships `rels`, then the charts its frames name. A drawing or chart that
/// an earlier sheet or frame read is not read again, and an external target is never
/// followed. The drawing counts as read when [`whole`] finds nothing else in it and every
/// graphic frame names a chart that was followed, else it stays reported, though its text
/// is read. A chart part counts as read when [`read_chart`] accounts for its text.
fn drawing(
    opc: &mut Opc<'_>,
    rels: &Relationships,
    root: Element<'_>,
    done: &mut HashSet<String>,
    out: &mut Output,
) -> Result<(), Failure> {
    let kind = format!("{REL}drawing");
    let rel = elements(root)
        .find(|e| e.has_name(Some(S), "drawing"))
        .and_then(|d| d.attribute(Some(R), "id"))
        .and_then(|rid| rels.by_id(rid))
        .filter(|rel| rel.kind == kind);
    let Some(rel) = rel else {
        return Ok(());
    };
    let Some(name) = named(opc, rels, rel, DRAWING_TYPE)? else {
        return Ok(());
    };
    if !done.insert(name.to_ascii_lowercase()) {
        return Ok(());
    }
    let part = opc.peek(&name, DRAWING_TYPE)?;
    Output::check_part(&part.name)?;
    let doc = opc.parse(&part.bytes)?;
    if !doc.root().has_name(Some(XDR), "wsDr") {
        return Err(broken().into());
    }
    let mut walk = Shapes {
        part: &part,
        out: &mut *out,
        ids: IdSet::default(),
        starts: doc
            .nodes()
            .filter_map(|n| match n {
                Node::Element(e) if e.has_name(Some(XDR), "sp") => Some(e.span().start),
                _ => None,
            })
            .collect(),
        bodies: HashSet::new(),
        frames: Vec::new(),
    };
    walk.tree(doc.root())?;
    let Shapes { bodies, frames, .. } = walk;
    let chart_kind = format!("{REL}chart");
    let chart_rels = opc.relationships(&name, &[&chart_kind])?;
    // Each relationship id is resolved once per drawing: frames that share one id reuse
    // the answer, so the work does not grow with the frames times the target length.
    let mut resolved: HashMap<&str, bool> = HashMap::new();
    let mut followed = HashSet::new();
    for (at, rid) in frames {
        // A frame whose id names no relationship is not followed and is not cached, so the
        // cache holds at most one entry per relationship.
        let Some(rel) = chart_rels.by_id(rid) else {
            continue;
        };
        let is_followed = if let Some(known) = resolved.get(rid) {
            *known
        } else {
            let chart = named(opc, &chart_rels, rel, CHART_TYPE)?;
            if let Some(chart) = &chart
                && done.insert(chart.to_ascii_lowercase())
            {
                read_chart(opc, chart, out)?;
            }
            #[cfg(test)]
            CACHED.with(|c| c.set(c.get().saturating_add(1)));
            resolved.insert(rid, chart.is_some());
            chart.is_some()
        };
        if is_followed {
            followed.insert(at);
        }
    }
    let read = whole(doc.root(), |at, e| match (e.namespace(), e.local_name()) {
        (Some(XDR), "graphicFrame") if !followed.contains(&e.span().start) => None,
        (Some(XDR), "txBody") if bodies.contains(&e.span().start) => Some(Place::Body),
        (Some(XDR), "col" | "colOff" | "row" | "rowOff") => Some(Place::Value),
        _ => Some(text_path(at, e).unwrap_or(Place::Other)),
    });
    if read {
        opc.mark(&name);
    }
    Ok(())
}

/// The walk over the shapes of one drawing part.
struct Shapes<'w, 'd> {
    part: &'w Part,
    out: &'w mut Output,
    /// The shape ids that a locator of the drawing used.
    ids: IdSet,
    /// The start of every `xdr:sp` of the part, in document order.
    starts: Vec<usize>,
    /// The start of each `xdr:txBody` that the walk accounted for.
    bodies: HashSet<usize>,
    /// The start and chart `r:id` of each graphic frame that holds a chart, in order.
    frames: Vec<(usize, &'d str)>,
}

impl<'d> Shapes<'_, 'd> {
    /// Read the objects inside `container`: the drawing root, an anchor, a group, or the
    /// first `mc:Choice` of a `mc:AlternateContent`.
    fn tree(&mut self, container: Element<'d>) -> Result<(), Failure> {
        for child in elements(container) {
            match (child.namespace(), child.local_name()) {
                (Some(XDR), "twoCellAnchor" | "oneCellAnchor" | "absoluteAnchor" | "grpSp") => {
                    self.tree(child)?;
                }
                (Some(XDR), "sp") => self.shape(child)?,
                (Some(XDR), "graphicFrame") => self.frame(child),
                (Some(MC), "AlternateContent") => {
                    if let Some(choice) = elements(child).find(|e| e.has_name(Some(MC), "Choice")) {
                        self.tree(choice)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Read the text body of the shape `sp`, one segment per paragraph with text, role
    /// body. A shape whose text links to a cell (`textlink`) holds a cached copy of that
    /// cell, which may sit on a sheet the reader does not read: its body is not read and
    /// not accounted for, so text in it leaves the drawing reported.
    fn shape(&mut self, sp: Element<'d>) -> Result<(), Failure> {
        let Some(body) = elements(sp).find(|e| e.has_name(Some(XDR), "txBody")) else {
            return Ok(());
        };
        if sp
            .attribute(None, "textlink")
            .is_some_and(|l| !l.is_empty())
        {
            return Ok(());
        }
        self.bodies.insert(body.span().start);
        let mut step: Option<String> = None;
        for (k, p) in drawingml::paragraphs(body).enumerate() {
            let Some(text) = drawingml::text(p, self.out)? else {
                continue;
            };
            let step = step.get_or_insert_with(|| {
                let id = elements(sp)
                    .find(|e| e.has_name(Some(XDR), "nvSpPr"))
                    .and_then(|nv| elements(nv).find(|e| e.has_name(Some(XDR), "cNvPr")))
                    .and_then(|c| c.attribute(None, "id"))
                    .filter(|v| {
                        (1..=10).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit())
                    });
                if let Some(id) = id.filter(|id| self.ids.claim(id)) {
                    format!("xdr:sp[@id={id}]")
                } else {
                    let at = sp.span().start;
                    let n = self.starts.partition_point(|s| *s < at).saturating_add(1);
                    format!("xdr:sp[{n}]")
                }
            });
            let suffix = format!("#{step}/a:p[{}]", k.saturating_add(1));
            let span = self.part.span(text.bytes);
            self.out
                .push(&self.part.name, &suffix, span, text.text, "body")?;
        }
        Ok(())
    }

    /// Note the graphic frame `frame` when it holds a chart (`a:graphicData` with the chart
    /// URI and a `c:chart r:id`). Any other frame, such as `SmartArt`, is not read.
    fn frame(&mut self, frame: Element<'d>) {
        let rid = elements(frame)
            .find(|e| e.has_name(Some(A), "graphic"))
            .and_then(|g| elements(g).find(|e| e.has_name(Some(A), "graphicData")))
            .filter(|d| d.attribute(None, "uri") == Some(C))
            .and_then(|d| elements(d).find(|e| e.has_name(Some(C), "chart")))
            .and_then(|c| c.attribute(Some(R), "id"));
        if let Some(rid) = rid {
            self.frames.push((frame.span().start, rid));
        }
    }
}

/// The axes of a chart's plot area, by local name in the chart namespace.
const AXES: &[&str] = &["catAx", "valAx", "dateAx", "serAx"];

/// The children of a series that hold data, by local name in the chart namespace.
const SERIES_DATA: &[&str] = &["tx", "cat", "val", "xVal", "yVal", "bubbleSize"];

/// The place of the chart element `e` inside `at`, for [`whole`]. Only what [`read_chart`]
/// read (`read`, by start offset), and the formula and cache of a cell reference in a title or a
/// series, hold text that is accounted for. A reference without a formula is not a reference.
/// Everything else, a `c:extLst` included, is [`Place::Other`], so text there leaves the chart
/// part reported.
fn chart_place(at: Place, e: Element<'_>, read: &HashSet<usize>) -> Place {
    let local = e.local_name();
    if e.namespace() != Some(C) {
        return text_path(at, e).unwrap_or(Place::Other);
    }
    let known = read.contains(&e.span().start);
    match (at, local) {
        (Place::ChartSpace, "chart") if known => Place::Chart,
        (Place::Chart, "plotArea") if known => Place::Plot,
        (Place::Chart | Place::Axis, "title") if known => Place::Title,
        (Place::Plot, _) if known => Place::Axis,
        (Place::Plot, _) if local.ends_with("Chart") => Place::Family,
        (Place::Title, "tx") => Place::TitleText,
        (Place::TitleText, "rich") if known => Place::Body,
        (Place::Family, "ser") => Place::Series,
        (Place::Series, name) if SERIES_DATA.contains(&name) => Place::SeriesData,
        (Place::TitleText, "strRef")
        | (Place::SeriesData, "strRef" | "numRef" | "multiLvlStrRef")
            if has_formula(e) =>
        {
            Place::Reference
        }
        (Place::Reference, "f") | (Place::Cache, "formatCode") | (Place::Point, "v") => {
            Place::Value
        }
        (Place::Reference, "strCache" | "numCache" | "multiLvlStrCache")
        | (Place::Cache, "lvl") => Place::Cache,
        (Place::Cache, "pt") => Place::Point,
        _ => text_path(at, e).unwrap_or(Place::Other),
    }
}

/// Whether the cell reference `e` holds a `c:f` whose text is not blank.
fn has_formula(e: Element<'_>) -> bool {
    elements(e).filter(|f| f.has_name(Some(C), "f")).any(|f| {
        f.children()
            .any(|n| matches!(n, Node::Text(run) if !run.text().trim().is_empty()))
    })
}

/// Read the first title of `e`: one segment of `role` per paragraph of its rich text, with a
/// locator that starts at `at`. The title and its rich text are noted in `read`.
fn read_title(
    part: &Part,
    e: Element<'_>,
    at: &str,
    role: &str,
    out: &mut Output,
    read: &mut HashSet<usize>,
) -> Result<(), Failure> {
    let Some(title) = elements(e).find(|t| t.has_name(Some(C), "title")) else {
        return Ok(());
    };
    read.insert(title.span().start);
    let rich = elements(title)
        .find(|t| t.has_name(Some(C), "tx"))
        .and_then(|tx| elements(tx).find(|r| r.has_name(Some(C), "rich")));
    let Some(rich) = rich else {
        return Ok(());
    };
    read.insert(rich.span().start);
    for (k, p) in drawingml::paragraphs(rich).enumerate() {
        if let Some(text) = drawingml::text(p, out)? {
            let suffix = format!("#{at}c:title/a:p[{}]", k.saturating_add(1));
            out.push(&part.name, &suffix, part.span(text.bytes), text.text, role)?;
        }
    }
    Ok(())
}

/// Read the title of each axis of the plot area of `chart`, in document order, as body text.
fn read_axes(
    part: &Part,
    chart: Element<'_>,
    out: &mut Output,
    read: &mut HashSet<usize>,
) -> Result<(), Failure> {
    let Some(plot) = elements(chart).find(|e| e.has_name(Some(C), "plotArea")) else {
        return Ok(());
    };
    read.insert(plot.span().start);
    let mut seen = [0usize; 4];
    for axis in elements(plot) {
        let Some(i) = AXES.iter().position(|a| axis.has_name(Some(C), a)) else {
            continue;
        };
        let (Some(n), Some(local)) = (seen.get_mut(i), AXES.get(i)) else {
            continue;
        };
        *n = n.saturating_add(1);
        read.insert(axis.span().start);
        read_title(part, axis, &format!("c:{local}[{n}]/"), "body", out, read)?;
    }
    Ok(())
}

/// Read the chart part `name`: the title of `c:chart`, role heading, then the title of each
/// axis of its plot area in document order, role body. A title of rich text (`c:tx/c:rich`)
/// gives one segment per paragraph with text. A title given as a cell reference
/// (`c:tx/c:strRef`) is formula-backed and not read, as a formula cell is not. The rest of
/// the chart, such as its data labels, literal series names and extensions, is not read.
/// The part counts as read when [`whole`] finds no text outside the titles and the cell
/// references of the titles and of the series data (`c:ser`), so one that holds only those is
/// not reported as unsupported. A reference counts only with a formula that is not blank, and
/// only its formula and cache. Cached text in a `c:extLst` or in a reference without a formula
/// leaves the part reported.
fn read_chart(opc: &mut Opc<'_>, name: &str, out: &mut Output) -> Result<(), Failure> {
    let part = opc.peek(name, CHART_TYPE)?;
    Output::check_part(&part.name)?;
    let doc = opc.parse(&part.bytes)?;
    let root = doc.root();
    if !root.has_name(Some(C), "chartSpace") {
        return Err(broken().into());
    }
    // The start of each element that the reads below used, so a second `c:title` or a
    // second `c:chart` that they did not read is not accounted for.
    let mut read = HashSet::new();
    if let Some(chart) = elements(root).find(|e| e.has_name(Some(C), "chart")) {
        read.insert(chart.span().start);
        read_title(&part, chart, "", "heading", out, &mut read)?;
        read_axes(&part, chart, out, &mut read)?;
    }
    let start = root.span().start;
    let complete = whole(root, |at, e| {
        Some(if at == Place::Other && e.span().start == start {
            Place::ChartSpace
        } else {
            chart_place(at, e, &read)
        })
    });
    if complete {
        opc.mark(name);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

    use std::fmt::Write as _;
    use std::io::{Cursor, Write as _};

    use slopvac_extract::{BinaryFormat, BudgetName, Extraction, Extractor, Failure, Reply};
    use zip::CompressionMethod;
    use zip::write::{SimpleFileOptions, ZipWriter};

    use super::{
        A, AUTHOR_VISITS, C, CACHED, CHART_TYPE, COPIES, DRAWING_TYPE, REL, S, SCANNED, SCRATCH,
        TC, THREADED_REL, THREADED_TYPE, XDR, a1, cell_ref, part_type, unescaped,
    };
    use crate::extract::{OutputLimits, run};
    use crate::limits::Limits;
    use crate::ooxml::opc::RESOLVED;

    /// An xlsx with one sheet of `cells` cells that all reference shared string 0, whose
    /// text is `text`, stored uncompressed.
    fn fan_out(cells: u32, text: &str) -> Vec<u8> {
        let mut data = String::new();
        for n in 1..=cells {
            write!(data, r#"<row r="{n}"><c r="A{n}" t="s"><v>0</v></c></row>"#)
                .expect("write to a String");
        }
        package(
            &format!("<sheetData>{data}</sheetData>"),
            &format!("<si><t>{text}</t></si>"),
        )
    }

    /// An xlsx with one sheet whose `worksheet` holds `sheet` and a shared-strings part
    /// whose `sst` holds `strings`, stored uncompressed.
    fn package(sheet: &str, strings: &str) -> Vec<u8> {
        package_with(sheet, strings, &[])
    }

    /// [`package`] with the parts `extra` that the sheet relates to, each a part name under
    /// `xl/`, its content type, the relationship type and its XML.
    fn package_with(
        sheet: &str,
        strings: &str,
        extra: &[(&str, String, String, String)],
    ) -> Vec<u8> {
        let main = BinaryFormat::Xlsx.main_content_type().expect("a main type");
        let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let rels = |inner: &str| {
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{inner}</Relationships>"#
            )
        };
        let mut overrides = String::new();
        let mut sheet_rels = String::new();
        for (n, (name, content_type, kind, _)) in extra.iter().enumerate() {
            write!(
                overrides,
                r#"<Override PartName="/{name}" ContentType="{content_type}"/>"#
            )
            .expect("write to a String");
            let target = name.strip_prefix("xl/").expect("a part under xl/");
            write!(
                sheet_rels,
                r#"<Relationship Id="x{n}" Type="{kind}" Target="../{target}"/>"#
            )
            .expect("write to a String");
        }
        let mut entries = vec![
            (
                "[Content_Types].xml".to_owned(),
                format!(
                    r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/xl/workbook.xml" ContentType="{main}"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="{}"/><Override PartName="/xl/sharedStrings.xml" ContentType="{}"/>{overrides}</Types>"#,
                    part_type("worksheet"),
                    part_type("sharedStrings")
                ),
            ),
            (
                "_rels/.rels".to_owned(),
                rels(&format!(
                    r#"<Relationship Id="r" Type="{REL}officeDocument" Target="xl/workbook.xml"/>"#
                )),
            ),
            (
                "xl/_rels/workbook.xml.rels".to_owned(),
                rels(&format!(
                    r#"<Relationship Id="s1" Type="{REL}worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="t" Type="{REL}sharedStrings" Target="sharedStrings.xml"/>"#
                )),
            ),
            (
                "xl/workbook.xml".to_owned(),
                format!(
                    r#"<workbook xmlns="{S}" xmlns:r="{r}"><sheets><sheet name="S" sheetId="1" r:id="s1"/></sheets></workbook>"#
                ),
            ),
            (
                "xl/sharedStrings.xml".to_owned(),
                format!(r#"<sst xmlns="{S}">{strings}</sst>"#),
            ),
            (
                "xl/worksheets/sheet1.xml".to_owned(),
                format!(r#"<worksheet xmlns="{S}">{sheet}</worksheet>"#),
            ),
        ];
        if !extra.is_empty() {
            entries.push((
                "xl/worksheets/_rels/sheet1.xml.rels".to_owned(),
                rels(&sheet_rels),
            ));
        }
        for (name, _, _, data) in extra {
            entries.push(((*name).to_owned(), data.clone()));
        }
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            writer.start_file(name, options).expect("start entry");
            writer.write_all(data.as_bytes()).expect("write entry");
        }
        writer.finish().expect("finish").into_inner()
    }

    /// Read `bytes` under the output budgets, with the segment texts it copied.
    fn counted(segments: u64, text_bytes: u64, bytes: &[u8]) -> (Result<Extraction, Failure>, u64) {
        let budget = OutputLimits {
            segments,
            text_bytes,
        };
        COPIES.with(|c| c.set(0));
        let result = run(BinaryFormat::Xlsx, bytes, &Limits::default(), budget);
        (result, COPIES.with(std::cell::Cell::get))
    }

    /// 20,000 cells reference one shared string under a budget of 100 segments. The read
    /// fails on the segment budget after 100 copies: each occurrence is charged before its
    /// text is copied, so no copy is made past the budget.
    #[test]
    fn a_shared_string_fan_out_fails_on_the_segment_budget_before_copying() {
        let bytes = fan_out(20_000, "Repeated.");
        let (result, copies) = counted(100, u64::MAX, &bytes);
        assert_eq!(
            result.map(|e| e.segments.len()),
            Err(Failure::Budget {
                budget: BudgetName::Segments,
                limit: 100,
            })
        );
        assert_eq!(copies, 100);
    }

    /// The same fan-out under a text budget of 50 bytes: five copies of the 9-byte text fit,
    /// the sixth is refused before it is copied.
    #[test]
    fn a_shared_string_fan_out_fails_on_the_text_budget_before_copying() {
        let bytes = fan_out(20_000, "Repeated.");
        let (result, copies) = counted(u64::MAX, 50, &bytes);
        assert_eq!(
            result.map(|e| e.segments.len()),
            Err(Failure::Budget {
                budget: BudgetName::Text,
                limit: 50,
            })
        );
        assert_eq!(copies, 5);
    }

    #[test]
    fn a_fan_out_within_the_budgets_gives_one_segment_per_cell() {
        let (result, copies) = counted(1_000, 9_000, &fan_out(1_000, "Repeated."));
        assert_eq!(result.map(|e| e.segments.len()), Ok(1_000));
        assert_eq!(copies, 1_000);
    }

    /// A blank shared string is classified once, when the index is built, so the work does
    /// not grow with the cells that reference it.
    #[test]
    fn classifying_a_blank_shared_string_costs_the_same_for_any_reference_count() {
        let blank = " ".repeat(1_000);
        let work = |cells| {
            SCANNED.with(|c| c.set(0));
            let (result, copies) = counted(u64::MAX, u64::MAX, &fan_out(cells, &blank));
            assert_eq!(result.map(|e| e.segments.len()), Ok(0));
            assert_eq!(copies, 0);
            SCANNED.with(std::cell::Cell::get)
        };
        assert_eq!(work(10), work(1_000));
    }

    /// The texts of the segments of `result`.
    fn segment_texts(result: Result<Extraction, Failure>) -> Result<Vec<String>, Failure> {
        result.map(|e| e.segments.into_iter().map(|s| s.text).collect())
    }

    /// An xlsx whose sheet has `notes` legacy notes by one author, `tc={id}` with child
    /// elements around its text, and, when `thread` holds, a thread with that id.
    fn by_one_author(notes: u32, thread: bool) -> Vec<u8> {
        const ID: &str = "{6F1B0C52-0000-4000-8000-000000000001}";
        let mut list = String::new();
        for n in 1..=notes {
            write!(
                list,
                r#"<comment ref="A{n}" authorId="0"><text><t>Note.</t></text></comment>"#
            )
            .expect("write to a String");
        }
        let author = format!("<b/><b/>tc={ID}<b/>");
        let mut extra = vec![(
            "xl/comments1.xml",
            part_type("comments"),
            format!("{REL}comments"),
            format!(
                r#"<comments xmlns="{S}"><authors><author>{author}</author></authors><commentList>{list}</commentList></comments>"#
            ),
        )];
        if thread {
            extra.push((
                "xl/threadedComments/threadedComment1.xml",
                THREADED_TYPE.to_owned(),
                THREADED_REL.to_owned(),
                format!(
                    r#"<ThreadedComments xmlns="{TC}"><threadedComment ref="A1" dT="2024-01-01T00:00:00.00" personId="{{P}}" id="{ID}"><text>Thread.</text></threadedComment></ThreadedComments>"#
                ),
            ));
        }
        package_with("<sheetData/>", "", &extra)
    }

    /// Whether an author mirrors a thread is worked out once per author, so the author
    /// children visited do not grow with the notes by that author, and a sheet without
    /// threads decodes no author for matching (CWE-400).
    #[test]
    fn matching_an_author_costs_the_same_for_any_number_of_notes_by_it() {
        let visits = |notes: u32, thread: bool| {
            AUTHOR_VISITS.with(|c| c.set(0));
            let (result, _) = counted(u64::MAX, u64::MAX, &by_one_author(notes, thread));
            let texts = segment_texts(result).expect("a read");
            if thread {
                assert_eq!(texts, ["Thread."]);
            } else {
                assert_eq!(texts.len(), usize::try_from(notes).expect("a usize"));
            }
            AUTHOR_VISITS.with(std::cell::Cell::get)
        };
        let with_one = visits(1, true);
        assert_eq!(
            [visits(1, false), visits(1_000, false), visits(1_000, true)],
            [0, 0, with_one]
        );
    }

    /// Each prose attribute of a data validation is charged before its text is copied: of
    /// four 10-byte texts under a text budget of 25, two are copied and the third fails.
    #[test]
    fn data_validation_text_fails_on_the_text_budget_before_copying() {
        let text = "Validated.";
        let bytes = package(
            &format!(
                r#"<sheetData/><dataValidations count="1"><dataValidation promptTitle="{text}" prompt="{text}" errorTitle="{text}" error="{text}" sqref="A1"/></dataValidations>"#
            ),
            "",
        );
        let (result, copies) = counted(u64::MAX, 25, &bytes);
        assert_eq!(
            segment_texts(result),
            Err(Failure::Budget {
                budget: BudgetName::Text,
                limit: 25,
            })
        );
        assert_eq!(copies, 2);
    }

    /// The paragraphs of drawing shapes count toward both output budgets.
    #[test]
    fn drawing_text_counts_toward_the_output_budgets() {
        let shape = "<xdr:twoCellAnchor><xdr:sp><xdr:txBody><a:p><a:r><a:t>Shape text.</a:t></a:r></a:p></xdr:txBody></xdr:sp></xdr:twoCellAnchor>";
        let drawing = format!(
            r#"<xdr:wsDr xmlns:xdr="{XDR}" xmlns:a="{A}">{}</xdr:wsDr>"#,
            shape.repeat(3)
        );
        let bytes = package_with(
            r#"<sheetData/><drawing xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" r:id="x0"/>"#,
            "",
            &[(
                "xl/drawings/drawing1.xml",
                DRAWING_TYPE.to_owned(),
                format!("{REL}drawing"),
                drawing,
            )],
        );
        let read = |segments, text_bytes| segment_texts(counted(segments, text_bytes, &bytes).0);
        assert_eq!(read(u64::MAX, u64::MAX).map(|t| t.len()), Ok(3));
        assert_eq!(
            read(2, u64::MAX),
            Err(Failure::Budget {
                budget: BudgetName::Segments,
                limit: 2,
            })
        );
        assert_eq!(
            read(u64::MAX, 30),
            Err(Failure::Budget {
                budget: BudgetName::Text,
                limit: 30,
            })
        );
    }

    /// A sheet whose drawing holds `frames` graphic frames that all name one chart through
    /// the relationship `c1`, whose target is padded to a long path.
    fn shared_chart(frames: usize) -> Vec<u8> {
        chart_frames(frames, |_| "c1".to_owned())
    }

    /// [`shared_chart`], with the chart `r:id` of frame `n` given by `rid`.
    fn chart_frames(frames: usize, rid: impl Fn(usize) -> String) -> Vec<u8> {
        let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let mut all = String::new();
        for n in 0..frames {
            write!(
                all,
                r#"<xdr:twoCellAnchor><xdr:graphicFrame><a:graphic><a:graphicData uri="{C}"><c:chart r:id="{}"/></a:graphicData></a:graphic></xdr:graphicFrame></xdr:twoCellAnchor>"#,
                rid(n)
            )
            .expect("write to a String");
        }
        let drawing = format!(
            r#"<xdr:wsDr xmlns:xdr="{XDR}" xmlns:a="{A}" xmlns:c="{C}" xmlns:r="{r}">{all}</xdr:wsDr>"#
        );
        let chart = format!(
            r#"<c:chartSpace xmlns:c="{C}" xmlns:a="{A}"><c:chart><c:title><c:tx><c:rich><a:p><a:r><a:t>Title.</a:t></a:r></a:p></c:rich></c:tx></c:title></c:chart></c:chartSpace>"#
        );
        let target = format!("{}../charts/chart1.xml", "./".repeat(200));
        let chart_rels = format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="c1" Type="{REL}chart" Target="{target}"/></Relationships>"#
        );
        package_with(
            &format!(r#"<sheetData/><drawing xmlns:r="{r}" r:id="x0"/>"#),
            "",
            &[
                (
                    "xl/drawings/drawing1.xml",
                    DRAWING_TYPE.to_owned(),
                    format!("{REL}drawing"),
                    drawing,
                ),
                (
                    "xl/charts/chart1.xml",
                    CHART_TYPE.to_owned(),
                    format!("{REL}chart"),
                    chart,
                ),
                (
                    "xl/drawings/_rels/drawing1.xml.rels",
                    "application/vnd.openxmlformats-package.relationships+xml".to_owned(),
                    format!("{REL}none"),
                    chart_rels,
                ),
            ],
        )
    }

    /// Frames that share one chart relationship resolve its target once per drawing, so
    /// the work does not grow with the frames, and the result is the same as for one frame
    /// (CWE-400).
    #[test]
    fn frames_that_share_a_chart_relationship_resolve_it_once() {
        let work = |frames| {
            RESOLVED.with(|c| c.set(0));
            let result = validated(&shared_chart(frames));
            let found = result.map(|e| {
                let parts: Vec<String> = e.unsupported.iter().map(|u| u.part.clone()).collect();
                (
                    e.segments.into_iter().map(|s| s.text).collect::<Vec<_>>(),
                    parts,
                )
            });
            (found, RESOLVED.with(std::cell::Cell::get))
        };
        let (one, one_work) = work(1);
        let (many, many_work) = work(1_000);
        assert_eq!(one, Ok((vec!["Title.".to_owned()], Vec::new())));
        assert_eq!(many, one);
        assert_eq!(many_work, one_work);
    }

    /// Read `bytes` and require the contract validator to accept the reply.
    fn validated(bytes: &[u8]) -> Result<Extraction, Failure> {
        let reply = crate::extract(BinaryFormat::Xlsx, bytes);
        let len = u64::try_from(bytes.len()).expect("a u64");
        slopvac_extract::validate(len, reply.clone(), Extractor::BuiltIn).expect("valid output");
        match reply {
            Reply::Read(extraction) => Ok(extraction),
            Reply::Failed(failure) => Err(failure),
            _ => panic!("an unknown reply"),
        }
    }

    /// Frames whose chart ids the drawing's relationships do not hold add nothing to the
    /// cache of resolved ids, so the cache stays bounded by the relationships however many
    /// distinct missing ids the frames name (CWE-400). Those frames are not followed, so the
    /// drawing stays reported.
    #[test]
    fn missing_chart_ids_are_not_cached() {
        CACHED.with(|c| c.set(0));
        let extraction = validated(&chart_frames(1_000, |n| format!("m{n}"))).expect("a read");
        assert!(
            extraction
                .unsupported
                .iter()
                .any(|u| u.part == "xl/drawings/drawing1.xml")
        );
        assert_eq!(CACHED.with(std::cell::Cell::get), 0);
    }

    /// A sheet with one odd header of the raw text `raw`.
    fn header(raw: &str) -> Vec<u8> {
        package(
            &format!("<sheetData/><headerFooter><oddHeader>{raw}</oddHeader></headerFooter>"),
            "",
        )
    }

    /// The padding that trimming drops is never charged: the joined, trimmed text of 10
    /// bytes fits a text budget of exactly 10.
    #[test]
    fn a_padded_header_that_fits_the_text_budget_exactly_is_read() {
        let bytes = header("&amp;L   Left   &amp;C &amp;RRight  ");
        let (result, _) = counted(u64::MAX, 10, &bytes);
        assert_eq!(segment_texts(result), Ok(vec!["Left\nRight".to_owned()]));
    }

    /// The line break between two sections is charged: 10 bytes do not fit a budget of 9.
    #[test]
    fn two_header_sections_one_byte_over_the_text_budget_fail_on_it() {
        let (result, _) = counted(u64::MAX, 9, &header("&amp;LLeft&amp;RRight"));
        assert_eq!(
            segment_texts(result),
            Err(Failure::Budget {
                budget: BudgetName::Text,
                limit: 9,
            })
        );
    }

    /// A header of `sections` empty or format-only sections gives no text, and the scratch
    /// it holds at once does not grow with the sections (threat model 5.6, aggregate
    /// expansion).
    #[test]
    fn header_scratch_stays_constant_as_empty_sections_grow() {
        let high_water = |section: &str, sections: usize| {
            SCRATCH.with(|c| c.set(0));
            let (result, copies) = counted(u64::MAX, u64::MAX, &header(&section.repeat(sections)));
            assert_eq!(segment_texts(result), Ok(Vec::new()));
            assert_eq!(copies, 0);
            SCRATCH.with(std::cell::Cell::get)
        };
        for section in ["&amp;L", "&amp;C&amp;B&amp;I&amp;12 "] {
            assert_eq!(
                high_water(section, 10),
                high_water(section, 10_000),
                "{section}"
            );
        }
    }

    /// An escape decodes across the text runs of one string element wherever the runs
    /// split it, and text that only looks like an escape stays as written.
    #[test]
    fn escapes_decode_across_text_runs() {
        let decoded = |runs: &[&str]| unescaped(runs.iter().copied()).collect::<String>();
        assert_eq!(decoded(&["Line_x", "0", "00D_break"]), "Line\rbreak");
        assert_eq!(decoded(&["_", "x", "0", "0", "0", "D", "_"]), "\r");
        assert_eq!(decoded(&["_xD83D", "_", "_xDE00_"]), "\u{1F600}");
        assert_eq!(decoded(&["_x005F", "_x000D_"]), "_x000D_");
        assert_eq!(decoded(&["a_", "", "x00zz_"]), "a_x00zz_");
        assert_eq!(decoded(&["_xD83D_", " end_x"]), "_xD83D_ end_x");
        assert_eq!(decoded(&[]), "");
    }

    #[test]
    fn references_round_trip_within_the_sheet() {
        for (text, at) in [
            ("A1", (1, 1)),
            ("Z9", (26, 9)),
            ("AA10", (27, 10)),
            ("AZ1", (52, 1)),
            ("XFD1048576", (16_384, 1_048_576)),
        ] {
            assert_eq!(cell_ref(text), Some(at), "{text}");
            assert_eq!(a1(at.0, at.1).as_deref(), Some(text));
        }
        for bad in [
            "", "1", "A", "a1", "XFE1", "A0", "A01", "A1048577", "AAAA1", "A1:B2", "A 1",
        ] {
            assert_eq!(cell_ref(bad), None, "{bad}");
        }
        assert_eq!(a1(0, 1), None);
        assert_eq!(a1(16_385, 1), None);
        assert_eq!(a1(1, 0), None);
        assert_eq!(a1(1, 1_048_577), None);
    }
}
