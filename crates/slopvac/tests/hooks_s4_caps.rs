//! Hook wiring S4, the fixer: the edit-count and inserted-text caps. Written from
//! `hook-wiring-design-r3.md` section 4 ("Caps") alone.
//!
//! Each cap is counted per fixer result and again across all fixers of one document: 1,000 edits
//! and 1 MiB of inserted text.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

mod hooks_s4;

use hooks_s4::{EVALUATIVE, FIRST_PERSON, Plugin, World, acme, fixer_entry, robust_lines};
use serde_json::json;

const MIB: usize = 1024 * 1024;

fn two_fixers() -> World {
    let config = format!(
        "{}{}",
        fixer_entry("acme:one", &[EVALUATIVE]),
        fixer_entry("acme:two", &[FIRST_PERSON])
    );
    let world = World::new(&[Plugin::fixers("acme", &["one", "two"])], &config);
    world.trust();
    world
}

/// A document with `robust` lines and `We` lines.
fn mixed(robust: usize, we: usize) -> String {
    format!(
        "# T\n\n{}{}",
        robust_lines(robust),
        "We read it.\n\n".repeat(we)
    )
}

/// > 1,000 edits ... counted per fixer result.
///
/// Boundary: exactly 1,000 edits apply.
#[test]
fn a_result_of_exactly_1000_edits_applies() {
    let world = acme(&[EVALUATIVE], "");
    world.write("a.md", &format!("# T\n\n{}", robust_lines(1000)));
    world.script(
        "acme",
        &json!({ "fix": { "edits": [{ "find": "robust", "with": "ok", "occurrence": "all" }] } }),
    );
    world.fix("a.md", &[]);
    assert!(!world.text("a.md").contains("robust"));
    assert_eq!(world.text("a.md").matches("It is ok.").count(), 1000);
}

/// > A single result over a limit is `plugin-output-invalid`.
///
/// 1,001 edits: the document is left as it was.
#[test]
fn a_result_of_1001_edits_is_plugin_output_invalid() {
    let world = acme(&[EVALUATIVE], "");
    let doc = format!("# T\n\n{}", robust_lines(1001));
    world.write("a.md", &doc);
    world.script(
        "acme",
        &json!({ "fix": { "edits": [{ "find": "robust", "with": "ok", "occurrence": "all" }] } }),
    );
    let run = world.fix("a.md", &[]);
    assert_eq!(run.code(), Some(2), "{}", run.stderr());
    assert!(
        run.reports_code("plugin-output-invalid"),
        "{}",
        run.stderr()
    );
    assert_eq!(world.text("a.md"), doc);
}

/// > A single result over a limit is `plugin-output-invalid`.
#[test]
fn a_result_inserting_one_byte_over_1_mib_is_plugin_output_invalid() {
    let world = acme(&[EVALUATIVE], "");
    let doc = "# T\n\nIt is robust.\n";
    world.write("a.md", doc);
    world.script(
        "acme",
        &json!({ "fix": { "edits": [{ "find": "robust", "with_len": MIB + 1 }] } }),
    );
    let run = world.fix("a.md", &[]);
    assert_eq!(run.code(), Some(2), "{}", run.stderr());
    assert!(
        run.reports_code("plugin-output-invalid"),
        "{}",
        run.stderr()
    );
    assert_eq!(world.text("a.md"), doc);
}

/// > ... again across all fixers of one document: 1,000 edits.
///
/// Boundary: 500 and 500 edits make exactly 1,000, and both apply.
#[test]
fn two_fixers_with_1000_edits_in_all_both_apply() {
    let world = two_fixers();
    world.write("a.md", &mixed(500, 500));
    world.script(
        "acme",
        &json!({
            "one": { "edits": [{ "find": "robust", "with": "ok", "occurrence": "all" }] },
            "two": { "edits": [{ "find": "We", "with": "I", "occurrence": "all" }] },
        }),
    );
    world.fix("a.md", &[]);
    let text = world.text("a.md");
    assert!(!text.contains("robust") && !text.contains("We read"));
    assert!(world.fix_requests("acme").len() >= 2);
}

/// > A result that would push the document's total over a limit is dropped whole, with the
/// > `info` notice `fix-plugin-budget`.
///
/// 500 + 501 edits: the second fixer's result is dropped whole, the first stays.
#[test]
fn a_second_fixer_that_pushes_the_edit_total_over_1000_is_dropped_whole() {
    let world = two_fixers();
    world.write("a.md", &mixed(500, 501));
    world.script(
        "acme",
        &json!({
            "one": { "edits": [{ "find": "robust", "with": "ok", "occurrence": "all" }] },
            "two": { "edits": [{ "find": "We", "with": "I", "occurrence": "all" }] },
        }),
    );
    let run = world.fix("a.md", &[]);
    let text = world.text("a.md");
    assert!(!text.contains("robust"), "the first fixer's edits apply");
    assert_eq!(
        text.matches("We read").count(),
        501,
        "the second is dropped whole"
    );
    let notices = run.notices("fix-plugin-budget");
    assert_eq!(notices.len(), 1, "{}", run.report());
    assert_eq!(notices[0]["level"], "info");
}

// The inserted-text boundaries at exactly 1 MiB, one fixer or two, are tested at the budget in
// `plugin_fixers.rs`: the limit that applies to a small finding is the lesser of 1 MiB and
// four times the findings' span bytes plus 4 KiB (threat-model.md, section 5.5), so no
// document that a test can lint in 100 ms reaches 1 MiB of insertions through a plugin.
