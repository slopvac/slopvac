//! Behaviour tests for `slopvac claims`: segmentation, alignment, literal diff.

use std::fs;

use slopvac_agents::claims::{self, Report, Summary, compare};

const ORIGINAL: &str = include_str!("../fixtures/claims/original.md");
const REVISED: &str = include_str!("../fixtures/claims/revised.md");

/// Facts the revision drops on purpose, as substrings of the original.
const PLANTED_DROPS: [&str; 3] = [
    "Entries expire after 24 hours.",
    "Each pack carries a minisign signature.",
    "The directory must be writable.",
];

fn kinds(list: &[claims::Literal]) -> Vec<(String, String)> {
    list.iter()
        .map(|l| (l.kind.to_owned(), l.text.clone()))
        .collect()
}

#[test]
fn fixture_summary_counts_match_the_hand_count() {
    let r = compare(ORIGINAL, REVISED).unwrap();
    assert_eq!(
        r.summary,
        Summary {
            original_sentences: 15,
            revised_sentences: 13,
            unchanged: 10,
            changed: 2,
            added: 1,
            dropped: 3,
        }
    );
}

#[test]
fn planted_drop_recall_and_precision_on_the_fixture() {
    let r = compare(ORIGINAL, REVISED).unwrap();
    let flagged: Vec<&str> = r
        .dropped
        .iter()
        .filter(|d| d.fact_candidate)
        .map(|d| d.text.as_str())
        .collect();
    let found = PLANTED_DROPS
        .iter()
        .filter(|p| flagged.contains(*p))
        .count();
    assert_eq!(found, PLANTED_DROPS.len(), "recall: flagged {flagged:?}");
    assert_eq!(
        flagged.len(),
        PLANTED_DROPS.len(),
        "precision: flagged {flagged:?}"
    );
}

#[test]
fn dropped_sentence_names_the_literal_the_revision_lost() {
    let r = compare(ORIGINAL, REVISED).unwrap();
    let d = r
        .dropped
        .iter()
        .find(|d| d.text.contains("24 hours"))
        .unwrap();
    assert_eq!(kinds(&d.lost_literals), [("number".into(), "24".into())]);
    assert_eq!(d.line, 3);
}

#[test]
fn changed_number_and_negation_are_reported_with_both_sentences() {
    let r = compare(ORIGINAL, REVISED).unwrap();
    let timeout = r
        .claims
        .iter()
        .find(|c| c.text.contains("timeout"))
        .unwrap();
    assert_eq!(timeout.change, "changed");
    assert_eq!(
        timeout.original.as_deref(),
        Some("The default timeout is 30 seconds.")
    );
    assert_eq!(
        kinds(&timeout.literals_removed),
        [("number".into(), "30".into())]
    );
    assert_eq!(
        kinds(&timeout.literals_added),
        [("number".into(), "60".into())]
    );
    let retry = r
        .claims
        .iter()
        .find(|c| c.text.contains("retries"))
        .unwrap();
    assert!(retry.negation_changed);
    assert!(!timeout.negation_changed);
}

#[test]
fn added_sentence_lists_its_literals() {
    let r = compare(ORIGINAL, REVISED).unwrap();
    let added = r.claims.iter().find(|c| c.change == "added").unwrap();
    assert_eq!(added.line, 11);
    assert_eq!(
        kinds(&added.literals_added),
        [("code".into(), "--refresh".into())]
    );
}

#[test]
fn a_merged_sentence_is_covered_not_a_dropped_fact() {
    let r = compare(
        "The tool reads the config. The tool reads the lockfile.",
        "The tool reads the config and the lockfile.",
    )
    .unwrap();
    assert_eq!(r.summary.dropped, 1);
    assert!(!r.dropped[0].fact_candidate, "{:?}", r.dropped[0]);
}

#[test]
fn identical_texts_report_nothing() {
    let r = compare(ORIGINAL, ORIGINAL).unwrap();
    assert!(r.claims.is_empty() && r.dropped.is_empty());
    assert_eq!(r.summary.unchanged, 15);
}

