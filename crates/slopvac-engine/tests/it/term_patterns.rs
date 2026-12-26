//! The `patterns` of the terms files: a match exempts its span from the lexical rules, as an
//! occurrence of a term does, and a pattern the engine cannot bound is refused at load.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use common::{engine, matched, rule};
use rstest::rstest;
use serde_json::json;
use slopvac_engine::{Engine, EngineError, Input, check_term_pattern};
use slopvac_terms::{EntryProblem, TermPattern};

fn pattern(source: &str) -> TermPattern {
    TermPattern {
        pattern: source.to_owned(),
        description: None,
    }
}

/// A lexical rule that flags `ACME` and `now`, with `patterns` as the terms patterns.
fn with_patterns(patterns: &[&str]) -> Engine {
    let flags = rule(
        "flags",
        &json!({"kind": "pattern", "pattern": r"\bACME\b|\bnow\b", "match_all_caps": true}),
        &json!({}),
    );
    let patterns: Vec<TermPattern> = patterns.iter().map(|p| pattern(p)).collect();
    engine(&[flags]).with_term_patterns(&patterns).unwrap()
}

fn found(engine: &Engine, text: &str) -> Vec<String> {
    let doc = engine.lint(&Input::markdown("a.md", text)).unwrap();
    matched(&doc).into_iter().map(str::to_owned).collect()
}

#[test]
fn a_pattern_match_exempts_a_finding_inside_it_and_not_one_beside_it() {
    let text = "Ünïcode **text** cites ACME-STD-12 now, and ACME alone.\n";
    assert_eq!(found(&with_patterns(&[]), text), ["ACME", "now", "ACME"]);
    assert_eq!(
        found(&with_patterns(&[r"\bACME-STD-\d+\b"]), text),
        ["now", "ACME"]
    );
}

#[test]
fn a_match_that_consumes_no_text_exempts_nothing() {
    // `\K` ends the match where it starts, so the pattern passes the load check but its
    // matches are empty.
    let text = "It cites ACME-STD-12.\n";
    assert_eq!(found(&with_patterns(&[r"ACME-STD-\d+\K"]), text), ["ACME"]);
}

#[rstest]
#[case::too_long(&"a".repeat(8193), EntryProblem::PatternTooLong)]
#[case::invalid("ACME-(", EntryProblem::PatternInvalid)]
#[case::unbounded_lookaround(r"^(?=[A-Z]*-)ACME", EntryProblem::PatternUnbounded)]
#[case::unchecked_syntax(r"(?x) ACME", EntryProblem::PatternUnbounded)]
#[case::optional(r"(?:ACME-\d+)?", EntryProblem::PatternEmptyMatch)]
#[case::lookahead_only(r"(?=ACME)", EntryProblem::PatternEmptyMatch)]
#[case::empty_alternative(r"ACME-\d+|", EntryProblem::PatternEmptyMatch)]
fn a_pattern_the_engine_cannot_bound_is_refused(
    #[case] source: &str,
    #[case] problem: EntryProblem,
) {
    assert_eq!(check_term_pattern(source).err(), Some(problem));
}

#[test]
fn an_engine_refuses_a_refused_pattern_by_its_place() {
    let flags = rule(
        "flags",
        &json!({"kind": "pattern", "pattern": "x"}),
        &json!({}),
    );
    let refused = engine(&[flags]).with_term_patterns(&[pattern(r"\bOK-\d+\b"), pattern("(")]);
    assert!(matches!(refused, Err(EngineError::Terms(_))));
}
