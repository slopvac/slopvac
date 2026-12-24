//! A standalone HTML file gets no fix: its findings carry none, and a fix run edits nothing.
use crate::common;

use std::path::PathBuf;

use common::{engine, rule};
use rstest::rstest;
use serde_json::json;
use slopvac_engine::{Engine, FileFix, Input, Kind, SkipReason, fix_document, fix_file};
use slopvac_model::{Edit, Extent, Fix, Span};

/// An engine whose one rule replaces `delta` with `d`.
fn swap() -> Engine {
    engine(&[rule(
        "swap",
        &json!({"kind": "substitution", "substitutions": {"delta": "d"}}),
        &json!({}),
    )])
}

#[rstest]
#[case::markdown(Input::markdown("page.md", "We use delta now.\n"), true)]
#[case::html(Input::html("page.html", "We use delta now.\n"), false)]
fn a_finding_carries_a_fix_only_outside_html(#[case] input: Input<'_>, #[case] fix: bool) {
    let doc = swap().lint(&input).expect("lint");
    assert_eq!(doc.findings.len(), 1, "{:?}", doc.findings);
    assert_eq!(doc.findings[0].fix().is_some(), fix);
}

#[test]
fn a_fix_run_on_an_html_file_edits_nothing_and_reports_each_fix_as_protected() {
    let html = "<p>We use delta now.</p>\n";
    let engine = swap();
    let input = Input::html("page.html", html);
    let mut doc = engine.lint(&input).expect("lint");
    // A fix that a caller built itself: `delta` is at 10..15.
    let finding = &mut doc.findings[0];
    let span = Span::new(10, 15).expect("span");
    let end = finding.extent().expect("extent").end;
    let fix = Fix::new(vec![Edit {
        span,
        text: "d".to_owned(),
    }])
    .expect("fix");
    *finding = finding
        .clone()
        .with_extent(Some(Extent { span, end }))
        .with_fix(Some(fix))
        .expect("no origin");
    let report = fix_document(&engine, &input, &doc, None).expect("fix");
    assert_eq!(report.text, html);
    assert_eq!(report.applied, 0);
    let reasons: Vec<SkipReason> = report.skipped.iter().map(|s| s.reason).collect();
    assert_eq!(reasons, [SkipReason::Protected]);
}

/// With no label from the caller, the notice of a fix run names the file by its path under the
/// root, directories included, never by the absolute path the caller gave. A relative root is
/// a directory in the current one, named by its file name.
#[rstest]
#[case::a_relative_root_and_a_target_under_it(true)]
#[case::an_absolute_root_and_an_absolute_target(false)]
fn a_fix_run_names_the_file_by_its_path_under_the_root_in_its_notice(
    #[case] relative: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(std::env::current_dir()?)?;
    std::fs::create_dir(dir.path().join("docs"))?;
    std::fs::write(
        dir.path().join("docs/page.html"),
        "<p>We use delta now.</p>\n",
    )?;
    let (root, target) = if relative {
        let name = dir.path().file_name().ok_or("the directory has no name")?;
        (PathBuf::from(name), PathBuf::from("docs/page.html"))
    } else {
        (dir.path().to_path_buf(), dir.path().join("docs/page.html"))
    };
    let FileFix::Done(result) = fix_file(&swap(), &root, &target, Kind::Html, false, None)? else {
        return Err("the fix run was refused".into());
    };
    let shown: Vec<(Option<&str>, &str)> = result
        .notices
        .iter()
        .map(|n| (n.path.as_deref(), n.message.as_str()))
        .collect();
    assert_eq!(
        shown,
        [(
            Some("docs/page.html"),
            "docs/page.html: fixes are not applied in HTML files"
        )]
    );
    Ok(())
}