#[test]
fn literal_kinds_are_diffed() {
    let cases = [
        (
            "The limit is 10 requests.",
            "The limit is 20 requests.",
            "number",
            "10",
            "20",
        ),
        (
            "Pass --fast to run.",
            "Pass --slow to run.",
            "flag",
            "--fast",
            "--slow",
        ),
        (
            "Call load_config first.",
            "Call read_config first.",
            "identifier",
            "load_config",
            "read_config",
        ),
        (
            "Ask Alice for access.",
            "Ask Bob for access.",
            "name",
            "Alice",
            "Bob",
        ),
        (
            "Run `slopvac lint`.",
            "Run `slopvac check`.",
            "code",
            "slopvac lint",
            "slopvac check",
        ),
    ];
    for (old, new, kind, gone, came) in cases {
        let r = compare(old, new).unwrap();
        assert_eq!(r.claims.len(), 1, "{old}");
        let c = &r.claims[0];
        assert_eq!(
            kinds(&c.literals_removed),
            [(kind.into(), gone.into())],
            "{old}"
        );
        assert_eq!(
            kinds(&c.literals_added),
            [(kind.into(), came.into())],
            "{old}"
        );
    }
}

#[test]
fn abbreviations_decimals_and_code_spans_do_not_split_sentences() {
    let r = compare(
        "Use a tool, e.g. the linter. Version 3.0.0 ships soon. Run `a. B` now.",
        "",
    )
    .unwrap();
    assert_eq!(r.summary.original_sentences, 3);
}

#[test]
fn front_matter_is_skipped_and_fenced_code_is_one_unit() {
    let old = "---\ntitle: x\n---\nRun it.\n\n```sh\nslopvac lint a.md\n```\n";
    let new = "Run it.\n\n```sh\nslopvac lint b.md\n```\n";
    let r = compare(old, new).unwrap();
    assert_eq!(r.summary.original_sentences, 2);
    assert_eq!(r.summary.changed, 1);
    assert_eq!(r.claims[0].line, 3);
}

#[test]
fn run_writes_json_for_a_reviewer_and_text_on_request() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("old.md"), ORIGINAL).unwrap();
    fs::write(dir.path().join("new.md"), REVISED).unwrap();
    let args = |format: &str| {
        claims::command()
            .try_get_matches_from([
                "claims",
                dir.path().join("new.md").to_str().unwrap(),
                "--original",
                dir.path().join("old.md").to_str().unwrap(),
                "--format",
                format,
            ])
            .unwrap()
    };
    let json: serde_json::Value =
        serde_json::from_str(&claims::run(&args("json")).unwrap()).unwrap();
    assert_eq!(json["schema_version"], 3);
    assert_eq!(json["summary"]["dropped"], 3);
    assert_eq!(json["claims"][0]["change"], "changed");
    let text = claims::run(&args("text")).unwrap();
    assert!(text.contains("dropped fact line 3: Entries expire after 24 hours."));
    assert!(text.contains("negation changed"));
}

#[test]
fn output_is_deterministic() {
    let a: Report = compare(ORIGINAL, REVISED).unwrap();
    let b: Report = compare(ORIGINAL, REVISED).unwrap();
    assert_eq!(
        serde_json::to_string(&a).unwrap(),
        serde_json::to_string(&b).unwrap()
    );
}

#[test]
fn indentation_only_change_in_fenced_code_is_a_changed_claim() {
    let old = "```sh\nrun a\n```\n";
    let new = "```sh\n    run a\n```\n";
    let r = compare(old, new).unwrap();
    assert_eq!(r.summary.changed, 1);
    assert!(
        r.claims[0].text.contains("\n    run a\n"),
        "{:?}",
        r.claims[0].text
    );
}

#[test]
fn negations_are_counted_not_flagged() {
    let cases = [
        ("It is not never ready.", "It is never ready.", 2, 1, true),
        ("It is never ready.", "It is not never ready.", 1, 2, true),
        ("It is not ready, not safe.", "It is not ready.", 2, 1, true),
        ("It is not ready.", "It is not ready now.", 1, 1, false),
        ("It is ready.", "It is not ready.", 0, 1, true),
    ];
    for (old, new, before, after, changed) in cases {
        let r = compare(old, new).unwrap();
        assert_eq!(r.claims.len(), 1, "{old}");
        let c = &r.claims[0];
        assert_eq!(
            (
                c.negations_original,
                c.negations_revised,
                c.negation_changed
            ),
            (before, after, changed),
            "{old}"
        );
    }
}

