//! `core:orwell.compound-preposition` under `--fix`, run from the shipped rule data
//! (slopvac-sc49.65). A fix is written only where the one-word swap keeps the meaning: the
//! review of the corpus fixes found `used in order to` (`used to` reads as a habit), `prior
//! to and including` (`before` drops the boundary) and `with regard to` (`about` is not
//! `regarding`) that change it, so those report with no fix. Each case is one document: the
//! exact text the fix writes, and the matched texts.

use crate::common::{core_set, engine, matched, read_json, root, settings};
use rstest::rstest;
use serde_json::Value;
use slopvac_engine::{Engine, Input, fix_document};

/// The shipped `compound-preposition` rule, whole, as JSON.
#[expect(
    clippy::expect_used,
    reason = "test helper: a missing rule is a failed test"
)]
fn rule() -> Value {
    let doc = read_json(&root().join("crates/slopvac-plugin-loader/core/categories/orwell.json"));
    doc["rules"]
        .as_array()
        .expect("orwell.json lists rules")
        .iter()
        .find(|r| r["id"] == "compound-preposition")
        .expect("orwell.json has the compound-preposition rule")
        .clone()
}

/// Lints `text` as Markdown, then fixes it: the fixed text and the matched texts.
#[expect(
    clippy::unwrap_used,
    reason = "test helper: an engine error is a failed test"
)]
fn fix(engine: &Engine, text: &str) -> (String, Vec<String>) {
    let input = Input::markdown("a.md", text);
    let doc = engine.lint(&input).unwrap();
    let found = matched(&doc).into_iter().map(str::to_owned).collect();
    let report = fix_document(engine, &input, &doc, None).unwrap();
    (report.text, found)
}

#[rstest]
// The swaps that keep the meaning.
#[case::in_order_to("Restart in order to apply it.", "Restart to apply it.", &["in order to"])]
#[case::sentence_start("In order to apply it, restart.", "To apply it, restart.", &["In order to"])]
#[case::prior_to_version("Docker versions prior to 18.09 differ.", "Docker versions before 18.09 differ.", &["prior to"])]
#[case::prior_to_start("Prior to **v1.0**, the flag differed.", "Before **v1.0**, the flag differed.", &["Prior to"])]
#[case::subsequent_to("It prints subsequent to each save.", "It prints after each save.", &["subsequent to"])]
#[case::due_to_the_fact("We stop due to the fact that it fails.", "We stop because it fails.", &["due to the fact that"])]
#[case::in_the_event("Wait in the event that the lock is held.", "Wait if the lock is held.", &["in the event that"])]
// `used in order to` is not `used to`: report it, write nothing.
#[case::used_in_order_to("The flag is used in order to apply it.", "The flag is used in order to apply it.", &["used in order to"])]
#[case::used_in_order_to_start("Used in order to apply it.", "Used in order to apply it.", &["Used in order to"])]
#[case::use_in_order_to("Use it in order to apply it.", "Use it to apply it.", &["in order to"])]
// `prior to and including` keeps its boundary only as `up to and including`.
#[case::prior_to_and_including(
    "Only the code prior to and including the yield runs.",
    "Only the code prior to and including the yield runs.",
    &["prior to and"]
)]
#[case::prior_to_two_spaces_and(
    "Only the code prior to  and including the yield runs.",
    "Only the code prior to  and including the yield runs.",
    &["prior to  and"]
)]
// `with regard to` is `regarding`, not `about`.
#[case::with_regard_to("It differs with regard to the type.", "It differs with regard to the type.", &["with regard to"])]
#[case::in_regard_to("It differs in regard to the type.", "It differs in regard to the type.", &["in regard to"])]
#[case::with_reference_to("See the notes with reference to the type.", "See the notes with reference to the type.", &["with reference to"])]
fn compound_preposition_fix_writes(
    #[case] text: &str,
    #[case] want: &str,
    #[case] want_matched: &[&str],
) {
    let (fixed, found) = fix(&engine(&[rule()]), text);
    assert_eq!(
        (fixed.as_str(), found),
        (want, want_matched.iter().map(|s| (*s).to_owned()).collect())
    );
}

/// The withheld shapes stay as written under the whole core plugin: `prose-craft.wordiness`
/// lists `in order to`, `prior to` and the `regard` phrases too, and its fix would write the
/// swap this rule withholds.
#[rstest]
#[case::used_in_order_to("The flag is used in order to apply it.", "used in order to")]
#[case::used_in_order_to_start("Used in order to apply it.", "Used in order to")]
#[case::prior_to_and_including(
    "Only the code prior to and including the yield runs.",
    "prior to and"
)]
#[case::prior_to_two_spaces_and(
    "Only the code prior to  and including the yield runs.",
    "prior to  and"
)]
#[case::with_regard_to("It differs with regard to the type.", "with regard to")]
#[case::in_regard_to("It differs in regard to the type.", "in regard to")]
#[case::with_reference_to("See the notes with reference to the type.", "with reference to")]
fn compound_preposition_withheld_under_the_core_plugin(
    #[case] text: &str,
    #[case] want_matched: &str,
) {
    let engine = Engine::new(vec![core_set()], settings()).unwrap();
    let input = Input::markdown("a.md", text);
    let doc = engine.lint(&input).unwrap();
    let compound: Vec<&str> = doc
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str() == "core:orwell.compound-preposition")
        .map(slopvac_model::Finding::matched_text)
        .collect();
    let fixed = fix_document(&engine, &input, &doc, None).unwrap().text;
    assert_eq!((fixed.as_str(), compound), (text, vec![want_matched]));
}
