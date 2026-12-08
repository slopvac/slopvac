//! The ods cell model (`OpenDocument` 1.3 Part 3, section 9).
//!
//! The reader reads each `table:table` (section 9.1.2) of `office:spreadsheet` in document
//! order. A text cell is a `table:table-cell` (9.1.4) with `office:value-type="string"` and
//! no `table:formula`: its text is its paragraphs joined by line breaks, one segment with
//! the role `cell`. A cell with a formula, whatever its type, and a cell of any other type
//! is skipped, though a shape anchored in it is still read. A `table:covered-table-cell`
//! (9.1.5) is skipped too, because a merge hides it. Each `office:annotation` (14.1) in a
//! cell is one segment with the role `comment`, in document order.
//!
//! `table:number-columns-repeated` and `table:number-rows-repeated` repeat a cell or a
//! row. A repeated text cell is one occurrence per cell it covers, and each occurrence is
//! charged as a segment before its reference is built or its text copied. The first
//! occurrence takes the cell text and each later one copies it from the output, so the
//! text held is the text given, and a repeat count past the budgets fails on them with
//! nothing allocated past them. A run of cells or rows without text costs the same for
//! any repeat count.
//!
//! A sheet whose `table:style-name` names an automatic table style with
//! `table:display="false"` is hidden, so it is not read. One `unsupported` entry for
//! `content.xml` reports that one or more sheets, or an inline embedded object, were
//! skipped. The change history, `table:tracked-changes` (section 9.9.1), holds earlier cell
//! values, so it is not read either.
//!
//! A cell is `content.xml#table[<t>]/<A1>` and its first annotation adds
//! `/office:annotation`, where `t` is the position of the sheet among all sheets from 1,
//! hidden ones included, and the A1 reference counts the repeats. A later annotation adds
//! `/office:annotation[<n>]`, where `n` is its position among the annotations of the cell
//! from 1. Each occurrence has its own row and column, and each annotation its own
//! position, so the locators are unique by construction. A text cell or annotation past `XFD1048576` is
//! malformed; a run without text past it is not, because it names no cell.

use std::collections::HashSet;

use slopvac_extract::{ByteSpan, Failure};

use super::text::{Line, Nested, Walk, inner};
use super::{OFFICE, STYLE, TABLE, TEXT, broken};
use crate::a1::a1;
use crate::xml::{Document, Element, elements};

#[cfg(test)]
thread_local! {
    /// The bytes of the segment texts copied so far, for the tests that bound repeat
    /// fan-out.
    pub(crate) static COPIES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The cells and repeated rows visited so far, for the tests that bound the work of
    /// runs without text.
    pub(crate) static VISITS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Count the copy of a segment text of `n` bytes. A no-op outside tests.
#[cfg_attr(
    not(test),
    expect(
        clippy::missing_const_for_fn,
        reason = "the test build updates a thread-local counter"
    )
)]
fn copied(n: usize) {
    #[cfg(test)]
    COPIES.with(|c| c.set(c.get().saturating_add(u64::try_from(n).unwrap_or(u64::MAX))));
    #[cfg(not(test))]
    let _ = n;
}

/// Count one cell or repeated row visited. A no-op outside tests.
#[cfg_attr(
    not(test),
    expect(
        clippy::missing_const_for_fn,
        reason = "the test build updates a thread-local counter"
    )
)]
fn visited() {
    #[cfg(test)]
    VISITS.with(|c| c.set(c.get().saturating_add(1)));
}

/// Read the sheets of `spreadsheet`, the body of the content document `doc`.
pub(super) fn read(
    walk: &mut Walk<'_, '_>,
    doc: &Document<'_>,
    spreadsheet: Element<'_>,
) -> Result<(), Failure> {
    let hidden = hidden_styles(doc);
    let mut table = 0u64;
    for child in elements(spreadsheet) {
        if child.has_name(Some(TABLE), "tracked-changes") {
            continue;
        }
        if !child.has_name(Some(TABLE), "table") {
            walk.block(child, "body")?;
            continue;
        }
        table = table.saturating_add(1);
        if child
            .attribute(Some(TABLE), "style-name")
            .is_some_and(|name| hidden.contains(name))
        {
            walk.not_read();
            continue;
        }
        Sheet {
            walk: &mut *walk,
            table,
            row: 0,
        }
        .rows(child)?;
    }
    Ok(())
}