#[test]
fn signed_numbers_are_distinct_literals() {
    let cases = [
        (
            "The offset is -5 pixels.",
            "The offset is 5 pixels.",
            "-5",
            "5",
        ),
        ("The step is +3 pixels.", "The step is 3 pixels.", "+3", "3"),
        (
            "The shift is 5 pixels.",
            "The shift is -5 pixels.",
            "5",
            "-5",
        ),
    ];
    for (old, new, gone, came) in cases {
        let r = compare(old, new).unwrap();
        let c = &r.claims[0];
        assert_eq!(
            kinds(&c.literals_removed),
            [("number".into(), gone.into())],
            "{old}"
        );
        assert_eq!(
            kinds(&c.literals_added),
            [("number".into(), came.into())],
            "{old}"
        );
    }
    let same = compare("The delta is \u{2212}2 units.", "The delta is -2 units.").unwrap();
    assert!(same.claims[0].literals_added.is_empty() && same.claims[0].literals_removed.is_empty());
}

#[test]
fn a_name_the_tokenizer_collapses_in_only_one_sentence_is_still_covered() {
    // "Alice Cooper" opens the original sentence, so slopvac-text keeps it as two words;
    // in the revision it follows other words and collapses into one placeholder.
    let r = compare(
        "Alice Cooper handles requests. The module handles routine requests.",
        "The module handles routine requests for Alice Cooper.",
    )
    .unwrap();
    assert_eq!(r.summary.dropped, 1, "{r:?}");
    assert!(!r.dropped[0].fact_candidate, "{:?}", r.dropped[0]);
}

#[test]
fn a_repeated_collapsed_phrase_does_not_count_as_covered() {
    // The quoted span repeats words ("normal jobs", "unique"). Each occurrence is a
    // token the revision lacks, so coverage is 6/12 and the sentence is a dropped fact.
    let r = compare(
        "The processor serves normal jobs. The processor serves 'normal jobs normal jobs unique unique unique' unique duties separately.",
        "The processor serves normal jobs.",
    )
    .unwrap();
    assert_eq!(r.summary.dropped, 1, "{r:?}");
    assert!(r.dropped[0].fact_candidate, "{:?}", r.dropped[0]);
}

#[test]
fn hyphenated_compounds_in_a_quoted_span_count_as_retained() {
    // The quoted span collapses to a placeholder, so its words are recovered from the text.
    // The revision keeps both compounds whole, so five of the six content words (all but
    // "check") are covered.
    let r = compare(
        "Keep alpha beta gamma. Check 'well-known cache-line' alpha beta gamma.",
        "Keep alpha beta gamma with well-known cache-line.",
    )
    .unwrap();
    assert_eq!(r.summary.dropped, 1, "{r:?}");
    assert_eq!(r.dropped[0].token_coverage, 0.833, "{:?}", r.dropped[0]);
    assert!(!r.dropped[0].fact_candidate, "{:?}", r.dropped[0]);
}

#[test]
fn stopwords_inside_a_collapsed_span_do_not_count_as_content() {
    // The quoted span holds six "this", all stopwords. Coverage counts only the three
    // content words, which the revision keeps, so the sentence is covered.
    let r = compare(
        "Keep alpha beta gamma. Check 'this this this this this this' alpha beta gamma.",
        "Keep alpha beta gamma.",
    )
    .unwrap();
    assert_eq!(r.summary.dropped, 1, "{r:?}");
    assert!(!r.dropped[0].fact_candidate, "{:?}", r.dropped[0]);
}

#[test]
fn doubled_hyphens_in_a_quoted_span_split_like_ordinary_tokens() {
    // The tokenizer keeps a hyphen only with a word character on both sides, so `alpha--beta`
    // is the two words `alpha` and `beta`. The revision keeps both words, so only "check"
    // of the five content words is missing: coverage 4/5 = 0.8.
    let r = compare(
        "Keep gamma delta. Check 'alpha--beta' gamma delta.",
        "Keep gamma delta with alpha beta.",
    )
    .unwrap();
    assert_eq!(r.summary.dropped, 1, "{r:?}");
    assert_eq!(r.dropped[0].token_coverage, 0.8, "{:?}", r.dropped[0]);
}

