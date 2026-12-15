//! A safe fix of the core rules' findings must be idempotent and stay inside its findings.
//!
//! The target lints the text, fixes it with `fix_document`, then lints and fixes the fixed
//! text again. It asserts:
//!
//! - no panic, and every finding's byte range lies inside the text it was found in;
//! - containment: every edit of a fix lies inside the byte range of the finding it fixes;
//! - idempotence: the second fix leaves the fixed text as it is.
//!
//! The input is the same as for `lint_document`: a form byte, then the document.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_engine::{FixReport, Input, fix_document};
use slopvac_fuzz::document::{
    Case, Form, assert_fix_not_a_bug, assert_spans_inside, lint, within_cap,
};
use slopvac_model::Document;

/// Every edit of every fix lies inside the byte range of its finding.
fn assert_edits_inside_findings(document: &Document) {
    for finding in &document.findings {
        let Some(fix) = finding.fix() else { continue };
        let extent = finding.extent();
        assert!(extent.is_some(), "a fix without a range: {finding:?}");
        let Some(extent) = extent else { continue };
        for edit in fix.edits() {
            assert!(
                extent.span.start() <= edit.span.start() && edit.span.end() <= extent.span.end(),
                "an edit outside its finding: {finding:?}"
            );
        }
    }
}

/// Lint and fix `input`, checking the spans and edits of the lint. `None` when the engine or
/// the fixer refused the text with a typed error.
fn lint_and_fix(form: Form, input: &Input<'_>) -> Option<FixReport> {
    let document = lint(form, input)?;
    assert_spans_inside(input.source, &document);
    assert_edits_inside_findings(&document);
    match fix_document(form.engine(), input, &document, None) {
        Ok(report) => Some(report),
        Err(err) => {
            assert_fix_not_a_bug(&err);
            None
        }
    }
}

fuzz_target!(init: slopvac_fuzz::known_panics::install(), |case: Case<'_>| {
    if !within_cap(case.text) {
        return;
    }
    let form = Form::from_byte(case.form);
    let Some(first) = lint_and_fix(form, &form.input(case.text)) else {
        return;
    };
    if first.applied == 0 {
        return;
    }
    if !within_cap(&first.text) {
        return;
    }
    let Some(second) = lint_and_fix(form, &form.input(&first.text)) else {
        return;
    };
    assert_eq!(second.text, first.text, "a second fix changed the text");
});