/// The names of the automatic table styles of `doc` that hide their table: a
/// `style:style` of the `table` family whose `style:table-properties` has
/// `table:display="false"`.
fn hidden_styles<'d>(doc: &'d Document<'_>) -> HashSet<&'d str> {
    elements(doc.root())
        .filter(|e| e.has_name(Some(OFFICE), "automatic-styles"))
        .flat_map(elements)
        .filter(|s| {
            s.has_name(Some(STYLE), "style")
                && s.attribute(Some(STYLE), "family") == Some("table")
                && elements(*s).any(|p| {
                    p.has_name(Some(STYLE), "table-properties")
                        && p.attribute(Some(TABLE), "display") == Some("false")
                })
        })
        .filter_map(|s| s.attribute(Some(STYLE), "name"))
        .collect()
}

/// The repeat count in the attribute `table:<name>` of `e`: a positive integer, 1 when
/// it is absent. Any other value is malformed.
fn repeat(e: Element<'_>, name: &str) -> Result<u64, Failure> {
    let Some(value) = e.attribute(Some(TABLE), name) else {
        return Ok(1);
    };
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(broken());
    }
    // All digits, so the only parse failure is a count past `u64`, which no sheet holds.
    match value.parse::<u64>() {
        Ok(0) => Err(broken()),
        Ok(n) => Ok(n),
        Err(_) => Ok(u64::MAX),
    }
}

/// A segment text of a cell: built and not given yet, then the index of the segment that
/// took it, which each later occurrence copies.
enum Source {
    Built(String),
    Given(usize),
}

/// The text of one cell, read once for all of its occurrences.
struct Found {
    /// The cell text, when it is a text cell with text.
    text: Option<Source>,
    /// The annotation texts, in document order, each with its position among the
    /// annotations of the cell, from 1, and its span. An annotation without text is not
    /// kept.
    notes: Vec<(usize, Source, ByteSpan)>,
    /// The span of the cell text.
    span: ByteSpan,
}

/// The walk over one sheet.
struct Sheet<'s, 'w, 'o> {
    walk: &'s mut Walk<'w, 'o>,
    /// The position of the sheet among all sheets, from 1.
    table: u64,
    /// The rows read so far, repeats counted.
    row: u64,
}

