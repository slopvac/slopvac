//! The work meter of `MeteredRegex`: every catastrophic shape that the match limit does not
//! stop ends in `MatchError::WorkBudget` under a budget that is linear in the subject, and the
//! meter changes no match. Each test asserts the outcome or the metered units, never a time.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::ops::{ControlFlow, Range};

use rstest::rstest;
use slopvac_pcre2::{MatchError, MeteredRegex, Options, Regex, SlowShape, WorkMeter};

/// The budget of a document of `bytes` bytes with one terms pattern, as `slopvac-engine` sets
/// it: 256 + 16 units per byte, plus a floor of 1 Mi units.
fn one_pattern_budget(bytes: usize) -> u64 {
    (256 + 16) * bytes as u64 + (1 << 20)
}

/// Every match of `re` in `subject` under `meter`.
fn matches(
    re: &MeteredRegex,
    subject: &str,
    meter: &mut WorkMeter,
) -> Result<Vec<Range<usize>>, MatchError> {
    let mut found = Vec::new();
    let flow = re.try_for_each_match(subject, meter, |r| {
        found.push(r);
        ControlFlow::<()>::Continue(())
    })?;
    assert!(flow.is_continue());
    Ok(found)
}

fn metered(pattern: &str) -> MeteredRegex {
    MeteredRegex::new(pattern, Options::new().ucp(true)).unwrap()
}

/// The shapes whose work grows faster than the subject: a scan retried at every start
/// position with the start-of-match skips off, a nested repeat, a counted `\X`, a backreference,
/// a repeat inside a lookahead or an atomic group, and a counted repeat that fails short of its
/// minimum. Each spends the budget of its subject and is abandoned.
#[rstest]
#[case::retried_scan(r"(*NO_JIT)(*NO_START_OPT)[a-z]*[!?]", "a".repeat(65_536))]
#[case::retried_scan_jit(r"(*NO_START_OPT)(?:a|b)*[!?]", "a".repeat(65_536))]
#[case::nested_repeat(r"(a+)+$", format!("{}!", "a".repeat(30)))]
#[case::counted_grapheme(r"\X{2}", format!("e{}", "\u{301}".repeat(32_768)))]
#[case::backreference(r"(?i)(a+)\1[!?]", "a".repeat(4_000))]
#[case::lookahead(r"(?=[a-z]*)[!?]", "a".repeat(65_536))]
#[case::atomic(r"(?>[a-z]*)[!?]", "a".repeat(65_536))]
#[case::exact_repeat(r"a{4000}", format!("{}c", "a".repeat(3_999)).repeat(4))]
fn a_catastrophic_pattern_spends_the_budget_and_is_abandoned(
    #[case] pattern: &str,
    #[case] subject: String,
) {
    let re = metered(pattern);
    let limit = one_pattern_budget(subject.len());
    let mut meter = WorkMeter::new(limit);
    assert_eq!(
        matches(&re, &subject, &mut meter),
        Err(MatchError::WorkBudget { limit }),
        "{pattern}"
    );
    assert!(meter.is_spent(), "{pattern}");
}

/// A pattern the JIT refuses once it holds callouts, an assertion condition, compiles and runs
/// on the interpreter under the same meter.
#[test]
fn a_pattern_the_jit_refuses_runs_metered_on_the_interpreter() {
    let re = metered(r"(?(?=[a-z]*!)[a-z]+|\d+)");
    assert!(!re.is_jit());
    let mut meter = WorkMeter::new(u64::MAX);
    assert_eq!(
        matches(&re, "abc! 12", &mut meter).unwrap(),
        [0..3, 5..7]
    );
    assert!(meter.used() > 0);
    let subject = "a".repeat(65_536);
    let limit = one_pattern_budget(subject.len());
    let mut meter = WorkMeter::new(limit);
    assert_eq!(
        matches(&re, &subject, &mut WorkMeter::new(limit)).err(),
        Some(MatchError::WorkBudget { limit })
    );
    assert!(matches(&re, "abc", &mut meter).is_ok());
}

