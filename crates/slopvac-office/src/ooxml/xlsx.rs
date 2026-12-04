//! The xlsx extractor, which also reads xlsm, xltx and xltm.
//!
//! The main part, `xl/workbook.xml` in practice, lists the sheets in `sheets`. The sheets
//! are read in the order of that list, by their `r:id`, not of the relationships or file
//! names. A sheet whose `state` is `hidden` or `veryHidden` is not read, and neither are
//! chartsheets, dialog sheets and macro sheets: each part is reported as unsupported
//! (threat model C11). A worksheet relationship that the list does not name is left
//! unread, so it is reported too.
//!
//! Each worksheet gives its text cells, then its headers and footers, then its comments.
//! A text cell holds a shared string (`t="s"`) or an inline string (`t="inlineStr"`). A
//! cell with a formula (`f`) is skipped whatever its type, and so are cached formula
//! strings (`t="str"`), numbers, booleans, errors and dates. The text of a string is its
//! `t` and the `t` of its rich-text runs (`r`), joined; phonetic runs (`rPh`) and phonetic
//! properties are dropped. `sharedStrings.xml` is never read on its own: each cell that
//! references a shared string is one segment, charged to the output budgets before its
//! text is copied, so one string referenced by millions of cells fails on the budget
//! instead of allocating each copy first. Its span is the text of the `si` in the
//! shared-strings part, which many cells may share (plugin-protocol.md section 5.5.3).
//!
//! Headers and footers are the six elements of `headerFooter`, one segment each, with the
//! roles `header` and `footer`. Their format codes are dropped (ECMA-376 part 1, section
//! 18.3.1.39): the section codes `&L`, `&C` and `&R`, which split the text into its left,
//! center and right sections, joined by line breaks; the fields `&P`, `&N`, `&D`, `&T`,
//! `&F`, `&A`, `&Z` and `&G`; the font codes `&"font,style"`, `&nn`, `&K` with its colour;
//! and the style codes `&B`, `&I`, `&U`, `&E`, `&S`, `&X`, `&Y`, `&O` and `&H`. `&&` is a
//! literal `&`.
//!
//! Comments are the threaded comments of MS-XLSX section 2.3.7, replies included, when the
//! sheet has them; then the legacy comments of ECMA-376 part 1, section 18.7, except those
//! on a cell that a threaded comment covers, because Excel writes a legacy mirror of each
//! threaded comment. A VML drawing whose shapes are all comment notes is counted as read
//! once the sheet's comments are read, because the note text comes from the comments part.
//! Any other VML drawing is reported as unsupported.
//!
//! Drawings, text boxes, charts, table parts, pivot tables and caches, external links and
//! data validation are not read. Each part of those is reported as unsupported; defined
//! names and data validation sit inside the parts that are read and hold no cell text.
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

use std::collections::HashSet;
use std::ops::Range;

use slopvac_extract::{BinaryFormat, Failure};

use super::ids::IdSet;
use super::opc::{Opc, Part, REL, Relationships, broken, elements, named};
use crate::extract::Output;
use crate::limits::Limits;
use crate::xml::{Document, Element, Node, Text, parse_xml};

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
/// The VML Excel namespace, which holds `x:ClientData`.
const X: &str = "urn:schemas-microsoft-com:office:excel";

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

/// The last column of a sheet, `XFD`.
const MAX_COLUMN: u32 = 16_384;
/// The last row of a sheet.
const MAX_ROW: u32 = 1_048_576;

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
    let doc = parse_xml(&part.bytes, limits)?;
    if !doc.root().has_name(Some(S), "workbook") {
        return Err(broken().into());
    }
    let sheet_type = part_type("worksheet");
    check_sheets(&opc, &rels, &worksheet, &sheet_type)?;
    let strings_part = shared_strings(&mut opc, &rels, &strings_kind)?;
    let strings_doc = match &strings_part {
        Some(part) => Some(parse_xml(&part.bytes, limits)?),
        None => None,
    };
    let strings = Strings::of(strings_part.as_ref(), strings_doc.as_ref())?;
    let mut done = HashSet::from([main.to_ascii_lowercase()]);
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
        read_sheet(&part, &strings, limits, out)?;
        comments(&mut opc, &name, limits, &mut done, out)?;
    }
    opc.unread(QUIET, out)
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

