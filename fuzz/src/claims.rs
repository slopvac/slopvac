//! The `claims_compare` target: how it reads its input, and what it asserts of a report.
//!
//! The input is the original text, then a NUL byte, then the revised text.

use slopvac_agents::claims::{Report, compare};

use crate::text::prefix;

/// The least alignment work a comparison may be allowed before it is refused,
/// `crates/slopvac-agents/src/claims/align.rs:41`. The allowance grows with the segments.
pub const WORK_FLOOR: u64 = 16_000_000;
/// The code of a text that the tokenizer or splitter fails on, `error.rs:268`.
pub const CODE_TEXT_FAILED: &str = "claims-text-failed";
/// The code of a text past a budget, `error.rs:13`.
pub const CODE_BUDGET: &str = "context-budget-exceeded";
/// The budget of the alignment work, `error.rs:21`.
pub const BUDGET_WORK: &str = "claims-alignment-work";
/// The budget of the sentences of a text, `crates/slopvac-context/src/error.rs`.
pub const BUDGET_SENTENCES: &str = "sentences";
/// The share of a dropped sentence's tokens below which it is a fact candidate, `claims.rs:32`.
pub const COVERED: f64 = 0.6;

/// The two texts of an input: the bytes before the first NUL byte, and those after it. An
/// input with no NUL byte compares a text with itself.
#[must_use]
pub fn split(data: &[u8]) -> (&str, &str) {
    match data.iter().position(|b| *b == 0) {
        Some(at) => (
            prefix(data.get(..at).unwrap_or_default()),
            prefix(data.get(at + 1..).unwrap_or_default()),
        ),
        None => (prefix(data), prefix(data)),
    }
}

/// Compare the two texts and check the report.
///
/// # Panics
/// When the report or the error breaks a property.
pub fn check(original: &str, revised: &str) {
    match compare(original, revised) {
        Ok(report) => {
            assert_report_sound(&report);
            if original == revised {
                let s = &report.summary;
                assert!(report.claims.is_empty(), "{:?}", report.claims);
                assert!(report.dropped.is_empty(), "{:?}", report.dropped);
                assert_eq!(s.unchanged, s.original_sentences);
                assert_eq!(s.unchanged, s.revised_sentences);
            }
        }
        Err(error) => {
            assert!(
                error.code() == CODE_TEXT_FAILED || error.code() == CODE_BUDGET,
                "{} {error}",
                error.code()
            );
            if let Some((budget, limit)) = error.budget() {
                assert!(error.code() == CODE_BUDGET, "{budget}");
                match budget {
                    BUDGET_WORK => assert!(limit as u64 >= WORK_FLOOR, "{limit}"),
                    BUDGET_SENTENCES => {}
                    other => panic!("an unlisted budget: {other}"),
                }
            }
        }
    }
}

/// The counts of a report agree with its lists, and each claim and dropped sentence is
/// well formed.
///
/// # Panics
/// On the first property that fails.
pub fn assert_report_sound(report: &Report) {
    let s = &report.summary;
    assert_eq!(s.revised_sentences, s.unchanged + s.changed + s.added);
    assert_eq!(s.original_sentences, s.unchanged + s.changed + s.dropped);
    assert_eq!(report.claims.len(), s.changed + s.added);
    assert_eq!(report.dropped.len(), s.dropped);
    assert_eq!(
        report.claims.iter().filter(|c| c.change == "added").count(),
        s.added
    );
    let mut line = 0;
    for claim in &report.claims {
        assert!(claim.line >= line && claim.line >= 1, "{claim:?}");
        line = claim.line;
        assert!((0.0..=1.0).contains(&claim.similarity), "{claim:?}");
        match claim.change {
            "added" => {
                // An added sentence has no original, so it never counts as a changed negation
                // (`claims.rs:556`).
                assert!(!claim.negation_changed, "{claim:?}");
                assert!(claim.original.is_none() && claim.original_line.is_none());
                assert!(claim.similarity.abs() < f64::EPSILON);
                assert_eq!(claim.negations_original, 0);
                assert!(claim.literals_removed.is_empty());
            }
            "changed" => {
                assert_eq!(
                    claim.negation_changed,
                    claim.negations_original != claim.negations_revised
                );
                assert_ne!(claim.original.as_deref(), Some(claim.text.as_str()));
                assert!(claim.original_line.is_some_and(|n| n >= 1), "{claim:?}");
            }
            other => panic!("an unlisted change: {other}"),
        }
    }
    let mut line = 0;
    for dropped in &report.dropped {
        assert!(dropped.line >= line && dropped.line >= 1, "{dropped:?}");
        line = dropped.line;
        assert!((0.0..=1.0).contains(&dropped.token_coverage), "{dropped:?}");
        // The coverage is rounded to three places, so only the safe sides are checked.
        if !dropped.fact_candidate {
            assert!(dropped.lost_literals.is_empty());
            assert!(dropped.token_coverage >= COVERED, "{dropped:?}");
        }
        if dropped.fact_candidate && dropped.lost_literals.is_empty() {
            assert!(dropped.token_coverage <= COVERED, "{dropped:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGINAL: &str =
        "The cache holds 10 entries. Entries expire after 24 hours. Use `--fresh` to skip it.\n";
    const REVISED: &str =
        "The cache holds 20 entries. Use `--fresh` to skip it. Do not set it twice.\n";

    #[test]
    fn splits_at_the_first_nul_and_compares_a_lone_text_with_itself() {
        assert_eq!(split(b"a\0b\0c"), ("a", "b\0c"));
        assert_eq!(split(b"a\0"), ("a", ""));
        assert_eq!(split(b"abc"), ("abc", "abc"));
        assert_eq!(split(b""), ("", ""));
    }

    // A pair that aligns, changes, adds and drops reaches every list of the report.
    #[test]
    fn a_revision_reaches_the_alignment_and_the_literal_diff() {
        let report = compare(ORIGINAL, REVISED).expect("compares");
        assert_report_sound(&report);
        assert!(report.summary.changed >= 1, "{:?}", report.summary);
        assert!(report.summary.added >= 1, "{:?}", report.summary);
        assert!(report.summary.dropped >= 1, "{:?}", report.summary);
        check(ORIGINAL, REVISED);
        check(ORIGINAL, ORIGINAL);
        check("", "");
    }
}
