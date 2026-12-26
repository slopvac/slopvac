//! The `pretty` format: the findings of each document under a header line, for a person at a
//! terminal.
//!
//! Each document opens with its path, finding count, verdict and score. A row per finding
//! follows, in report order: `line:column`, the severity word, the message and the rule ID.
//! Checks that did not run and gate reasons follow the rows, the run notices follow the last
//! document, and the totals line ends the output.
//!
//! On a terminal, or with colour on, the output is laid out to the width in [`HumanStyle`]
//! when that width is at least [`LAYOUT_MIN`] columns: the rows are a table and a long
//! message wraps inside its column. When the other columns
//! leave the message too little room, each finding stacks instead. Every other
//! line wraps to the width too. Otherwise each row is its cells joined by one space, with no
//! padding and no line break inside a message (policies.md, section 2.1). Colour comes from
//! [`anstyle`] and only when the style turns it on; the words carry every signal, so the
//! output reads the same without it.

use anstyle::{AnsiColor, Effects, Style};
use comfy_table::presets::NOTHING;
use comfy_table::{ColumnConstraint, ContentArrangement, Table, Width};
use slopvac_model::{Document, Finding, Report, Severity};
use slopvac_sanitize::{line, rewrapped};
use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};

use crate::HumanStyle;
use crate::buffer::put;
use crate::messages::Line;
use crate::origin::text_form;
use crate::text::{
    density_text, notice_line, score_text, severity_word, sorted_categories, verdict_word,
};

/// The path in a document header and the totals line.
pub(crate) const STRONG: Style = Style::new().effects(Effects::BOLD);
/// A finding's location and rule ID.
pub(crate) const DIM: Style =
    Style::new().fg_color(Some(anstyle::Color::Ansi(AnsiColor::BrightBlack)));
/// The word `error` and the verdict `FAIL`.
pub(crate) const ALARM: Style = Style::new()
    .fg_color(Some(anstyle::Color::Ansi(AnsiColor::Red)))
    .effects(Effects::BOLD);
/// The word `warning` and a check that did not run.
pub(crate) const CAUTION: Style =
    Style::new().fg_color(Some(anstyle::Color::Ansi(AnsiColor::Yellow)));
/// The word `suggestion` and a run notice.
pub(crate) const HINT: Style = Style::new().fg_color(Some(anstyle::Color::Ansi(AnsiColor::Cyan)));
/// The verdict `PASS`.
pub(crate) const GOOD: Style = Style::new().fg_color(Some(anstyle::Color::Ansi(AnsiColor::Green)));

/// Columns between the cells of a table row, and before the first cell.
const GAP: u16 = 2;
/// The narrowest width the output is laid out to. A narrower one gets the unpadded form, as
/// off a terminal, because an indented line may have no room for one wide character.
pub(crate) const LAYOUT_MIN: u16 = 20;
/// The columns that [`slopvac_sanitize::rewrapped`] adds to a piece that starts with `::`:
/// `\u{3a}:` for `::`.
const COMMAND_ESCAPE: usize = 5;
/// The fewest columns a wrapped message gets.
const MESSAGE_MIN: u16 = 20;
/// Columns before the message and the rule ID of a stacked finding.
const STACK_INDENT: u16 = 4;
/// The widest line that a cell of a fixed-width column (the location and the rule ID) hands the
/// table. A longer line breaks at a word, because the table counts column widths in 16 bits.
const HARD_LINE: usize = 4096;
/// The widest column the message gets, in columns. The table adds the widths of its four columns
/// in 16 bits, so this leaves room for two fixed columns of [`HARD_LINE`] and their gaps under
/// 65 535. A word wider than the column splits; a narrower one stays whole.
const COLUMN_MAX: usize = 65_535 - 2 * HARD_LINE - 64;

/// How this run paints and lays out text.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Look {
    pub(crate) color: bool,
    pub(crate) table: bool,
    pub(crate) width: u16,
    pub(crate) verbose: bool,
}

impl Look {
    pub(crate) const fn new(style: HumanStyle) -> Self {
        Self {
            color: style.color(),
            // Padding is allowed on a terminal or with colour on (policies.md, section 2.1),
            // and only a width of at least `LAYOUT_MIN` gets it.
            table: (style.terminal() || style.color()) && style.width() >= LAYOUT_MIN,
            width: style.width(),
            verbose: style.verbose(),
        }
    }

