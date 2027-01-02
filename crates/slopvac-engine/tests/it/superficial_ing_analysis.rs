//! `core:ai-tells-content-shape.superficial-ing-analysis` from the shipped core data: the list
//! of significance-claiming `-ing` verbs after a comma, as the rule shipped in 3.0.0-rc.17, and
//! its level. The part-of-speech reading of every trailing `-ing` clause is
//! `core:prose-discipline.trailing-participle-clause` (`trailing_participle_clause.rs`).
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use slopvac_engine::{Engine, Input};
use slopvac_model::Severity;

const RULE: &str = "core:ai-tells-content-shape.superficial-ing-analysis";

/// The matches of the rule on `markdown`, with their levels.
fn findings(engine: &Engine, markdown: &str) -> Vec<(String, Severity)> {
    engine
        .lint(&Input::markdown("a.md", markdown))
        .unwrap()
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str() == RULE)
        .map(|f| (f.matched_text().to_owned(), f.severity()))
        .collect()
}

/// Each input and the texts it must match. The rows that fire show that the rule is loaded, so
/// a silent row fails only on its own exclusion.
const CASES: &[(&str, &[&str])] = &[
    // The examples the rule shipped with in rc.17.
    (
        "The gate reads one config file, ensuring reliability.",
        &[", ensuring"],
    ),
    (
        "The release adds retries, highlighting our focus on stability.",
        &[", highlighting"],
    ),
    (
        "The cache sits on shared storage, allowing for faster builds.",
        &[", allowing for"],
    ),
    (
        "The retry limit is three, demonstrating how cautious the defaults are.",
        &[", demonstrating"],
    ),
    // The list needs no verb before the comma, and ignores case.
    (
        "The cache, allowing for faster builds.",
        &[", allowing for"],
    ),
    (
        "The new flag, Paving the way for plugins.",
        &[", Paving the way"],
    ),
    // An `-ing` verb off the list stays silent, with or without a verb before the comma.
    ("The job runs every night, keeping the cache warm.", &[]),
    ("We moved the job to a worker, freeing the main host.", &[]),
    // The list word must follow a comma and end at a word boundary.
    ("The gate keeps ensuring reliability.", &[]),
    ("The build has two stages, showcasings of the cache.", &[]),
];

#[test]
fn matches_the_listed_verbs_after_a_comma_at_error() {
    let engine = Engine::new(
        vec![common::shipped_rule(
            "ai-tells-content-shape",
            "superficial-ing-analysis",
        )],
        common::settings(),
    )
    .unwrap();
    let failures: Vec<String> = CASES
        .iter()
        .filter_map(|(input, want)| {
            let got = findings(&engine, input);
            let want: Vec<(String, Severity)> = want
                .iter()
                .map(|m| ((*m).to_owned(), Severity::Error))
                .collect();
            (got != want).then(|| format!("{input:?}: want {want:?}, got {got:?}"))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
