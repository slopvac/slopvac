//! The case runner on synthetic rules and on the shipped core rules.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(
    clippy::print_stderr,
    reason = "test code: it prints diagnostics to the test log"
)]

use crate::common;
use slopvac_fs::fork_fence::FencedCommand as _;

use std::collections::BTreeSet;
use std::path::PathBuf;

use common::{engine, id, ruleset, settings, tokens};
use rstest::rstest;
use serde_json::{Value, json};
use slopvac_engine::cases::cli::default_settings;
use slopvac_engine::cases::{CaseReport, Origin, Outcome, coverage, run_cases};
use slopvac_engine::{Engine, Input, Level, Mode};
use slopvac_model::PluginId;
use slopvac_rules::{CompileOptions, LoadedRule, MatchKind, RuleSet};

/// A tokens rule `cat.r` that matches "foo" with the given `cases` and `examples`.
fn foo_rule(extra: &Value) -> Value {
    tokens("r", "foo", extra)
}

fn run(extra: &Value) -> CaseReport {
    run_cases(&engine(&[foo_rule(extra)]), None).unwrap()
}

fn outcomes(report: &CaseReport) -> Vec<(Origin, bool)> {
    report
        .results
        .iter()
        .map(|r| (r.origin, r.outcome == Outcome::Passed))
        .collect()
}

#[test]
fn want_counts_the_findings_of_the_rule() {
    let report = run(&json!({"cases": [
        {"input": "foo and foo", "want": 2},
        {"input": "foo and foo", "want": 1},
        {"input": "bar", "want": 0},
    ]}));
    assert_eq!(
        outcomes(&report),
        [
            (Origin::Case(0), true),
            (Origin::Case(1), false),
            (Origin::Case(2), true)
        ]
    );
}

#[test]
fn want_range_is_inclusive_and_either_bound_may_be_open() {
    let report = run(&json!({"cases": [
        {"input": "foo foo", "want": {"min": 2, "max": 3}},
        {"input": "foo foo foo", "want": {"min": 2, "max": 3}},
        {"input": "foo foo foo foo", "want": {"min": 2, "max": 3}},
        {"input": "foo", "want": {"min": 2}},
        {"input": "foo foo foo foo foo", "want": {"max": 4}},
    ]}));
    let passed: Vec<bool> = outcomes(&report).iter().map(|o| o.1).collect();
    assert_eq!(passed, [true, true, false, false, false]);
}

#[test]
fn contains_and_absent_read_the_matched_text_and_the_message() {
    let report = run(&json!({"cases": [
        {"input": "a foo b", "contains": ["foo"]},
        {"input": "a foo b", "contains": ["Found"]},
        {"input": "a foo b", "contains": ["nope"]},
        {"input": "a foo b", "absent": ["nope"]},
        {"input": "a foo b", "absent": ["foo"]},
    ]}));
    let passed: Vec<bool> = outcomes(&report).iter().map(|o| o.1).collect();
    assert_eq!(passed, [true, true, false, true, false]);
}

#[test]
fn a_failure_says_what_was_expected_and_found() {
    let report = run(&json!({"cases": [{"input": "foo", "want": 2}]}));
    assert_eq!(
        report.to_string(),
        "core:cat.r cases[0]: want 2 finding(s), got 1\n0 passed, 1 failed, 0 incomplete"
    );
    assert_eq!(report.failing_rules(), [&id("core:cat.r")]);
}

#[test]
fn a_mechanical_rule_examples_are_cases() {
    let report = run(&json!({"examples": [
        {"bad": "use foo", "good": "use bar"},
        {"bad": "foo"},
    ]}));
    assert_eq!(
        outcomes(&report),
        [
            (Origin::ExampleBad(0), true),
            (Origin::ExampleGood(0), true),
            (Origin::ExampleBad(1), true),
        ]
    );
}

#[test]
fn a_bad_example_the_engine_does_not_flag_fails() {
    // The pattern matches the bad text, but the engine skips list items for this rule.
    let report = run(&json!({
        "exclude_blocks": ["list-item"],
        "examples": [{"bad": "- foo"}],
    }));
    assert_eq!(outcomes(&report), [(Origin::ExampleBad(0), false)]);
}

#[test]
fn a_good_example_the_engine_flags_fails() {
    // Raw text "foo **bar**" does not match `foo bar`, so the loader accepts it as a good
    // example. The prose projection drops the emphasis marks and the rule fires.
    let rule = common::rule(
        "p",
        &json!({"kind": "pattern", "pattern": "foo bar"}),
        &json!({"examples": [{"bad": "foo bar", "good": "foo **bar**"}]}),
    );
    let report = run_cases(&engine(&[rule]), None).unwrap();
    assert_eq!(
        outcomes(&report),
        [
            (Origin::ExampleBad(0), true),
            (Origin::ExampleGood(0), false)
        ]
    );
}

#[test]
fn a_heading_scoped_example_is_linted_as_a_heading() {
    let heading = common::rule(
        "h",
        &json!({"kind": "pattern", "pattern": "^Foo"}),
        &json!({"scope": "heading", "examples": [{"bad": "Foo bar", "good": "Bar foo"}]}),
    );
    let report = run_cases(&engine(&[heading]), None).unwrap();
    assert_eq!(report.passed(), 2, "{report}");
}

