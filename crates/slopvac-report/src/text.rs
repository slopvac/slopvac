//! Plain text output: `path:line:column severity rule-id message`.

use std::fmt::Write as _;

use slopvac_model::density_measured;
use slopvac_model::{
    CategoryScore, Density, Document, Notice, NoticeLevel, Report, Score, Severity,
};
use slopvac_sanitize::line;

use crate::HumanStyle;
use crate::buffer::put;
use crate::messages::{Label, Line};
use crate::origin::text_form;

pub(crate) const fn severity_word(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => Label::SeverityError,
        Severity::Warning => Label::SeverityWarning,
        Severity::Suggestion => Label::SeveritySuggestion,
    }
    .as_static()
}

/// The level of a notice as the JSON report spells it.
pub(crate) const fn notice_level_name(level: NoticeLevel) -> &'static str {
    match level {
        NoticeLevel::Info => "info",
        NoticeLevel::Warning => "warning",
    }
}

pub(crate) const fn verdict_word(passed: bool) -> &'static str {
    if passed { Label::Pass } else { Label::Fail }.as_static()
}

/// A score with one decimal, the way every format shows it.
pub(crate) fn score_text(score: Score) -> String {
    format!("{:.1}", f64::from(score))
}

pub(crate) fn notice_line(notice: &Notice) -> String {
    Line::TextNotice {
        code: line(notice.code.as_str()),
        message: line(notice.message.as_str()),
    }
    .to_string()
}

/// The categories of `doc`, sorted by name, zero rows included. A format that lists them
/// prints the table after the document's findings and notices.
pub(crate) fn sorted_categories(doc: &Document) -> Vec<&CategoryScore> {
    let mut rows: Vec<&CategoryScore> = doc.categories.iter().collect();
    rows.sort_by(|a, b| a.category.as_str().cmp(b.category.as_str()));
    rows
}

/// A density with two decimals, the way the category table shows it, or `-` for a document
/// too short to measure one.
pub(crate) fn density_text(density: Density, words: usize) -> String {
    if density_measured(words) {
        Line::Density {
            value: format!("{:.2}", density.get()),
        }
        .to_string()
    } else {
        Label::DensityUnmeasured.as_static().to_owned()
    }
}

pub(crate) fn render(report: &Report, style: HumanStyle) -> String {
    let mut out = String::new();
    for doc in &report.documents {
        document(&mut out, doc, style.verbose());
    }
    for notice in &report.notices {
        let _ = writeln!(out, "{}", notice_line(notice));
    }
    let s = &report.summary;
    let _ = writeln!(
        out,
        "{}",
        Line::TextSummary {
            documents: s.documents,
            findings: s.findings,
            errors: s.errors,
            warnings: s.warnings,
            suggestions: s.suggestions,
            score: score_text(s.score),
            verdict: verdict_word(s.passed).to_owned(),
        }
    );
    out
}

fn document(out: &mut String, doc: &Document, verbose: bool) {
    let path = line(doc.path.as_str());
    for f in &doc.findings {
        let severity = severity_word(f.severity()).to_owned();
        let rule = line(f.rule_id().as_str());
        let message = line(f.message().as_str());
        let finding = match text_form(doc.path.as_str(), f) {
            Some(form) => Line::TextBinaryFinding {
                location: line(&form),
                severity,
                rule,
                message,
            },
            None => Line::TextFinding {
                path: path.clone(),
                line: f.start().line(),
                column: f.start().column(),
                severity,
                rule,
                message,
            },
        };
        put(out, format_args!("{finding}\n"));
    }
    for n in &doc.unchecked {
        let _ = writeln!(
            out,
            "{}",
            Line::TextUnchecked {
                path: path.clone(),
                code: line(n.code.as_str()),
                message: line(n.message.as_str()),
            }
        );
    }
    if verbose {
        for c in sorted_categories(doc) {
            let row = Line::TextCategory {
                path: path.clone(),
                category: line(c.category.as_str()),
                findings: c.findings,
                errors: c.errors,
                warnings: c.warnings,
                density: density_text(c.per_100_words, doc.words),
                score: score_text(c.score),
            };
            put(out, format_args!("{row}\n"));
        }
    }
    let _ = writeln!(
        out,
        "{}",
        Line::TextDocument {
            path: path.clone(),
            verdict: verdict_word(doc.gate.is_passed()).to_owned(),
            score: score_text(doc.score),
        }
    );
    for reason in doc.gate.reasons() {
        let _ = writeln!(
            out,
            "{}",
            Line::TextReason {
                path: path.clone(),
                reason: line(reason),
            }
        );
    }
}
