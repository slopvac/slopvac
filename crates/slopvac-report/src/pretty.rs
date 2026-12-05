//! The `pretty` format: the findings of each document under a header line, for a person at a
//! terminal.
//!
//! Each document opens with its path, finding count, verdict and score. A row per finding
//! follows, in report order: `line:column`, the severity word, the message and the rule ID.
//! Checks that did not run and gate reasons follow the rows, the run notices follow the last
//! document, and the totals line ends the output.
//!
//! On a terminal, or with colour on, the rows are a table laid out to the width in
//! [`RenderOptions`], and a long message wraps inside its column. Otherwise each row is its
//! cells joined by one space, with no padding and no line break inside a message
//! (policies.md, section 2.1). Colour comes from [`anstyle`] and only when the options turn it
//! on; the words carry every signal, so the output reads the same without it.

use anstyle::{AnsiColor, Effects, Style};
use comfy_table::presets::NOTHING;
use comfy_table::{ColumnConstraint, ContentArrangement, Table, Width};
use slopvac_model::{Document, Report, Severity};
use slopvac_sanitize::{line, rewrapped};

use crate::RenderOptions;
use crate::buffer::put;
use crate::messages::Line;
use crate::origin::text_form;
use crate::text::{notice_line, score_text, severity_word, verdict_word};

/// The path in a document header and the totals line.
const STRONG: Style = Style::new().effects(Effects::BOLD);
/// A finding's location and rule ID.
const DIM: Style = Style::new().fg_color(Some(anstyle::Color::Ansi(AnsiColor::BrightBlack)));
/// The word `error` and the verdict `FAIL`.
const ALARM: Style = Style::new()
    .fg_color(Some(anstyle::Color::Ansi(AnsiColor::Red)))
    .effects(Effects::BOLD);
/// The word `warning` and a check that did not run.
const CAUTION: Style = Style::new().fg_color(Some(anstyle::Color::Ansi(AnsiColor::Yellow)));
/// The word `suggestion` and a run notice.
const HINT: Style = Style::new().fg_color(Some(anstyle::Color::Ansi(AnsiColor::Cyan)));
/// The verdict `PASS`.
const GOOD: Style = Style::new().fg_color(Some(anstyle::Color::Ansi(AnsiColor::Green)));

/// Columns between the cells of a table row, and before the first cell.
const GAP: u16 = 2;
/// The fewest columns a wrapped message gets.
const MESSAGE_MIN: u16 = 20;

/// How this run paints and lays out text.
#[derive(Debug, Clone, Copy)]
struct Look {
    color: bool,
    table: bool,
    width: u16,
}

impl Look {
    const fn new(options: &RenderOptions) -> Self {
        Self {
            color: options.color(),
            // Padding is allowed on a terminal or with colour on (policies.md, section 2.1).
            table: options.terminal() || options.color(),
            width: options.width(),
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
}

const fn severity_style(severity: Severity) -> Style {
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
enum Noun {
    Document,
    Finding,
    Error,
    Warning,
    Suggestion,
}

/// `count` with its noun, singular for one.
fn counted(noun: Noun, count: usize) -> String {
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
    }
    .to_string()
}

pub(crate) fn render(report: &Report, options: &RenderOptions) -> String {
    let look = Look::new(options);
    let mut out = String::new();
    for doc in &report.documents {
        document(&mut out, doc, look);
    }
    for notice in &report.notices {
        put(
            &mut out,
            format_args!("{}\n", look.paint(HINT, &notice_line(notice))),
        );
    }
    let s = &report.summary;
    let summary = Line::PrettySummary {
        documents: counted(Noun::Document, s.documents),
        findings: counted(Noun::Finding, s.findings),
        errors: counted(Noun::Error, s.errors),
        warnings: counted(Noun::Warning, s.warnings),
        suggestions: counted(Noun::Suggestion, s.suggestions),
        score: score_text(s.score),
        verdict: look.paint(verdict_style(s.passed), verdict_word(s.passed)),
    };
    put(
        &mut out,
        format_args!("{}\n", look.paint(STRONG, &summary.to_string())),
    );
    out
}

/// The cells of one finding row, each sanitized and then painted.
struct Row {
    location: String,
    severity: String,
    message: String,
    rule: String,
}

fn rows(doc: &Document, look: Look) -> Vec<Row> {
    doc.findings
        .iter()
        .map(|f| {
            let location = match text_form(doc.path.as_str(), f) {
                Some(form) => line(&form),
                None => Line::PrettyLocation {
                    line: f.start.line(),
                    column: f.start.column(),
                }
                .to_string(),
            };
            Row {
                location: look.paint(DIM, &location),
                severity: look.paint(severity_style(f.severity), severity_word(f.severity)),
                message: line(f.message.as_str()),
                rule: look.paint(DIM, &line(f.rule_id.as_str())),
            }
        })
        .collect()
}

fn document(out: &mut String, doc: &Document, look: Look) {
    let path = line(doc.path.as_str());
    let passed = doc.gate.is_passed();
    let header = Line::PrettyDocument {
        path: look.paint(STRONG, &path),
        findings: counted(Noun::Finding, doc.total_findings),
        verdict: look.paint(verdict_style(passed), verdict_word(passed)),
        score: score_text(doc.score),
    };
    put(out, format_args!("{header}\n"));
    let rows = rows(doc, look);
    if look.table {
        table(out, rows, look.width);
    } else {
        for row in rows {
            let flat = Line::PrettyRow {
                location: row.location,
                severity: row.severity,
                message: row.message,
                rule: row.rule,
            };
            put(out, format_args!("{flat}\n"));
        }
    }
    for n in &doc.unchecked {
        let unchecked = Line::TextUnchecked {
            path: path.clone(),
            code: line(n.code.as_str()),
            message: line(n.message.as_str()),
        };
        put(
            out,
            format_args!("{}\n", look.paint(CAUTION, &unchecked.to_string())),
        );
    }
    for reason in doc.gate.reasons() {
        let reason = Line::TextReason {
            path: path.clone(),
            reason: line(reason),
        };
        put(out, format_args!("{reason}\n"));
    }
}

/// The rows as a borderless table `width` columns wide. The location, severity and rule
/// columns keep their width, and the message wraps inside the rest. A message column gets at
/// least [`MESSAGE_MIN`] columns, so on a very narrow terminal the row runs past the width
/// and the terminal wraps it.
///
/// The width is always set and terminal detection is off, so the table never asks the
/// terminal for its size or whether it is one: the caller decides both.
fn table(out: &mut String, rows: Vec<Row>, width: u16) {
    if rows.is_empty() {
        return;
    }
    let mut table = Table::new();
    table
        .load_style(NOTHING)
        .force_no_tty()
        .set_width(width)
        .set_content_arrangement(ContentArrangement::Dynamic);
    for row in rows {
        table.add_row([row.location, row.severity, row.message, row.rule]);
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
    // A wrap can start a line with a `::` from inside a message, so each laid-out line is
    // guarded again; the cells themselves are already escaped.
    for row in table.lines() {
        put(out, format_args!("{}\n", rewrapped(row.trim_end())));
    }
}