#[test]
fn nightly_many_paragraphs_that_together_pass_the_budget_are_refused_with_the_budget_code() {
    // 30 paragraphs of 10000 sentences of 4 bytes, about 1.2 MB. Each paragraph fits the
    // budget of its own length, 5,000 + 65,536, but the 300000 sentences of all of them pass
    // the budget of the whole text, about 150,000 + 65,536.
    let paragraph = "Go. ".repeat(10_000);
    let revised = vec![paragraph; 30].join("\n\n");
    let result = compare("The pack is signed.\n", &revised);
    assert!(
        matches!(&result, Err(slopvac_agents::AgentsError::Context(_))),
        "{:?}",
        result.map(|r| r.summary)
    );
    assert!(matches!(&result, Err(e) if e.code() == "context-budget-exceeded"));
}

#[test]
fn nightly_a_paragraph_of_very_short_sentences_is_refused_with_the_budget_code_and_names_the_budget()
 {
    // 300000 sentences of 4 bytes, "Go. ": 1,200,000 bytes plus the newline. One sentence
    // for every 8 bytes, plus 65,536, is 150,000 + 65,536 = 215,536, so the paragraph is not
    // segmented, and the refusal names that limit and none of the text.
    let paragraph = format!("{}\n", "Go. ".repeat(300_000));
    let limit = paragraph.len() / 8 + 65_536;
    let error = compare("The pack is signed.\n", &paragraph)
        .map(|r| r.summary)
        .expect_err("the text passes the sentence budget");
    assert_eq!(error.code(), "context-budget-exceeded");
    assert_eq!(
        error.to_string(),
        format!("the text has more than {limit} sentences")
    );
}

// Owner exception 2026-12-21: the only wall-clock tests; release gate only (the nextest perf profile), never on pull requests.
/// Timing budgets. Wall-clock ratios are noisy when other tests share the machine, so the
/// `perf_budget::` prefix keeps these tests out of the parallel `ci` nextest profile. The serial
/// `perf` profile runs them, one at a time, as it runs `crates/slopvac/tests/it/perf_budget.rs`.
mod perf_budget {
    use std::time::{Duration, Instant};

    use rstest::rstest;
    use slopvac_agents::claims::compare;

    /// Repeats of the unit in the small input, about 16 KB; the large input has four times as
    /// many.
    const SMALL_REPEATS: usize = 8_000;
    /// Timed runs per input, after one warm-up run of each. The runs alternate between the
    /// small and the large input, and the test keeps the fastest of each, so a slow spell on
    /// the machine slows both inputs or neither.
    const RUNS: usize = 3;
    /// Bound on time(large) / time(small). A linear cost gives about 4, a quadratic one about 16.
    const MAX_TIME_RATIO: u32 = 8;
    /// Added to the bound, so start-up noise on a small input cannot fail the test.
    const TIME_FLOOR: Duration = Duration::from_millis(250);

    fn timed(f: &mut impl FnMut(&str), text: &str) -> Duration {
        let start = Instant::now();
        f(text);
        start.elapsed()
    }

    /// Whether `cost`, timed on `unit` repeated [`SMALL_REPEATS`] times and four times as
    /// often, stays within the linear bound. Returns the two times for the failure message.
    fn grows_linearly(unit: &str, mut cost: impl FnMut(&str)) -> (bool, Duration, Duration) {
        let small = unit.repeat(SMALL_REPEATS);
        let large = unit.repeat(4 * SMALL_REPEATS);
        timed(&mut cost, &small);
        timed(&mut cost, &large);
        let (mut small_time, mut large_time) = (Duration::MAX, Duration::MAX);
        for _ in 0..RUNS {
            small_time = small_time.min(timed(&mut cost, &small));
            large_time = large_time.min(timed(&mut cost, &large));
        }
        let within = large_time < small_time * MAX_TIME_RATIO + TIME_FLOOR;
        (within, small_time, large_time)
    }

