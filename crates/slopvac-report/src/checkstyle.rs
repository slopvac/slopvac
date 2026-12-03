//! Checkstyle XML: one `<file>` per document, one `<error>` per finding, then one `<file>` per
//! root notice that names a file.

use std::fmt::Write as _;

use slopvac_model::{Report, Severity};

use crate::escape::xml_attr as xml;
use crate::text::notice_level_name;

pub(crate) fn render(report: &Report) -> String {
    let mut out =
        String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<checkstyle version=\"8.0\">\n");
    for doc in &report.documents {
        // ast-grep-ignore: user-text-literal
        let _ = writeln!(out, "  <file name=\"{}\">", xml(doc.path.as_str()));
        for f in &doc.findings {
            let severity = match f.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
                Severity::Suggestion => "info",
            };
            // ast-grep-ignore: user-text-literal
            let _ = writeln!(
                out,
                "    <error line=\"{}\" column=\"{}\" severity=\"{severity}\" message=\"{}\" source=\"{}\"/>",
                f.start.line(),
                f.start.column(),
                xml(f.message.as_str()),
                xml(f.rule_id.as_str())
            );
        }
        out.push_str("  </file>\n");
    }
    // A root notice is an `<error>` at the notice's level, `info` for an `info` notice, with the
    // code as its source and no line. It sits in a `<file>` of its own, named for the file the
    // notice names. A `<file>` name is a path, so a notice that names no file is left out.
    for n in &report.notices {
        let Some(path) = n.path.as_deref() else {
            continue;
        };
        // ast-grep-ignore: user-text-literal
        let _ = writeln!(
            out,
            "  <file name=\"{}\">\n    <error severity=\"{}\" message=\"{}\" source=\"{}\"/>\n  </file>",
            xml(path),
            notice_level_name(n.level),
            xml(n.message.as_str()),
            xml(n.code.as_str())
        );
    }
    out.push_str("</checkstyle>\n");
    out
}
