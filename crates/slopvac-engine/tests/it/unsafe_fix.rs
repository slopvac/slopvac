//! The engine drops a fix whose replacement holds a character that `slopvac-sanitize` treats
//! as unsafe, other than a newline or a tab, where it builds the finding (policies section
//! 1.8). The finding still reports, so every surface that reads the fix offers none.
//!
//! The rules here belong to a plugin, `acme`, and load through `RuleSet::from_sources`, the
//! call that the plugin loader in `slopvac-plugin-loader` makes (through its budgeted form) for the
//! categories of a synced plugin.
use crate::common;

use std::collections::HashMap;
use std::error::Error;
use std::path::{Path, PathBuf};

use common::{rule, settings};
use rstest::rstest;
use serde_json::{Value, json};
use slopvac_comments::Language;
use slopvac_engine::rst::RstOptions;
use slopvac_engine::{
    Engine, FileFix, FileResult, Input, Kind, SkipReason, fix_document, fix_file,
};
use slopvac_model::{Document, Edit, Extent, Fix, PluginId, Report, Span};
use slopvac_report::{Format, render};
use slopvac_rules::{CompileOptions, RuleSet};

const RST_FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/rst");

/// A right-to-left override.
const RLO: &str = "d\u{202e}x";
/// An escape, which starts a terminal control sequence.
const ESC: &str = "d\u{1b}[2Jx";

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

/// An engine whose one rule, `acme:style.swap`, has the `substitutions` table. Its message
/// names the match only, so no output carries the replacement through the message.
fn plugin_engine(substitutions: &Value) -> TestResult<Engine> {
    let category = json!({
        "schema_version": 3, "id": "style", "title": "t", "description": "d",
        "rules": [rule(
            "swap",
            &json!({"kind": "substitution", "substitutions": substitutions}),
            &json!({}),
        )],
    });
    let set = RuleSet::from_sources(
        &PluginId::new("acme")?,
        vec![(PathBuf::from("style.json"), category.to_string())],
        &CompileOptions::default(),
    )?;
    Ok(Engine::new(vec![set], settings())?)
}

/// [`plugin_engine`] with one substitution, `delta` to `to`.
fn swap(to: &str) -> TestResult<Engine> {
    plugin_engine(&json!({"delta": to}))
}

/// The text of each edit of each finding of the plugin rule, `None` for a finding with no fix.
fn fixes(doc: &Document) -> Vec<Option<Vec<String>>> {
    doc.findings
        .iter()
        .filter(|f| f.rule_id().as_str() == "acme:style.swap")
        .map(|f| {
            f.fix()
                .map(|fix| fix.edits().iter().map(|e| e.text.clone()).collect())
        })
        .collect()
}

#[rstest]
#[case::a_bidi_override(RLO)]
#[case::an_escape(ESC)]
#[case::a_carriage_return("d\rx")]
#[case::an_isolate("d\u{2066}x")]
fn a_finding_whose_replacement_is_unsafe_reports_without_a_fix(#[case] to: &str) -> TestResult {
    let doc = swap(to)?.lint(&Input::markdown("doc.md", "We use delta now.\n"))?;
    assert_eq!(fixes(&doc), [None]);
    Ok(())
}

#[rstest]
#[case::a_newline("d\nx")]
#[case::a_tab("d\tx")]
#[case::safe_non_ascii_text("café")]
fn a_finding_whose_replacement_is_safe_keeps_its_fix(#[case] to: &str) -> TestResult {
    let doc = swap(to)?.lint(&Input::markdown("doc.md", "We use delta now.\n"))?;
    assert_eq!(fixes(&doc), [Some(vec![to.to_owned()])]);
    Ok(())
}

/// No replacement on main takes text from the document: a substitution names its own
/// replacement, and term casing names the term. So the check reads the replacement only, and
/// an isolate in the matched text does not drop a safe fix, which removes the isolate.
#[test]
fn an_unsafe_character_in_the_matched_text_keeps_a_safe_fix() -> TestResult {
    let engine = plugin_engine(&json!({"del\\x{2066}ta": "d"}))?;
    let input = Input::markdown("doc.md", "We use del\u{2066}ta now.\n");
    let doc = engine.lint(&input)?;
    assert_eq!(fixes(&doc), [Some(vec!["d".to_owned()])]);
    let report = fix_document(&engine, &input, &doc, None)?;
    assert_eq!(report.text, "We use d now.\n");
    Ok(())
}

