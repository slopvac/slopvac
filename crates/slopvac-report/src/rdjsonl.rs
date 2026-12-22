//! reviewdog diagnostic format. Columns are UTF-8 bytes (reviewdog.proto).

use std::borrow::Cow;

use serde::Serialize;
use slopvac_model::{ColumnUnit, Finding, NoticeLevel, Report, Severity};

use crate::locate::{DocIndex, Pos};
use crate::origin::{text_form, with_form};
use crate::{RenderError, RenderOptions, Sources};

// The models below borrow from the report and serialize in declaration order. The output has
// always had alphabetically sorted keys, so each struct lists its fields in that order.

#[derive(Serialize)]
struct Diagnostic<'a> {
    code: Code<'a>,
    location: Location<'a>,
    message: Cow<'a, str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    original_output: Option<String>,
    severity: Level,
    source: Source,
    #[serde(skip_serializing_if = "Option::is_none")]
    suggestions: Option<Vec<Suggestion<'a>>>,
}

#[derive(Serialize)]
struct Code<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    value: &'a str,
}

#[derive(Serialize)]
struct Location<'a> {
    path: &'a str,
    range: Range,
}

/// The range of a finding: both ends, or the start line alone when it has no source range.
/// A root notice that names a file starts at line 1, column 1.
#[derive(Serialize)]
#[serde(untagged)]
enum Range {
    Span(Span),
    Line { start: Line },
    Point { start: Position },
}

#[derive(Serialize)]
struct Span {
    end: Position,
    start: Position,
}

#[derive(Serialize)]
struct Position {
    column: usize,
    line: usize,
}

#[derive(Serialize)]
struct Line {
    line: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "UPPERCASE")]
enum Level {
    Error,
    Warning,
    Info,
}

#[derive(Serialize)]
struct Source {
    name: &'static str,
}

#[derive(Serialize)]
struct Suggestion<'a> {
    range: Span,
    text: &'a str,
}

impl From<Pos> for Position {
    fn from(p: Pos) -> Self {
        Self {
            column: p.column,
            line: p.line,
        }
    }
}

/// Line 1, column 1: where a root notice that names a file sits, and the file-level anchor of
/// a binary-host finding.
const FILE_START: Position = Position { column: 1, line: 1 };

/// The range and suggestions of a finding in a text file.
fn placed<'a>(
    doc: &DocIndex<'_>,
    f: &'a Finding,
) -> Result<(Range, Option<Vec<Suggestion<'a>>>), RenderError> {
    let at = doc.locate(f, ColumnUnit::Utf8)?;
    // Without a source range the stored column counts code points, not bytes, so a
    // document-level finding carries the line only. The proto makes the column optional.
    let range = match at.end {
        Some(end) => Range::Span(Span {
            end: end.into(),
            start: at.start.into(),
        }),
        None => Range::Line {
            start: Line {
                line: at.start.line,
            },
        },
    };
    let suggestions = match &f.fix() {
        Some(fix) => {
            let mut suggestions = Vec::new();
            for edit in fix.edits() {
                let (s, e) = doc.locate_edit(edit.span, ColumnUnit::Utf8)?;
                suggestions.push(Suggestion {
                    range: Span {
                        end: e.into(),
                        start: s.into(),
                    },
                    text: &edit.text,
                });
            }
            Some(suggestions)
        }
        None => None,
    };
    Ok((range, suggestions))
}

pub(crate) fn render(
    report: &Report,
    sources: &dyn Sources,
    options: &RenderOptions,
) -> Result<String, RenderError> {
    let mut out = String::new();
    for document in &report.documents {
        let doc = DocIndex::new(document, sources, "rdjsonl");
        for f in &document.findings {
            let severity = match f.severity() {
                Severity::Error => Level::Error,
                Severity::Warning => Level::Warning,
                Severity::Suggestion => Level::Info,
            };
            // A binary host keeps the container path with a file-level anchor, and the text
            // form ends the message (positions.md, Binary hosts). It takes no suggestion.
            let (range, suggestions, message, original_output) =
                if let Some(form) = text_form(document.path.as_str(), f) {
                    (
                        Range::Point { start: FILE_START },
                        None,
                        Cow::Owned(with_form(f.message().as_str(), &form)),
                        Some(form),
                    )
                } else {
                    let (range, suggestions) = placed(&doc, f)?;
                    (
                        range,
                        suggestions,
                        Cow::Borrowed(f.message().as_str()),
                        None,
                    )
                };
            let diagnostic = Diagnostic {
                code: Code {
                    url: options.rule_page(f.rule_id(), f.category().as_str()),
                    value: f.rule_id().as_str(),
                },
                location: Location {
                    path: document.path.as_str(),
                    range,
                },
                message,
                original_output,
                severity,
                source: Source { name: "slopvac" },
                suggestions,
            };
            out.push_str(&serde_json::to_string(&diagnostic).map(slopvac_sanitize::json_document)?);
            out.push('\n');
        }
    }
    // A root notice that names a file is one diagnostic with its code at line 1, column 1 of
    // that file, at INFO for an `info` notice, so reviewdog filters it like any other
    // diagnostic on line 1. A notice that names no file has no place in rdjsonl.
    for n in &report.notices {
        let Some(path) = n.path.as_deref() else {
            continue;
        };
        let diagnostic = Diagnostic {
            code: Code {
                url: None,
                value: n.code.as_str(),
            },
            location: Location {
                path,
                range: Range::Point { start: FILE_START },
            },
            message: Cow::Borrowed(n.message.as_str()),
            original_output: None,
            severity: match n.level {
                NoticeLevel::Info => Level::Info,
                NoticeLevel::Warning => Level::Warning,
            },
            source: Source { name: "slopvac" },
            suggestions: None,
        };
        out.push_str(&serde_json::to_string(&diagnostic).map(slopvac_sanitize::json_document)?);
        out.push('\n');
    }
    Ok(out)
}
