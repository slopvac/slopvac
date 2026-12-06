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

/// A grapheme cluster that a terminal draws in two columns, but whose scalars add up to four
/// (an emoji and its skin-tone modifier), would push the caret to the right, so the finding
/// keeps its `pretty` row.
#[test]
fn the_caret_stays_under_the_span_after_a_wide_cluster() {
    let text = "a 👍🏻 target tail";
    let start = text.find("target").unwrap();
    let column = text[..start].chars().count() + 1;
    let report = report_of(json!([finding(start, start + 6, column)]), false);

    let out = full(&report, Some(text), false);

    assert_eq!(out, pretty(&report, Some(text)));
}

/// A match that is itself such a cluster is not shown with a scalar left out: it keeps its
/// `pretty` row.
#[test]
fn a_wide_cluster_match_falls_back_to_the_pretty_row() {
    let text = "a 👍🏻 b";
    let start = text.find('👍').unwrap();
    let end = start + "👍🏻".len();
    let report = report_of(json!([finding(start, end, 3)]), false);

    let out = full(&report, Some(text), false);

    assert_eq!(out, pretty(&report, Some(text)));
    assert!(!out.contains('👍'), "no match is shown cut short\n{out}");
}

/// `format` on a terminal `width` columns wide.
fn narrow(format: Format, report: &Report, text: &str, width: u16) -> String {
    render_human(
        format,
        report,
        &HashMap::from([(PATH.to_owned(), text.to_owned())]),
        &RenderOptions::default(),
        style(false).with_width(width),
    )
    .unwrap()
}

/// On a narrow terminal a finding whose snippet would be wider than the terminal keeps its
/// `pretty` row, and no line of the output is wider than the terminal.
#[rstest::rstest]
#[case::no_prefix("", 50)]
#[case::prefix("some words before the match ", 50)]
#[case::wide("", 400)]
fn no_line_is_wider_than_the_terminal(#[case] before: &str, #[case] len: usize) {
    let text = format!("{before}{} tail", "m".repeat(len));
    let start = before.len();
    let report = report_of(
        json!([finding(start, start + len, before.chars().count() + 1)]),
        false,
    );

    let out = narrow(Format::Full, &report, &text, 20);

    assert_eq!(out, narrow(Format::Pretty, &report, &text, 20));
    for line in out.lines() {
        assert!(line.width() <= 20, "{line:?} in\n{out}");
    }
}

/// An escape just before the match on a narrow terminal is never cut to a lone backslash.
#[test]
fn an_escape_is_never_cut_on_a_narrow_terminal() {
    let text = "123456789\u{1b}match tail";
    let start = text.find("match").unwrap();
    let report = report_of(json!([finding(start, start + 5, 11)]), false);

    let out = narrow(Format::Full, &report, text, 20);

    assert_eq!(out, narrow(Format::Pretty, &report, text, 20));
    for (at, _) in out.match_indices('\\') {
        assert!(out[at..].starts_with("\\u{1b}"), "{out}");
    }
}

/// At the default width a long message wraps in the title and the snippet stays.
#[test]
fn a_long_message_wraps_at_eighty_columns_and_keeps_its_snippet() {
    let mut f = finding(0, 4, 1);
    f["message"] = json!(
        "Replace this word with a plainer one that says the same thing. "
            .repeat(2)
            .trim()
    );
    let message = f["message"].as_str().unwrap().to_owned();
    assert!(message.len() >= 120);
    let report = report_of(json!([f]), false);

    let out = narrow(Format::Full, &report, "word tail", 80);

    assert_ne!(
        out,
        narrow(Format::Pretty, &report, "word tail", 80),
        "{out}"
    );
    assert!(out.contains("--> "), "{out}");
    assert!(out.contains("| word tail"), "{out}");
    let title: Vec<&str> = out.lines().take_while(|l| !l.contains("--> ")).collect();
    assert!(title.len() > 1, "the message wraps\n{out}");
    for line in out.lines() {
        assert!(line.width() <= 80, "{line:?} in\n{out}");
    }
}

/// A long message on a narrow terminal: every line, the title included, fits the terminal.
#[test]
fn a_long_message_fits_a_narrow_terminal() {
    let mut f = finding(0, 4, 1);
    f["message"] = json!("Replace this word with a plainer one that says the same thing.");
    let report = report_of(json!([f]), false);

    let out = narrow(Format::Full, &report, "word tail", 20);

    for line in out.lines() {
        assert!(line.width() <= 20, "{line:?} in\n{out}");
    }
}

/// Findings with no source text lay out as one table, as in `pretty`, so their columns line
/// up whatever their severities.
#[test]
fn fallback_rows_share_one_table() {
    let mut error = finding(0, 4, 1);
    error["severity"] = json!("error");
    let mut suggestion = finding(5, 9, 6);
    suggestion["severity"] = json!("suggestion");
    suggestion["message"] = json!("A much longer message than the other.");
    let report = report_of(json!([error, finding(2, 3, 3), suggestion]), false);

    let out = full(&report, None, false);

    let expected = render_human(
        Format::Pretty,
        &report,
        &NoSources,
        &RenderOptions::default(),
        style(false),
    )
    .unwrap();
    assert_eq!(out, expected);
    let rows: Vec<&str> = out.lines().filter(|l| l.contains("slop-lexicon")).collect();
    assert_eq!(rows.len(), 3, "{out}");
    let at = |l: &str| l.find("Replace").or_else(|| l.find("A much")).unwrap();
    assert!(rows.iter().all(|l| at(l) == at(rows[0])), "{out}");
}