#[test]
fn a_judgement_rule_examples_are_documentation_only() {
    let judgement = common::rule(
        "j",
        &json!({"kind": "judgement", "question": "Is it vague?"}),
        &json!({"severity": "suggestion", "examples": [{"bad": "foo", "good": "foo"}]}),
    );
    let report = run_cases(
        &engine(&[
            judgement,
            foo_rule(&json!({"cases": [{"input": "foo", "want": 1}]})),
        ]),
        None,
    )
    .unwrap();
    assert_eq!(report.results.len(), 1);
}

#[test]
fn only_the_findings_of_the_rule_under_test_count() {
    let report = run_cases(
        &engine(&[
            foo_rule(&json!({"cases": [{"input": "foo bar", "want": 1}]})),
            tokens("other", "bar", &json!({})),
        ]),
        Some(&id("core:cat.r")),
    )
    .unwrap();
    assert!(report.is_clean(), "{report}");
    assert_eq!(report.passed(), 1);
}

fn reasons(report: &CaseReport) -> Vec<(Origin, String)> {
    report
        .incomplete()
        .map(|r| match &r.outcome {
            Outcome::Incomplete(why) => (r.origin, why.clone()),
            _ => unreachable!(),
        })
        .collect()
}

#[test]
fn a_rule_that_is_switched_off_is_not_run_and_not_passed() {
    let set = ruleset(vec![common::category(
        "cat",
        &[foo_rule(&json!({"cases": [{"input": "foo", "want": 1}]}))],
    )]);
    let mut s = settings();
    s.rule_levels.insert(id("core:cat.r"), Level::Off);
    let report = run_cases(&Engine::new(vec![set], s).unwrap(), None).unwrap();
    assert!(report.results.is_empty(), "{report}");
    assert_eq!(report.exit_code(), 0);
}

/// A rule that `applies_to` other genres than the runner's default runs its cases under the
/// first genre it lists, so a failing case fails the run and a passing one passes. Only
/// `security`, the first genre, declares the `security` context the rule needs, so a run
/// under `internal`, the last one, finds nothing.
#[test]
fn a_genre_limited_rule_runs_its_cases_under_a_genre_it_applies_to() {
    let rule = foo_rule(&json!({
        "applies_to": {"genres": ["security", "internal"]},
        "contexts": {"only": ["security"]},
        "cases": [{"input": "foo", "want": 1}, {"input": "foo", "want": 2}],
    }));
    let report = run_cases(&engine(&[rule]), None).unwrap();
    assert_eq!(
        outcomes(&report),
        [(Origin::Case(0), true), (Origin::Case(1), false)]
    );
    assert_eq!(report.exit_code(), 1);
}

/// An engine that chooses a genre per document runs a genre-limited rule's cases under the
/// genre the rule lists, not the genre it detects for the case text, so a case that wants no
/// finding fails.
#[test]
fn a_genre_limited_rule_runs_its_cases_under_its_genre_when_genres_are_chosen_per_document() {
    let set = ruleset(vec![common::category(
        "cat",
        &[foo_rule(&json!({
            "applies_to": {"genres": ["internal"]},
            "cases": [{"input": "foo", "want": 0}],
        }))],
    )]);
    let mut s = settings();
    s.genre_assignments = Some(vec![]);
    let report = run_cases(&Engine::new(vec![set], s).unwrap(), None).unwrap();
    assert_eq!(outcomes(&report), [(Origin::Case(0), false)]);
    assert_eq!(report.exit_code(), 1);
}

/// A genre-limited rule that is switched off stays off under the genre or mode it applies to.
#[rstest]
#[case::genre_limited(json!({"genres": ["internal"]}))]
#[case::mode_limited(json!({"modes": ["code-comments"]}))]
fn a_switched_off_limited_rule_is_not_run(#[case] applies_to: Value) {
    let set = ruleset(vec![common::category(
        "cat",
        &[foo_rule(&json!({
            "applies_to": applies_to,
            "cases": [{"input": "foo", "want": 2}],
        }))],
    )]);
    let mut s = settings();
    s.rule_levels.insert(id("core:cat.r"), Level::Off);
    let report = run_cases(&Engine::new(vec![set], s).unwrap(), None).unwrap();
    assert!(report.results.is_empty(), "{report}");
    assert_eq!(report.exit_code(), 0);
}

/// A rule limited to a mode other than the runner's runs its cases in the first mode it
/// lists, so a failing case fails the run and a passing one passes (rules.md, "Test cases").
#[rstest]
#[case::code_comments_under_prose("code-comments", Mode::Prose)]
#[case::prose_under_code_comments("prose", Mode::CodeComments)]
fn a_mode_limited_rule_runs_its_cases_in_a_mode_it_applies_to(
    #[case] rule_mode: &str,
    #[case] runner_mode: Mode,
) {
    let set = ruleset(vec![common::category(
        "cat",
        &[foo_rule(&json!({
            "applies_to": {"modes": [rule_mode]},
            "cases": [{"input": "foo", "want": 1}, {"input": "foo", "want": 2}],
        }))],
    )]);
    let mut s = default_settings().unwrap();
    s.mode = runner_mode;
    let report = run_cases(&Engine::new(vec![set], s).unwrap(), None).unwrap();
    assert_eq!(
        outcomes(&report),
        [(Origin::Case(0), true), (Origin::Case(1), false)]
    );
    assert_eq!(report.exit_code(), 1);
}