#[rstest]
#[case::code_comments(Input::comments("doc.rs", "// We use delta now.\n", Language::Rust))]
#[case::html(Input::html("doc.html", "<p>We use delta now.</p>\n"))]
fn each_kind_reports_the_finding_without_its_unsafe_fix(
    #[case] input: Input<'_>,
    #[values(RLO, ESC)] to: &str,
) -> TestResult {
    let doc = swap(to)?.lint(&input)?;
    assert_eq!(fixes(&doc), [None]);
    Ok(())
}

/// The fake interpreter prints the driver output that docutils wrote for `fix.rst.in`.
#[cfg(unix)]
#[rstest]
fn an_rst_document_reports_each_finding_without_its_unsafe_fix(
    #[values(RLO, ESC)] to: &str,
) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let dir = common::private_dir("unsafe-fix-rst");
    let path = dir.path().join("fake-python");
    std::fs::write(
        &path,
        format!("#!/bin/sh\ncat >/dev/null\ncat '{RST_FIXTURES}/fix.json'\n"),
    )?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    let mut options = RstOptions::default();
    options.interpreter = Some(path);
    let engine = swap(to)?.with_rst(options);
    let source = std::fs::read_to_string(format!("{RST_FIXTURES}/fix.rst.in"))?;
    let doc = engine.lint(&Input::rst("doc.rst", &source))?;
    let found = fixes(&doc);
    assert!(!found.is_empty(), "the rule found nothing");
    assert!(found.iter().all(Option::is_none), "{found:?}");
    Ok(())
}

/// A report of `doc`, on the run fields of a valid conformance report.
fn report_of(doc: &Document) -> TestResult<Report> {
    let base = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schemas/v3/conformance/lint-report/valid/multi-document.json"
    );
    let mut report: Value = serde_json::from_str(&std::fs::read_to_string(base)?)?;
    report["documents"] = json!([doc]);
    Ok(serde_json::from_value(report)?)
}

#[rstest]
#[case::json(Format::Json, "fix")]
#[case::sarif(Format::Sarif, "fixes")]
#[case::rdjsonl(Format::Rdjsonl, "suggestions")]
fn a_report_carries_no_fix_for_an_unsafe_replacement(
    #[case] format: Format,
    #[case] key: &str,
    #[values(RLO, ESC)] to: &str,
) -> TestResult {
    let text = "We use delta now.\n";
    let doc = swap(to)?.lint(&Input::markdown("doc.md", text))?;
    let sources = HashMap::from([("doc.md".to_owned(), text.to_owned())]);
    let out = render(format, &report_of(&doc)?, &sources)?;
    assert!(out.contains("acme:style.swap"), "{out}");
    assert!(!out.contains(&format!("\"{key}\"")), "{out}");
    assert!(!out.contains(to), "{out}");
    Ok(())
}

/// The result of a fix run of `file` under `root`, which must finish.
fn fix_run(engine: &Engine, root: &Path, file: &Path, kind: Kind) -> TestResult<FileResult> {
    match fix_file(engine, root, file, kind, false, None)? {
        FileFix::Done(result) => Ok(*result),
        FileFix::Refused(refusal) => Err(format!("the fix run was refused: {refusal:?}").into()),
    }
}

#[rstest]
fn a_fix_run_leaves_the_file_byte_identical(#[values(RLO, ESC)] to: &str) -> TestResult {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("doc.md");
    let text = "We use delta now.\n";
    std::fs::write(&file, text)?;
    let result = fix_run(&swap(to)?, dir.path(), &file, Kind::Markdown)?;
    assert_eq!(std::fs::read(&file)?, text.as_bytes());
    assert_eq!(result.report.applied, 0);
    assert_eq!(fixes(&result.document), [None]);
    Ok(())
}

/// The engine drops the only fix of this HTML file as unsafe, and Markdown carries no such fix
/// either, so the fix run reports no `fix-html-unavailable` notice for it.
#[test]
fn an_unsafe_fix_in_an_html_file_does_not_count_as_a_withheld_html_fix() -> TestResult {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("page.html");
    let html = "<p>We use delta now.</p>\n";
    std::fs::write(&file, html)?;
    let result = fix_run(&swap(RLO)?, dir.path(), &file, Kind::Html)?;
    let codes: Vec<&str> = result.notices.iter().map(|n| n.code.as_str()).collect();
    assert_eq!(codes, Vec::<&str>::new());
    assert_eq!(fixes(&result.document), [None]);
    assert_eq!(std::fs::read(&file)?, html.as_bytes());
    Ok(())
}

