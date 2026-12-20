//! `JUnit` XML. The schema has no line or column attribute, so the position goes in the
//! test case name (`<rule-id> <location>`) and at the start of its `system-out`.
//!
//! Failures follow the document gate. Each document has one `gate` test case that fails when
//! the gate failed, with the reasons as its message. Findings are separate test cases that
//! pass and carry the diagnostic as `system-out`, so a warning under the threshold never
//! fails a build.
//!
//! Root notices follow the documents in one `slopvac` suite of passing test cases.

use std::collections::HashMap;
use std::fmt::Write as _;

use slopvac_model::{Document, Notice, Report};

use crate::escape::{xml, xml_attr};
use crate::origin::text_form;
use crate::text::{notice_level_name, severity_word};

pub(crate) fn render(report: &Report) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let tests: usize = report
        .documents
        .iter()
        .map(|d| d.findings.len() + 1)
        .sum::<usize>()
        + report.notices.len();
    let failures = report
        .documents
        .iter()
        .filter(|d| !d.gate.is_passed())
        .count();
    // ast-grep-ignore: user-text-literal
    let _ = writeln!(
        out,
        "<testsuites name=\"slopvac\" tests=\"{tests}\" failures=\"{failures}\">"
    );
    for doc in &report.documents {
        suite(&mut out, doc);
    }
    notices(&mut out, &report.notices);
    out.push_str("</testsuites>\n");
    out
}

/// The root notices, as one `slopvac` suite with a passing test case for each notice, so a
/// notice never fails a build. The class name is the file the notice names, or `.` (the
/// project root) when it names none, and `system-out` carries the level, the code and the
/// message. The case name is the code and the ordinal of the notice among the notices with
/// that code and file, from 1, so two such notices make two cases.
fn notices(out: &mut String, notices: &[Notice]) {
    if notices.is_empty() {
        return;
    }
    // ast-grep-ignore: user-text-literal
    let _ = writeln!(
        out,
        "  <testsuite name=\"slopvac\" tests=\"{}\" failures=\"0\">",
        notices.len()
    );
    let mut seen: HashMap<(&str, &str), usize> = HashMap::new();
    for n in notices {
        let file = n.path.as_deref().unwrap_or(".");
        let ordinal = seen.entry((n.code.as_str(), file)).or_default();
        *ordinal += 1;
        // ast-grep-ignore: user-text-literal
        let _ = writeln!(
            out,
            "    <testcase classname=\"{}\" name=\"{} {ordinal}\"><system-out>{} {}: {}</system-out></testcase>",
            xml_attr(file),
            xml_attr(n.code.as_str()),
            notice_level_name(n.level),
            xml(n.code.as_str()),
            xml(n.message.as_str())
        );
    }
    out.push_str("  </testsuite>\n");
}

fn suite(out: &mut String, doc: &Document) {
    let path = xml_attr(doc.path.as_str());
    // ast-grep-ignore: user-text-literal
    let _ = writeln!(
        out,
        "  <testsuite name=\"{path}\" tests=\"{}\" failures=\"{}\">",
        doc.findings.len() + 1,
        usize::from(!doc.gate.is_passed())
    );
    for f in &doc.findings {
        // A binary host names its place by the text form (positions.md, Binary hosts).
        let at = text_form(doc.path.as_str(), f)
            .unwrap_or_else(|| format!("{}:{}", f.start().line(), f.start().column()));
        // ast-grep-ignore: user-text-literal
        let _ = write!(
            out,
            "    <testcase classname=\"{path}\" name=\"{} {}\">",
            xml_attr(f.rule_id().as_str()),
            xml_attr(&at)
        );
        let _ = write!(
            out,
            "<system-out>{} {} {}: {}</system-out>",
            xml(&at),
            severity_word(f.severity()),
            xml(f.rule_id().as_str()),
            xml(f.message().as_str())
        );
        out.push_str("</testcase>\n");
    }
    // ast-grep-ignore: user-text-literal
    let _ = write!(out, "    <testcase classname=\"{path}\" name=\"gate\">");
    if !doc.gate.is_passed() {
        let reasons = doc.gate.reasons().join("; ");
        // ast-grep-ignore: user-text-literal
        let _ = write!(
            out,
            "<failure type=\"gate\" message=\"{}\">{}</failure>",
            xml_attr(&reasons),
            xml(&reasons)
        );
    }
    out.push_str("</testcase>\n  </testsuite>\n");
}
