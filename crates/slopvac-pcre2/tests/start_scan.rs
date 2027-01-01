//! The start-of-match searches of the interpreter, which skip ahead to the first or required
//! code unit of a pattern, read each subject byte a bounded number of times over a whole
//! `find_all`, whatever the case of the text (slopvac-8l4.23.266). PCRE2 keeps what those
//! searches found for one `pcre2_match` call only, and `find_all` makes a call per match. A
//! caseless search that looked for each case over the rest of the subject read to its end on
//! every call when one case was absent, so a scan cost the square of the subject length.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::ops::Range;
use std::sync::LazyLock;

use proptest::prelude::*;
use rstest::rstest;
use slopvac_pcre2::{Options, Regex, take_start_scan_bytes};

/// The bytes one `find_all` of the fixtures below may read in its start-of-match searches, per
/// subject byte: a budget for these fixtures, which the patched searches meet, not a bound on
/// every scan.
const BYTES_PER_SUBJECT_BYTE: usize = 8;

/// Every match of caseless `pattern` on the interpreter, and the bytes its start-of-match
/// searches read.
fn scan(pattern: &str, subject: &str) -> (Vec<Range<usize>>, usize) {
    let regex = Regex::new(pattern, Options::new().caseless(true)).unwrap();
    assert!(
        !regex.is_jit(),
        "the searches under test are the interpreter's"
    );
    let _ = take_start_scan_bytes();
    let matches = regex.find_all(subject).unwrap();
    (matches, take_start_scan_bytes())
}

#[rstest]
// The first code unit is `f`, and a one-letter pattern has no required code unit, so the first
// code unit search is the only one that runs; the text has no `F`.
#[case::other_case_of_the_first_code_unit_absent("f", "foo bar ")]
// The first code unit is `F`; the text has no `F`.
#[case::pattern_case_of_the_first_code_unit_absent("F", "foo bar ")]
// `\w+` gives no first code unit, so the required code unit search is the only one that runs.
// The required code unit is `R`; the text has no `R`.
#[case::pattern_case_of_the_required_code_unit_absent(r"\w+AR", "foo bar ")]
// The required code unit is `r`; the text has no `R`.
#[case::other_case_of_the_required_code_unit_absent(r"\w+ar", "foo bar ")]
fn the_start_searches_of_a_caseless_scan_read_each_byte_a_bounded_number_of_times(
    #[case] pattern: &str,
    #[case] unit: &str,
) {
    for repeats in [256, 1024] {
        let subject = unit.repeat(repeats);
        let (matches, scanned) = scan(pattern, &subject);
        assert_eq!(matches.len(), repeats, "{pattern:?} x {repeats}");
        // Each match starts where the search under test found a code unit, and a hit reads at
        // least that byte. The other search does not run, so a counter that counts nothing, or
        // a search under test that never runs, fails.
        assert!(
            scanned >= repeats,
            "{pattern:?} x {repeats}: the start searches read {scanned} bytes for {repeats} matches"
        );
        assert!(
            scanned <= BYTES_PER_SUBJECT_BYTE * subject.len(),
            "{pattern:?} x {repeats}: the start searches read {scanned} bytes of a {} byte subject",
            subject.len()
        );
    }
}

/// Caseless patterns with a first code unit, a required code unit, or both.
const PATTERNS: [&str; 11] = [
    "ab", "AB", "a", r"\w+B", r"\w+b", r"a\w*b", "(?<=b)a", "a(?=b)", "é+a", r"\bab\b", "a$",
];

/// Caseless `pattern` compiled for the interpreter as it is and with `(*NO_START_OPT)`.
fn with_reference(pattern: &str) -> (Regex, Regex) {
    let caseless = Options::new().caseless(true);
    let regex = Regex::new(pattern, caseless).unwrap();
    assert!(
        !regex.is_jit(),
        "the searches under test are the interpreter's"
    );
    let reference = Regex::new(&format!("(*NO_START_OPT){pattern}"), caseless).unwrap();
    (regex, reference)
}