/// A genre in `applies_to.genres` that no registered genre answers to makes the rule
/// unchecked under the default `plugins test` settings and under per-document genres: its
/// cases do not run, the report names the rule and the genre, and the run exits 2. Every
/// listed genre is looked up, not only the one the cases would run under.
#[rstest]
#[case::fixed_genre(false, json!(["no-such-genre"]))]
#[case::per_document(true, json!(["no-such-genre"]))]
#[case::after_a_known_genre(false, json!(["internal", "no-such-genre"]))]
#[case::after_a_known_genre_per_document(true, json!(["internal", "no-such-genre"]))]
fn a_rule_that_applies_to_an_unknown_genre_is_unchecked(
    #[case] per_document: bool,
    #[case] genres: Value,
) {
    let set = ruleset(vec![common::category(
        "cat",
        &[foo_rule(&json!({
            "applies_to": {"genres": genres},
            "cases": [{"input": "foo", "want": 1}],
        }))],
    )]);
    let mut s = default_settings().unwrap();
    if per_document {
        s.genre_assignments = Some(vec![]);
    }
    let report = run_cases(&Engine::new(vec![set], s).unwrap(), None).unwrap();
    assert_eq!(
        reasons(&report),
        [(Origin::Missing, "unknown genre `no-such-genre`".to_owned())]
    );
    assert_eq!(report.passed(), 0, "{report}");
    assert!(
        report
            .to_string()
            .contains("core:cat.r cases: incomplete: unknown genre `no-such-genre`"),
        "{report}"
    );
    let notice = report.unchecked_notice().expect("an unchecked notice");
    assert_eq!(notice.code.as_str(), "cases-rule-unchecked");
    assert_eq!(report.exit_code(), 2);
}

/// An unknown genre makes a rule invalid even when the run switches the rule off: the
/// invalid rule reports the genre, counts as unchecked and the run exits 2 (rules.md, "Test
/// cases").
#[test]
fn a_switched_off_rule_that_applies_to_an_unknown_genre_is_unchecked() {
    let set = ruleset(vec![common::category(
        "cat",
        &[foo_rule(&json!({
            "applies_to": {"genres": ["no-such-genre"]},
            "cases": [{"input": "foo", "want": 1}],
        }))],
    )]);
    let mut s = default_settings().unwrap();
    s.rule_levels.insert(id("core:cat.r"), Level::Off);
    let report = run_cases(&Engine::new(vec![set], s).unwrap(), None).unwrap();
    assert_eq!(
        reasons(&report),
        [(Origin::Missing, "unknown genre `no-such-genre`".to_owned())]
    );
    let notice = report.unchecked_notice().expect("an unchecked notice");
    assert_eq!(notice.code.as_str(), "cases-rule-unchecked");
    assert_eq!(report.exit_code(), 2);
}

/// A case in `code-comments` mode lints its input as the text of a code comment, as lint reads
/// a source file, so a fenced block in the input is comment prose, not a Markdown code block
/// (rules.md, "Test cases").
#[test]
fn a_code_comments_case_lints_its_input_as_comment_text() {
    let set = ruleset(vec![common::category(
        "cat",
        &[foo_rule(&json!({
            "applies_to": {"modes": ["code-comments"]},
            "cases": [{"input": "```\nfoo\n```\n", "want": 1}],
        }))],
    )]);
    let report = run_cases(
        &Engine::new(vec![set], default_settings().unwrap()).unwrap(),
        None,
    )
    .unwrap();
    assert_eq!(outcomes(&report), [(Origin::Case(0), true)], "{report}");
    assert_eq!(report.exit_code(), 0);
}

/// A rule that code-comment lint never runs, here a metric, is unchecked when its cases run in
/// `code-comments` mode: neither case passes, each reports the rule as not run, and the run
/// exits 2 (rules.md, "Test cases").
#[test]
fn a_code_comments_rule_of_a_kind_comment_lint_never_runs_is_unchecked() {
    let rule = common::rule(
        "r",
        &json!({"kind": "metric", "metric": "sentence_words", "threshold": 3, "comparison": "gt"}),
        &json!({
            "applies_to": {"modes": ["code-comments"]},
            "cases": [
                {"input": "One two.", "want": 0},
                {"input": "One two three four five six.", "want": 1},
            ],
        }),
    );
    let set = ruleset(vec![common::category("cat", &[rule])]);
    let report = run_cases(
        &Engine::new(vec![set], default_settings().unwrap()).unwrap(),
        None,
    )
    .unwrap();
    let not_run = "the engine does not run this kind, style or metric of rule".to_owned();
    assert_eq!(
        reasons(&report),
        [
            (Origin::Case(0), not_run.clone()),
            (Origin::Case(1), not_run)
        ]
    );
    assert_eq!(report.passed(), 0, "{report}");
    assert_eq!(incomplete_count(&report), 2, "{report}");
    let notice = report.unchecked_notice().expect("an unchecked notice");
    assert_eq!(notice.code.as_str(), "cases-rule-unchecked");
    assert_eq!(report.exit_code(), 2);
}

fn passed_flags(report: &CaseReport) -> Vec<bool> {
    report
        .results
        .iter()
        .map(|r| r.outcome == Outcome::Passed)
        .collect()
}

fn incomplete_count(report: &CaseReport) -> usize {
    report.incomplete().count()
}

fn metric_rule(metric: &str) -> Value {
    common::rule(
        "m",
        &json!({"kind": "metric", "metric": metric, "threshold": 3, "comparison": "gt"}),
        &json!({"cases": [
            {"input": "One two.", "want": 0},
            {"input": "One two three four five six.", "want": 1},
        ]}),
    )
}