impl Sheet<'_, '_, '_> {
    /// Read the rows of `container`, a table or a row group. Other content, such as the
    /// shapes of the sheet, is read as block content.
    fn rows(&mut self, container: Element<'_>) -> Result<(), Failure> {
        for child in elements(container) {
            match (child.namespace(), child.local_name()) {
                (Some(TABLE), "table-row") => self.row(child)?,
                (Some(TABLE), "table-row-group" | "table-rows" | "table-header-rows") => {
                    self.rows(child)?;
                }
                _ => self.walk.block(child, "body")?,
            }
        }
        Ok(())
    }

    /// Read one row and its repeats. The text of each cell is built once, its first row of
    /// occurrences is given at once, and only the cells with text are kept for the
    /// repeated rows, so a row without text costs nothing per repeat.
    fn row(&mut self, row: Element<'_>) -> Result<(), Failure> {
        let repeats = repeat(row, "number-rows-repeated")?;
        let first = self.row.saturating_add(1);
        self.row = self.row.saturating_add(repeats);
        let mut column = 0u64;
        let mut kept = Vec::new();
        for cell in elements(row) {
            let covered = cell.has_name(Some(TABLE), "covered-table-cell");
            if !covered && !cell.has_name(Some(TABLE), "table-cell") {
                continue;
            }
            visited();
            let columns = repeat(cell, "number-columns-repeated")?;
            let start = column.saturating_add(1);
            column = column.saturating_add(columns);
            if covered {
                continue;
            }
            let (found, nested) = self.cell(cell)?;
            if let Some(mut found) = found {
                self.occurrences(&mut found, first, start, columns)?;
                if repeats > 1 {
                    kept.push((found, start, columns));
                }
            }
            self.walk.nested(nested)?;
        }
        if kept.is_empty() {
            return Ok(());
        }
        for offset in 1..repeats {
            visited();
            for (found, start, columns) in &mut kept {
                self.occurrences(found, first.saturating_add(offset), *start, *columns)?;
            }
        }
        Ok(())
    }

    /// Read the text and annotations of `cell` once, with the content nested in it, such as
    /// a frame, which is read once as its own segments after the cell. The text is `None`
    /// when the cell gives no segment of its own. The value type and formula rules apply to
    /// the cell's own text only: the paragraphs of any other cell are walked for the content
    /// nested in them, without their text. The cell text and the annotations are built
    /// together, so each growth check counts every other buffer of the cell.
    fn cell<'d>(&mut self, cell: Element<'d>) -> Result<(Option<Found>, Nested<'d>), Failure> {
        let text_cell = cell.attribute(Some(OFFICE), "value-type") == Some("string")
            && cell.attribute(Some(TABLE), "formula").is_none();
        let mut line = if text_cell {
            Line::new()
        } else {
            Line::muted()
        };
        let mut notes = Vec::new();
        let mut annotations = 0usize;
        let mut held = 0usize;
        let mut nested = Vec::new();
        for child in elements(cell) {
            if child.has_name(Some(OFFICE), "annotation") {
                annotations = annotations.saturating_add(1);
                let mut text = Line::new();
                text.beside(line.retained().saturating_add(held));
                self.joined(child, "comment", &mut text, &mut nested)?;
                if !text.text.is_empty() {
                    let span = self.walk.part.span(text.bytes(child.span()));
                    held = held.saturating_add(text.text.len());
                    notes.push((annotations, Source::Built(text.text), span));
                }
            } else {
                line.beside(held);
                self.joined_child(child, "cell", &mut line, &mut nested)?;
            }
        }
        let range = line.bytes(cell.span());
        let text = Some(line.text).filter(|t| !t.is_empty());
        if text.is_none() && notes.is_empty() {
            return Ok((None, nested));
        }
        let found = Found {
            text: text.map(Source::Built),
            notes,
            span: self.walk.part.span(range),
        };
        Ok((Some(found), nested))
    }

    /// Append the paragraphs of `container` to `line`, each after a line break.
    fn joined<'d>(
        &mut self,
        container: Element<'d>,
        role: &'static str,
        line: &mut Line,
        nested: &mut Nested<'d>,
    ) -> Result<(), Failure> {
        for child in elements(container) {
            self.joined_child(child, role, line, nested)?;
        }
        Ok(())
    }

    /// Append `child` of a cell or annotation to `line`: a paragraph, or the paragraphs of
    /// a list or section. Other content is nested and read as its own segments.
    fn joined_child<'d>(
        &mut self,
        child: Element<'d>,
        role: &'static str,
        line: &mut Line,
        nested: &mut Nested<'d>,
    ) -> Result<(), Failure> {
        match (child.namespace(), child.local_name()) {
            (Some(TEXT), "p" | "h") => {
                line.next_paragraph(self.walk.out)?;
                self.walk.inline(child, role, line, nested)
            }
            (Some(TEXT), "list" | "list-item" | "list-header" | "section") => {
                self.joined(child, role, line, nested)
            }
            (Some(TEXT), _) => Ok(()),
            _ => {
                nested.push((child, inner(child, role)));
                Ok(())
            }
        }
    }

    /// Give the `columns` occurrences of `found` from column `start` of `row`.
    fn occurrences(
        &mut self,
        found: &mut Found,
        row: u64,
        start: u64,
        columns: u64,
    ) -> Result<(), Failure> {
        for offset in 0..columns {
            visited();
            let column = start.saturating_add(offset);
            if let Some(text) = &mut found.text {
                self.occurrence(text, column, row, "", found.span, "cell")?;
            }
            for (position, note, span) in &mut found.notes {
                let tail = if *position == 1 {
                    String::from("/office:annotation")
                } else {
                    format!("/office:annotation[{position}]")
                };
                self.occurrence(note, column, row, &tail, *span, "comment")?;
            }
        }
        Ok(())
    }

    /// Give one occurrence of `source` at `column` and `row`. The segment is charged before
    /// its reference is built or its text copied. The first occurrence takes the built text
    /// and each later one copies it from the output, so the text held is the text given.
    fn occurrence(
        &mut self,
        source: &mut Source,
        column: u64,
        row: u64,
        tail: &str,
        span: ByteSpan,
        role: &'static str,
    ) -> Result<(), Failure> {
        let out = &mut *self.walk.out;
        let len = match source {
            Source::Built(text) => text.len(),
            Source::Given(index) => out.text_at(*index).len(),
        };
        out.reserve(len)?;
        let suffix = format!("#table[{}]/{}{tail}", self.table, reference(column, row)?);
        let part = &self.walk.part.name;
        match source {
            Source::Built(text) => {
                let text = std::mem::take(text);
                *source = Source::Given(out.given());
                // The first occurrence sits at the element's own position.
                out.push(part, &suffix, span, text, role)
            }
            Source::Given(index) => {
                copied(len);
                let text = out.text_at(*index).to_owned();
                out.push_expanded(part, &suffix, span, text, role)
            }
        }
    }
}