/// Each of [`PATTERNS`], compiled caseless for the interpreter as it is and with
/// `(*NO_START_OPT)`, which turns the start-of-match searches off so that every start position
/// is tried: for patterns without backtracking verbs its matches are the reference ones.
static COMPILED: LazyLock<Vec<(Regex, Regex)>> =
    LazyLock::new(|| PATTERNS.into_iter().map(with_reference).collect());

// The searches read the first 16 bytes from the start, then 32, then 64: offset 15 is the last
// byte of the first chunk and offset 16 the first of the second. Each subject is `x` repeated
// `offset` times, then `tail`. `ab` has the first code unit `a` and the required code unit
// `b`; `\w+B` has only the required code unit `B`.
#[rstest]
#[case::first_unit_at_15("ab", 15, "ab", &[(15, 17)])]
#[case::first_unit_other_case_at_16("ab", 16, "Ab", &[(16, 18)])]
#[case::first_unit_at_15_no_match("ab", 15, "ax", &[])]
#[case::first_unit_other_case_at_16_no_match("ab", 16, "Ax", &[])]
// `a` at 18 in the second chunk, `A` before it at 16: the search must give the earlier `A`.
#[case::first_unit_earlier_other_case_hit("ab", 16, "Abab", &[(16, 18), (18, 20)])]
// `A` at 15 in the first chunk, `a` at 16 in the second.
#[case::first_unit_cases_across_the_chunk_edge("ab", 15, "Aab", &[(16, 18)])]
// A 20-byte subject: the second chunk holds the last 4 bytes only.
#[case::first_unit_in_a_short_final_chunk("ab", 18, "AB", &[(18, 20)])]
#[case::first_unit_absent_with_a_short_final_chunk("ab", 20, "", &[])]
#[case::required_unit_other_case_at_15(r"\w+B", 15, "b", &[(0, 16)])]
#[case::required_unit_at_16(r"\w+B", 16, "B", &[(0, 17)])]
#[case::required_unit_other_case_at_16_no_match(r"\w+B", 15, " b", &[])]
// `B` at 18 in the second chunk, `b` before it at 16.
#[case::required_unit_earlier_other_case_hit(r"\w+B", 16, "bxB", &[(0, 19)])]
#[case::required_unit_in_a_short_final_chunk(r"\w+B", 19, "b", &[(0, 20)])]
#[case::required_unit_absent_with_a_short_final_chunk(r"\w+B", 20, "", &[])]
fn a_hit_at_a_chunk_edge_gives_the_same_matches(
    #[case] pattern: &str,
    #[case] offset: usize,
    #[case] tail: &str,
    #[case] expected: &[(usize, usize)],
) {
    let subject = format!("{}{tail}", "x".repeat(offset));
    let (regex, reference) = with_reference(pattern);
    let matches = regex.find_all(&subject).unwrap();
    let expected: Vec<Range<usize>> = expected.iter().map(|&(start, end)| start..end).collect();
    assert_eq!(matches, expected, "{pattern:?} on {subject:?}");
    assert_eq!(
        matches,
        reference.find_all(&subject).unwrap(),
        "{pattern:?} on {subject:?}"
    );
}

/// Subjects long enough to cross several search chunks, with both cases of each letter rare
/// or common in turn.
fn subject() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        prop_oneof![
            8 => Just("x"),
            2 => Just(" "),
            1 => Just("a"),
            1 => Just("A"),
            1 => Just("b"),
            1 => Just("B"),
            1 => Just("é"),
            1 => Just("É"),
        ],
        0..300,
    )
    .prop_map(|parts| parts.concat())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]

    #[test]
    fn the_start_searches_never_change_a_match(subject in subject()) {
        for ((regex, reference), pattern) in COMPILED.iter().zip(PATTERNS) {
            prop_assert_eq!(
                regex.find_all(&subject).unwrap(),
                reference.find_all(&subject).unwrap(),
                "{:?}", pattern
            );
        }
    }
}
