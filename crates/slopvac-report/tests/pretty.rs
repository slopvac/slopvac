//! The `pretty` format against hostile text and its layout rules.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use serde_json::{Value, json};
use slopvac_model::Report;
use slopvac_report::{Format, NoSources, RenderOptions, render_with};

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../schemas/v3/conformance/lint-report/valid/multi-document.json"
);

/// A one-document report whose finding, check that did not run, gate reason and notice all
/// carry `hostile`.
fn report_with(hostile: &str) -> Report {
    let mut base: Value = serde_json::from_str(&std::fs::read_to_string(FIXTURE).unwrap()).unwrap();
    let mut doc = base["documents"][0].clone();
    doc["path"] = json!(format!("{hostile}.md"));
    doc["findings"] = json!([{
        "rule_id": "core:test.rule", "plugin": "core", "category": "orwell",
        "severity": "warning", "message": hostile, "line": 1, "column": 1,
        "contexts": ["prose"], "ai_signal": "none", "matched_text": "x",
    }]);
    doc["total_findings"] = json!(1);
    doc["unchecked"] =
        json!([{"code": "x-skipped", "level": "warning", "message": hostile, "path": "t.txt"}]);
    doc["gate"] = json!({"passed": false, "reasons": [hostile]});
    base["documents"] = json!([doc]);
    base["notices"] = json!([{"code": "n-code", "level": "info", "message": hostile}]);
    serde_json::from_value(base).unwrap()
}

fn pretty(report: &Report, color: bool, terminal: bool, width: u16) -> String {
    let options = RenderOptions::default()
        .with_color(color)
        .with_terminal(terminal)
        .with_width(width);
    render_with(Format::Pretty, report, &NoSources, &options).unwrap()
}

/// `text` without its SGR sequences (`ESC [ digits and ; m`), or `None` when an `ESC` starts
/// anything else.
fn without_sgr(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        if chars.next() != Some('[') {
            return None;
        }
        loop {
            match chars.next() {
                Some('m') => break,
                Some(d) if d.is_ascii_digit() || d == ';' => {}
                _ => return None,
            }
        }
    }
    Some(out)
}

/// ESC, a tab and `##[` in every field print escaped, with colour on and off, on a
/// terminal and not. With colour on the only escape sequences are the format's own styles.
#[rstest::rstest]
#[case::plain_piped(false, false)]
#[case::plain_terminal(false, true)]
#[case::color_piped(true, false)]
#[case::color_terminal(true, true)]
fn hostile_text_prints_escaped(#[case] color: bool, #[case] terminal: bool) {
    let report = report_with("a\u{1b}[2Jb\tc ##[group]d");

    let rendered = pretty(&report, color, terminal, 80);

    if !color {
        assert!(!rendered.contains('\u{1b}'), "no escape byte: {rendered:?}");
    }
    let visible = without_sgr(&rendered).expect("only SGR sequences");
    let raw: Vec<char> = visible
        .chars()
        .filter(|c| c.is_control() && *c != '\n')
        .collect();
    assert!(raw.is_empty(), "raw controls {raw:?} in {rendered:?}");
    assert!(
        visible.contains("a\\u{1b}[2Jb\\u{9}c \\u{23}#[group]d"),
        "{visible}"
    );
    assert!(!visible.contains(" ##["), "{visible}");
}

/// A `::` that a wrap moves to the start of a line prints escaped, so no workflow command
/// starts there.
#[test]
fn a_wrapped_message_starts_no_workflow_command() {
    let report = report_with("one two three four five six seven ::warning::boom");

    let rendered = pretty(&report, false, true, 40);

    for line in rendered.lines() {
        assert!(!line.trim_start().starts_with("::"), "{rendered}");
    }
    assert!(rendered.contains("\\u{3a}:warning::boom"), "{rendered}");
}

/// Not a terminal and colour off: a row is its cells joined by single spaces, a long message
/// stays on its line, and nothing is padded.
#[test]
fn piped_rows_are_single_space_cells() {
    let long = "word ".repeat(40);
    let report = report_with(long.trim_end());

    let rendered = pretty(&report, false, false, 40);

    let row = format!("1:1 warning {} core:test.rule", long.trim_end());
    assert!(rendered.lines().any(|l| l == row), "{rendered}");
    assert!(!rendered.contains("  1:1"), "{rendered}");
}

/// On a terminal the table fits the width it is given and wraps the message.
#[rstest::rstest]
#[case::default_width(80)]
#[case::narrow(50)]
fn terminal_rows_fit_the_width(#[case] width: u16) {
    let long = "word ".repeat(40);
    let report = report_with(long.trim_end());

    let rendered = pretty(&report, false, true, width);

    let rows: Vec<&str> = rendered.lines().filter(|l| l.starts_with("  ")).collect();
    assert!(rows.len() > 1, "the message wraps: {rendered}");
    for row in rows {
        assert!(row.chars().count() <= usize::from(width), "{row:?}");
    }
}

/// Counts take the singular form for one and the plural form for any other number.
#[test]
fn counts_are_pluralised() {
    let mut value = serde_json::to_value(report_with("m")).unwrap();
    let summary = &mut value["summary"];
    summary["documents"] = json!(1);
    summary["findings"] = json!(1);
    summary["errors"] = json!(0);
    summary["warnings"] = json!(1);
    summary["suggestions"] = json!(2);
    let report: Report = serde_json::from_value(value).unwrap();

    let rendered = pretty(&report, false, false, 80);

    assert!(rendered.contains("  1 finding: FAIL, score "), "{rendered}");
    let summary = rendered.lines().last().unwrap();
    assert!(
        summary.starts_with("1 document, 1 finding (0 errors, 1 warning, 2 suggestions), score "),
        "{summary}"
    );
}
