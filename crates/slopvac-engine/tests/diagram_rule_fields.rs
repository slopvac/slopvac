//! A diagram rule's `exclude_blocks`, `text_type` and `allowlist` filter its hits through
//! `Engine::lint`, as they filter the matches of a lexical rule.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(missing_docs, reason = "test crate: nothing public to document")]

mod common;

use common::{category, ruleset, settings};
use rstest::rstest;
use serde_json::{Value, json};
use slopvac_diagrams::Format;
use slopvac_engine::{Engine, Input};

const FENCE: &str = "```mermaid\nflowchart TD\n  A[Start] --> B[End]\n```\n";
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

fn matched(engine: &Engine, input: &Input<'_>) -> Vec<String> {
    engine
        .lint(input)
        .unwrap()
        .findings
        .iter()
        .map(|f| f.matched_text().to_owned())
        .collect()
}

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
