//! Plugin fixers at the callback seam of `fix_file_with` (hook wiring design, section 4): what
//! the engine does with the fixes that the callback returns, with no plugin process.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use std::cell::Cell;
use std::path::Path;

use common::{engine, rule};
use serde_json::json;
use slopvac_engine::{
    Engine, FileContext, FileFix, FileResult, Kind, PluginFix, PluginFixes, Refusal, Root,
    SkipReason, Step, fix_file_with,
};
use slopvac_model::{Edit, Span};

const DOC: &str = "We say robust. We say robust again.\n";

/// A rule that flags `robust` with no fix, and one that flags `delta` with a fix.
fn engine_with_both() -> Engine {
    engine(&[
        rule(
            "flag",
            &json!({"kind": "tokens", "tokens": ["robust"]}),
            &json!({}),
        ),
        rule(
            "swap",
            &json!({"kind": "substitution", "substitutions": {"delta": "d"}}),
            &json!({}),
        ),
    ])
}

fn edit(start: usize, end: usize, text: &str) -> Edit {
    Edit {
        span: Span::new(start, end).unwrap(),
        text: text.to_owned(),
    }
}

fn fix(finding: usize, edits: Vec<Edit>) -> PluginFix {
    PluginFix { finding, edits }
}

struct Outcome {
    result: Box<FileResult>,
    steps: usize,
    on_disk: String,
}

/// Fix `text` as `doc.md` with `fixes` from the callback, which also sees the snapshot.
fn run(
    text: &str,
    dry_run: bool,
    changed: Option<&[std::ops::RangeInclusive<usize>]>,
    fixes: &[PluginFix],
    tamper: Option<(Step, &str)>,
) -> Result<Outcome, Refusal> {
    run_with(
        &engine_with_both(),
        text,
        dry_run,
        changed,
        &|_| fixes.to_vec(),
        tamper,
    )
}

/// Fix `text` with `e`, where the callback plans its fixes from the findings it is sent.
fn run_planned(
    e: &Engine,
    text: &str,
    plan: &dyn Fn(&slopvac_model::Document) -> Vec<PluginFix>,
) -> Outcome {
    run_with(e, text, false, None, plan, None).unwrap()
}

fn run_with(
    e: &Engine,
    text: &str,
    dry_run: bool,
    changed: Option<&[std::ops::RangeInclusive<usize>]>,
    plan: &dyn Fn(&slopvac_model::Document) -> Vec<PluginFix>,
    tamper: Option<(Step, &str)>,
) -> Result<Outcome, Refusal> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("doc.md");
    std::fs::write(&path, text).unwrap();
    let root = Root::open(dir.path()).unwrap();
    let steps = Cell::new(0);
    let mut seen = |input: &slopvac_engine::Input<'_>, doc: &slopvac_model::Document| {
        assert_eq!(input.source, text, "the callback sees the snapshot text");
        assert_ne!(doc.findings, []);
        PluginFixes {
            fixes: plan(doc),
            notices: Vec::new(),
        }
    };
    let out = fix_file_with(
        e,
        &root,
        Path::new("doc.md"),
        &FileContext::new(Kind::Markdown),
        dry_run,
        changed,
        &mut |step| {
            steps.set(steps.get() + 1);
            match tamper {
                Some((at, bytes)) if at == step => std::fs::write(&path, bytes),
                _ => Ok(()),
            }
        },
        &mut seen,
    )
    .unwrap();
    match out {
        FileFix::Done(result) => Ok(Outcome {
            result,
            steps: steps.get(),
            on_disk: std::fs::read_to_string(&path).unwrap(),
        }),
        FileFix::Refused(why) => Err(why),
    }
}

#[test]
fn a_plugin_fix_is_applied_and_the_committed_text_is_linted_again() {
    // "We say robust." has `robust` at 7..13.
    let out = run(DOC, false, None, &[fix(0, vec![edit(7, 13, "firm")])], None).unwrap();
    assert!(out.result.written);
    assert_eq!(out.on_disk, "We say firm. We say robust again.\n");
    assert_eq!(out.result.report.applied, 1);
    assert_eq!(
        out.result.document.findings.len(),
        1,
        "one `robust` is left"
    );
}

#[test]
fn a_plugin_fix_overlapping_an_accepted_one_is_skipped_whole() {
    let out = run(
        DOC,
        false,
        None,
        &[
            fix(0, vec![edit(7, 13, "firm")]),
            fix(1, vec![edit(0, 2, "I"), edit(10, 13, "x")]),
        ],
        None,
    )
    .unwrap();
    assert_eq!(out.on_disk, "We say firm. We say robust again.\n");
    assert_eq!(out.result.report.skipped.len(), 1);
    assert_eq!(out.result.report.skipped[0].reason, SkipReason::Overlap);
}