    /// `text`, already sanitized, in `style` when colour is on.
    fn paint(self, style: Style, text: &str) -> String {
        if self.color {
            format!("{style}{text}{style:#}")
        } else {
            text.to_owned()
        }
    }

    /// `text`, already sanitized, made ready by [`fit`] for a line `indent` columns in, when
    /// the output is laid out. Unchanged otherwise.
    pub(crate) fn fit(self, text: &str, indent: u16) -> String {
        if self.table {
            fit(text, usize::from(self.width.saturating_sub(indent)))
        } else {
            text.to_owned()
        }
    }

    /// One line of `text`, already fitted, `indent` columns in and wrapped to the width when
    /// the output is laid out, and as it is otherwise. With a `style`, each line that results
    /// is painted in it; without one, `text` comes painted.
    pub(crate) fn block(self, out: &mut String, text: &str, indent: u16, style: Option<Style>) {
        let paint = |line: &str| match style {
            Some(style) => self.paint(style, line),
            None => line.to_owned(),
        };
        if !self.table {
            put(out, format_args!("{}\n", paint(text)));
            return;
        }
        let mut table = Table::new();
        table
            .load_style(NOTHING)
            .force_no_tty()
            .set_width(self.width)
            .set_content_arrangement(ContentArrangement::Dynamic)
            .add_row([text]);
        for column in table.column_iter_mut() {
            column.set_padding((indent, 0));
        }
        for laid in table.lines() {
            let laid = rewrapped(laid.trim_end());
            let words = laid.trim_start();
            let lead = &laid[..laid.len() - words.len()];
            put(out, format_args!("{lead}{}\n", paint(words)));
        }
    }
}

pub(crate) const fn severity_style(severity: Severity) -> Style {
    match severity {
        Severity::Error => ALARM,
        Severity::Warning => CAUTION,
        Severity::Suggestion => HINT,
    }
}

const fn verdict_style(passed: bool) -> Style {
    if passed { GOOD } else { ALARM }
}

/// What a count counts, for the counted phrases of the registry.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Noun {
    Document,
    Finding,
    Error,
    Warning,
    Suggestion,
    Notice,
    Word,
}

/// `count` with its noun, singular for one.
pub(crate) fn counted(noun: Noun, count: usize) -> String {
    let one = count == 1;
    match (noun, one) {
        (Noun::Document, true) => Line::PrettyDocumentsOne { count },
        (Noun::Document, false) => Line::PrettyDocumentsOther { count },
        (Noun::Finding, true) => Line::PrettyFindingsOne { count },
        (Noun::Finding, false) => Line::PrettyFindingsOther { count },
        (Noun::Error, true) => Line::PrettyErrorsOne { count },
        (Noun::Error, false) => Line::PrettyErrorsOther { count },
        (Noun::Warning, true) => Line::PrettyWarningsOne { count },
        (Noun::Warning, false) => Line::PrettyWarningsOther { count },
        (Noun::Suggestion, true) => Line::PrettySuggestionsOne { count },
        (Noun::Suggestion, false) => Line::PrettySuggestionsOther { count },
        (Noun::Notice, true) => Line::PrettyNoticesOne { count },
        (Noun::Notice, false) => Line::PrettyNoticesOther { count },
        (Noun::Word, true) => Line::PrettyWordsOne { count },
        (Noun::Word, false) => Line::PrettyWordsOther { count },
    }
    .to_string()
}

pub(crate) fn render(report: &Report, style: HumanStyle) -> String {
    render_by(report, style, &mut |out, doc, look| {
        finding_rows(out, doc, doc.findings.iter(), look);
    })
}

/// What lays out the findings of one document under its header: the output, the document and
/// how this run paints and lays out text.
pub(crate) type Body<'a> = dyn FnMut(&mut String, &Document, Look) + 'a;