    /// A long run of one short word or number was quadratic: about 6 minutes for 1 MB of
    /// `"A "` before the sentence splitter (#467) and the tokenizer's PCRE2 wrapper behind
    /// `slopvac_text::tokens` (#434) became linear. The text is one sentence, so this guards
    /// the text helpers, not the pairwise alignment of sentences.
    #[rstest]
    #[case::letter("A ")]
    #[case::number("1 ")]
    fn comparing_a_long_repetitive_text_takes_linear_time(#[case] unit: &str) {
        let (within, small, large) = grows_linearly(unit, |text| {
            compare(text, text).unwrap();
        });
        eprintln!("{unit:?}: small {small:?}, large {large:?}");
        assert!(
            within,
            "{unit:?}: {small:?} for {SMALL_REPEATS} repeats, {large:?} for four times as many"
        );
    }
}

/// Work counts, not times: what `compare` does to align the segments.
mod alignment_work {
    use std::fmt::Write as _;

    use slopvac_agents::AgentsError;
    use slopvac_agents::claims::{Counts, compare, counts};

    /// What one comparison did, and its result.
    fn measured(
        original: &str,
        revised: &str,
    ) -> (Counts, Result<slopvac_agents::claims::Report, AgentsError>) {
        let before = counts();
        let result = compare(original, revised);
        (counts().since(before), result)
    }

    /// A word of letters only for each `i`, so that no two collide and none is a number.
    fn word(i: usize) -> String {
        let mut word = String::from("zx");
        let mut rest = i;
        loop {
            word.push(
                char::from_digit(u32::try_from(rest % 26).unwrap_or(0) + 10, 36).unwrap_or('a'),
            );
            rest /= 26;
            if rest == 0 {
                return word;
            }
        }
    }

    #[test]
    fn nightly_identical_segments_are_paired_without_scoring_any_pair() {
        for n in [1_000, 4_000, 16_000] {
            let text = "Word. ".repeat(n);
            let (done, report) = measured(&text, &text);
            let report = report.expect("within budget");
            assert_eq!(report.summary.unchanged, n);
            assert_eq!(done, Counts::default(), "{n} identical segments");
        }
    }

    #[test]
    fn a_few_changed_segments_among_many_identical_ones_do_few_steps() {
        // Each changed sentence scores against the changed ones only, so the count follows
        // the changes, not the 2n segments.
        let counted: Vec<Counts> = [1_000, 4_000]
            .into_iter()
            .map(|n| {
                let old = format!("{}Alpha beta.\n\nGamma delta.\n", "Word. ".repeat(n));
                let new = format!(
                    "{}Alpha beta now.\n\nGamma delta now.\n",
                    "Word. ".repeat(n)
                );
                let (done, report) = measured(&old, &new);
                assert_eq!(report.expect("within budget").summary.changed, 2);
                done
            })
            .collect();
        assert_eq!(counted[0], counted[1]);
        assert!(
            counted[1].visits + counted[1].cosine_ops < 100,
            "{counted:?}"
        );
    }

    #[test]
    fn nightly_one_wide_segment_against_many_one_token_segments_takes_linear_work() {
        // The wide vector is read once for its norm, not once for each of the n pairs.
        for n in [2_000, 8_000] {
            let old = (0..n).fold(String::new(), |mut t, i| {
                write!(t, "{} ", word(i)).unwrap();
                t
            });
            let new = (0..n).fold(String::new(), |mut t, i| {
                write!(t, "{}\n\n", word(i)).unwrap();
                t
            });
            let (done, report) = measured(&old, &new);
            report.expect("within budget");
            // Each token of the wide segment has one revised segment: one visit, one cosine of
            // the shorter vector's one lookup, plus one for the pair.
            assert_eq!(done.visits, n, "n = {n}");
            assert_eq!(done.pairs, n, "n = {n}");
            assert_eq!(done.cosine_ops, 2 * n, "n = {n}");
        }
    }

    #[test]
    fn many_segments_sharing_one_token_are_charged_for_every_visit() {
        for m in [50, 100] {
            let side = |first: usize| {
                (first..first + m).fold(String::new(), |mut t, i| {
                    write!(t, "Common {}.\n\n", word(i)).unwrap();
                    t
                })
            };
            let (done, report) = measured(&side(0), &side(m));
            report.expect("within budget");
            // Every original shares "common" with every revised segment: m visits for each
            // original, m * m pairs, each costing 1 + the two-token vectors' shorter length.
            assert_eq!(done.visits, m * m, "m = {m}");
            assert_eq!(done.pairs, m * m, "m = {m}");
            assert_eq!(done.cosine_ops, 3 * m * m, "m = {m}");
        }
    }

