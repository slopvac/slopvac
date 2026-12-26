//! Every format's full output for one rich report, pinned byte for byte.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use std::collections::HashMap;

use serde_json::{Value, json};
use slopvac_model::{Document, Report};
use slopvac_report::{Format, HumanStyle, RenderOptions, render_human, render_with};

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../schemas/v3/conformance/lint-report/valid/multi-document.json"
);

/// Three documents from the conformance fixture (all severities, a fix, an unchecked check,
/// a gate failure, a zero-finding file, a run notice) plus a fourth with non-ASCII text, hostile
/// characters in the message, a fix, and a span that ends at the end of the file.
fn report() -> Report {
    let mut base: Value = serde_json::from_str(&std::fs::read_to_string(FIXTURE).unwrap()).unwrap();
    let mut extra = base["documents"][0].clone();
    extra["path"] = json!("dossiers/ça & <é>.md");
    extra["findings"] = json!([{
        "rule_id": "core:prose-inflation.slop-lexicon",
        "plugin": "core",
        "category": "prose-inflation",
        "severity": "warning",
        "message": "Replace \"wörld\" <b>& `x` | y\u{1}",
        "span": {"start": 12, "end": 18},
        "line": 2,
        "column": 7,
        "end_line": 2,
        "end_column": 12,
        "contexts": ["prose"],
        "ai_signal": "weak",
        "matched_text": "wörld",
        "fix": {"edits": [{"span": {"start": 12, "end": 18}, "text": "monde"}]}
    }]);
    extra["total_findings"] = json!(1);
    extra["unchecked"] = json!([]);
    extra["gate"] = json!({"passed": true, "reasons": []});
    base["documents"].as_array_mut().unwrap().push(extra);
    serde_json::from_value(base).unwrap()
}

fn sources() -> HashMap<String, String> {
    let guide = format!("{}\n{}", "a".repeat(300), "b".repeat(300));
    HashMap::from([
        ("docs/guide.md".to_owned(), guide),
        ("README.md".to_owned(), "# Readme\n".to_owned()),
        ("src/app.py".to_owned(), "# comment\n".to_owned()),
        // 12 bytes before "wörld" (6 bytes) which ends the file.
        (
            "dossiers/ça & <é>.md".to_owned(),
            "héllo 😀\nwörld".to_owned(),
        ),
    ])
}

fn rendered(format: Format) -> String {
    let options = RenderOptions {
        docs_base: Some("https://docs.example/slopvac/".to_owned()),
    };
    render_with(format, &report(), &sources(), &options)
        .unwrap_or_else(|e| panic!("{}: {e}", format.name()))
}

macro_rules! snapshot {
    ($name:ident, $format:expr) => {
        #[test]
        fn $name() {
            insta::assert_snapshot!(rendered($format));
        }
    };
}

snapshot!(text, Format::Text);
snapshot!(json, Format::Json);
snapshot!(github, Format::Github);
snapshot!(sarif, Format::Sarif);
snapshot!(rdjsonl, Format::Rdjsonl);
snapshot!(codeclimate, Format::CodeClimate);
snapshot!(junit, Format::Junit);
snapshot!(checkstyle, Format::Checkstyle);
snapshot!(markdown, Format::Markdown);
snapshot!(html, Format::Html);

/// `pretty` for the same report, with the terminal settings of a run.
fn pretty(color: bool, terminal: bool, width: u16) -> String {
    let style = HumanStyle::default()
        .with_color(color)
        .with_terminal(terminal)
        .with_width(width);
    render_human(
        Format::Pretty,
        &report(),
        &sources(),
        &RenderOptions::default(),
        style,
    )
    .unwrap()
}

/// Colour on at a terminal 80 columns wide: the escape sequences show in the snapshot.
#[test]
fn pretty_color() {
    insta::assert_snapshot!(pretty(true, true, 80));
}

/// Colour off at a terminal 80 columns wide: aligned columns and no escape sequence.
#[test]
fn pretty_terminal() {
    insta::assert_snapshot!(pretty(false, true, 80));
}

/// A terminal 60 columns wide: the message wraps inside its column.
#[test]
fn pretty_narrow() {
    insta::assert_snapshot!(pretty(false, true, 60));
}

