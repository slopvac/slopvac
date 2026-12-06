//! The `full` format quotes each finding's line under a caret, and falls back to the `pretty`
//! row where there is nothing to quote.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::collections::HashMap;

use serde_json::{Value, json};
use slopvac_model::Report;
use slopvac_report::{Format, HumanStyle, NoSources, RenderOptions, render_human};
use unicode_width::UnicodeWidthStr;

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../schemas/v3/conformance/lint-report/valid/multi-document.json"
);

const PATH: &str = "notes.md";

/// A report of one document holding `findings`, with the notices and unchecked rules of the
/// fixture kept when `keep_extras` is set.
fn report_of(findings: Value, keep_extras: bool) -> Report {
    let mut base: Value = serde_json::from_str(&std::fs::read_to_string(FIXTURE).unwrap()).unwrap();
    let mut doc = base["documents"][0].clone();
    doc["path"] = json!(PATH);
    doc["total_findings"] = json!(findings.as_array().unwrap().len());
    doc["findings"] = findings;
    doc["gate"] = json!({"passed": true, "reasons": []});
    if keep_extras {
        doc["unchecked"] = json!([{
            "code": "vale-not-found",
            "level": "warning",
            "message": "Vale is not installed, so the Vale-backed rules did not run.",
            "path": PATH
        }]);
    } else {
        doc["unchecked"] = json!([]);
        base["notices"] = json!([]);
    }
    base["documents"] = json!([doc]);
    serde_json::from_value(base).unwrap()
}

/// A finding over `text[start..end]`, which sits on line 1 at `column`.
fn finding(start: usize, end: usize, column: usize) -> Value {
    json!({
        "rule_id": "core:prose-inflation.slop-lexicon",
        "plugin": "core",
        "category": "prose-inflation",
        "severity": "warning",
        "message": "Replace the word.",
        "span": {"start": start, "end": end},
        "line": 1,
        "column": column,
        "end_line": 1,
        "end_column": column + (end - start),
        "contexts": ["prose"],
        "ai_signal": "weak",
        "matched_text": "x"
    })
}

fn style(color: bool) -> HumanStyle {
    HumanStyle::default()
        .with_color(color)
        .with_terminal(true)
        .with_width(120)
}

fn full(report: &Report, text: Option<&str>, color: bool) -> String {
    let out = match text {
        Some(text) => render_human(
            Format::Full,
            report,
            &HashMap::from([(PATH.to_owned(), text.to_owned())]),
            &RenderOptions::default(),
            style(color),
        ),
        None => render_human(
            Format::Full,
            report,
            &NoSources,
            &RenderOptions::default(),
            style(color),
        ),
    };
    out.unwrap()
}

/// The display column of the first `needle` in `line`, in terminal columns.
fn column_of(line: &str, needle: &str) -> usize {
    line[..line.find(needle).unwrap()].width()
}

/// The caret sits under `target`, whatever comes before it on the line.
#[rstest::rstest]
#[case::escape("a\u{1b}[31mb target tail")]
#[case::tab("a\tb\t target tail")]
#[case::command_guard("##[error]x ##[group]y target tail")]
#[case::multibyte("héllo 😀 wörld çé target tail")]
#[case::all("\u{1b}[1m\t##[x] héé 😀 target tail")]
fn the_caret_stays_under_the_span(#[case] text: &str, #[values(false, true)] color: bool) {
    let start = text.find("target").unwrap();
    let column = text[..start].chars().count() + 1;
    let report = report_of(json!([finding(start, start + 6, column)]), false);

    let out = full(&report, Some(text), color);

    assert!(
        !out.chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\u{1b}')),
        "{out:?}"
    );
    assert!(color || !out.contains('\u{1b}'), "{out:?}");
    let plain = if color { strip(&out) } else { out.clone() };
    let lines: Vec<&str> = plain.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.contains(" | ") && l.contains("target"))
        .unwrap_or_else(|| panic!("no source line in\n{plain}"));
    let caret = lines[at + 1];
    assert_eq!(
        caret.find('^').map(|i| caret[..i].width()),
        Some(column_of(lines[at], "target")),
        "{plain}"
    );
    assert_eq!(caret.matches('^').count(), 6, "{plain}");
    assert!(
        plain.contains(&format!("{PATH}:1:{column}")),
        "the location is the source's own\n{plain}"
    );
}

/// `out` without its colour sequences.
fn strip(out: &str) -> String {
    let mut plain = String::new();
    let mut chars = out.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for e in chars.by_ref() {
                if e == 'm' {
                    break;
                }
            }
        } else {
            plain.push(c);
        }
    }
    plain
}

fn pretty(report: &Report, text: Option<&str>) -> String {
    let sources: HashMap<String, String> = text
        .map(|t| HashMap::from([(PATH.to_owned(), t.to_owned())]))
        .unwrap_or_default();
    render_human(
        Format::Pretty,
        report,
        &sources,
        &RenderOptions::default(),
        style(false),
    )
    .unwrap()
}

/// A finding with no span has no snippet: `full` prints what `pretty` prints.
#[test]
fn a_spanless_finding_falls_back_to_the_pretty_row() {
    let mut f = finding(0, 1, 1);
    for key in ["span", "end_line", "end_column"] {
        f.as_object_mut().unwrap().remove(key);
    }
    let report = report_of(json!([f]), true);

    let out = full(&report, Some("some text"), false);

    assert_eq!(out, pretty(&report, Some("some text")));
    assert!(!out.contains('^'), "{out}");
}

/// A run without the source text (a stdin run) prints the `pretty` layout.
#[test]
fn no_source_falls_back_to_the_pretty_layout() {
    let report = report_of(json!([finding(0, 4, 1)]), true);

    let out = full(&report, None, false);

    assert_eq!(
        out,
        render_human(
            Format::Pretty,
            &report,
            &NoSources,
            &RenderOptions::default(),
            style(false),
        )
        .unwrap()
    );
    assert!(!out.contains('^'), "{out}");
}

/// A span that does not fit the text is not quoted.
#[test]
fn a_span_outside_the_text_falls_back_to_the_pretty_row() {
    let report = report_of(json!([finding(100, 104, 1)]), false);

    let out = full(&report, Some("short"), false);

    assert_eq!(out, pretty(&report, Some("short")));
}

/// Unchecked rules and notices print as in `pretty`, next to a quoted finding.
#[test]
fn unchecked_rules_and_notices_print_as_in_pretty() {
    let report = report_of(json!([finding(0, 4, 1)]), true);

    let out = full(&report, Some("word and more"), false);

    assert!(out.contains("UNCHECKED [vale-not-found]"), "{out}");
    assert!(out.contains("notice["), "{out}");
    assert!(out.contains("^^^^"), "{out}");
}

/// A `##[` that only exists once the parts of the line are joined is guarded, and the caret
/// still starts at the span.
#[test]
fn a_guard_that_spans_the_split_keeps_the_caret_aligned() {
    let text = "a ##[b";
    let report = report_of(json!([finding(3, 6, 4)]), false);

    let out = full(&report, Some(text), false);

    let lines: Vec<&str> = out.lines().collect();
    let at = lines.iter().position(|l| l.contains(" | a ")).unwrap();
    assert!(lines[at].contains("\\u{23}"), "{out}");
    let caret = lines[at + 1];
    assert_eq!(
        caret.find('^').map(|i| caret[..i].width()),
        Some(
            lines[at]
                .find("#[b")
                .map(|i| lines[at][..i].width())
                .unwrap()
        ),
        "{out}"
    );
    assert_eq!(caret.matches('^').count(), 3, "{out}");
}
