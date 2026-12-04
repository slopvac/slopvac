//! GitHub Actions workflow-command annotations.

use std::fmt::Write as _;

use slopvac_model::{NoticeLevel, Report, Severity};

use slopvac_sanitize::{workflow_data, workflow_property};

use crate::origin::{text_form, with_form};

pub(crate) fn render(report: &Report) -> String {
    let mut out = String::new();
    for doc in &report.documents {
        for f in &doc.findings {
            let level = match f.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
                Severity::Suggestion => "notice",
            };
            // A binary host: a file-level anchor at line 1 of the container, and the text
            // form ends the message, as in rdjsonl (positions.md, Binary hosts).
            let (position, message) = match text_form(doc.path.as_str(), f) {
                Some(form) => ("line=1".to_owned(), with_form(f.message.as_str(), &form)),
                None => (
                    format!("line={},col={}", f.start.line(), f.start.column()),
                    f.message.as_str().to_owned(),
                ),
            };
            let _ = writeln!(
                out,
                "::{level} file={},{position},title={}::{}",
                workflow_property(doc.path.as_str()),
                workflow_property(f.rule_id.as_str()),
                workflow_data(&message)
            );
        }
    }
    // A root `extract-unsupported` notice is one `notice` annotation on line 1 of the file it
    // names, at `warning` for a `warning` notice.
    for n in &report.notices {
        let Some(path) = n.path.as_deref() else {
            continue;
        };
        if n.code.as_str() != "extract-unsupported" {
            continue;
        }
        let level = match n.level {
            NoticeLevel::Info => "notice",
            NoticeLevel::Warning => "warning",
        };
        let _ = writeln!(
            out,
            "::{level} file={},line=1,title={}::{}",
            workflow_property(path),
            workflow_property(n.code.as_str()),
            workflow_data(n.message.as_str())
        );
    }
    out
}