/// The `pretty` layout, with `body` laying out the findings of each document. The header, the
/// checks that did not run, the gate reasons, the notices and the totals line are the same
/// for every body.
pub(crate) fn render_by(report: &Report, style: HumanStyle, body: &mut Body<'_>) -> String {
    let look = Look::new(style);
    let mut out = String::new();
    totals(&mut out, report, look);
    for doc in &report.documents {
        document(&mut out, doc, look, body);
    }
    for notice in &report.notices {
        let notice = look.fit(&notice_line(notice), 0);
        look.block(&mut out, &notice, 0, Some(HINT));
    }
    out
}

/// The run's lead: the verdict and the counts of the run, then its score and density. Every
/// notice counts, the ones of a document and the ones of the run, whatever its level.
fn totals(out: &mut String, report: &Report, look: Look) {
    let s = &report.summary;
    let notices = report.notices.len()
        + report
            .documents
            .iter()
            .map(|d| d.unchecked.len())
            .sum::<usize>();
    let summary = Line::PrettySummary {
        verdict: look.paint(verdict_style(s.passed), verdict_word(s.passed)),
        documents: counted(Noun::Document, s.documents),
        errors: counted(Noun::Error, s.errors),
        warnings: counted(Noun::Warning, s.warnings),
        suggestions: counted(Noun::Suggestion, s.suggestions),
        notices: counted(Noun::Notice, notices),
        words: counted(Noun::Word, s.words),
    };
    look.block(out, &look.paint(STRONG, &summary.to_string()), 0, None);
    let score = Line::PrettyScore {
        score: score_text(s.score),
        density: density_text(s.per_100_words, s.words),
    };
    look.block(out, &score.to_string(), 2, None);
}

/// The cells of one finding row, each sanitized and not yet painted.
struct Row {
    location: String,
    severity: Severity,
    message: String,
    rule: String,
}

fn rows<'a>(doc: &Document, findings: impl Iterator<Item = &'a Finding>) -> Vec<Row> {
    findings
        .map(|f| {
            let location = match text_form(doc.path.as_str(), f) {
                Some(form) => line(&form),
                None => Line::PrettyLocation {
                    line: f.start().line(),
                    column: f.start().column(),
                }
                .to_string(),
            };
            Row {
                location,
                severity: f.severity(),
                message: line(f.message().as_str()),
                rule: line(f.rule_id().as_str()),
            }
        })
        .collect()
}

fn document(out: &mut String, doc: &Document, look: Look, body: &mut Body<'_>) {
    let path = line(doc.path.as_str());
    let passed = doc.gate.is_passed();
    let header = Line::PrettyDocument {
        verdict: look.paint(verdict_style(passed), verdict_word(passed)),
        path: look.paint(STRONG, &look.fit(&path, 0)),
        errors: counted(Noun::Error, doc.errors),
        warnings: counted(Noun::Warning, doc.warnings),
        suggestions: counted(Noun::Suggestion, doc.suggestions),
        notices: counted(Noun::Notice, doc.unchecked.len()),
        words: counted(Noun::Word, doc.words),
    };
    look.block(out, &header.to_string(), 0, None);
    let score = Line::PrettyScore {
        score: score_text(doc.score),
        density: density_text(doc.per_100_words, doc.words),
    };
    look.block(out, &score.to_string(), 2, None);
    body(out, doc, look);
    for n in &doc.unchecked {
        let unchecked = Line::TextUnchecked {
            path: path.clone(),
            code: line(n.code.as_str()),
            message: line(n.message.as_str()),
        };
        let unchecked = look.fit(&unchecked.to_string(), 0);
        look.block(out, &unchecked, 0, Some(CAUTION));
    }
    if look.verbose {
        for c in sorted_categories(doc) {
            let row = Line::PrettyCategory {
                category: line(c.category.as_str()),
                findings: counted(Noun::Finding, c.findings),
                errors: counted(Noun::Error, c.errors),
                warnings: counted(Noun::Warning, c.warnings),
                density: density_text(c.per_100_words, doc.words),
                score: score_text(c.score),
            };
            look.block(out, &look.fit(&row.to_string(), 0), 0, Some(HINT));
        }
    }
    for reason in doc.gate.reasons() {
        let reason = Line::TextReason {
            path: path.clone(),
            reason: line(reason),
        };
        look.block(out, &look.fit(&reason.to_string(), 0), 0, None);
    }
}