/// Not a terminal and colour off: each row is its cells joined by one space.
#[test]
fn pretty_piped() {
    insta::assert_snapshot!(pretty(false, false, 80));
}

/// `full` for the same report, with the terminal settings of a run.
fn full(color: bool, terminal: bool, width: u16) -> String {
    let style = HumanStyle::default()
        .with_color(color)
        .with_terminal(terminal)
        .with_width(width);
    render_human(
        Format::Full,
        &report(),
        &sources(),
        &RenderOptions::default(),
        style,
    )
    .unwrap()
}

/// Colour on at a terminal 80 columns wide: the escape sequences show in the snapshot.
#[test]
fn full_color() {
    insta::assert_snapshot!(full(true, true, 80));
}

/// Colour off at a terminal 80 columns wide: the source lines trim to the width.
#[test]
fn full_terminal() {
    insta::assert_snapshot!(full(false, true, 80));
}

/// Not a terminal and colour off: nothing trims.
#[test]
fn full_piped() {
    insta::assert_snapshot!(full(false, false, 80));
}

/// On a terminal every line of `pretty` fits the width, for the rich report and the
/// binary-host report (whose locations and rule IDs leave a row no room at 80 columns),
/// with colour on and off.
#[rstest::rstest]
fn pretty_lines_fit_the_width(
    #[values(report as fn() -> Report, common::binary_host_report as fn() -> Report)]
    fixture: fn() -> Report,
    #[values(false, true)] color: bool,
    #[values(120, 80, 60, 40, 24, 20)] width: u16,
) {
    let style = HumanStyle::default()
        .with_color(color)
        .with_terminal(true)
        .with_width(width);

    let rendered = render_human(
        Format::Pretty,
        &fixture(),
        &sources(),
        &RenderOptions::default(),
        style,
    )
    .unwrap();

    assert_inside(&rendered, width);
}

/// Every line of `rendered` fits `width` columns.
fn assert_inside(rendered: &str, width: u16) {
    for line in rendered.lines() {
        assert!(
            common::display_width(line) <= usize::from(width),
            "{line:?} is wider than {width} in\n{rendered}"
        );
    }
}

/// On a terminal every line of `pretty` fits the width for each valid lint-report
/// conformance fixture, whose long locators and labels hold words wider than any line.
#[rstest::rstest]
fn every_conformance_fixture_fits_the_width(
    #[values(false, true)] color: bool,
    #[values(120, 80, 40, 24, 20)] width: u16,
) {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schemas/v3/conformance/lint-report/valid"
    );
    let style = HumanStyle::default()
        .with_color(color)
        .with_terminal(true)
        .with_width(width);
    let mut seen = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let report: Report =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();

        let rendered = render_human(
            Format::Pretty,
            &report,
            &sources(),
            &RenderOptions::default(),
            style,
        )
        .unwrap();

        assert_inside(&rendered, width);
        seen += 1;
    }
    assert!(seen > 10, "{seen} fixtures");
}

/// The same report with a binary-host document after the plain ones: a container with two
/// segments, an equal finding in each, and a root `extract-unsupported` notice for it
/// (`tests/fixtures/binary-host.json`). No source text exists for the container.
fn binary_rendered(format: Format) -> String {
    let options = RenderOptions {
        docs_base: Some("https://docs.example/slopvac/".to_owned()),
    };
    render_with(format, &common::binary_host_report(), &sources(), &options)
        .unwrap_or_else(|e| panic!("{}: {e}", format.name()))
}

macro_rules! binary_snapshot {
    ($name:ident, $format:expr) => {
        #[test]
        fn $name() {
            insta::assert_snapshot!(binary_rendered($format));
        }
    };
}

binary_snapshot!(binary_text, Format::Text);
binary_snapshot!(binary_json, Format::Json);
binary_snapshot!(binary_github, Format::Github);
binary_snapshot!(binary_sarif, Format::Sarif);
binary_snapshot!(binary_rdjsonl, Format::Rdjsonl);
binary_snapshot!(binary_codeclimate, Format::CodeClimate);
binary_snapshot!(binary_junit, Format::Junit);
binary_snapshot!(binary_checkstyle, Format::Checkstyle);
binary_snapshot!(binary_markdown, Format::Markdown);
binary_snapshot!(binary_html, Format::Html);

