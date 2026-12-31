//! `core:ai-tells-structure.blanket-universal-density`, run from the shipped rule data: a page
//! with more than 3 blanket `every` per 1,000 words gets one finding that lists the lines
//! (slopvac-8l4.24.208).

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common::{category, engine, id, read_json, root, ruleset, settings};
use rstest::rstest;
use serde_json::Value;
use slopvac_engine::{Engine, Input};
use slopvac_model::Document;
use std::collections::BTreeMap;

const ID: &str = "blanket-universal-density";

fn density_rule() -> Value {
    let category = read_json(
        &root().join("crates/slopvac-plugin-loader/core/categories/ai-tells-structure.json"),
    );
    category["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == ID)
        .expect("the shipped rule")
        .clone()
}

fn density() -> Engine {
    engine(&[density_rule()])
}

fn lint(text: &str) -> Document {
    density().lint(&Input::markdown("a.md", text)).unwrap()
}

/// A page of `words` prose words: one line per `every` phrase, each `"<phrase> rule."`, then
/// filler lines of ten words.
fn page(words: usize, phrases: &[&str]) -> String {
    let mut out = String::new();
    let mut left = words;
    for phrase in phrases {
        out.push_str(phrase);
        out.push_str(" rule.\n\n");
        left -= phrase.split(' ').count() + 1;
    }
    while left > 0 {
        let n = left.min(10);
        out.push_str(&vec!["word"; n].join(" "));
        out.push_str(".\n\n");
        left -= n;
    }
    out
}

#[rstest]
// 3 in 1,034 words is 2.90 per 1,000.
#[case::just_under(1034, &["every", "every", "every"], false)]
// 3 in 967 words is 3.10 per 1,000.
#[case::just_over(967, &["every", "every", "every"], true)]
// Time phrases and `not every` are not blanket universals. Under 333 words, one match that
// leaks is over 3 per 1,000, so each exemption must hold.
#[case::time_phrases_and_not_every(
    300,
    &["every day", "every 5 minutes", "every other", "not every", "not  every", "Every week"],
    false
)]
#[case::capitalised(600, &["Every", "every", "Every"], true)]
fn the_rule_flags_a_page_over_three_blanket_every_per_thousand_words(
    #[case] words: usize,
    #[case] phrases: &[&str],
    #[case] fires: bool,
) {
    let doc = lint(&page(words, phrases));
    let ours = doc
        .findings
        .iter()
        .filter(|f| f.rule_id().local().ends_with(ID))
        .count();
    assert_eq!(ours, usize::from(fires), "{words} words, {phrases:?}");
}

#[test]
fn one_finding_per_page_lists_the_lines_of_its_matches() {
    // Six matches on lines 1, 3, 5, 7 and 9; line 9 holds two.
    let text = page(1000, &["every", "every", "every", "every", "every every"]);
    let doc = lint(&text);
    assert_eq!(doc.findings.len(), 1);
    let finding = &doc.findings[0];
    assert_eq!(finding.start().line(), 1);
    assert!(finding.extent().is_none(), "a page finding has no range");
    assert_eq!(
        finding.message().as_str(),
        "universal density: 6.00 \"every\" per 1000 words, on lines 1, 3, 5, 7, 9 -- name the \
         set, the count or the condition, and keep \"every\" where the universal is the fact the \
         reader needs."
    );
}

/// The rule's findings on `text` when the settings set its threshold to `threshold`.
fn findings_at(threshold: f64, text: &str) -> usize {
    let mut settings = settings();
    settings.rule_thresholds = BTreeMap::from([(id(&format!("core:cat.{ID}")), threshold)]);
    let engine = Engine::new(
        vec![ruleset(vec![category("cat", &[density_rule()])])],
        settings,
    )
    .unwrap();
    engine
        .lint(&Input::markdown("a.md", text))
        .unwrap()
        .findings
        .len()
}

/// A threshold in the settings replaces the rule's own `3` in both directions, and the rule
/// keeps its comparison (`docs/contract/config.md`, section 4, `rule_thresholds`).
#[rstest]
// 2.90 per 1,000 is under 3 and over 2.
#[case::lowered(2.0, 1034, true)]
// 3.10 per 1,000 is over 3 and under 4.
#[case::raised(4.0, 967, false)]
// `gt`: a page exactly at the threshold does not fire. 3 in 1,000 words is 3.00.
#[case::at_the_threshold(3.0, 1000, false)]
fn a_threshold_in_the_settings_replaces_the_rules_own(
    #[case] threshold: f64,
    #[case] words: usize,
    #[case] fires: bool,
) {
    let text = page(words, &["every", "every", "every"]);
    assert_eq!(findings_at(threshold, &text), usize::from(fires));
}