    #[test]
    fn a_pair_that_shares_several_tokens_is_visited_once_for_each() {
        let k = 50;
        let new = (0..k).fold(String::new(), |mut t, i| {
            write!(t, "Alpha beta gamma {}.\n\n", word(i)).unwrap();
            t
        });
        let (done, report) = measured("Alpha beta gamma.\n", &new);
        report.expect("within budget");
        assert_eq!(done.visits, 3 * k);
        assert_eq!(done.pairs, k);
        assert_eq!(done.cosine_ops, k * (1 + 4));
    }

    #[test]
    fn near_identical_segments_within_the_work_budget_score_at_most_all_pairs() {
        // Every pair is scored and kept, and the sort of n pairs is charged n steps.
        let n = 500;
        let (done, report) = measured(&"Word. ".repeat(n), &"Word two. ".repeat(n));
        report.expect("within budget");
        assert!(done.pairs <= n * n, "{done:?}");
    }

    #[test]
    fn a_terminology_edit_across_repeated_requirements_is_within_the_work_budget() {
        // 1,000 repeated sentences on each side, each changed and sharing words with its
        // original: every pair is scored and kept, and the sort charges one step for each
        // pair, not a log factor.
        let n = 1_000;
        let (done, report) = measured(
            &"The service logs the event. ".repeat(n),
            &"The service records the event. ".repeat(n),
        );
        report.expect("within budget");
        let floor = 16_000_000 + 32 * 2 * n;
        assert!(
            done.visits + done.cosine_ops + done.pairs < floor,
            "{done:?}"
        );
    }

    #[test]
    fn near_identical_segments_past_the_work_budget_are_refused_with_the_budget_code() {
        let n = 4_000;
        // The limit is 16,000,000 steps and 32 for each of the 8,000 segments.
        let limit = 16_000_000 + 32 * 2 * n;
        let (done, report) = measured(&"Word. ".repeat(n), &"Word two. ".repeat(n));
        let error = report.map(|r| r.summary).expect_err("past the work budget");
        assert_eq!(error.code(), "context-budget-exceeded");
        assert_eq!(error.budget(), Some(("claims-alignment-work", limit)));
        assert_eq!(
            error.to_string(),
            format!("the comparison would take more than {limit} steps to align")
        );
        assert!(done.visits + done.cosine_ops <= limit, "{done:?}");
    }

    #[test]
    fn a_revision_with_every_sentence_aligned_is_not_tokenized_for_dropped_facts() {
        // One sentence changes and no sentence is lost, so no coverage is asked of the
        // revision. A revision of mostly blank lines costs nothing to tokenize in whole.
        let blanks = "\n".repeat(1_000);
        let (done, report) = measured(
            &format!("The server listens on port 80.\n{blanks}"),
            &format!("The server now listens on port 80.\n{blanks}"),
        );
        let report = report.expect("within budget");
        assert_eq!((report.summary.changed, report.summary.dropped), (1, 0));
        assert_eq!(done.revision_tokenizations, 0);
    }

    #[test]
    fn a_lost_sentence_asks_for_one_tokenization_of_the_revision() {
        let (done, report) = measured(
            "Keep this one here.\n\nThe cache holds 90 entries.\n",
            "Keep this one here.\n",
        );
        let report = report.expect("within budget");
        assert_eq!(report.summary.dropped, 1);
        assert_eq!(done.revision_tokenizations, 1);
    }

    #[test]
    fn a_long_fenced_listing_that_the_revision_removes_is_a_dropped_fact() {
        // One literal of 6,000 bytes is one pattern: its construction costs its bytes, not the
        // square of them, so the comparison completes.
        let listing = "x".repeat(6_000);
        let old = format!("Intro.\n\n```\n{listing}\n```\n");
        let revised = format!("Intro.\n\n{}", "Other words here. ".repeat(400));
        let (done, report) = measured(&old, &revised);
        let report = report.expect("within budget");
        assert_eq!(report.dropped.len(), 1);
        assert!(report.dropped[0].fact_candidate);
        assert_eq!(done.literal_passes, 1);
    }

