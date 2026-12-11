//! A diagram rule's `exclude_blocks`, `text_type` and `allowlist` filter its hits through
//! `Engine::lint`, as they filter the matches of a lexical rule.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

mod common;

use common::{category, ruleset, settings};
use rstest::rstest;
use serde_json::{Value, json};
use slopvac_diagrams::Format;
use slopvac_engine::{Engine, Input};

/// A fenced diagram with two short labels.
const FENCE: &str = "```mermaid\nflowchart TD\n  A[Start] --> B[End]\n```\n";
/// A label of more than four words.
const LONG_LABEL: &str = "This label has far too many words in it";

/// An engine with one rule of the diagram signal `check` in the category `diagram`.
fn engine(check: &str, fields: &Value) -> Engine {
    let rule = common::rule("r", &json!({"kind": "structure", "check": check}), fields);
    Engine::new(
        vec![ruleset(vec![category("diagram", &[rule])])],
        settings(),
    )
    .unwrap()
}

/// The matched text of each finding for `paragraph` before a fenced diagram.
fn beside_a_diagram(engine: &Engine, paragraph: &str) -> Vec<String> {
    let source = format!("{paragraph}\n\n{FENCE}");
    matched(engine, &Input::markdown("a.md", &source))
}

/// The matched text of each finding of `engine` for `input`.
fn matched(engine: &Engine, input: &Input<'_>) -> Vec<String> {
    engine
        .lint(input)
        .unwrap()
        .findings
        .iter()
        .map(|f| f.matched_text().to_owned())
        .collect()
}

/// A prose check reports nothing in a block that its `exclude_blocks` names.
#[rstest]
#[case::quote("quote", "> See the diagram below for details.")]
#[case::list_item("list-item", "- See the diagram below for details.")]
fn a_prose_check_reports_nothing_in_a_block_it_excludes(
    #[case] block: &str,
    #[case] excluded: &str,
) {
    let e = engine(
        "diagram-meta-reference",
        &json!({"scope": "prose", "exclude_blocks": [block]}),
    );
    assert_eq!(beside_a_diagram(&e, excluded), Vec::<String>::new());
    assert_eq!(
        beside_a_diagram(&e, "See the diagram below for details."),
        ["the diagram below"]
    );
}

/// A prose check limited to a text type reports only in sentences of that type.
#[test]
fn a_prose_check_limited_to_a_text_type_reports_only_sentences_of_that_type() {
    let e = engine(
        "diagram-meta-reference",
        &json!({"scope": "prose", "text_type": "procedural"}),
    );
    assert_eq!(
        beside_a_diagram(&e, "Check the diagram below."),
        ["the diagram below"]
    );
    assert_eq!(
        beside_a_diagram(&e, "The diagram below shows the request flow."),
        Vec::<String>::new()
    );
}

/// A prose check drops a hit whose phrase its allowlist names.
#[test]
fn a_prose_check_does_not_report_an_allowlisted_phrase() {
    let e = engine(
        "diagram-meta-reference",
        &json!({"scope": "prose", "allowlist": ["The Diagram Below"]}),
    );
    assert_eq!(
        beside_a_diagram(&e, "See the diagram below for details."),
        Vec::<String>::new()
    );
    assert_eq!(
        beside_a_diagram(&e, "As shown in the diagram, requests fan out."),
        ["As shown in the diagram"]
    );
}

/// A label check drops a label that its allowlist names, in a diagram file and in a fence.
#[rstest]
#[case::diagram_file(Input::diagram(
    "flow.mmd",
    "flowchart TD\n  A[This label has far too many words in it] --> B[End]\n",
    Format::Mermaid,
))]
#[case::fenced(Input::markdown(
    "a.md",
    "Intro.\n\n```mermaid\nflowchart TD\n  A[This label has far too many words in it] --> B[End]\n```\n",
))]
fn a_label_check_does_not_report_an_allowlisted_label(#[case] input: Input<'_>) {
    let listed = engine(
        "diagram-label-run-on",
        &json!({"scope": "diagram-label", "allowlist": [LONG_LABEL]}),
    );
    assert_eq!(matched(&listed, &input), Vec::<String>::new());
    let other = engine(
        "diagram-label-run-on",
        &json!({"scope": "diagram-label", "allowlist": ["Retry queue"]}),
    );
    assert_eq!(matched(&other, &input), [LONG_LABEL]);
}

/// An allowlisted phrase that holds the hit drops it.
#[test]
fn a_prose_check_does_not_report_a_phrase_inside_a_longer_allowlisted_phrase() {
    let e = engine(
        "diagram-meta-reference",
        &json!({"scope": "prose", "allowlist": ["the diagram below for details"]}),
    );
    assert_eq!(
        beside_a_diagram(&e, "See the diagram below for details."),
        Vec::<String>::new()
    );
    assert_eq!(
        beside_a_diagram(&e, "See the diagram below for more."),
        ["the diagram below"]
    );
}