#[test]
fn two_insertions_at_one_offset_keep_only_the_first() {
    let out = run(
        DOC,
        false,
        None,
        &[fix(0, vec![edit(7, 7, "A")]), fix(1, vec![edit(7, 7, "B")])],
        None,
    )
    .unwrap();
    assert_eq!(out.on_disk, "We say Arobust. We say robust again.\n");
    assert_eq!(out.result.report.skipped[0].reason, SkipReason::Overlap);
}

/// The tie check holds inside one fix too: two insertions of one finding at one offset overlap,
/// as they do across fixes (plugin-protocol.md section 5.2).
#[test]
fn two_insertions_at_one_offset_inside_one_fix_skip_the_whole_fix() {
    let out = run(
        DOC,
        false,
        None,
        &[fix(0, vec![edit(7, 7, "A"), edit(7, 7, "B")])],
        None,
    )
    .unwrap();
    assert_eq!(out.on_disk, DOC);
    assert_eq!(out.result.report.applied, 0);
    assert_eq!(out.result.report.skipped[0].reason, SkipReason::Overlap);
}

#[test]
fn an_insertion_at_the_start_of_an_accepted_replacement_goes_before_its_text() {
    let out = run(
        DOC,
        false,
        None,
        &[
            fix(0, vec![edit(7, 13, "firm")]),
            fix(1, vec![edit(7, 7, "B")]),
        ],
        None,
    )
    .unwrap();
    assert_eq!(out.on_disk, "We say Bfirm. We say robust again.\n");
    assert_eq!(out.result.report.skipped, []);
}

#[test]
fn an_edit_that_touches_an_unchanged_line_skips_the_whole_fix() {
    // The finding is on line 1, which changed. The edit runs on into line 2, which did not.
    let text = "We say robust.\nWe say more.\n";
    let out = run(
        text,
        false,
        Some(std::slice::from_ref(&(1..=1))),
        &[fix(0, vec![edit(7, 22, "firm")])],
        None,
    )
    .unwrap();
    assert_eq!(out.on_disk, text);
    assert_eq!(
        out.result.report.skipped[0].reason,
        SkipReason::OutsideChangedLines
    );
    let out = run(
        text,
        false,
        Some(std::slice::from_ref(&(1..=2))),
        &[fix(0, vec![edit(7, 22, "firm")])],
        None,
    )
    .unwrap();
    assert_eq!(out.on_disk, "We say firmmore.\n");
}

#[test]
fn a_fix_that_changes_a_protected_region_is_skipped() {
    let text = "We say robust. `code robust`\n";
    let out = run(text, false, None, &[fix(0, vec![edit(20, 26, "x")])], None).unwrap();
    assert_eq!(out.on_disk, text);
    assert_eq!(out.result.report.skipped[0].reason, SkipReason::Protected);
}

/// slopvac-8l4.6.23: an edit inside the finding envelope must still leave an HTML comment
/// alone. In an HTML block the parser reports each line, and each half of a CRLF, on its
/// own, so the comment's second line holds no `<!--`. The finding spans the comment, so the
/// envelope (plugin-protocol.md section 5.2) admits an edit of its hidden tail, and only the
/// protection can refuse it.
#[rstest::rstest]
#[case::crlf("<div>\r\nOne. <!-- a\r\nhidden --> Next\r\n</div>\r\n")]
#[case::lf("<div>\nOne. <!-- a\nhidden --> Next\n</div>\n")]
#[case::three_lines("<div>\r\nOne. <!-- a\r\nb\r\nhidden --> Next\r\n</div>\r\n")]
fn an_edit_of_a_comment_line_in_an_html_block_is_protected(#[case] text: &str) {
    let e = engine(&[rule(
        "join",
        &json!({"kind": "pattern", "pattern": r"One\. +Next"}),
        &json!({}),
    )]);
    let out = run_planned(&e, text, &|doc| {
        let [finding] = doc.findings.as_slice() else {
            panic!("one finding: {:?}", doc.findings);
        };
        let span = finding.extent().unwrap().span;
        let at = text.find("hidden").unwrap();
        assert!(
            span.start() <= at && at + 6 <= span.end(),
            "the finding envelope admits the edit"
        );
        vec![fix(0, vec![edit(at, at + 6, "shown")])]
    });
    assert_eq!(out.on_disk, text);
    assert_eq!(out.result.report.applied, 0);
    let reasons: Vec<SkipReason> = out.result.report.skipped.iter().map(|s| s.reason).collect();
    assert_eq!(reasons, [SkipReason::Protected]);
}