/// The safe fix of this HTML file still counts as withheld, so one notice reports it, while the
/// unsafe fix beside it adds nothing. The file stays as it is.
#[test]
fn an_html_file_with_a_safe_and_an_unsafe_fix_reports_one_withheld_html_fix() -> TestResult {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("page.html");
    let html = "<p>We use delta and omega now.</p>\n";
    std::fs::write(&file, html)?;
    let engine = plugin_engine(&json!({"delta": "d", "omega": RLO}))?;
    let result = fix_run(&engine, dir.path(), &file, Kind::Html)?;
    let codes: Vec<&str> = result.notices.iter().map(|n| n.code.as_str()).collect();
    assert_eq!(codes, ["fix-html-unavailable"]);
    assert_eq!(std::fs::read(&file)?, html.as_bytes());
    Ok(())
}

/// `fix_document` refuses a fix that a caller built itself when its text is unsafe, and the
/// text stays.
#[rstest]
fn fix_document_refuses_a_caller_built_unsafe_fix(
    #[values(RLO, ESC, "d\rx")] to: &str,
) -> TestResult {
    let engine = swap("d")?;
    let text = "We use delta now.\n";
    let input = Input::markdown("doc.md", text);
    let mut doc = engine.lint(&input)?;
    let finding = doc.findings.first_mut().ok_or("no finding")?;
    // `delta` is at bytes 7 to 12.
    let span = Span::new(7, 12)?;
    let end = finding.extent().ok_or("no extent")?.end;
    let fix = Fix::new(vec![Edit {
        span,
        text: to.to_owned(),
    }])?;
    *finding = finding
        .clone()
        .with_extent(Some(Extent { span, end }))
        .with_fix(Some(fix))?;
    let report = fix_document(&engine, &input, &doc, None)?;
    assert_eq!(report.text, text);
    assert_eq!(report.applied, 0);
    let reasons: Vec<SkipReason> = report.skipped.iter().map(|s| s.reason).collect();
    assert_eq!(reasons, [SkipReason::UnsafeReplacement]);
    Ok(())
}

/// The span of the first edit of each finding's fix, in report order.
fn edit_spans(doc: &Document) -> TestResult<Vec<Span>> {
    doc.findings
        .iter()
        .map(|f| {
            f.fix()
                .and_then(|fix| fix.edits().first())
                .map(|e| e.span)
                .ok_or_else(|| "a finding has no fix".into())
        })
        .collect()
}

/// A fix with a safe first edit and an unsafe second one is refused whole: the guard reads every
/// edit, so neither applies.
#[test]
fn fix_document_refuses_a_fix_whose_later_edit_is_unsafe() -> TestResult {
    let engine = swap("d")?;
    let text = "We use delta and delta now.\n";
    let input = Input::markdown("doc.md", text);
    let mut doc = engine.lint(&input)?;
    let [first, second] = edit_spans(&doc)?[..] else {
        return Err("expected two findings".into());
    };
    doc.findings.truncate(1);
    let finding = doc.findings.first_mut().ok_or("no finding")?;
    let fix = Fix::new(vec![
        Edit {
            span: first,
            text: "d".to_owned(),
        },
        Edit {
            span: second,
            text: RLO.to_owned(),
        },
    ])?;
    *finding = finding.clone().with_fix(Some(fix))?;
    let report = fix_document(&engine, &input, &doc, None)?;
    assert_eq!(report.text, text);
    assert_eq!(report.applied, 0);
    let reasons: Vec<SkipReason> = report.skipped.iter().map(|s| s.reason).collect();
    assert_eq!(reasons, [SkipReason::UnsafeReplacement]);
    Ok(())
}

/// One finding's unsafe fix is refused while another finding's safe fix still applies.
#[test]
fn fix_document_applies_a_safe_fix_beside_a_refused_unsafe_one() -> TestResult {
    let engine = swap("d")?;
    let input = Input::markdown("doc.md", "We use delta and delta now.\n");
    let mut doc = engine.lint(&input)?;
    let [_, second] = edit_spans(&doc)?[..] else {
        return Err("expected two findings".into());
    };
    let finding = doc.findings.get_mut(1).ok_or("no second finding")?;
    let fix = Fix::new(vec![Edit {
        span: second,
        text: RLO.to_owned(),
    }])?;
    *finding = finding.clone().with_fix(Some(fix))?;
    let report = fix_document(&engine, &input, &doc, None)?;
    assert_eq!(report.text, "We use d and delta now.\n");
    assert_eq!(report.applied, 1);
    let reasons: Vec<SkipReason> = report.skipped.iter().map(|s| s.reason).collect();
    assert_eq!(reasons, [SkipReason::UnsafeReplacement]);
    Ok(())
}