/// An allowlisted phrase matches the projected text, so markup does not break it.
#[test]
fn a_prose_check_matches_an_allowlisted_phrase_through_markup() {
    let paragraph = "See the **diagram** below for details.";
    let listed = engine(
        "diagram-meta-reference",
        &json!({"scope": "prose", "allowlist": ["the diagram below"]}),
    );
    assert_eq!(beside_a_diagram(&listed, paragraph), Vec::<String>::new());
    let other = engine(
        "diagram-meta-reference",
        &json!({"scope": "prose", "allowlist": ["Retry queue"]}),
    );
    assert_eq!(beside_a_diagram(&other, paragraph).len(), 1);
}

/// A fenced diagram with four labels that `RESTATING` restates.
const LABELS: &str = "```mermaid\nflowchart TD\n  A[Load Balancer] --> B[API Gateway]\n  B --> C[Auth Service]\n  C --> D[User Database]\n```\n";
/// Descriptive prose that restates the labels of `LABELS`.
const RESTATING: &str = "Requests reach the load balancer first. The balancer forwards each request to the API gateway. The gateway asks the auth service to check the token, and then the user database returns the account record for that user. Responses travel back through the same path to the client over the network connection.";

/// The number of findings for a short `before` paragraph, the fenced diagram, and `after`.
fn restates(fields: &Value, before: &str, after: &str) -> usize {
    let e = engine("diagram-prose-restates-labels", fields);
    let source = format!("{before}\n\n{LABELS}\n{after}\n");
    e.lint(&Input::markdown("a.md", &source))
        .unwrap()
        .findings
        .len()
}

/// A neighbour that the rule excludes gives no evidence: its words and label mentions do not
/// count towards a restatement reported on the other neighbour.
#[rstest]
#[case::excluded_block(
    json!({"scope": "prose", "exclude_blocks": ["quote"]}),
    "Check the request path.",
    format!("> {RESTATING}")
)]
#[case::other_text_type(
    json!({"scope": "prose", "text_type": "procedural"}),
    "Check the request path.",
    RESTATING.to_owned()
)]
fn prose_restates_labels_reads_no_evidence_from_a_neighbour_it_excludes(
    #[case] fields: Value,
    #[case] before: &str,
    #[case] after: String,
) {
    assert_eq!(restates(&fields, before, &after), 0);
    assert_eq!(restates(&json!({"scope": "prose"}), before, &after), 1);
}

/// A meta reference is filtered by the sentence and the span it matches, not by the paragraph
/// it sits in: a later sentence of the rule's text type, or inline code elsewhere in the
/// paragraph, leaves the hit in place.
#[rstest]
#[case::later_sentence_of_the_type(
    json!({"scope": "prose", "text_type": "procedural"}),
    "The request flow is stable. Check the diagram below."
)]
#[case::code_span_elsewhere(
    json!({"scope": "prose", "exclude_blocks": ["code-span"]}),
    "Run `make` first. See the diagram below for details."
)]
fn a_meta_reference_is_filtered_by_its_own_sentence_and_span(
    #[case] fields: Value,
    #[case] paragraph: &str,
) {
    let e = engine("diagram-meta-reference", &fields);
    assert_eq!(beside_a_diagram(&e, paragraph), ["the diagram below"]);
}

/// Procedural sentences that restate the labels, after one descriptive sentence.
const RESTATING_STEPS: &str = "The flow is stable. Send each request to the load balancer first. Send the request from the load balancer to the API gateway. Check the token with the auth service before the gateway continues. Read the account record from the user database for that user. Send the response back to the client through the same path.";

/// A restatement reads the sentences of the rule's text type in each neighbour, wherever they
/// sit in the paragraph, and inline code that the rule excludes does not drop the paragraph.
#[rstest]
#[case::later_sentences_of_the_type(
    json!({"scope": "prose", "text_type": "procedural"}),
    RESTATING_STEPS.to_owned(),
    1
)]
#[case::only_the_first_sentence_of_the_type(
    json!({"scope": "prose", "text_type": "procedural"}),
    format!("Check the request path. {RESTATING}"),
    0
)]
#[case::code_span_elsewhere(
    json!({"scope": "prose", "exclude_blocks": ["code-span"]}),
    format!("Run `make` first. {RESTATING}"),
    1
)]
fn prose_restates_labels_reads_the_sentences_and_spans_the_rule_may_read(
    #[case] fields: Value,
    #[case] before: String,
    #[case] expected: usize,
) {
    assert_eq!(restates(&fields, &before, "Done."), expected);
}
