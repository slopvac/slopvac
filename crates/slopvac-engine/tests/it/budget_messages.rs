//! Each budget a document can pass has its own refusal text: the text names the budget that
//! ran out and its limit, and holds none of the document.
#![cfg(unix)]

use crate::common;

use rstest::rstest;
use serde_json::json;
use slopvac_engine::{Engine, Input};

/// The text of every cell of the table-cell case: a word the message must not repeat.
const CELL_MARKER: &str = "zq";

fn engine() -> Engine {
    common::engine(&[common::tokens("r", "leverage", &json!({}))])
}

#[rstest]
#[case::tags(common::over_the_tag_ceiling(), "context tags")]
#[case::sentences(common::over_the_sentence_budget(), "sentences")]
#[case::table_cells(common::over_the_cell_budget(CELL_MARKER), "table cells")]
fn nightly_a_refusal_names_its_budget_and_limit_and_none_of_the_document(
    #[case] input: (String, usize),
    #[case] noun: &str,
) {
    let (source, limit) = input;
    let error = engine()
        .lint(&Input::markdown("a.md", &source))
        .map(|d| d.findings.len())
        .expect_err("the document passes a budget");
    let message = error.to_string();
    let expected = format!("the document has more than {limit} {noun}");
    assert!(message.starts_with(&expected), "{message}");
    assert!(
        !message.contains("must") && !message.contains("Go.") && !message.contains(CELL_MARKER),
        "{message}"
    );
}