#[test]
fn a_supported_metric_executes_and_an_unsupported_one_is_incomplete() {
    let ok = run_cases(&engine(&[metric_rule("sentence_words")]), None).unwrap();
    assert_eq!(passed_flags(&ok), [true, true], "{ok}");
    let bad = run_cases(&engine(&[metric_rule("not_a_metric")]), None).unwrap();
    assert_eq!((bad.passed(), incomplete_count(&bad)), (0, 2), "{bad}");
}

fn caps_rule(style: &str) -> Value {
    common::rule(
        "c",
        &json!({"kind": "capitalization", "style": style}),
        &json!({"scope": "heading", "cases": [
            {"input": "# Install the plugin", "want": 0},
            {"input": "# Install The Plugin", "want": 1},
        ]}),
    )
}

#[test]
fn the_sentence_style_executes_and_other_capitalization_styles_are_incomplete() {
    let ok = run_cases(&engine(&[caps_rule("sentence")]), None).unwrap();
    assert_eq!(passed_flags(&ok), [true, true], "{ok}");
    let title = run_cases(&engine(&[caps_rule("title")]), None).unwrap();
    assert_eq!(
        (title.passed(), incomplete_count(&title)),
        (0, 2),
        "{title}"
    );
}

fn vocabulary_rule() -> Value {
    common::rule(
        "word-outside-controlled-vocabulary",
        &json!({"kind": "vocabulary", "check": "word-outside-controlled-vocabulary"}),
        &json!({"cases": [
            {"input": "The deploy failed.", "want": 1},
            {"input": "We deploy the app.", "want": 0},
        ]}),
    )
}

#[test]
fn a_vocabulary_rule_needs_a_blocklist_and_isolation_keeps_it() {
    let without = run_cases(&engine(&[vocabulary_rule()]), None).unwrap();
    assert_eq!(
        (without.passed(), incomplete_count(&without)),
        (0, 2),
        "{without}"
    );
    let list = slopvac_terms::Blocklist::parse(
        "b.toml",
        "toml",
        "schema_version = 3\n[[entries]]\nword = \"deploy\"\npos = \"noun\"\nreason = \"r\"\n",
    )
    .unwrap();
    let with = engine(&[vocabulary_rule()]).with_blocklist(&list).unwrap();
    let report = run_cases(&with, None).unwrap();
    assert_eq!(passed_flags(&report), [true, true], "{report}");
}

#[test]
fn an_engine_without_checkable_rules_is_an_empty_run_that_exits_0() {
    let judgement = common::rule(
        "j",
        &json!({"kind": "judgement", "question": "Is it vague?"}),
        &json!({"severity": "suggestion"}),
    );
    let report = run_cases(&engine(&[judgement]), None).unwrap();
    assert!(report.results.is_empty(), "{report}");
    assert_eq!(report.exit_code(), 0);
}

#[test]
fn only_the_last_definition_of_a_duplicated_id_runs() {
    // Two sets define `cat.r`; the engine runs the later one, so the earlier one's failing
    // case must not appear.
    let shadowed = ruleset(vec![common::category(
        "cat",
        &[foo_rule(&json!({"cases": [{"input": "foo", "want": 5}]}))],
    )]);
    let effective = ruleset(vec![common::category(
        "cat",
        &[foo_rule(&json!({"cases": [{"input": "foo", "want": 1}]}))],
    )]);
    let e = Engine::new(vec![shadowed, effective], settings()).unwrap();
    let report = run_cases(&e, None).unwrap();
    assert_eq!(outcomes(&report), [(Origin::Case(0), true)]);
    let cov = coverage(&e, &[Input::markdown("a.md", "foo")]).unwrap();
    assert_eq!(cov.findings.len(), 1);
}

#[test]
fn coverage_leaves_out_an_id_that_a_later_non_lexical_definition_replaces() {
    let lexical = ruleset(vec![common::category("cat", &[foo_rule(&json!({}))])]);
    let judgement = ruleset(vec![common::category(
        "cat",
        &[common::rule(
            "r",
            &json!({"kind": "judgement", "question": "Is it vague?"}),
            &json!({"severity": "suggestion"}),
        )],
    )]);
    let e = Engine::new(vec![lexical, judgement], settings()).unwrap();
    let cov = coverage(&e, &[Input::markdown("a.md", "foo")]).unwrap();
    assert_eq!(cov.findings.len(), 0);
}

#[test]
fn a_rule_the_engine_cannot_execute_never_passes_a_zero_count_case() {
    let structure = common::rule(
        "s",
        &json!({"kind": "structure", "check": "unknown-check"}),
        &json!({"cases": [{"input": "nothing to see", "want": 0}]}),
    );
    let report = run_cases(&engine(&[structure]), None).unwrap();
    assert_eq!(report.passed(), 0);
    assert_eq!(
        reasons(&report),
        [(
            Origin::Case(0),
            "the engine does not run this kind, style or metric of rule".to_owned()
        )]
    );
}

#[test]
fn a_testable_rule_without_cases_or_examples_is_incomplete() {
    let report = run_cases(&engine(&[tokens("bare", "foo", &json!({}))]), None).unwrap();
    assert_eq!(
        reasons(&report),
        [(
            Origin::Missing,
            "the rule has no cases or checkable examples".to_owned()
        )]
    );
    assert_eq!(report.exit_code(), 2);
}

