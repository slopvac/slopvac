//! Rule 195 (`diagram-prose-restates-labels`) on a paragraph that several diagrams share: what
//! a changed-line scope keeps, what an allowlist suppresses, and the work that the fences add
//! to a suppressed paragraph. The rule reports the whole paragraph, whichever diagram found it.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use common::{category, ruleset, settings};
use serde_json::json;
use slopvac_engine::{Engine, Input};
use slopvac_model::Finding;
use slopvac_parse::scan_work;

const RULE: &str = "core:diagram.r";

/// An engine whose one diagram rule, [`RULE`], is the restatement check with `allowlist`.
fn restatement_only(allowlist: &[&str]) -> Engine {
    restatement_with(&json!({"scope": "prose", "allowlist": allowlist}))
}

/// An engine whose one diagram rule, [`RULE`], is the restatement check with `fields`.
fn restatement_with(fields: &serde_json::Value) -> Engine {
    let rule = common::rule(
        "r",
        &json!({"kind": "structure", "check": "diagram-prose-restates-labels"}),
        fields,
    );
    Engine::new(
        vec![ruleset(vec![category("diagram", &[rule])])],
        settings(),
    )
    .unwrap()
}

/// The labels of the first of two diagrams beside [`SHARED_A`] and [`SHARED_B`].
const FIRST: &str =
    "flowchart TD\n  A[Load Balancer] --> B[API Gateway]\n  B --> C[Auth Service]\n";
/// The labels of the second diagram: they name words of the paragraph's second line only.
const SECOND: &str =
    "flowchart TD\n  A[User Database] --> B[Session Cache]\n  B --> C[Audit Log]\n";
/// The first source line of the shared paragraph: it holds every label word of [`FIRST`].
const SHARED_A: &str = "Requests reach the load balancer first, which forwards each one to the API gateway, and the gateway asks the auth service to check the token.";
/// The second source line of the shared paragraph: it holds every label word of [`SECOND`].
const SHARED_B: &str = "After that check passes, the user database returns the account record, the session cache keeps it warm, and the audit log records every access for later review by the operators.";
/// A phrase inside the paragraph, shorter than the reported whole paragraph.
const SHORT_PHRASE: &str = "load balancer first, which forwards each one to the API gateway, and the gateway asks the auth service";

/// A paragraph of two source lines, after a fence of `before` and before a fence of `after`,
/// and the one-based line of each of its lines.
fn shared_paragraph(before: Option<&str>, after: Option<&str>) -> (String, u32, u32) {
    let fence = |labels: &str| format!("```mermaid\n{labels}```\n");
    let head = before.map_or_else(String::new, |l| format!("{}\n", fence(l)));
    let tail = after.map_or_else(String::new, |l| format!("\n{}", fence(l)));
    let line_a = u32::try_from(head.matches('\n').count()).unwrap() + 1;
    let source = format!("{head}{SHARED_A}\n{SHARED_B}\n{tail}");
    (source, line_a, line_a + 1)
}

/// The paragraph between a fence of [`FIRST`] and a fence of [`SECOND`].
fn two_fences() -> (String, u32, u32) {
    shared_paragraph(Some(FIRST), Some(SECOND))
}

fn restatements(engine: &Engine, input: &Input<'_>) -> Vec<Finding> {
    engine
        .lint(input)
        .unwrap()
        .findings
        .into_iter()
        .filter(|f| f.rule_id().as_str() == RULE)
        .collect()
}

/// Asserts that a lint of `source` scoped to line `changed` keeps one restatement whose
/// lines hold `changed`.
fn assert_one_restatement_on(source: &str, changed: u32) {
    let range = changed..=changed;
    let input = Input::markdown("a.md", source).with_changed_lines(std::slice::from_ref(&range));
    let found = restatements(&restatement_only(&[]), &input);
    assert_eq!(found.len(), 1, "{found:#?}");
    let changed = changed as usize;
    let (first, last) = (
        found[0].start().line(),
        found[0].extent().unwrap().end.line(),
    );
    assert!(
        first <= changed && last >= changed,
        "lines {first}..={last} miss changed line {changed}"
    );
}

/// Each diagram finds the paragraph without the other, so neither control leans on the other.
#[rstest::rstest]
#[case::first_only(Some(FIRST), None)]
#[case::second_only(None, Some(SECOND))]
fn one_diagram_alone_keeps_the_paragraph_on_its_second_line(
    #[case] before: Option<&str>,
    #[case] after: Option<&str>,
) {
    let (source, _, changed) = shared_paragraph(before, after);
    assert_one_restatement_on(&source, changed);
}

