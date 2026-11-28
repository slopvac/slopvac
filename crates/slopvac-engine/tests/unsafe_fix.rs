//! A fix whose replacement holds a character that `slopvac-sanitize` treats as unsafe, other
//! than a newline or a tab, is dropped where the engine builds the finding (policies section
//! 1.8). The finding still reports, so every surface that reads the fix offers none.
//!
//! The rules here belong to a plugin, `acme`, and load through `RuleSet::from_sources`, the
//! call that the plugin loader in `slopvac-packs` makes (through its budgeted form) for the
//! categories of a synced plugin.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

mod common;

use std::collections::HashMap;
use std::path::PathBuf;

use common::{rule, settings};
use rstest::rstest;
use serde_json::{Value, json};
use slopvac_comments::Language;
use slopvac_engine::rst::RstOptions;
use slopvac_engine::{Engine, FileFix, Input, Kind, SkipReason, fix_document, fix_file};
use slopvac_model::{Document, Edit, Extent, Fix, PackId, Report, Span};
use slopvac_report::{Format, render};
use slopvac_rules::{CompileOptions, RuleSet};

const RST_FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/rst");

/// A right-to-left override.
const RLO: &str = "d\u{202e}x";
/// An escape, which starts a terminal control sequence.
const ESC: &str = "d\u{1b}[2Jx";

