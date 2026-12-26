//! The `pretty` format against hostile text and its layout rules.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use common::{display_width, without_sgr};
use serde_json::{Value, json};
use slopvac_model::Report;
use slopvac_report::{Format, HumanStyle, NoSources, RenderOptions, render_human};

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
    let style = HumanStyle::default()
        .with_color(color)
        .with_terminal(terminal)
        .with_width(width);
    render_human(
        Format::Pretty,
        report,
        &NoSources,
        &RenderOptions::default(),
        style,
    )
    .unwrap()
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

/// A rule ID long enough that, on 80 columns, the message column gets fewer than 20 columns.
const LONG_RULE: &str = "core:test.a-rule-name-long-enough-to-leave-the-message-no-room";

/// One finding with the message `Replace this word with a plainer one.` in a document at
/// `path`, from the rule `rule`.
fn crowded(path: &str, rule: &str) -> Report {
    let mut value =
        serde_json::to_value(report_with("Replace this word with a plainer one.")).unwrap();
    value["documents"][0]["path"] = json!(path);
    value["documents"][0]["findings"][0]["rule_id"] = json!(rule);
    serde_json::from_value(value).unwrap()
}

/// When the location, severity and rule leave the message too few columns, or a path is
/// longer than a line, every line still fits the width, and a finding still reads location,
/// severity, message, rule ID, in that order.
#[rstest::rstest]
#[case::long_rule("a.md", LONG_RULE, 80)]
#[case::long_path(&format!("docs/{}file.md", "deeply-nested-directory/".repeat(6)), "core:test.rule", 80)]
#[case::narrow("a.md", "core:test.rule", 30)]
#[case::narrower_than_the_rule("a.md", LONG_RULE, 24)]
fn crowded_rows_fit_the_width(
    #[case] path: &str,
    #[case] rule: &str,
    #[case] width: u16,
    #[values(false, true)] color: bool,
) {
    let report = crowded(path, rule);

    let rendered = pretty(&report, color, true, width);

    for line in rendered.lines() {
        assert!(
            display_width(line) <= usize::from(width),
            "{line:?} in\n{rendered}"
        );
    }
    let plain: String = without_sgr(&rendered).unwrap().split_whitespace().collect();
    // The counts above the findings name warnings too: look from the first finding on.
    let first = plain
        .find("1:1")
        .unwrap_or_else(|| panic!("1:1 in {rendered}"));
    let at = |needle: &str| {
        first
            + plain[first..]
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} in {rendered}"))
    };
    assert!(at("1:1") < at("warning"), "{rendered}");
    assert!(at("warning") < at("Replacethisword"), "{rendered}");
    let rule: String = rule.split_whitespace().collect();
    assert!(at("Replacethisword") < at(&rule), "{rendered}");
}

/// One finding with `message` in a document at `a.md`, from the rule `rule`. Its check that
/// did not run, gate reason and notice carry `message` too.
fn with_message(message: &str, rule: &str) -> Report {
    let mut value = serde_json::to_value(report_with(message)).unwrap();
    value["documents"][0]["path"] = json!("a.md");
    value["documents"][0]["findings"][0]["rule_id"] = json!(rule);
    serde_json::from_value(value).unwrap()
}

/// Every line of `rendered` fits `width` columns.
fn assert_inside(rendered: &str, width: u16) {
    for line in rendered.lines() {
        assert!(
            display_width(line) <= usize::from(width),
            "{line:?} is wider than {width} in\n{rendered}"
        );
    }
}

/// A word of white space and then `::` that fills the message width of a stacked finding,
/// 76 columns at 80, still fits once the start of its line is escaped: the escape counts in
/// its width before the layout places it.
#[rstest::rstest]
#[case::no_break_space("\u{a0}")]
#[case::ideographic_space("\u{3000}")]
#[case::two_spaces("\u{2003}\u{a0}")]
fn a_word_that_reads_as_a_command_fits_once_escaped(#[case] lead: &str) {
    let fill = 76 - unicode_width::UnicodeWidthStr::width(lead) - 2;
    let word = format!("{lead}::{}", "q".repeat(fill));
    let report = with_message(&format!("Replace {word}"), LONG_RULE);

    let rendered = pretty(&report, false, true, 80);

    assert_inside(&rendered, 80);
    for line in rendered.lines() {
        assert!(!line.trim_start().starts_with("::"), "{rendered}");
    }
    assert!(
        rendered.contains(&format!("{lead}\\u{{3a}}:q")),
        "{rendered}"
    );
}

