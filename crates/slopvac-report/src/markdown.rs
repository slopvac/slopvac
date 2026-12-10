//! Markdown summary for pull request comments and job summaries.

use std::fmt::Write as _;

use slopvac_model::{Document, Report};

use crate::buffer::put;
use crate::messages::{Label, Line};
use crate::origin::text_form;
use crate::text::{notice_level_name, score_text, severity_word, verdict_word};

fn cell(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '|' | '\\' | '`' | '<' | '>' | '&' | '*' | '_' | '[' | ']' => {
                out.push('\\');
                out.push(c);
            }
            '\n' | '\r' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn render(report: &Report) -> String {
    let s = &report.summary;
    let mut out = format!("{}\n\n", Label::MarkdownTitle.as_static());
    let _ = writeln!(
        out,
        "{}\n",
        Line::MarkdownSummary {
            verdict: verdict_word(s.passed).to_owned(),
            documents: s.documents,
            findings: s.findings,
            errors: s.errors,
            warnings: s.warnings,
            suggestions: s.suggestions,
            score: score_text(s.score),
        }
    );
    if !report.notices.is_empty() {
        let _ = write!(out, "{}\n\n", Label::MarkdownNoticesHeading.as_static());
        for n in &report.notices {
            let _ = writeln!(
                out,
                "{}",
                Line::MarkdownNotice {
                    level: notice_level_name(n.level).to_owned(),
                    code: n.code.to_string(),
                    message: cell(n.message.as_str()),
                }
            );
        }
        out.push('\n');
    }
    for doc in &report.documents {
        document(&mut out, doc);
    }
    out
}

fn document(out: &mut String, doc: &Document) {
    let _ = writeln!(
        out,
        "{}\n",
        Line::MarkdownDocumentHeading {
            path: cell(doc.path.as_str()),
            verdict: verdict_word(doc.gate.is_passed()).to_owned(),
        }
    );
    let _ = writeln!(
        out,
        "{}\n",
        Line::MarkdownDocumentStats {
            score: score_text(doc.score),
            words: doc.words,
            findings: doc.total_findings,
        }
    );
    for reason in doc.gate.reasons() {
        let _ = writeln!(
            out,
            "{}",
            Line::MarkdownReason {
                reason: cell(reason)
            }
        );
    }
    for n in &doc.unchecked {
        let _ = writeln!(
            out,
            "{}",
            Line::MarkdownUnchecked {
                code: n.code.to_string(),
                message: cell(n.message.as_str()),
            }
        );
    }
    if !doc.gate.reasons().is_empty() || !doc.unchecked.is_empty() {
        out.push('\n');
    }
    if doc.findings.is_empty() {
        return;
    }
    let _ = writeln!(out, "{}", Label::MarkdownTableHeader.as_static());
    for f in &doc.findings {
        let severity = severity_word(f.severity()).to_owned();
        let rule = cell(f.rule_id().as_str());
        let message = cell(f.message().as_str());
        // A binary host names its place by the text form (positions.md, Binary hosts).
        let row = match text_form(doc.path.as_str(), f) {
            Some(form) => Line::MarkdownBinaryRow {
                location: cell(&form),
                severity,
                rule,
                message,
            },
            None => Line::MarkdownRow {
                line: f.start().line(),
                column: f.start().column(),
                severity,
                rule,
                message,
            },
        };
        put(out, format_args!("{row}\n"));
    }
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use super::cell;

    #[test]
    fn cells_cannot_break_the_table_or_inject_markup() {
        assert_eq!(
            cell("a|b\n`c` <x> [l](u)"),
            "a\\|b \\`c\\` \\<x\\> \\[l\\](u)"
        );
    }
}