#[test]
fn an_unknown_selected_rule_is_an_error() {
    let e = engine(&[foo_rule(&json!({}))]);
    let err = run_cases(&e, Some(&id("core:cat.nope"))).unwrap_err();
    assert_eq!(err.to_string(), "no rule core:cat.nope");
}

#[test]
fn a_failed_case_outranks_an_incomplete_one_in_the_exit_code() {
    let report = run_cases(
        &engine(&[
            foo_rule(&json!({"cases": [{"input": "foo", "want": 2}]})),
            tokens("bare", "bar", &json!({})),
        ]),
        None,
    )
    .unwrap();
    assert_eq!(report.exit_code(), 1);
}

#[test]
fn heavy_a_rule_that_exhausts_the_match_limit_cannot_abort_another_rules_cases() {
    // `^(a|aa)+$` on 64 a's and a b exhausts the PCRE2 match limit (slopvac-text pattern.rs).
    let bomb = common::rule(
        "bomb",
        &json!({"kind": "pattern", "pattern": "^(a|aa)+$"}),
        &json!({"cases": [{"input": format!("{}b", "a".repeat(64)), "want": 0}]}),
    );
    let ok = foo_rule(&json!({"cases": [
        {"input": format!("{}b", "a".repeat(64)), "want": 0},
        {"input": "foo", "want": 1},
    ]}));
    let report = run_cases(&engine(&[bomb, ok]), None).unwrap();
    let by_rule = |rule: &str| {
        report
            .results
            .iter()
            .filter(|r| r.rule == id(rule))
            .map(|r| matches!(r.outcome, Outcome::Passed))
            .collect::<Vec<_>>()
    };
    assert_eq!(by_rule("core:cat.r"), [true, true]);
    assert_eq!(report.failing_rules(), [&id("core:cat.bomb")], "{report}");
}

#[test]
fn only_selects_one_rule() {
    let e = engine(&[
        foo_rule(&json!({"cases": [{"input": "bar", "want": 1}]})),
        tokens(
            "ok",
            "bar",
            &json!({"cases": [{"input": "bar", "want": 1}]}),
        ),
    ]);
    let all = run_cases(&e, None).unwrap();
    let one = run_cases(&e, Some(&id("core:cat.ok"))).unwrap();
    assert_eq!((all.results.len(), one.results.len()), (2, 1));
    assert!(one.is_clean());
}

#[test]
fn without_sets_known_failures_aside() {
    let report = run(&json!({"cases": [{"input": "foo", "want": 2}]}));
    assert!(!report.is_clean());
    assert!(report.without(&["core:cat.r"]).is_clean());
}

#[test]
fn coverage_flags_rules_that_match_nothing_in_the_corpus() {
    let e = engine(&[
        foo_rule(&json!({})),
        tokens("never", "zzz", &json!({})),
        common::rule(
            "j",
            &json!({"kind": "judgement", "question": "Is it vague?"}),
            &json!({"severity": "suggestion"}),
        ),
    ]);
    let corpus = [
        Input::markdown("a.md", "foo here"),
        Input::markdown("b.md", "foo and foo"),
    ];
    let cov = coverage(&e, &corpus).unwrap();
    assert_eq!(cov.documents, 2);
    assert_eq!(cov.findings[&id("core:cat.r")], 3);
    assert_eq!(cov.unmatched().collect::<Vec<_>>(), [&id("core:cat.never")]);
    assert_eq!(cov.findings.len(), 2, "judgement rules are not mechanical");
    assert_eq!(
        cov.to_string(),
        "core:cat.never: matched nothing\n1 of 2 rules matched in 2 document(s); 1 matched nothing"
    );
}

// ---- the shipped core rules ----

