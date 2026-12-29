//! The `claims_compare` property (proptest in `cases.rs`): how it reads an input, and what it asserts of a report.
//!
//! The input is the original text, then a NUL byte, then the revised text.

use slopvac_agents::claims::{Report, compare};

use crate::text::prefix;

/// The alignment work that a comparison is allowed before it is refused, beyond the allowance
/// of each segment: `WORK_FLOOR` at `crates/slopvac-agents/src/claims/align.rs:58`. The
/// shipped constant is private, so [`work_allowance_probe`] pins it through a refusal.
pub const WORK_FLOOR: u64 = 16_000_000;
/// The allowance of each segment of the two texts: `WORK_PER_SEGMENT` at `align.rs:61`.
pub const WORK_PER_SEGMENT: u64 = 32;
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
                    // The allowance is the floor and a whole number of segment allowances.
                    BUDGET_WORK => assert!(
                        (limit as u64)
                            .checked_sub(WORK_FLOOR)
                            .is_some_and(|extra| extra % WORK_PER_SEGMENT == 0),
                        "{limit}"
                    ),
                    BUDGET_SENTENCES => {}
                    other => panic!("an unlisted budget: {other}"),
                }
            }
        }
    }
}

/// The refusal of a text pair that needs more than the allowance, written out: `pairs`
/// sentences of the original and of the revision, which share a word, so that every pair is
/// scored. The limit it names is the exact allowance, `WORK_FLOOR + WORK_PER_SEGMENT * 2 *
/// pairs`, so a floor that drifts in either direction changes it.
///
/// # Errors
/// What differs from `context-budget-exceeded` naming `claims-alignment-work` and that limit.
pub fn work_allowance_probe(pairs: u64) -> Result<(), String> {
    let n = usize::try_from(pairs).map_err(|e| e.to_string())?;
    let error = compare(&"Word. ".repeat(n), &"Word two. ".repeat(n))
        .map(|report| report.summary)
        .err()
        .ok_or("the comparison was not refused")?;
    let limit =
        usize::try_from(WORK_FLOOR + WORK_PER_SEGMENT * 2 * pairs).map_err(|e| e.to_string())?;
    if error.code() != CODE_BUDGET || error.budget() != Some((BUDGET_WORK, limit)) {
        return Err(format!("{} {:?}: {error}", error.code(), error.budget()));
    }
    Ok(())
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

    // One unit over the allowance: the refusal names the exact allowance, 16,000,000 steps
    // and 32 for each of the 8,000 segments.
    #[test]
    fn the_work_allowance_is_the_floor_and_32_steps_for_each_segment() {
        assert_eq!(work_allowance_probe(4_000), Ok(()));
        let error = compare(&"Word. ".repeat(4_000), &"Word two. ".repeat(4_000)).map(drop);
        let error = error.expect_err("refused");
        assert_eq!(error.code(), "context-budget-exceeded");
        assert_eq!(error.budget(), Some(("claims-alignment-work", 16_256_000)));
    }

    // The charge equals the allowance and is accepted; one step more is refused. The meter
    // refuses when the steps charged so far pass the limit (`align.rs:81-88`), and the limit
    // is `WORK_FLOOR + WORK_PER_SEGMENT * segments` (`align.rs:41`, `:44`, `:58`). 1,556
    // "Alpha beta." sentences against 1,724 "Beta alpha." sentences plus one unrelated
    // sentence are 3,281 segments, so the allowance is 16,000,000 + 32 * 3,281 = 16,104,992,
    // the figure of the refusal below.
    //
    // The charge: `1556 * 1724 * 6 + 1556 * 4 + 1724 * 2 + 2 + 52` is the part that does not
    // depend on the tail. The tail sentence is a text of its own, and each of its tokens is
    // charged `token.len() + 1` steps (`claims.rs:346`), so a tail word adds its byte length;
    // the other charges for the tail do not depend on the word (`claims.rs:351`, `:368-382`;
    // `align.rs:230-304`). "Gamma delta." charges 16,104,990, two under the allowance.
    // "Gamma epsilon." has a word 2 bytes longer than "delta", so it charges 16,104,992,
    // the allowance, and is accepted. "Gamma alphabet." has one 3 bytes longer, so it
    // charges 16,104,993, one over. Raising the floor by 1 or changing `>` to `>=` at
    // `align.rs:83` fails this test, which the review of PR 1219 ran.
    #[test]
    fn a_comparison_that_charges_exactly_the_allowance_passes_and_one_step_more_is_refused() {
        let original = "Alpha beta. ".repeat(1_556);
        let revised = |tail: &str| format!("{}{tail}", "Beta alpha. ".repeat(1_724));
        let at = compare(&original, &revised("Gamma epsilon.")).map(|r| r.summary);
        assert!(at.is_ok(), "{at:?}");
        let error = compare(&original, &revised("Gamma alphabet."))
            .map(drop)
            .expect_err("one step over");
        assert_eq!(error.code(), "context-budget-exceeded");
        assert_eq!(error.budget(), Some(("claims-alignment-work", 16_104_992)));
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