/// The `pretty` rows of `findings`, which belong to `doc`: a table, or stacked findings, or
/// single-space rows, by `look`.
pub(crate) fn finding_rows<'a>(
    out: &mut String,
    doc: &Document,
    findings: impl Iterator<Item = &'a Finding>,
    look: Look,
) {
    let rows = rows(doc, findings);
    if look.table {
        self::findings(out, rows, look);
    } else {
        for row in rows {
            let flat = Line::PrettyRow {
                location: look.paint(DIM, &row.location),
                severity: look.paint(severity_style(row.severity), severity_word(row.severity)),
                message: row.message,
                rule: look.paint(DIM, &row.rule),
            };
            put(out, format_args!("{flat}\n"));
        }
    }
}

/// The finding rows of a document laid out to the width: a table when the location, severity
/// and rule columns leave the message at least [`MESSAGE_MIN`] columns, and otherwise each
/// finding stacked.
fn findings(out: &mut String, rows: Vec<Row>, look: Look) {
    // Any word of a table cell can start a line, so each cell is fitted before it is
    // measured.
    let rows: Vec<Row> = rows
        .into_iter()
        .map(|row| Row {
            location: fit(&row.location, HARD_LINE),
            rule: fit(&row.rule, HARD_LINE),
            ..row
        })
        .collect();
    let widest = |cell: fn(&Row) -> &str| rows.iter().map(|r| cell(r).width()).max();
    let (Some(location), Some(severity), Some(rule)) = (
        widest(|r| &r.location),
        widest(|r| severity_word(r.severity)),
        widest(|r| &r.rule),
    ) else {
        return;
    };
    // Each of the four columns has `GAP` columns after it, and the first has `GAP` before.
    let fixed = location + severity + rule + 5 * usize::from(GAP);
    match usize::from(look.width).checked_sub(fixed) {
        Some(room) if room >= usize::from(MESSAGE_MIN) => table(out, rows, look, room),
        _ => stacked(out, rows, look),
    }
}

/// The rows as a borderless table [`Look::width`] columns wide, with at most `room` columns
/// for the message. The location, severity and rule columns keep their width, and the
/// message wraps inside the rest.
///
/// The width is always set and terminal detection is off, so the table never asks the
/// terminal for its size or whether it is one: the caller decides both.
fn table(out: &mut String, rows: Vec<Row>, look: Look, room: usize) {
    let mut table = Table::new();
    table
        .load_style(NOTHING)
        .force_no_tty()
        .set_width(look.width)
        .set_content_arrangement(ContentArrangement::Dynamic);
    for row in rows {
        table.add_row([
            look.paint(DIM, &row.location),
            look.paint(severity_style(row.severity), severity_word(row.severity)),
            fit(&row.message, room),
            look.paint(DIM, &row.rule),
        ]);
    }
    table.set_constraints([
        ColumnConstraint::ContentWidth,
        ColumnConstraint::ContentWidth,
        ColumnConstraint::LowerBoundary(Width::Fixed(MESSAGE_MIN)),
        ColumnConstraint::ContentWidth,
    ]);
    for (index, column) in table.column_iter_mut().enumerate() {
        let left = if index == 0 { GAP } else { 0 };
        column.set_padding((left, GAP));
    }
    lines(out, &table);
}

/// Each finding stacked: the location and severity, then the message, then the
/// rule ID, each wrapped to the width. A finding still reads in the order of a table row.
fn stacked(out: &mut String, rows: Vec<Row>, look: Look) {
    for row in rows {
        let head = Line::PrettyStacked {
            location: look.paint(DIM, &look.fit(&row.location, GAP)),
            severity: look.paint(severity_style(row.severity), severity_word(row.severity)),
        };
        look.block(out, &head.to_string(), GAP, None);
        let message = look.fit(&row.message, STACK_INDENT);
        look.block(out, &message, STACK_INDENT, None);
        let rule = look.fit(&row.rule, STACK_INDENT);
        look.block(out, &rule, STACK_INDENT, Some(DIM));
    }
}