/// The A1 reference of `column` and `row`. A cell past the last row or column is
/// malformed.
fn reference(column: u64, row: u64) -> Result<String, Failure> {
    let column = u32::try_from(column).map_err(|_| broken())?;
    let row = u32::try_from(row).map_err(|_| broken())?;
    a1(column, row).ok_or_else(broken)
}

#[cfg(test)]
mod tests {
    use slopvac_extract::{BinaryFormat, BudgetName, Extraction, Failure, MAX_TEXT_BYTES};

    use super::super::testkit::{checked, package};
    use super::super::text::STAGED;
    use super::{COPIES, VISITS};

    /// An ods whose one sheet holds `rows`.
    fn ods(rows: &str) -> Vec<u8> {
        package(
            BinaryFormat::Ods,
            &format!("<table:table>{rows}</table:table>"),
        )
    }

    /// Read `bytes` under the contract budgets, with the texts copied and the cells and rows
    /// visited. The validator checks the reply.
    fn counted(bytes: &[u8]) -> (Result<Extraction, Failure>, u64, u64) {
        COPIES.with(|c| c.set(0));
        VISITS.with(|c| c.set(0));
        let result = checked(BinaryFormat::Ods, bytes);
        (
            result,
            COPIES.with(std::cell::Cell::get),
            VISITS.with(std::cell::Cell::get),
        )
    }

    /// A text cell of 64 KiB that covers every cell of the sheet fails on the text budget
    /// after the 512 occurrences that fit it, the first of which takes the cell text and
    /// the rest copy it: each occurrence is charged before its text is copied, and the
    /// cells are visited only up to the refused occurrence.
    #[test]
    fn a_repeat_fan_out_fails_on_the_text_budget_before_copying() {
        let text = "x".repeat(65_536);
        let bytes = ods(&format!(
            r#"<table:table-row table:number-rows-repeated="1048576"><table:table-cell table:number-columns-repeated="16384" office:value-type="string"><text:p>{text}</text:p></table:table-cell></table:table-row>"#,
        ));
        let (result, copies, visits) = counted(&bytes);
        assert_eq!(
            result.map(|e| e.segments.len()),
            Err(Failure::Budget {
                budget: BudgetName::Text,
                limit: MAX_TEXT_BYTES,
            })
        );
        assert_eq!(copies, MAX_TEXT_BYTES - 65_536);
        // The cell, then one visit per occurrence up to the refused one.
        assert_eq!(visits, 1 + MAX_TEXT_BYTES / 65_536 + 1);
    }

    /// A cell of more than half the text budget in a repeated row fails on the budget at
    /// its second occurrence, and the text built and copied for it stays within the budget.
    #[test]
    fn a_repeated_cell_holds_no_text_past_the_text_budget() {
        let half = MAX_TEXT_BYTES / 2;
        let bytes = ods(&format!(
            r#"<table:table-row table:number-rows-repeated="2"><table:table-cell office:value-type="string"><text:p>a<text:s text:c="{half}"/>b</text:p></table:table-cell></table:table-row>"#
        ));
        STAGED.with(|c| c.set(0));
        let (result, copies, _) = counted(&bytes);
        assert_eq!(
            result.map(|e| e.segments.len()),
            Err(Failure::Budget {
                budget: BudgetName::Text,
                limit: MAX_TEXT_BYTES,
            })
        );
        let staged = STAGED.with(std::cell::Cell::get);
        assert!(
            staged + copies <= MAX_TEXT_BYTES,
            "staged {staged} and copied {copies}"
        );
    }

    /// An occurrence is charged before its reference is built, so an occurrence past the
    /// last column that the budget refuses fails on the budget.
    #[test]
    fn an_occurrence_is_charged_before_its_reference_is_built() {
        let half = MAX_TEXT_BYTES / 2;
        let bytes = ods(&format!(
            r#"<table:table-row><table:table-cell table:number-columns-repeated="16383"/><table:table-cell table:number-columns-repeated="2" office:value-type="string"><text:p>a<text:s text:c="{half}"/>b</text:p></table:table-cell></table:table-row>"#
        ));
        assert_eq!(
            checked(BinaryFormat::Ods, &bytes).map(|e| e.segments.len()),
            Err(Failure::Budget {
                budget: BudgetName::Text,
                limit: MAX_TEXT_BYTES,
            })
        );
    }

