//! Code Climate issues. Only `location.lines` is emitted (docs/contract/positions.md): GitLab
//! Code Quality requires it, and the spec treats lines and positions as alternatives. The end
//! line is inclusive.
//!
//! A finding in a binary host sits on line 1 of the container, with the text form after its
//! message, and its fingerprint hashes the segment-local match, never a container position
//! (lint-report.md, Fingerprints).

use serde::Serialize;
use slopvac_model::{ColumnUnit, NoticeLevel, Report, Severity};

use crate::locate::DocIndex;
use crate::origin::{text_form, with_form};
use crate::{RenderError, Sources};

// The models below borrow from the report and serialize in declaration order. The output has
// always had alphabetically sorted keys, so each struct lists its fields in that order.

#[derive(Serialize)]
struct Issue<'a> {
    categories: [&'static str; 1],
    check_name: &'a str,
    description: String,
    fingerprint: String,
    location: Location<'a>,
    severity: Level,
    #[serde(rename = "type")]
    kind: &'static str,
}

#[derive(Serialize)]
struct Location<'a> {
    lines: Lines,
    path: &'a str,
}

#[derive(Serialize)]
struct Lines {
    begin: usize,
    end: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Level {
    Major,
    Minor,
    Info,
}

/// The spec wants a description on one line.
fn single_line(text: &str) -> String {
    text.split(['\r', '\n'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Matched text with each run of whitespace as one space and no space at either end, so a
/// fingerprint does not change with the line breaks an extractor writes.
fn normalized(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// FNV-1a, 64 bit. Stable across releases, unlike the standard hasher.
fn fingerprint(parts: &[&str]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for b in part.bytes().chain(std::iter::once(0)) {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

pub(crate) fn render(report: &Report, sources: &dyn Sources) -> Result<String, RenderError> {
    let mut issues = Vec::new();
    for document in &report.documents {
        let doc = DocIndex::new(document, sources, "codeclimate");
        for f in &document.findings {
            let severity = match f.severity() {
                Severity::Error => Level::Major,
                Severity::Warning => Level::Minor,
                Severity::Suggestion => Level::Info,
            };
            let path = document.path.as_str();
            let (lines, description, fingerprint) =
                if let (Some(origin), Some(form)) = (&f.origin(), text_form(path, f)) {
                    // A binary host: a file-level anchor on line 1 of the container, the text
                    // form after the message, and a fingerprint over the segment-local match
                    // (lint-report.md, Fingerprints).
                    let range = origin.range();
                    let matched = normalized(f.matched_text());
                    (
                        Lines { begin: 1, end: 1 },
                        single_line(&with_form(&single_line(f.message().as_str()), &form)),
                        fingerprint(&[
                            path,
                            f.rule_id().as_str(),
                            origin.locator().as_str(),
                            &range.start().to_string(),
                            &range.end().to_string(),
                            &matched,
                        ]),
                    )
                } else {
                    let at = doc.locate(f, ColumnUnit::CodePoint)?;
                    let lines_end = match f.extent().map(|e| e.span) {
                        Some(span) if !span.is_empty() => doc.last_included(span)?.line,
                        _ => at.start.line,
                    };
                    let key = format!("{}:{}", at.start.line, at.start.column);
                    (
                        Lines {
                            begin: at.start.line,
                            end: lines_end,
                        },
                        single_line(f.message().as_str()),
                        fingerprint(&[path, f.rule_id().as_str(), &key, f.message().as_str()]),
                    )
                };
            issues.push(Issue {
                categories: ["Style"],
                check_name: f.rule_id().as_str(),
                description,
                fingerprint,
                location: Location { lines, path },
                severity,
                kind: "issue",
            });
        }
    }
    // A root notice is one issue at the notice's level, `info` for an `info` notice, on line 1
    // of the file it names. The spec requires a file path, so a notice that names no file
    // has no place in Code Climate and is left out.
    for n in &report.notices {
        let Some(path) = n.path.as_deref() else {
            continue;
        };
        issues.push(Issue {
            categories: ["Style"],
            check_name: n.code.as_str(),
            description: single_line(n.message.as_str()),
            fingerprint: fingerprint(&[path, n.code.as_str(), n.message.as_str()]),
            location: Location {
                lines: Lines { begin: 1, end: 1 },
                path,
            },
            severity: match n.level {
                NoticeLevel::Info => Level::Info,
                NoticeLevel::Warning => Level::Minor,
            },
            kind: "issue",
        });
    }
    Ok(serde_json::to_string_pretty(&issues).map(slopvac_sanitize::json_document)?)
}

#[cfg(test)]
mod tests {
    use super::fingerprint;

    #[test]
    fn fingerprint_is_fnv1a_and_separates_parts() {
        assert_eq!(fingerprint(&[]), "cbf29ce484222325");
        assert_ne!(fingerprint(&["ab", "c"]), fingerprint(&["a", "bc"]));
    }
}