#[test]
fn binary_pretty() {
    let style = HumanStyle::default().with_terminal(true);
    let rendered = render_human(
        Format::Pretty,
        &common::binary_host_report(),
        &sources(),
        &RenderOptions::default(),
        style,
    )
    .unwrap();
    insta::assert_snapshot!(rendered);
}

/// The `text` output of `report` with the default style.
fn text_of(report: &Report) -> String {
    render_with(Format::Text, report, &sources(), &RenderOptions::default()).unwrap()
}

/// The second line of the run's lead and of each document's lead in `text`.
fn second_lines(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut seconds = vec![lines[1].to_owned()];
    seconds.extend(
        lines
            .windows(2)
            .skip(2)
            .filter(|w| w[0].contains(": PASS, ") || w[0].contains(": FAIL, "))
            .map(|w| w[1].to_owned()),
    );
    seconds
}

/// The weight the engine's gate gives `doc`'s findings, every category weighted: 1 for an
/// error and 0.5 for a warning; a suggestion adds nothing.
fn gated(doc: &Document) -> f64 {
    #[allow(clippy::cast_precision_loss, reason = "a handful of findings")]
    let (errors, warnings) = (doc.errors as f64, doc.warnings as f64);
    errors + 0.5 * warnings
}

/// A report read back from JSON carries no warning budget, so each lead shows the score.
#[test]
fn a_stored_report_has_no_budget_and_its_text_shows_the_score() {
    let report = report();
    assert!(report.documents.iter().all(|d| d.warning_budget.is_none()));
    assert_eq!(
        second_lines(&text_of(&report)),
        [
            "score 93.0, 0.54 per 100 words",
            "docs/guide.md: score 88.5, 0.73 per 100 words",
            "README.md: score 100.0, 0.00 per 100 words",
            "src/app.py: score 94.0, 1.25 per 100 words",
            "dossiers/ça & <é>.md: score 88.5, 0.73 per 100 words",
        ]
    );
}

/// With one budget of 2.0 on every document, each lead shows the gated density, the weighted
/// count the gate compares, as a whole percent of it: an error and a warning in 412 words are
/// 0.364 per 100 words, 18%; nothing is 0%; one warning in 80 words is 0.625, 31%. The run
/// lead is the same ratio over the run: the documents' weights, 3.5, over the summary's 742
/// words is 0.472, 24%. The JSON output does not change.
#[test]
fn one_budget_on_every_document_shows_each_share_of_it_and_leaves_json_alone() {
    let plain = report();
    let mut budgeted = plain.clone();
    for d in &mut budgeted.documents {
        d.warning_budget = Some(2.0);
        d.gated_weight = gated(d);
    }
    assert_eq!(
        second_lines(&text_of(&budgeted)),
        [
            "24% of the warning budget",
            "docs/guide.md: 18% of the warning budget",
            "README.md: 0% of the warning budget",
            "src/app.py: 31% of the warning budget",
            "dossiers/ça & <é>.md: 18% of the warning budget",
        ]
    );
    for format in [Format::Json, Format::Sarif] {
        let options = RenderOptions::default();
        assert_eq!(
            render_with(format, &budgeted, &sources(), &options).unwrap(),
            render_with(format, &plain, &sources(), &options).unwrap(),
        );
    }
}

/// Documents with different budgets, or one with none, give the run's lead the score, while
/// each document with a budget still shows its share. A budget of 0 shows the score.
#[test]
fn mixed_budgets_give_the_run_lead_the_score() {
    let mut report = report();
    let budgets = [Some(2.0), Some(1.0), None, Some(0.0)];
    for (d, b) in report.documents.iter_mut().zip(budgets) {
        d.warning_budget = b;
        d.gated_weight = gated(d);
    }
    assert_eq!(
        second_lines(&text_of(&report)),
        [
            "score 93.0, 0.54 per 100 words",
            "docs/guide.md: 18% of the warning budget",
            "README.md: 0% of the warning budget",
            "src/app.py: score 94.0, 1.25 per 100 words",
            "dossiers/ça & <é>.md: score 88.5, 0.73 per 100 words",
        ]
    );
}