/// A word that fits the message width as a whole string stays whole, even when its
/// characters one by one would not: eleven Lam-Alef pairs take 11 columns, not 22, in the
/// 20 columns of a stacked message at 24.
#[test]
fn a_word_that_fits_as_a_string_stays_whole() {
    let word = "\u{644}\u{627}".repeat(11);
    assert_eq!(unicode_width::UnicodeWidthStr::width(word.as_str()), 11);
    let report = with_message(&format!("Replace {word} here."), "core:test.rule");

    let rendered = pretty(&report, false, true, 24);

    let whole = pretty(&report, false, false, 24).matches(&word).count();
    assert!(whole > 1, "the word is in more than the message");
    assert_eq!(rendered.matches(&word).count(), whole, "{rendered}");
    assert_inside(&rendered, 24);
}

/// A word wider than the line breaks into pieces that each fit as a string, also when the
/// string is wider than its characters one by one: the escape of a leading `::` adds five
/// columns to the first piece.
#[test]
fn a_split_word_fits_as_a_string() {
    let word = format!("::{}", "q".repeat(200));
    let report = with_message(&format!("Replace {word}"), LONG_RULE);

    for width in [80, 24, 20] {
        let rendered = pretty(&report, false, true, width);

        assert_inside(&rendered, width);
        let joined: String = rendered.split_whitespace().collect();
        let escaped = format!("\\u{{3a}}:{}", "q".repeat(200));
        assert!(joined.contains(&escaped), "{rendered}");
    }
}

/// The message of the narrow-width tests: a wide character, two columns, among narrow words.
const WIDE: &str = "Replace \u{754c} here.";

/// Under 20 columns the output is the unpadded form, with single-space cells and no line
/// break inside a value, as off a terminal. Colour, when on, still paints it.
#[rstest::rstest]
#[case::five(5)]
#[case::nineteen(19)]
fn under_twenty_columns_the_output_is_unpadded(#[case] width: u16) {
    let report = with_message(WIDE, "core:test.rule");
    let unpadded = pretty(&report, false, false, width);

    assert_eq!(pretty(&report, false, true, width), unpadded);
    let painted = pretty(&report, true, true, width);
    assert!(painted.contains('\u{1b}'), "{painted:?}");
    assert_eq!(without_sgr(&painted).unwrap(), unpadded);
    assert!(
        unpadded
            .lines()
            .any(|l| l == "1:1 warning Replace \u{754c} here. core:test.rule"),
        "{unpadded}"
    );
}

/// At 20 columns the output is laid out to the width.
#[test]
fn at_twenty_columns_the_output_is_laid_out() {
    let report = with_message(WIDE, "core:test.rule");

    let rendered = pretty(&report, false, true, 20);

    assert_ne!(rendered, pretty(&report, false, false, 20));
    assert_inside(&rendered, 20);
}

/// Counts take the singular form for one and the plural form for any other number.
#[test]
fn counts_are_pluralised() {
    let mut value = serde_json::to_value(report_with("m")).unwrap();
    let summary = &mut value["summary"];
    summary["documents"] = json!(1);
    summary["errors"] = json!(0);
    summary["warnings"] = json!(1);
    summary["suggestions"] = json!(2);
    let document = &mut value["documents"][0];
    document["errors"] = json!(1);
    document["warnings"] = json!(0);
    document["suggestions"] = json!(1);
    document["words"] = json!(1);
    let report: Report = serde_json::from_value(value).unwrap();

    let rendered = pretty(&report, false, false, 80);

    let summary = rendered.lines().next().unwrap();
    assert!(
        summary.starts_with("FAIL  1 document: 0 errors, 1 warning, 2 suggestions, "),
        "{summary}"
    );
    let header = rendered
        .lines()
        .find(|l| l.contains("1 word"))
        .unwrap_or_else(|| panic!("{rendered}"));
    assert!(
        header.contains(": 1 error, 0 warnings, 1 suggestion, "),
        "{header}"
    );
    assert!(header.ends_with(", 1 word"), "{header}");
}