    /// The work of a row of empty cells is the same for any repeat count: the cells are
    /// visited once, not once per row or column they cover.
    #[test]
    fn a_run_of_empty_cells_costs_the_same_for_any_repeat_count() {
        let run_of = |rows: u64, columns: u64| {
            let bytes = ods(&format!(
                r#"<table:table-row table:number-rows-repeated="{rows}"><table:table-cell table:number-columns-repeated="{columns}"/><table:table-cell office:value-type="float" table:number-columns-repeated="{columns}"><text:p>1</text:p></table:table-cell></table:table-row>"#
            ));
            let (result, copies, visits) = counted(&bytes);
            assert_eq!(result.map(|e| e.segments.len()), Ok(0));
            assert_eq!(copies, 0);
            visits
        };
        assert_eq!(run_of(1, 1), run_of(1_048_576, 8_192));
    }

    /// A repeated row of one text cell among many empty ones visits the empty cells once
    /// per row element, and each repeated row only the cell with text.
    #[test]
    fn a_repeated_row_revisits_only_its_text_cells() {
        let bytes = ods(&format!(
            r#"<table:table-row table:number-rows-repeated="50">{}<table:table-cell office:value-type="string"><text:p>x</text:p></table:table-cell></table:table-row>"#,
            "<table:table-cell/>".repeat(1_000)
        ));
        let (result, copies, visits) = counted(&bytes);
        assert_eq!(result.map(|e| e.segments.len()), Ok(50));
        // The first occurrence takes the one-byte text; each later one copies it.
        assert_eq!(copies, 49);
        // 1,001 cells, then one visit per occurrence and per repeated row.
        assert_eq!(visits, 1_001 + 50 + 49);
    }

    /// A cell's text and its annotation are staged together, so together they never grow
    /// past the text budget: each growth check counts both buffers.
    #[test]
    fn a_cell_text_and_its_annotation_stage_within_the_text_budget() {
        let half = MAX_TEXT_BYTES / 2 + 1;
        let paragraph = format!(r#"<text:p>a<text:s text:c="{half}"/>b</text:p>"#);
        let bytes = ods(&format!(
            r#"<table:table-row><table:table-cell office:value-type="string"><office:annotation>{paragraph}</office:annotation>{paragraph}</table:table-cell></table:table-row>"#
        ));
        STAGED.with(|c| c.set(0));
        let result = checked(BinaryFormat::Ods, &bytes);
        assert_eq!(
            result.map(|e| e.segments.len()),
            Err(Failure::Budget {
                budget: BudgetName::Text,
                limit: MAX_TEXT_BYTES,
            })
        );
        assert!(STAGED.with(std::cell::Cell::get) <= MAX_TEXT_BYTES);
    }

    /// Each annotation of a cell is its own segment, in document order: the first keeps
    /// the plain annotation locator and each later one adds its position in the cell.
    #[test]
    fn every_annotation_of_a_cell_is_read() {
        let bytes = ods(concat!(
            r#"<table:table-row><table:table-cell office:value-type="string">"#,
            "<office:annotation><text:p>First.</text:p></office:annotation>",
            "<text:p>Cell.</text:p>",
            "<office:annotation><text:p>Second.</text:p></office:annotation>",
            "</table:table-cell></table:table-row>",
        ));
        let segments = checked(BinaryFormat::Ods, &bytes).expect("read").segments;
        let found: Vec<(&str, &str, &str)> = segments
            .iter()
            .map(|s| (s.locator.as_str(), s.text.as_str(), s.role.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                ("content.xml#table[1]/A1", "Cell.", "cell"),
                (
                    "content.xml#table[1]/A1/office:annotation",
                    "First.",
                    "comment"
                ),
                (
                    "content.xml#table[1]/A1/office:annotation[2]",
                    "Second.",
                    "comment"
                ),
            ]
        );
    }

    /// Two annotations of one cell are staged together, so together they never grow past
    /// the text budget: each growth check counts every buffer of the cell.
    #[test]
    fn the_annotations_of_a_cell_stage_within_the_text_budget() {
        let half = MAX_TEXT_BYTES / 2 + 1;
        let note = format!(
            r#"<office:annotation><text:p>a<text:s text:c="{half}"/>b</text:p></office:annotation>"#
        );
        let bytes = ods(&format!(
            r#"<table:table-row><table:table-cell office:value-type="string">{note}{note}</table:table-cell></table:table-row>"#
        ));
        STAGED.with(|c| c.set(0));
        let result = checked(BinaryFormat::Ods, &bytes);
        let staged = STAGED.with(std::cell::Cell::get);
        assert!(staged <= MAX_TEXT_BYTES, "staged {staged}");
        assert_eq!(
            result.map(|e| e.segments.len()),
            Err(Failure::Budget {
                budget: BudgetName::Text,
                limit: MAX_TEXT_BYTES,
            })
        );
    }
}
