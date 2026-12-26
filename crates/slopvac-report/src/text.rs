//! Plain text output: the lead of the run and of each document, then `path:line:column severity rule-id message` per finding.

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
use crate::pretty::{Noun, counted};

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
    lead(&mut out, report);
    for doc in &report.documents {
        document(&mut out, doc, style.verbose());
    }
    for notice in &report.notices {
        let _ = writeln!(out, "{}", notice_line(notice));
    }
    out
}

/// The run's lead: the verdict and the counts of the run, then its score and density. Every
/// notice counts, the ones of a document and the ones of the run, whatever its level.
fn lead(out: &mut String, report: &Report) {
    let s = &report.summary;
    let notices = report.notices.len()
        + report
            .documents
            .iter()
            .map(|d| d.unchecked.len())
            .sum::<usize>();
    let _ = writeln!(
        out,
        "{}",
        Line::TextSummary {
            verdict: verdict_word(s.passed).to_owned(),
            documents: counted(Noun::Document, s.documents),
            errors: counted(Noun::Error, s.errors),
            warnings: counted(Noun::Warning, s.warnings),
            suggestions: counted(Noun::Suggestion, s.suggestions),
            notices: counted(Noun::Notice, notices),
            words: counted(Noun::Word, s.words),
        }
    );
    let gated: f64 = report.documents.iter().map(|d| d.gated_weight).sum();
    let budget = run_budget(report).and_then(|b| budget_percent(gated, s.words, b));
    let second = match budget {
        Some(percent) => Line::TextBudget { percent },
        None => Line::PrettyScore {
            score: score_text(s.score),
            density: density_text(s.per_100_words, s.words),
        },
    };
    let _ = writeln!(out, "{second}");
}

/// The warning budget of the run: the one budget every document had, if they all had the
/// same one.
fn run_budget(report: &Report) -> Option<f64> {
    let mut budgets = report.documents.iter().map(|d| d.warning_budget);
    let first = budgets.next()??;
    budgets.all(|b| b == Some(first)).then_some(first)
}

/// The gated density of `gated`, the weighted count the warning budget gates, over `words`, as
/// a whole percent of `budget`, rounded to the nearest: the ratio the gate compares with the
/// budget, unrounded until here. None when the text is too short to measure a density or the
/// budget is zero, so the line shows the score.
fn budget_percent(gated: f64, words: usize, budget: f64) -> Option<u64> {
    if !density_measured(words) || budget <= 0.0 {
        return None;
    }
    #[allow(clippy::cast_precision_loss, reason = "a word count far below 2^52")]
    let density = gated / words as f64 * 100.0;
    let percent = (density / budget * 100.0).round();
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a non-negative density over a positive budget, rounded to a whole number"
    )]
    Some(percent as u64)
}

fn document(out: &mut String, doc: &Document, verbose: bool) {
    let path = line(doc.path.as_str());
    let _ = writeln!(
        out,
        "{}",
        Line::TextDocument {
            path: path.clone(),
            verdict: verdict_word(doc.gate.is_passed()).to_owned(),
            errors: counted(Noun::Error, doc.errors),
            warnings: counted(Noun::Warning, doc.warnings),
            suggestions: counted(Noun::Suggestion, doc.suggestions),
            notices: counted(Noun::Notice, doc.unchecked.len()),
            words: counted(Noun::Word, doc.words),
        }
    );
    let second = match doc
        .warning_budget
        .and_then(|b| budget_percent(doc.gated_weight, doc.words, b))
    {
        Some(percent) => Line::TextDocumentBudget {
            path: path.clone(),
            percent,
        },
        None => Line::TextDocumentScore {
            path: path.clone(),
            score: score_text(doc.score),
            density: density_text(doc.per_100_words, doc.words),
        },
    };
    let _ = writeln!(out, "{second}");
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