    #[test]
    fn literals_of_every_length_are_searched_for_in_one_pass_over_the_revision() {
        // Code spans of 40 different lengths in sentences the revision lacks: one search for
        // them all, not one pass over the revision for each length.
        let old = (1..=40).fold(String::new(), |mut text, n| {
            write!(text, "Run `{}` here.\n\n", "q".repeat(n)).unwrap();
            text
        });
        let revised = format!("{}\n", "Unrelated text. ".repeat(5_000));
        let (done, report) = measured(&old, &revised);
        assert_eq!(report.expect("within budget").dropped.len(), 40);
        assert_eq!(done.literal_passes, 1);
    }

    /// The same text twice scores no pair, however often a sentence repeats in it. The old
    /// 1 MB case is not kept: the claims benchmark tops out near 13.5 kB and does not assert
    /// zero pairs, so a fault specific to large input is not covered here or there.
    #[test]
    fn identical_repeated_sentences_score_no_pair() {
        let text = "Word. ".repeat(200);
        let (done, report) = measured(&text, &text);
        let report = report.expect("within budget");
        assert_eq!(report.summary.unchanged, report.summary.original_sentences);
        assert_eq!(done.pairs, 0);
        assert_eq!(done.visits, 0);
        assert_eq!(done.cosine_ops, 0);
    }

    /// Every segment of the original is unaligned and holds a code span that the revision lacks,
    /// except two that it holds inside a longer word. Each literal was searched for in the whole revision, so this took
    /// minutes at 1 MB.
    #[test]
    fn nightly_many_unaligned_literals_are_found_lost_or_kept_in_one_pass() {
        let n = 10_000;
        let old = (0..n).fold(String::new(), |mut text, i| {
            write!(text, "Run `cmd{i}` now. ").unwrap();
            text
        });
        let revised = format!("{}Unrelated text mentions CMD77X.\n", "Word. ".repeat(n));
        let report = compare(&old, &revised).expect("within budget");
        assert_eq!(report.dropped.len(), n);
        let kept: Vec<usize> = report
            .dropped
            .iter()
            .enumerate()
            .filter(|(_, d)| d.lost_literals.is_empty())
            .map(|(i, _)| i)
            .collect();
        // `cmd7` and `cmd77` are substrings of `cmd77x`, as `contains` finds them.
        assert_eq!(kept, [7, 77]);
        assert!(
            report
                .dropped
                .iter()
                .all(|d| d.fact_candidate || d.lost_literals.is_empty())
        );
    }

    #[test]
    fn run_names_the_revised_file_in_a_work_budget_refusal() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("old.md"), "Word. ".repeat(4_000)).unwrap();
        std::fs::write(dir.path().join("new.md"), "Word two. ".repeat(4_000)).unwrap();
        let matches = slopvac_agents::claims::command()
            .try_get_matches_from([
                "claims",
                dir.path().join("new.md").to_str().unwrap(),
                "--original",
                dir.path().join("old.md").to_str().unwrap(),
            ])
            .unwrap();
        let error = slopvac_agents::claims::run(&matches).expect_err("past the work budget");
        assert_eq!(
            error.budget().map(|(name, _)| name),
            Some("claims-alignment-work")
        );
        assert!(
            error.input_path().is_some_and(|p| p.ends_with("new.md")),
            "{error:?}"
        );
    }
}

#[test]
fn a_failed_read_of_an_absolute_path_outside_the_root_shows_as_external() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("old.md"), ORIGINAL).unwrap();
    let missing = dir.path().join("missing.md");
    let args = claims::command()
        .try_get_matches_from([
            "claims",
            missing.to_str().unwrap(),
            "--original",
            dir.path().join("old.md").to_str().unwrap(),
        ])
        .unwrap();
    let err = claims::run(&args).unwrap_err();
    let mut texts = vec![err.to_string(), format!("{err:?}")];
    let mut next = std::error::Error::source(&err);
    while let Some(e) = next {
        texts.push(format!("{e} {e:?}"));
        next = e.source();
    }
    for text in &texts {
        assert!(
            !text.contains(dir.path().to_str().unwrap()),
            "leaked in: {text}"
        );
    }
    assert!(err.to_string().contains("<external>/missing.md"), "{err}");
}