/// An engine whose one rule, `acme:style.swap`, replaces `delta` with `to`. Its message names
/// the match only, so no output carries the replacement through the message.
fn swap(to: &str) -> Engine {
    let category = json!({
        "schema_version": 3, "id": "style", "title": "t", "description": "d",
        "rules": [rule(
            "swap",
            &json!({"kind": "substitution", "substitutions": {"delta": to}}),
            &json!({}),
        )],
    });
    let set = RuleSet::from_sources(
        &PackId::new("acme").expect("plugin id"),
        vec![(PathBuf::from("style.json"), category.to_string())],
        &CompileOptions::default(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    Engine::new(vec![set], settings()).expect("engine")
}

/// The text of each edit of each finding of the plugin rule, `None` for a finding with no fix.
fn fixes(doc: &Document) -> Vec<Option<Vec<String>>> {
    doc.findings
        .iter()
        .filter(|f| f.rule_id.as_str() == "acme:style.swap")
        .map(|f| {
            f.fix
                .as_ref()
                .map(|fix| fix.edits().iter().map(|e| e.text.clone()).collect())
        })
        .collect()
}

#[rstest]
#[case::a_bidi_override(RLO)]
#[case::an_escape(ESC)]
#[case::a_carriage_return("d\rx")]
#[case::an_isolate("d\u{2066}x")]
fn a_finding_whose_replacement_is_unsafe_reports_without_a_fix(#[case] to: &str) {
    let doc = swap(to)
        .lint(&Input::markdown("doc.md", "We use delta now.\n"))
        .expect("lint");
    assert_eq!(fixes(&doc), [None]);
}

#[rstest]
#[case::a_newline("d\nx")]
#[case::a_tab("d\tx")]
#[case::safe_non_ascii_text("café")]
fn a_finding_whose_replacement_is_safe_keeps_its_fix(#[case] to: &str) {
    let doc = swap(to)
        .lint(&Input::markdown("doc.md", "We use delta now.\n"))
        .expect("lint");
    assert_eq!(fixes(&doc), [Some(vec![to.to_owned()])]);
}

/// No replacement on main takes text from the document: a substitution names its own
/// replacement, and term casing names the term. So the check reads the replacement only, and
/// an isolate in the matched text does not drop a safe fix, which removes the isolate.
#[test]
fn an_unsafe_character_in_the_matched_text_keeps_a_safe_fix() {
    let category = json!({
        "schema_version": 3, "id": "style", "title": "t", "description": "d",
        "rules": [rule(
            "swap",
            &json!({"kind": "substitution", "substitutions": {"del\\x{2066}ta": "d"}}),
            &json!({}),
        )],
    });
    let set = RuleSet::from_sources(
        &PackId::new("acme").expect("plugin id"),
        vec![(PathBuf::from("style.json"), category.to_string())],
        &CompileOptions::default(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let engine = Engine::new(vec![set], settings()).expect("engine");
    let input = Input::markdown("doc.md", "We use del\u{2066}ta now.\n");
    let doc = engine.lint(&input).expect("lint");
    assert_eq!(fixes(&doc), [Some(vec!["d".to_owned()])]);
    let report = fix_document(&engine, &input, &doc, None).expect("fix");
    assert_eq!(report.text, "We use d now.\n");
}

#[rstest]
#[case::markdown(Input::markdown("doc.md", "We use delta now.\n"))]
#[case::code_comments(Input::comments("doc.rs", "// We use delta now.\n", Language::Rust))]
#[case::html(Input::html("doc.html", "<p>We use delta now.</p>\n"))]
fn each_kind_reports_the_finding_without_its_unsafe_fix(
    #[case] input: Input<'_>,
    #[values(RLO, ESC)] to: &str,
) {
    let doc = swap(to).lint(&input).expect("lint");
    assert_eq!(fixes(&doc), [None]);
}

/// The fake interpreter prints the driver output that docutils wrote for `fix.rst.in`.
#[cfg(unix)]
#[rstest]
fn an_rst_document_reports_each_finding_without_its_unsafe_fix(#[values(RLO, ESC)] to: &str) {
    use std::os::unix::fs::PermissionsExt;
    let dir = common::private_dir("unsafe-fix-rst");
    let path = dir.join("fake-python");
    std::fs::write(
        &path,
        format!("#!/bin/sh\ncat >/dev/null\ncat '{RST_FIXTURES}/fix.json'\n"),
    )
    .expect("write the fake interpreter");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let mut options = RstOptions::default();
    options.interpreter = Some(path);
    let engine = swap(to).with_rst(options);
    let source = std::fs::read_to_string(format!("{RST_FIXTURES}/fix.rst.in")).expect("read");
    let doc = engine.lint(&Input::rst("doc.rst", &source)).expect("lint");
    let found = fixes(&doc);
    assert!(!found.is_empty(), "the rule found nothing");
    assert!(found.iter().all(Option::is_none), "{found:?}");
}

/// A report of `doc`, on the run fields of a valid conformance report.
fn report_of(doc: &Document) -> Report {
    let base = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schemas/v3/conformance/lint-report/valid/multi-document.json"
    );
    let mut report: Value =
        serde_json::from_str(&std::fs::read_to_string(base).expect("read")).expect("json");
    report["documents"] = json!([doc]);
    serde_json::from_value(report).expect("report")
}

#[rstest]
#[case::json(Format::Json, &["fix"])]
#[case::sarif(Format::Sarif, &["fixes"])]
#[case::rdjsonl(Format::Rdjsonl, &["suggestions"])]
fn a_report_carries_no_fix_for_an_unsafe_replacement(
    #[case] format: Format,
    #[case] keys: &[&str],
    #[values(RLO, ESC)] to: &str,
) {
    let text = "We use delta now.\n";
    let doc = swap(to)
        .lint(&Input::markdown("doc.md", text))
        .expect("lint");
    let sources = HashMap::from([("doc.md".to_owned(), text.to_owned())]);
    let out = render(format, &report_of(&doc), &sources).expect("render");
    assert!(out.contains("acme:style.swap"), "{out}");
    for key in keys {
        assert!(!out.contains(&format!("\"{key}\"")), "{key}: {out}");
    }
    assert!(!out.contains(to), "{out}");
}

#[rstest]
fn a_fix_run_leaves_the_file_byte_identical(#[values(RLO, ESC)] to: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("doc.md");
    let text = "We use delta now.\n";
    std::fs::write(&file, text).expect("write");
    let result = fix_file(&swap(to), dir.path(), &file, Kind::Markdown, false, None);
    let Ok(FileFix::Done(result)) = result else {
        panic!("the fix run did not finish: {result:?}");
    };
    assert_eq!(std::fs::read(&file).expect("read"), text.as_bytes());
    assert_eq!(result.report.applied, 0);
    assert_eq!(fixes(&result.document), [None]);
}

/// An HTML file whose only fix is dropped as unsafe would carry no fix in Markdown either, so
/// the fix run reports no `fix-html-unavailable` notice for it.
#[test]
fn an_unsafe_fix_in_an_html_file_does_not_count_as_a_withheld_html_fix() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("page.html");
    let html = "<p>We use delta now.</p>\n";
    std::fs::write(&file, html).expect("write");
    let result = fix_file(&swap(RLO), dir.path(), &file, Kind::Html, false, None);
    let Ok(FileFix::Done(result)) = result else {
        panic!("the fix run did not finish: {result:?}");
    };
    let codes: Vec<&str> = result.notices.iter().map(|n| n.code.as_str()).collect();
    assert_eq!(codes, Vec::<&str>::new());
    assert_eq!(fixes(&result.document), [None]);
    assert_eq!(std::fs::read(&file).expect("read"), html.as_bytes());
}

/// A fix that a caller built itself is refused when its text is unsafe, and the text stays.
#[rstest]
fn fix_document_refuses_a_caller_built_unsafe_fix(#[values(RLO, ESC, "d\rx")] to: &str) {
    let engine = swap("d");
    let text = "We use delta now.\n";
    let input = Input::markdown("doc.md", text);
    let mut doc = engine.lint(&input).expect("lint");
    let finding = &mut doc.findings[0];
    let span = Span::new(7, 12).expect("span");
    let end = finding.extent.expect("extent").end;
    finding.extent = Some(Extent { span, end });
    finding.fix = Some(
        Fix::new(vec![Edit {
            span,
            text: to.to_owned(),
        }])
        .expect("fix"),
    );
    let report = fix_document(&engine, &input, &doc, None).expect("fix");
    assert_eq!(report.text, text);
    assert_eq!(report.applied, 0);
    let reasons: Vec<SkipReason> = report.skipped.iter().map(|s| s.reason).collect();
    assert_eq!(reasons, [SkipReason::UnsafeReplacement]);
}