fn core_set() -> RuleSet {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../slopvac-plugin-loader/core/categories");
    RuleSet::load_dir(
        &PluginId::new("core").unwrap(),
        &dir,
        // The core patterns are trusted and match on the JIT, as in the embedded core load.
        &CompileOptions {
            trusted_patterns: true,
            jit: true,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("core rules must load:\n{e}"))
}

fn core_engine() -> Engine {
    Engine::new(vec![core_set()], settings()).unwrap()
}

/// Core rules whose cases or examples fail today, with the reason. Rule data belongs to the
/// rule-accuracy epic (slopvac-8l4.6); this list is the work it has to clear. A rule that
/// starts to pass must leave the list.
const KNOWN_FAILURES: &[(&str, &str)] = &[];

/// The checks of the known failures that fail, by rule and origin. Every other check of those
/// rules must pass, so a new failure in a listed rule still fails the suite.
const KNOWN_FAILING_CHECKS: &[(&str, Origin)] = &[];

const VOCABULARY: &str = "vocabulary rule: no cases, and it needs a word blocklist to run";

/// Core rules with no executable check, with the reason. They report `Incomplete`, so the
/// suite lists them instead of passing them. Authoring cases (and for structure and
/// vocabulary rules, engine support) clears an entry; the test fails if an entry is stale.
const NO_EXECUTABLE_CHECK: &[(&str, &str)] = &[
    ("core:ste-verbs.verb-form-not-listed", VOCABULARY),
    (
        "core:ste-words.word-outside-controlled-vocabulary",
        VOCABULARY,
    ),
    (
        "core:ste-words.word-used-in-wrong-part-of-speech",
        VOCABULARY,
    ),
    (
        "core:ste-words.verb-or-adjective-form-not-permitted",
        VOCABULARY,
    ),
];

fn names(list: &[(&str, &str)]) -> Vec<String> {
    let mut names: Vec<String> = list.iter().map(|(r, _)| (*r).to_owned()).collect();
    names.sort();
    names
}

fn strings(rules: &[&slopvac_model::RuleId]) -> Vec<String> {
    rules.iter().map(ToString::to_string).collect()
}

/// A finding's byte span reads back as its matched text where markup, entities and soft wraps
/// do not change the text. A span that ends short of the text before a link or ends inside
/// emphasis fails here; the golden comparison masks those ends.
#[test]
fn findings_point_at_their_matched_text_around_markup() {
    let text = "We utilize the [install guide](https://x.y) to leverage **robust** seamless \
                tooling, a very important `code` point.\n\n> Quote with *emphasis* that we \
                leverage.\n\n- item with [link text](u) utilize\n";
    let doc = core_engine()
        .lint(&Input::markdown("markup.md", text))
        .unwrap();
    let mut checked = 0;
    for f in &doc.findings {
        // A metric finding has a line and no range.
        let Some(extent) = f.extent() else { continue };
        let source = &text[extent.span.start()..extent.span.end()];
        if !f.matched_text().contains(['\n', '\0', '&', '*', '[', '`'])
            && !source.contains(['\n', '&', '*', '[', '`'])
        {
            assert_eq!(source, f.matched_text(), "{}", f.rule_id());
            checked += 1;
        }
    }
    assert!(checked >= 10, "only {checked} findings were checked");
    // The link's `[` sits inside this match, so the loop above skips it. Its raw slice must
    // still reach the whole of the matched text.
    let across = doc
        .findings
        .iter()
        .find(|f| f.rule_id() == &id("core:ste-words.verb-used-as-noun"))
        .expect("`the install` is a verb used as a noun");
    let extent = across.extent().unwrap();
    assert_eq!(across.matched_text(), "the install");
    assert_eq!(
        &text[extent.span.start()..extent.span.end()],
        "the [install"
    );
}

/// Every mechanical rule is listed, metric rules included, with no corpus to lint.
#[test]
fn coverage_lists_the_shipped_metric_rules() {
    let cov = coverage(&core_engine(), &[]).unwrap();
    assert_eq!(
        cov.findings[&id("core:ai-tells-formatting.em-dash-density")],
        0
    );
}

/// Every check the runner should pass on the shipped core rules: each case, each `bad` and
/// each `good` of a mechanical rule, less the unexecutable rules and the known failing checks.
fn expected_passes(set: &RuleSet) -> BTreeSet<(String, Origin)> {
    let skipped = names(NO_EXECUTABLE_CHECK);
    let mut want = BTreeSet::new();
    for rule in set.rules() {
        let name = rule.id().to_string();
        if rule.kind() == MatchKind::Judgement || skipped.contains(&name) {
            continue;
        }
        for i in 0..rule.rule().cases().len() {
            want.insert((name.clone(), Origin::Case(i)));
        }
        for (i, example) in rule.rule().examples().iter().enumerate() {
            want.insert((name.clone(), Origin::ExampleBad(i)));
            if example.good.is_some() {
                want.insert((name.clone(), Origin::ExampleGood(i)));
            }
        }
    }
    for (rule, origin) in KNOWN_FAILING_CHECKS {
        want.remove(&((*rule).to_owned(), *origin));
    }
    want
}

#[test]
fn nightly_every_core_case_and_example_passes_but_the_known_failures() {
    let set = core_set();
    let report = run_cases(&core_engine(), None).unwrap();
    assert_eq!(
        strings(&report.failing_rules()),
        names(KNOWN_FAILURES),
        "{report}"
    );
    // Each example and case ran and passed, by id: a skipped rule or example fails here.
    let passed: BTreeSet<(String, Origin)> = report
        .results
        .iter()
        .filter(|r| r.outcome == Outcome::Passed)
        .map(|r| (r.rule.to_string(), r.origin))
        .collect();
    let failed: BTreeSet<(String, Origin)> = report
        .results
        .iter()
        .filter(|r| matches!(r.outcome, Outcome::Failed(_)))
        .map(|r| (r.rule.to_string(), r.origin))
        .collect();
    let known: BTreeSet<(String, Origin)> = KNOWN_FAILING_CHECKS
        .iter()
        .map(|(rule, origin)| ((*rule).to_owned(), *origin))
        .collect();
    assert_eq!(failed, known, "{report}");
    let want = expected_passes(&set);
    let missing: Vec<_> = want.difference(&passed).collect();
    let extra: Vec<_> = passed.difference(&want).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "did not pass: {missing:?}\nunexpected: {extra:?}"
    );
    // Judgement examples are documentation: the runner reports none of them.
    let judgement: Vec<&LoadedRule> = set
        .rules()
        .filter(|r| r.kind() == MatchKind::Judgement)
        .collect();
    assert!(
        report
            .results
            .iter()
            .all(|r| judgement.iter().all(|j| j.id() != &r.rule)),
        "{report}"
    );
    let examples: usize = judgement.iter().map(|r| r.rule().examples().len()).sum();
    eprintln!(
        "{} checks passed; {examples} examples of {} judgement rules are not run",
        passed.len(),
        judgement.len()
    );
}