/// The meter changes no match: the metered search finds what the plain search finds, on the
/// JIT and, for a variable-length lookbehind, on the interpreter.
#[rstest]
#[case::identifier(r"\bACME-\d+\b", "ACME-1 and ACME-22, not ACME-x.")]
#[case::lookbehind(r"(?<=\bv|\bversion )\d+(?:\.\d+)*", "version 1.2 and v3 not xv4")]
#[case::alternation(r"\b(?:RFC|PEP) \d+\b", "RFC 9110, PEP 8 and RFC9110")]
#[case::unicode(r"\p{Lu}\p{Ll}+", "Élan and Ölfass")]
fn the_meter_changes_no_match(#[case] pattern: &str, #[case] subject: &str) {
    let plain = Regex::new(pattern, Options::new().ucp(true)).unwrap();
    let mut meter = WorkMeter::new(u64::MAX);
    assert_eq!(
        matches(&metered(pattern), subject, &mut meter).unwrap(),
        plain.find_all(subject).unwrap(),
        "{pattern}"
    );
}

/// One meter spans many searches: a second search goes on from what the first spent, and
/// stops once the total passes the limit.
#[test]
fn one_meter_spans_the_searches_of_several_patterns() {
    let text = "ACME-1 ".repeat(1_000);
    let first = metered(r"\bACME-\d+\b");
    let mut meter = WorkMeter::new(u64::MAX);
    matches(&first, &text, &mut meter).unwrap();
    let once = meter.used();
    assert!(once > 0);
    matches(&metered(r"\bACME\b"), &text, &mut meter).unwrap();
    assert!(meter.used() > once);
    let limit = once + once / 2;
    let mut meter = WorkMeter::new(limit);
    matches(&first, &text, &mut meter).unwrap();
    assert_eq!(
        matches(&first, &text, &mut meter),
        Err(MatchError::WorkBudget { limit })
    );
}

/// A search that finds nothing still pays for the text its start-of-match scan reads, one
/// unit per byte, so a pattern that never starts a match is not free.
#[test]
fn a_search_that_finds_nothing_pays_for_the_text_it_scans() {
    let text = "x".repeat(10_000);
    let mut meter = WorkMeter::new(u64::MAX);
    assert_eq!(
        matches(&metered(r"\bACME\b"), &text, &mut meter).unwrap(),
        []
    );
    assert!(meter.used() >= 10_000, "{}", meter.used());
}

/// A realistic identifier pattern stays far inside the budget: on 100 KB of prose that holds
/// an identifier in every sentence, it spends fewer than 16 units per byte.
#[test]
fn an_identifier_pattern_spends_a_few_units_per_byte() {
    let text = "The service reads ACME-STD-12 before it writes the record. ".repeat(1_700);
    let mut meter = WorkMeter::new(u64::MAX);
    let found = matches(&metered(r"\bACME-STD-\d+\b"), &text, &mut meter).unwrap();
    assert_eq!(found.len(), 1_700);
    assert!(
        meter.used() < 16 * text.len() as u64,
        "{} units on {} bytes",
        meter.used(),
        text.len()
    );
}

/// Nested repeats and backreferences are the slow shapes; an anchored identifier is none.
#[rstest]
#[case::nested(r"(a+)+$", Some(SlowShape::NestedRepeat))]
#[case::nested_class(r"(?:[a-z]+\s)*!", Some(SlowShape::NestedRepeat))]
#[case::backreference(r"(\w)\1", Some(SlowShape::Backreference))]
#[case::named_backreference(r"(?<w>\w)\k<w>", Some(SlowShape::Backreference))]
#[case::identifier(r"\bACME-STD-\d+\b", None)]
#[case::optional_group(r"\bv(?:\d+)?\b", None)]
fn the_slow_shapes_are_nested_repeats_and_backreferences(
    #[case] pattern: &str,
    #[case] shape: Option<SlowShape>,
) {
    assert_eq!(metered(pattern).slow_shape(), shape, "{pattern}");
}