/// Bead fixture 1: the paragraph both diagrams share survives when only its second line, which
/// holds no label of the first diagram, changed.
#[test]
fn a_shared_paragraph_survives_when_only_its_second_line_changed() {
    let (source, _, changed) = two_fences();
    assert_one_restatement_on(&source, changed);
}

/// A changed line outside the paragraph keeps none of its findings.
#[test]
fn a_changed_line_outside_the_shared_paragraph_keeps_no_restatement() {
    let (source, _, changed) = two_fences();
    let range = changed + 3..=changed + 3;
    let input = Input::markdown("a.md", &source).with_changed_lines(std::slice::from_ref(&range));
    let found = restatements(&restatement_only(&[]), &input);
    assert_eq!(found.len(), 0, "{found:#?}");
}

/// Two diagrams whose labels name different parts of one paragraph report it once.
#[test]
fn a_shared_paragraph_is_reported_once_whatever_each_diagram_names() {
    let (source, _, _) = two_fences();
    let found = restatements(&restatement_only(&[]), &Input::markdown("a.md", &source));
    assert_eq!(found.len(), 1, "{found:#?}");
}

/// An allowlist entry suppresses only a hit it equals or contains: a phrase shorter than the
/// paragraph leaves the finding, and the whole paragraph removes it.
#[rstest::rstest]
#[case::short_phrase(SHORT_PHRASE.to_owned(), 1)]
#[case::whole_paragraph(format!("{SHARED_A} {SHARED_B}"), 0)]
fn an_allowlist_entry_suppresses_only_a_hit_it_contains(
    #[case] entry: String,
    #[case] expected: usize,
) {
    let (source, _, _) = two_fences();
    let found = restatements(
        &restatement_only(&[&entry]),
        &Input::markdown("a.md", &source),
    );
    assert_eq!(found.len(), expected, "{found:#?}");
}

/// The number of fences beside the paragraph of [`fence_work`].
const FENCE_COUNT: usize = 60;

/// A markup run that holds no label word; each one projects to several tokens.
const FILLER_RUN: &str = "**filler** ";

/// A sentence that holds no label word.
const FILLER: &str = "The team reviews each request and records the outcome for the operators. ";

/// The projection work that [`FENCE_COUNT`] fences add to a lint of one paragraph, and the
/// findings of the lint with the fences. Every fence finds the same whole paragraph, which
/// holds `runs` of [`FILLER_RUN`].
fn fence_work(engine: &Engine, directive: &str, runs: usize) -> (usize, usize) {
    let paragraph = format!(
        "{directive}{lead}The load balancer forwards each request to the API gateway, which asks the auth service. {interior}{lead}\n\n",
        lead = FILLER.repeat(20),
        interior = FILLER_RUN.repeat(runs),
    );
    let fences = format!("```mermaid\n{FIRST}```\n\n").repeat(FENCE_COUNT);
    let lint = |source: &str| {
        let before = scan_work();
        let findings = restatements(engine, &Input::markdown("a.md", source)).len();
        (scan_work() - before, findings)
    };
    let (alone, _) = lint(&paragraph);
    let (with_fences, findings) = lint(&format!("{paragraph}{fences}"));
    (with_fences - alone, findings)
}

/// Bead fixture 2: a suppressed paragraph is not mapped through its projection once for each
/// fence. Doubling the interior adds work within a few reads of the added bytes. The
/// unsuppressed lint shows that the same paragraph and fences do produce a finding.
#[rstest::rstest]
#[case::disable_block(json!({"scope": "prose"}), "<!-- slopvac-disable -->\n\n")]
#[case::disable_next_line(json!({"scope": "prose"}), "<!-- slopvac-disable-next-line -->\n")]
#[case::exception_detector(
    json!({"scope": "prose", "exceptions": [{"name": "quotation", "detector": "quotation"}]}),
    "<!-- slopvac-disable -->\n\n"
)]
fn a_suppressed_shared_paragraph_is_not_walked_for_every_fence(
    #[case] fields: serde_json::Value,
    #[case] directive: &str,
) {
    const RUNS: usize = 100;
    let engine = restatement_with(&fields);
    assert_eq!(fence_work(&engine, "", RUNS).1, 1, "positive control");
    let (short, short_findings) = fence_work(&engine, directive, RUNS);
    let (long, long_findings) = fence_work(&engine, directive, 2 * RUNS);
    assert_eq!((short_findings, long_findings), (0, 0));
    let added = long.saturating_sub(short);
    assert!(
        added <= 4 * RUNS * FILLER_RUN.len(),
        "{FENCE_COUNT} fences read {added} more for {} more bytes",
        RUNS * FILLER_RUN.len()
    );
}