/// The vocabulary rules need the project's blocklist. Under one that refuses the words their
/// bad examples use, in the parts of speech the examples use them in, each rule runs alone
/// and passes every example by id. The rules are unchanged: the blocklist is the input.
#[test]
fn the_vocabulary_examples_pass_under_a_blocklist_of_their_words() {
    let refused = [
        ("utilize", "verb"),
        ("leverage", "verb"),
        ("facilitates", "verb"),
        ("test", "verb"),
        ("log", "verb"),
        ("flag", "verb"),
        ("retrying", "verb"),
        ("rotated", "verb"),
        ("draining", "verb"),
        ("deletablest", "adjective"),
        ("rerunned", "verb"),
        ("usefuller", "adjective"),
    ];
    let entries = refused.map(|(word, pos)| {
        format!("[[entries]]\nword = \"{word}\"\npos = \"{pos}\"\nreason = \"r\"\n")
    });
    let toml = format!("schema_version = 3\n{}", entries.concat());
    let list = slopvac_terms::Blocklist::parse("b.toml", "toml", &toml).unwrap();
    let set = core_set();
    let engine = core_engine().with_blocklist(&list).unwrap();
    let mut ran = Vec::new();
    for (rule, _) in NO_EXECUTABLE_CHECK
        .iter()
        .filter(|(_, reason)| *reason == VOCABULARY)
    {
        let report = run_cases(&engine, Some(&id(rule))).unwrap();
        let origins: Vec<(Origin, bool)> = outcomes(&report);
        let examples = set
            .rules()
            .find(|r| r.id().as_str() == *rule)
            .unwrap_or_else(|| panic!("no rule {rule}"))
            .rule()
            .examples();
        assert!(!examples.is_empty(), "{rule} declares no examples");
        let want: Vec<(Origin, bool)> = examples
            .iter()
            .enumerate()
            .flat_map(|(i, example)| {
                let good = example
                    .good
                    .as_ref()
                    .map(|_| (Origin::ExampleGood(i), true));
                std::iter::once((Origin::ExampleBad(i), true)).chain(good)
            })
            .collect();
        assert_eq!(origins, want, "{rule}: {report}");
        ran.push(*rule);
    }
    assert_eq!(ran.len(), 4, "{ran:?}");
}

#[test]
fn nightly_the_core_rules_without_an_executable_check_are_listed() {
    let report = run_cases(&core_engine(), None).unwrap();
    assert_eq!(
        strings(&report.incomplete_rules()),
        names(NO_EXECUTABLE_CHECK),
        "{report}"
    );
}

/// The mechanical core rules that the owner reviewed: those whose rule text has a `what`.
fn reviewed_mechanical_rules(set: &RuleSet) -> Vec<&LoadedRule> {
    set.rules()
        .filter(|r| r.kind() != MatchKind::Judgement && r.rule().what.is_some())
        .collect()
}