/// The text runs of one string, borrowed from its part: no text is copied until a
/// segment that fits the budgets needs it.
struct Rich<'d> {
    runs: Vec<Text<'d>>,
    len: usize,
    bytes: Option<Range<usize>>,
}

impl<'d> Rich<'d> {
    /// The text of a rich string (`CT_Rst`): its `t` and the `t` of its runs, without the
    /// phonetic runs and properties.
    fn of(e: Element<'d>) -> Self {
        let mut rich = Self {
            runs: Vec::new(),
            len: 0,
            bytes: None,
        };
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
        let mut rich = Self {
            runs: Vec::new(),
            len: 0,
            bytes: None,
        };
        rich.add(e);
        rich
    }

    /// Add the text runs of `e`.
    fn add(&mut self, e: Element<'d>) {
        for node in e.children() {
            if let Node::Text(run) = node {
                self.len = self.len.saturating_add(run.text().len());
                cover(&mut self.bytes, run.span());
                self.runs.push(run);
            }
        }
    }

    /// Whether the text is empty or only white space.
    fn blank(&self) -> bool {
        self.runs.iter().all(|r| {
            scanned(r.text().len());
            r.text().trim().is_empty()
        })
    }

    /// The text, copied once `out` has room for one more segment of its length.
    fn text(&self, out: &Output) -> Result<String, Failure> {
        out.reserve(self.len)?;
        copied();
        let mut text = String::with_capacity(self.len);
        for run in &self.runs {
            text.push_str(run.text());
        }
        Ok(text)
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

/// The A1 reference of `column` and `row`, when both are on the sheet.
fn a1(column: u32, row: u32) -> Option<String> {
    if !(1..=MAX_COLUMN).contains(&column) || !(1..=MAX_ROW).contains(&row) {
        return None;
    }
    let mut letters = Vec::new();
    let mut n = column;
    while n > 0 {
        let rest = (n - 1) % 26;
        letters.push(char::from(b'A' + u8::try_from(rest).ok()?));
        n = (n - 1) / 26;
    }
    letters.reverse();
    let mut out: String = letters.into_iter().collect();
    out.push_str(&row.to_string());
    Some(out)
}

/// Read the cells and the headers and footers of the worksheet `part`.
fn read_sheet(
    part: &Part,
    strings: &Strings<'_>,
    limits: &Limits,
    out: &mut Output,
) -> Result<(), Failure> {
    Output::check_part(&part.name)?;
    let doc = parse_xml(&part.bytes, limits)?;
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
                self.cell(c, at, strings)?;
            }
        }
        Ok(())
    }

    /// Read the cell `c` at `at`, when it holds a shared or inline string and no formula.
    fn cell(
        &mut self,
        c: Element<'_>,
        at: Option<(u32, u32)>,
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
        let reference = at
            .and_then(|(column, row)| a1(column, row))
            .filter(|r| self.ids.claim(r));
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
            let mut raw = String::new();
            let mut bytes = None;
            for node in e.children() {
                if let Node::Text(run) = node {
                    raw.push_str(run.text());
                    cover(&mut bytes, run.span());
                }
            }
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

/// The text of a header or footer `raw` without its format codes: its sections, trimmed,
/// joined by line breaks, or `None` when no section has text. Each character is charged to
/// the text budget of `out` before it is kept.
fn strip_codes(raw: &str, out: &Output) -> Result<Option<String>, Failure> {
    let mut sections = vec![String::new()];
    let mut held = 0usize;
    let mut keep = |sections: &mut Vec<String>, c: char| -> Result<(), Failure> {
        out.room(held, c.len_utf8())?;
        held = held.saturating_add(c.len_utf8());
        if let Some(last) = sections.last_mut() {
            last.push(c);
        }
        Ok(())
    };
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '&' {
            keep(&mut sections, c)?;
            continue;
        }
        match chars.next() {
            // Fields, then font styles: neither leaves text.
            None
            | Some(
                'N' | 'D' | 'T' | 'F' | 'A' | 'Z' | 'G' | 'B' | 'I' | 'U' | 'E' | 'S' | 'X' | 'Y'
                | 'O' | 'H',
            ) => {}
            Some('&') => keep(&mut sections, '&')?,
            Some('L' | 'C' | 'R') => sections.push(String::new()),
            Some('"') => {
                for f in chars.by_ref() {
                    if f == '"' {
                        break;
                    }
                }
            }
            Some('K') => {
                for _ in 0..6 {
                    chars.next();
                }
            }
            Some('P') => {
                // A page number may carry an offset, as in `&P+1`.
                if chars.next_if(|n| matches!(n, '+' | '-')).is_some() {
                    while chars.next_if(char::is_ascii_digit).is_some() {}
                }
            }
            Some(d) if d.is_ascii_digit() => while chars.next_if(char::is_ascii_digit).is_some() {},
            Some(other) => keep(&mut sections, other)?,
        }
    }
    let kept: Vec<&str> = sections
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    Ok((!kept.is_empty()).then(|| kept.join("\n")))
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

/// Read the comments of the worksheet `sheet`: its threaded comments, then the legacy
/// comments that no threaded comment mirrors. Then count each VML drawing that only backs
/// those comments as read.
fn comments(
    opc: &mut Opc<'_>,
    sheet: &str,
    limits: &Limits,
    done: &mut HashSet<String>,
    out: &mut Output,
) -> Result<(), Failure> {
    let legacy_kind = format!("{REL}comments");
    let vml_kind = format!("{REL}vmlDrawing");
    let rels = opc.relationships(sheet, &[&legacy_kind, THREADED_REL, &vml_kind])?;
    let threaded = targets(opc, &rels, THREADED_REL, THREADED_TYPE)?;
    let legacy_type = part_type("comments");
    let legacy = targets(opc, &rels, &legacy_kind, &legacy_type)?;
    let mut mirrored = HashSet::new();
    for name in &threaded {
        if done.insert(name.to_ascii_lowercase()) {
            let part = opc.part(name, THREADED_TYPE)?;
            let doc = parse_xml(&part.bytes, limits)?;
            Notes::new(&part, out)?.threaded(&doc, &mut mirrored)?;
        }
    }
    for name in &legacy {
        if done.insert(name.to_ascii_lowercase()) {
            let part = opc.part(name, &legacy_type)?;
            let doc = parse_xml(&part.bytes, limits)?;
            Notes::new(&part, out)?.legacy(&doc, &mirrored)?;
        }
    }
    if threaded.is_empty() && legacy.is_empty() {
        return Ok(());
    }
    for rel in rels.of(&vml_kind) {
        let Some(name) = named(opc, &rels, rel, VML_TYPE)? else {
            continue;
        };
        if done.contains(&name.to_ascii_lowercase()) {
            continue;
        }
        let part = opc.peek(&name, VML_TYPE)?;
        if parse_xml(&part.bytes, limits).is_ok_and(|doc| notes_only(&doc)) {
            opc.mark(&name);
            done.insert(name.to_ascii_lowercase());
        }
    }
    Ok(())
}

/// Whether every shape of the VML drawing `doc` is a comment note: a `v:shape` whose
/// `x:ClientData` has `ObjectType="Note"`. Shape types are templates and hold no content;
/// any other VML element at the top level, such as a group, an image or a form control
/// shape, holds content that no reader reads.
fn notes_only(doc: &Document<'_>) -> bool {
    elements(doc.root()).all(|e| {
        if e.namespace() != Some(V) {
            return true;
        }
        match e.local_name() {
            "shapetype" => true,
            "shape" => elements(e).any(|d| {
                d.has_name(Some(X), "ClientData") && d.attribute(None, "ObjectType") == Some("Note")
            }),
            _ => false,
        }
    })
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
    /// document order. The cell of each one is added to `mirrored`.
    fn threaded(
        &mut self,
        doc: &Document<'_>,
        mirrored: &mut HashSet<String>,
    ) -> Result<(), Failure> {
        if !doc.root().has_name(Some(TC), "ThreadedComments") {
            return Err(broken().into());
        }
        let list = elements(doc.root()).filter(|e| e.has_name(Some(TC), "threadedComment"));
        for (n, comment) in list.enumerate() {
            if let Some(reference) = comment.attribute(None, "ref") {
                mirrored.insert(canonical(reference));
            }
            let Some(text) = elements(comment).find(|e| e.has_name(Some(TC), "text")) else {
                continue;
            };
            let rich = Rich::plain(text);
            if rich.blank() {
                continue;
            }
            let id = guid(comment.attribute(None, "id")).filter(|id| self.ids.claim(id));
            let suffix = id.map_or_else(
                || format!("#threadedComment[{}]", n.saturating_add(1)),
                |id| format!("#threadedComment[@id={id}]"),
            );
            self.emit(&rich, comment, &suffix)?;
        }
        Ok(())
    }

    /// Read a legacy comments part: each `comment` of its `commentList`, except one on a
    /// cell in `mirrored`.
    fn legacy(&mut self, doc: &Document<'_>, mirrored: &HashSet<String>) -> Result<(), Failure> {
        if !doc.root().has_name(Some(S), "comments") {
            return Err(broken().into());
        }
        let list = elements(doc.root()).find(|e| e.has_name(Some(S), "commentList"));
        let comments = list
            .into_iter()
            .flat_map(elements)
            .filter(|e| e.has_name(Some(S), "comment"));
        for (n, comment) in comments.enumerate() {
            let reference = comment.attribute(None, "ref");
            if reference.is_some_and(|r| mirrored.contains(&canonical(r))) {
                continue;
            }
            let Some(text) = elements(comment).find(|e| e.has_name(Some(S), "text")) else {
                continue;
            };
            let rich = Rich::of(text);
            if rich.blank() {
                continue;
            }
            let at = reference
                .and_then(cell_ref)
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

/// The reference `reference` as a comment matches it: its A1 form when it is one, else
/// the text as it stands.
fn canonical(reference: &str) -> String {
    cell_ref(reference)
        .and_then(|(column, row)| a1(column, row))
        .unwrap_or_else(|| reference.to_owned())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

    use std::fmt::Write as _;
    use std::io::{Cursor, Write as _};

    use slopvac_extract::{BinaryFormat, BudgetName, Extraction, Failure};
    use zip::CompressionMethod;
    use zip::write::{SimpleFileOptions, ZipWriter};

    use super::{COPIES, REL, S, SCANNED, a1, cell_ref, part_type};
    use crate::extract::{OutputLimits, run};
    use crate::limits::Limits;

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
        let main = BinaryFormat::Xlsx.main_content_type().expect("a main type");
        let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let rels = |inner: &str| {
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{inner}</Relationships>"#
            )
        };
        let entries = [
            (
                "[Content_Types].xml",
                format!(
                    r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/xl/workbook.xml" ContentType="{main}"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="{}"/><Override PartName="/xl/sharedStrings.xml" ContentType="{}"/></Types>"#,
                    part_type("worksheet"),
                    part_type("sharedStrings")
                ),
            ),
            (
                "_rels/.rels",
                rels(&format!(
                    r#"<Relationship Id="r" Type="{REL}officeDocument" Target="xl/workbook.xml"/>"#
                )),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                rels(&format!(
                    r#"<Relationship Id="s1" Type="{REL}worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="t" Type="{REL}sharedStrings" Target="sharedStrings.xml"/>"#
                )),
            ),
            (
                "xl/workbook.xml",
                format!(
                    r#"<workbook xmlns="{S}" xmlns:r="{r}"><sheets><sheet name="S" sheetId="1" r:id="s1"/></sheets></workbook>"#
                ),
            ),
            (
                "xl/sharedStrings.xml",
                format!(r#"<sst xmlns="{S}">{strings}</sst>"#),
            ),
            (
                "xl/worksheets/sheet1.xml",
                format!(r#"<worksheet xmlns="{S}">{sheet}</worksheet>"#),
            ),
        ];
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