/// The laid-out lines of `table`, each guarded again and without trailing padding.
fn lines(out: &mut String, table: &Table) {
    // A wrap can start a line with a `::` from inside a value, so each laid-out line is
    // guarded again; the cells themselves are already escaped.
    for row in table.lines() {
        put(out, format_args!("{}\n", rewrapped(row.trim_end())));
    }
}

/// `text`, already sanitized, made ready for a table column `limit` columns wide, in work
/// linear in its length.
///
/// - Each word, and each piece of a split word, gets the escape that
///   [`slopvac_sanitize::rewrapped`] gives a line start, so a word that the table moves to the
///   start of a line starts no workflow command, and the escape counts in the column widths.
///   The guard after the layout applies the same function, so the two cannot disagree.
/// - Each word counts as a whole string, as the table measures it. Only a word wider than
///   `limit` breaks, into pieces of at most `limit` columns joined by a space, so the table
///   never splits a word itself. Its own split copies the rest of the word for each line,
///   which takes time in the square of the word's length.
/// - A line breaks at a word before it passes `limit` columns, or [`HARD_LINE`] when `limit` is
///   narrower, so a column wider than [`HARD_LINE`] keeps a word of that width whole.
fn fit(text: &str, limit: usize) -> String {
    let limit = limit.clamp(1, COLUMN_MAX);
    let cap = limit.max(HARD_LINE);
    let mut out = String::with_capacity(text.len() + text.len() / limit + 8);
    // Columns since the last line break.
    let mut line = 0;
    let mut place = |out: &mut String, unit: &str, width: usize, first: bool| {
        if !first {
            separate(out, &mut line, width, cap);
        }
        out.push_str(unit);
        line += width;
    };
    for (index, word) in text.split(' ').enumerate() {
        let whole = rewrapped(word);
        let width = whole.width();
        if width <= limit {
            place(&mut out, &whole, width, index == 0);
            continue;
        }
        let mut rest = word;
        let mut first = index == 0;
        while !rest.is_empty() {
            let (unit, width, taken) = piece(rest, limit);
            place(&mut out, &unit, width, first);
            first = false;
            rest = &rest[taken..];
        }
    }
    out
}

/// The first piece of `rest`, a part of a word wider than `limit`: the piece escaped as a
/// line start, its width as a string, and the bytes of `rest` it takes.
///
/// The piece is the longest start of `rest` whose characters, one by one, fit `limit`
/// columns less the columns that the escape of a line start adds. That escape is
/// known before the walk: a piece that starts with `::` gets [`COMMAND_ESCAPE`] more columns.
/// Counting it first keeps the piece from being cut again, which would copy the whole piece
/// for each probe. A string can still be wider than its characters when some other part
/// of it needs an escape; halving shortens such a piece until it fits. A piece holds at
/// least one character.
fn piece(rest: &str, limit: usize) -> (String, usize, usize) {
    let budget = if rest.starts_with("::") {
        limit.saturating_sub(COMMAND_ESCAPE).max(1)
    } else {
        limit
    };
    let mut end = 0;
    let mut columns = 0;
    for (at, c) in rest.char_indices() {
        let width = c.width().unwrap_or(0);
        if at > 0 && columns + width > budget {
            break;
        }
        columns += width;
        end = at + c.len_utf8();
    }
    let measure = |end: usize| {
        let unit = rewrapped(&rest[..end]);
        let width = unit.width();
        (unit, width, end)
    };
    let candidate = measure(end);
    if candidate.1 <= limit {
        return candidate;
    }
    let ends: Vec<usize> = rest[..end]
        .char_indices()
        .map(|(at, c)| at + c.len_utf8())
        .collect();
    // The search keeps `ends[low]` even when it does not fit, so each piece holds a
    // character. `ends[high]` does not fit.
    let (mut low, mut high) = (0, ends.len() - 1);
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if measure(ends[middle]).1 <= limit {
            low = middle;
        } else {
            high = middle;
        }
    }
    measure(ends[low])
}

/// A space before the next word or piece, `next` columns wide, or a line break when the line
/// would pass `cap` columns.
fn separate(out: &mut String, line: &mut usize, next: usize, cap: usize) {
    if *line + 1 + next > cap {
        out.push('\n');
        *line = 0;
    } else {
        out.push(' ');
        *line += 1;
    }
}