/// Each reviewed mechanical rule shows at least three different rewrites that the runner
/// checks, never the same pair twice. An example with no `good` is a deletion, which its
/// `note` must state, and it does not count as a rewrite.
#[test]
fn every_reviewed_mechanical_rule_has_three_distinct_checked_pairs() {
    let set = core_set();
    let rules = reviewed_mechanical_rules(&set);
    assert!(rules.len() > 60, "only {} reviewed rules", rules.len());
    let mut problems = Vec::new();
    for rule in rules {
        let examples = rule.rule().examples();
        let bads: BTreeSet<&str> = examples.iter().map(|e| e.bad.as_str()).collect();
        if bads.len() != examples.len() {
            problems.push(format!("{}: a bad text repeats", rule.id()));
        }
        let pairs: BTreeSet<(&str, &str)> = examples
            .iter()
            .filter_map(|e| Some((e.bad.as_str(), e.good.as_deref()?)))
            .collect();
        if pairs.len() < 3 {
            problems.push(format!("{}: {} checked pairs", rule.id(), pairs.len()));
        }
        if examples
            .iter()
            .any(|e| e.good.is_none() && e.note.is_none())
        {
            problems.push(format!("{}: a deletion without a note", rule.id()));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

fn plugin_dir(want: u32) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let (name, text) = common::category(
        "cat",
        &[foo_rule(
            &json!({"cases": [{"input": "foo", "want": want}]}),
        )],
    );
    std::fs::write(dir.path().join(name), text).unwrap();
    dir
}

fn cli(args: &[&str]) -> (i32, String) {
    let m = slopvac_engine::cases::cli::command()
        .try_get_matches_from(std::iter::once("cases").chain(args.iter().copied()))
        .unwrap();
    let mut out = Vec::new();
    let code = slopvac_engine::cases::cli::run(&m, &mut out).unwrap();
    (code, String::from_utf8(out).unwrap())
}

#[test]
fn the_command_exits_0_when_every_case_passes() {
    let dir = plugin_dir(1);
    let (code, out) = cli(&[dir.path().to_str().unwrap()]);
    assert_eq!(
        (code, out.as_str()),
        (0, "1 passed, 0 failed, 0 incomplete\n")
    );
}

#[test]
fn the_command_exits_2_on_an_incomplete_check() {
    let dir = tempfile::tempdir().unwrap();
    let (name, text) = common::category("cat", &[tokens("bare", "foo", &json!({}))]);
    std::fs::write(dir.path().join(name), text).unwrap();
    let (code, out) = cli(&[dir.path().to_str().unwrap()]);
    assert_eq!(code, 2);
    assert_eq!(
        out,
        "core:cat.bare cases: incomplete: the rule has no cases or checkable examples\n\
         0 passed, 0 failed, 1 incomplete\n\
         notice[cases-rule-unchecked]: 1 rule(s) of a mechanically checkable kind were not checked by the case runner\n"
    );
}

#[test]
fn the_command_exits_0_on_a_plugin_with_only_judgement_rules() {
    let dir = tempfile::tempdir().unwrap();
    let judgement = common::rule(
        "j",
        &json!({"kind": "judgement", "question": "Is it vague?"}),
        &json!({"severity": "suggestion"}),
    );
    let (name, text) = common::category("cat", &[judgement]);
    std::fs::write(dir.path().join(name), text).unwrap();
    let (code, out) = cli(&[dir.path().to_str().unwrap()]);
    assert_eq!(
        (code, out.as_str()),
        (0, "0 passed, 0 failed, 0 incomplete\n")
    );
}

#[test]
fn the_plugin_option_names_the_plugin_whose_rule_runs() {
    let dir = plugin_dir(1);
    let (code, out) = cli(&[
        dir.path().to_str().unwrap(),
        "--plugin",
        "acme",
        "--rule",
        "acme:cat.r",
    ]);
    assert_eq!(
        (code, out.as_str()),
        (0, "1 passed, 0 failed, 0 incomplete\n")
    );
}

#[test]
fn the_retired_plugin_option_is_a_usage_error() {
    let dir = plugin_dir(1);
    let err = slopvac_engine::cases::cli::command()
        .try_get_matches_from(["cases", dir.path().to_str().unwrap(), "--pack", "acme"])
        .unwrap_err();
    assert_eq!(err.kind(), clap::error::ErrorKind::UnknownArgument);
}

#[test]
fn the_command_rejects_an_unknown_rule() {
    let dir = plugin_dir(1);
    let m = slopvac_engine::cases::cli::command()
        .try_get_matches_from([
            "cases",
            dir.path().to_str().unwrap(),
            "--rule",
            "core:cat.nope",
        ])
        .unwrap();
    let err = slopvac_engine::cases::cli::run(&m, &mut Vec::new()).unwrap_err();
    assert_eq!(err.to_string(), "no rule core:cat.nope");
}

#[test]
fn the_command_exits_1_on_a_failed_case_and_prints_the_coverage_of_a_corpus() {
    let dir = plugin_dir(2);
    let doc = dir.path().join("doc.md");
    std::fs::write(&doc, "no match here").unwrap();
    let (code, out) = cli(&[
        dir.path().to_str().unwrap(),
        "--coverage",
        doc.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert_eq!(
        out,
        "core:cat.r cases[0]: want 2 finding(s), got 1\n0 passed, 1 failed, 0 incomplete\n\
         core:cat.r: matched nothing\n0 of 1 rules matched in 1 document(s); 1 matched nothing\n"
    );
}

#[test]
fn a_corpus_file_one_byte_over_the_document_cap_is_refused_with_its_code() {
    let dir = plugin_dir(1);
    let doc = dir.path().join("big.md");
    std::fs::File::create(&doc)
        .unwrap()
        .set_len(slopvac_engine::MAX_FILE_BYTES + 1)
        .unwrap();
    let m = slopvac_engine::cases::cli::command()
        .try_get_matches_from([
            "cases",
            dir.path().to_str().unwrap(),
            "--coverage",
            doc.to_str().unwrap(),
        ])
        .unwrap();
    let err = slopvac_engine::cases::cli::run(&m, &mut Vec::new()).unwrap_err();
    assert!(
        err.to_string().starts_with("[document-too-large] "),
        "{err}"
    );
}

#[test]
fn a_fifo_coverage_file_is_refused_without_blocking() {
    let dir = plugin_dir(1);
    let fifo = dir.path().join("pipe.md");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status_fenced()
            .unwrap()
            .success()
    );
    let plugin = dir.path().to_str().unwrap().to_owned();
    let corpus = fifo.to_str().unwrap().to_owned();
    let probe = fifo.clone();
    let result = common::within_timeout(&probe, move || {
        let m = slopvac_engine::cases::cli::command()
            .try_get_matches_from(["cases", &plugin, "--coverage", &corpus])
            .unwrap();
        slopvac_engine::cases::cli::run(&m, &mut Vec::new())
    });
    let err = result.unwrap_err();
    assert!(err.to_string().contains("not a regular file"), "{err}");
}

/// A link to a regular corpus file is read through the link.
#[test]
fn a_symlinked_coverage_file_is_read() {
    let dir = plugin_dir(1);
    let real = dir.path().join("real.txt");
    std::fs::write(&real, "no match here").unwrap();
    let link = dir.path().join("doc.md");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let (code, out) = cli(&[
        dir.path().to_str().unwrap(),
        "--coverage",
        link.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{out}");
}

/// A dangling link is a missing file, as before.
#[test]
fn a_dangling_coverage_link_is_a_not_found_error() {
    let dir = plugin_dir(1);
    let link = dir.path().join("doc.md");
    std::os::unix::fs::symlink(dir.path().join("gone.md"), &link).unwrap();
    let m = slopvac_engine::cases::cli::command()
        .try_get_matches_from([
            "cases",
            dir.path().to_str().unwrap(),
            "--coverage",
            link.to_str().unwrap(),
        ])
        .unwrap();
    let err = slopvac_engine::cases::cli::run(&m, &mut Vec::new()).unwrap_err();
    assert!(err.to_string().contains("No such file"), "{err}");
}
