//! A diagram rule's `exclude_blocks`, `text_type` and `allowlist` filter its hits through
//! `Engine::lint`, as they filter the matches of a lexical rule.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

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

/// Meta references in one paragraph.
const REFERENCES: usize = 40;

/// A paragraph with many meta references and an allowlist entry that holds none of them is
/// lowered once for the rule's allowlist, not once per reference. The test counts the
/// lowerings (`test-counters`), not time; the counter is per thread.
#[test]
fn a_paragraph_is_lowered_once_for_the_allowlist_of_a_rule() {
    let e = engine(
        "diagram-meta-reference",
        &json!({"scope": "prose", "allowlist": ["the retry queue path"]}),
    );
    let paragraph = "See the diagram below. ".repeat(REFERENCES);
    let before = slopvac_engine::allowlist_lowerings();
    let found = beside_a_diagram(&e, paragraph.trim_end());
    let lowerings = slopvac_engine::allowlist_lowerings() - before;
    assert_eq!(found.len(), REFERENCES);
    assert_eq!(lowerings, 1);
}

/// A restatement rule weighs whole paragraphs, so loading fails for one that sets
/// `exclude_blocks` or a `text_type` other than `any`, with the code
/// `rules-restatement-field`. Its `allowlist` loads.
#[rstest]
#[case::exclude_blocks(json!({"scope": "prose", "exclude_blocks": ["quote"]}), Some("rules-restatement-field"))]
#[case::text_type(json!({"scope": "prose", "text_type": "procedural"}), Some("rules-restatement-field"))]
#[case::allowlist(json!({"scope": "prose", "allowlist": ["the load balancer"]}), None)]
fn a_restatement_rule_loads_only_without_block_and_text_type_filters(
    #[case] fields: Value,
    #[case] refused: Option<&str>,
) {
    let rule = common::rule(
        "r",
        &json!({"kind": "structure", "check": "diagram-prose-restates-labels"}),
        &fields,
    );
    let loaded = slopvac_rules::RuleSet::from_sources(
        &slopvac_model::PackId::new("core").unwrap(),
        [category("diagram", &[rule])],
        &slopvac_rules::CompileOptions::default(),
    );
    if let Some(code) = refused {
        let errors = loaded.expect_err("the rule is refused");
        let codes: Vec<_> = errors.errors().iter().map(|e| e.kind.code()).collect();
        assert_eq!(codes, [Some(code)], "{errors}");
    } else {
        let set = loaded.unwrap();
        assert!(Engine::new(vec![set], settings()).is_ok());
    }
}

/// A fenced diagram with four labels that [`RESTATING`] names.
const NAMED_FENCE: &str = "```mermaid\nflowchart TD\n  A[Load Balancer] --> B[API Gateway]\n  B --> C[Auth Service]\n  C --> D[User Database]\n```\n";
/// A paragraph of more than 40 words that names every label of [`NAMED_FENCE`].
const RESTATING: &str = "Each request enters at the edge of the network. It reaches the load balancer first, and the balancer forwards it to the API gateway. The gateway asks the auth service to check the token, and the user database returns the account record. Responses travel back over the same path to the client.";
/// The quote of the restatement: from the first label word of [`RESTATING`] to the last.
const QUOTE: &str = "load balancer first, and the balancer forwards it to the API gateway. The gateway asks the auth service to check the token, and the user database";

/// A restatement reports the span from the first label word to the last, and its allowlist
/// drops it only when an allowlisted phrase holds that whole span: a phrase inside the span or
/// beside it does not.
#[rstest]
#[case::the_quote(QUOTE, Vec::<&str>::new())]
#[case::the_paragraph(RESTATING, Vec::<&str>::new())]
#[case::inside_the_quote("the API gateway", vec![QUOTE])]
#[case::overlapping_its_start("It reaches the load balancer first", vec![QUOTE])]
#[case::before_the_quote("the edge of the network", vec![QUOTE])]
fn a_restatement_is_allowlisted_only_by_a_phrase_that_holds_its_quote(
    #[case] allowed: &str,
    #[case] expected: Vec<&str>,
) {
    let e = engine(
        "diagram-prose-restates-labels",
        &json!({"scope": "prose", "allowlist": [allowed]}),
    );
    let source = format!("{RESTATING}\n\n{NAMED_FENCE}");
    assert_eq!(matched(&e, &Input::markdown("a.md", &source)), expected);
}