/// slopvac-8l4.6.23: `<!-->` and `<!--->` are whole, empty comments in HTML, so the prose
/// after them on the line stays fixable.
#[rstest::rstest]
#[case::abrupt("<div>\r\nOne <!--> Next word\r\n</div>\r\n")]
#[case::abrupt_dash("<div>\r\nOne <!---> Next word\r\n</div>\r\n")]
#[case::inline("One <!--> Next word.\r\n")]
fn prose_after_an_abruptly_closed_comment_is_fixable(#[case] text: &str) {
    let e = engine(&[rule(
        "next",
        &json!({"kind": "tokens", "tokens": ["Next"]}),
        &json!({}),
    )]);
    let out = run_planned(&e, text, &|doc| {
        assert_eq!(doc.findings.len(), 1, "{:?}", doc.findings);
        let span = doc.findings[0].extent().unwrap().span;
        assert_eq!(&text[span.start()..span.end()], "Next");
        vec![fix(0, vec![edit(span.start(), span.end(), "Then")])]
    });
    assert_eq!(out.result.report.skipped, []);
    assert_eq!(out.result.report.applied, 1);
    assert_eq!(out.on_disk, text.replacen("Next", "Then", 1));
}

/// slopvac-8l4.6.23: a comment with a `>` in it ends at its `-->`, not at the `>`.
#[rstest::rstest]
#[case::inner_gt("We say robust. <!-- a > b --> Next.\n", 23, 30)]
#[case::inner_gt_crlf("<!-- a -> b -->\r\nWe say robust.\r\n", 7, 15)]
#[case::inner_gt_multibyte("We say robust. <!-- é > b --> Next.\n", 25, 31)]
fn a_plugin_fix_that_covers_an_html_comment_is_skipped(
    #[case] text: &str,
    #[case] start: usize,
    #[case] end: usize,
) {
    assert!(
        text[start..end].contains("-->"),
        "the edit covers a comment"
    );
    let out = run(
        text,
        false,
        None,
        &[fix(0, vec![edit(start, end, " ")])],
        None,
    )
    .unwrap();
    assert_eq!(out.on_disk, text);
    assert_eq!(out.result.report.applied, 0);
    let reasons: Vec<SkipReason> = out.result.report.skipped.iter().map(|s| s.reason).collect();
    assert_eq!(reasons, [SkipReason::Protected]);
    assert_eq!(
        out.result.document.findings.len(),
        1,
        "the finding is still reported"
    );
    // Control: a fix of the word beside the comment applies and keeps the comment.
    let word = text.find("robust").unwrap();
    let out = run(
        text,
        false,
        None,
        &[fix(0, vec![edit(word, word + 6, "firm")])],
        None,
    )
    .unwrap();
    assert_eq!(out.on_disk, text.replacen("robust", "firm", 1));
}

#[test]
fn an_unsafe_replacement_is_skipped() {
    let out = run(
        DOC,
        false,
        None,
        &[fix(0, vec![edit(7, 13, "a\u{1b}b")])],
        None,
    )
    .unwrap();
    assert_eq!(out.on_disk, DOC);
    assert_eq!(
        out.result.report.skipped[0].reason,
        SkipReason::UnsafeReplacement
    );
}

#[test]
fn a_dry_run_applies_the_plugin_edits_to_the_diff_and_runs_no_step() {
    let out = run(DOC, true, None, &[fix(0, vec![edit(7, 13, "firm")])], None).unwrap();
    assert!(!out.result.written);
    assert_eq!(out.steps, 0);
    assert_eq!(out.on_disk, DOC);
    assert!(
        out.result.diff.contains("+We say firm."),
        "{}",
        out.result.diff
    );
}

#[test]
fn a_run_whose_plugin_edits_are_all_skipped_reaches_no_write_step() {
    let out = run(
        DOC,
        false,
        None,
        &[fix(0, vec![edit(7, 7, "")]), fix(1, vec![edit(7, 7, "")])],
        None,
    );
    let out = out.unwrap();
    // Only the first empty insertion is taken; both are no-ops, so the text is unchanged.
    assert_eq!(out.on_disk, DOC);
    assert!(!out.result.written);
    assert_eq!(out.steps, 0);
}

#[test]
fn a_write_runs_the_six_steps_once() {
    let out = run(DOC, false, None, &[fix(0, vec![edit(7, 13, "firm")])], None).unwrap();
    assert!(out.result.written);
    assert_eq!(out.steps, 6);
}

#[test]
fn a_file_changed_at_the_verify_step_is_refused_and_keeps_the_other_bytes() {
    let other = "Another writer was here.\n";
    let refused = run(
        DOC,
        false,
        None,
        &[fix(0, vec![edit(7, 13, "firm")])],
        Some((Step::Verify, other)),
    );
    assert_eq!(refused.err(), Some(Refusal::Changed));
}
