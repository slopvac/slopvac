//! Rule 195 (`diagram-prose-restates-labels`) on a paragraph that several diagrams share: what
//! a changed-line scope keeps, and the work that distinct suppressed quotes of the paragraph
//! add. The assertions hold for a whole-paragraph span and for a narrower quote alike.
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
/// The quote of [`FIRST`] in the shared paragraph when the span is the label words.
const FIRST_QUOTE: &str = "load balancer first, which forwards each one to the API gateway, and the gateway asks the auth service";

/// A paragraph of two source lines between a fence of [`FIRST`] and a fence of [`SECOND`],
/// and the one-based line of each of its lines.
fn two_fences() -> (String, u32, u32) {
    let head = format!("```mermaid\n{FIRST}```\n\n");
    let line_a = u32::try_from(head.matches('\n').count()).unwrap() + 1;
    let source = format!("{head}{SHARED_A}\n{SHARED_B}\n\n```mermaid\n{SECOND}```\n");
    (source, line_a, line_a + 1)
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

/// Bead fixture 1: the first diagram's quote lies on an unchanged line, the second diagram's
/// on the changed line. The paragraph's one finding touches the changed line.
#[test]
fn a_quote_on_an_unchanged_line_does_not_hide_one_on_a_changed_line() {
    let (source, _, changed) = two_fences();
    let ranges = [changed..=changed];
    let input = Input::markdown("a.md", &source).with_changed_lines(&ranges);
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

/// A changed line outside the paragraph keeps none of its findings.
#[test]
fn a_changed_line_outside_the_shared_paragraph_keeps_no_restatement() {
    let (source, _, changed) = two_fences();
    let ranges = [changed + 3..=changed + 3];
    let input = Input::markdown("a.md", &source).with_changed_lines(&ranges);
    assert!(restatements(&restatement_only(&[]), &input).is_empty());
}

/// Two diagrams whose labels name different parts of one paragraph report it once.
#[test]
fn a_shared_paragraph_is_reported_once_whatever_each_diagram_names() {
    let (source, _, _) = two_fences();
    let found = restatements(&restatement_only(&[]), &Input::markdown("a.md", &source));
    assert_eq!(found.len(), 1, "{found:#?}");
}

/// An allowlisted phrase that holds the first diagram's quote does not silence the paragraph.
#[test]
fn an_allowlisted_first_quote_does_not_silence_the_shared_paragraph() {
    let (source, _, _) = two_fences();
    let found = restatements(
        &restatement_only(&[FIRST_QUOTE]),
        &Input::markdown("a.md", &source),
    );
    assert_eq!(found.len(), 1, "{found:#?}");
}

/// The number of fences beside the paragraph of [`interior_work`], each with its own last label.
const DISTINCT: usize = 60;

/// A markup run that holds no label word; each one projects to several tokens.
const FILLER_RUN: &str = "**filler** ";

/// A sentence that holds no label word.
const FILLER: &str = "The team reviews each request and records the outcome for the operators. ";

/// The last label word of fence `i`: letters only, so it is one content word.
fn tail_word(i: usize) -> String {
    let letter = |n: usize| char::from(b'a' + u8::try_from(n % 26).unwrap());
    format!("zz{}{}", letter(i / 26), letter(i))
}

/// The projection work that [`DISTINCT`] fences add to a lint of one suppressed paragraph,
/// and the findings of the lint with the fences. Fence `i` labels `Load Balancer`,
/// `API Gateway` and [`tail_word`]`(i)`, so each fence quotes a different span of the
/// paragraph, and every span holds the `runs` of [`FILLER_RUN`] between them.
fn interior_work(engine: &Engine, directive: &str, runs: usize) -> (usize, usize) {
    let tails: Vec<String> = (0..DISTINCT).map(tail_word).collect();
    let paragraph = format!(
        "{directive}{lead}The load balancer forwards each request to the API gateway. {interior}The request then visits {tails} in turn. {lead}\n\n",
        lead = FILLER.repeat(20),
        interior = FILLER_RUN.repeat(runs),
        tails = tails.join(", "),
    );
    let fences: String = tails
        .iter()
        .map(|t| format!("```mermaid\nflowchart TD\n  A[Load Balancer] --> B[API Gateway]\n  B --> C[{t}]\n```\n\n"))
        .collect();
    let lint = |source: &str| {
        let before = scan_work();
        let findings = restatements(engine, &Input::markdown("a.md", source)).len();
        (scan_work() - before, findings)
    };
    let (alone, _) = lint(&paragraph);
    let (with_fences, findings) = lint(&format!("{paragraph}{fences}"));
    (with_fences - alone, findings)
}

/// Bead fixture 2: distinct overlapping quotes of one paragraph that a directive suppresses do
/// not each walk the shared interior. Doubling the interior adds work within a few reads of
/// the added bytes, however many fences quote it.
#[rstest::rstest]
#[case::disable_block(json!({"scope": "prose"}), "<!-- slopvac-disable -->\n\n")]
#[case::disable_next_line(json!({"scope": "prose"}), "<!-- slopvac-disable-next-line -->\n")]
#[case::exception_detector(
    json!({"scope": "prose", "exceptions": [{"name": "quotation", "detector": "quotation"}]}),
    "<!-- slopvac-disable -->\n\n"
)]
fn distinct_suppressed_quotes_do_not_each_walk_the_shared_interior(
    #[case] fields: serde_json::Value,
    #[case] directive: &str,
) {
    const RUNS: usize = 100;
    let engine = restatement_with(&fields);
    let (short, short_findings) = interior_work(&engine, directive, RUNS);
    let (long, long_findings) = interior_work(&engine, directive, 2 * RUNS);
    assert_eq!((short_findings, long_findings), (0, 0));
    let added = long.saturating_sub(short);
    assert!(
        added <= 4 * RUNS * FILLER_RUN.len(),
        "{DISTINCT} fences read {added} more for {} more bytes",
        RUNS * FILLER_RUN.len()
    );
}
