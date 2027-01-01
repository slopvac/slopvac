//! The `pos` entries of a pattern rule: each tests the Penn tag of one token of a match, and
//! the engine tags a document once, only when a rule asks.
//!
//! The expected tags are linguistic facts worked out apart from the code: a verb follows a
//! subject pronoun (`it prints`), a noun follows a determiner or a verb (`the plan`, `writes
//! reports`), `not` and `very` are adverbs, and `supported` after `is` is a participle.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use common::{category, engine, matched, rule, ruleset, settings};
use rstest::rstest;
use serde_json::{Value, json};
use slopvac_engine::{Engine, Input};
use slopvac_rules::PennTag;

const VERBS: [&str; 7] = ["MD", "VB", "VBD", "VBG", "VBN", "VBP", "VBZ"];

fn pattern(id: &str, pattern: &str, pos: &Value) -> Value {
    rule(
        id,
        &json!({"kind": "pattern", "ignore_case": false, "pattern": pattern, "pos": pos}),
        &json!({}),
    )
}

/// A word in `-s` that the tagger reads as a verb in the third person.
fn verb_in_s() -> Value {
    pattern(
        "verb-s",
        r"\b(?<word>[a-z]+s)\b",
        &json!([{"group": "word", "tags": ["VBZ"]}]),
    )
}

/// `only` before a verb in `-s`, with no verb just before `only`.
fn only_verb() -> Value {
    pattern(
        "only-verb",
        r"\b(?<only>only)\s+(?<verb>[a-z]+s)\b",
        &json!([
            {"group": "verb", "tags": ["VBZ"]},
            {"group": "only", "token": "previous", "not_tags": VERBS},
        ]),
    )
}

/// `is` or `are` before a participle, past any adverbs, `not` included.
fn passive() -> Value {
    pattern(
        "passive",
        r"\b(?<be>is|are)\b",
        &json!([{"group": "be", "token": "next", "skip": ["RB", "RBR", "RBS"], "tags": ["VBN"]}]),
    )
}

fn lint(engine: &Engine, text: &str) -> Vec<String> {
    matched(&engine.lint(&Input::markdown("a.md", text)).unwrap())
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[rstest]
#[case::verb_after_a_pronoun(verb_in_s(), "It prints files.", &["prints"])]
#[case::noun_after_a_determiner(verb_in_s(), "Read the logs.", &[])]
#[case::verb_not_after_a_verb(only_verb(), "It only prints the plan.", &["only prints"])]
#[case::noun_after_a_verb(only_verb(), "Slopvac writes only reports.", &[])]
#[case::start_of_the_text_has_no_previous_token(only_verb(), "only prints the plan", &["only prints"])]
#[case::participle_after_be(passive(), "It is supported.", &["is"])]
#[case::participle_past_not(passive(), "It is not supported.", &["is"])]
#[case::participle_past_two_adverbs(passive(), "It is very well supported.", &["is"])]
#[case::adjective_past_not(passive(), "It is not ready.", &[])]
#[case::no_next_token(passive(), "It is", &[])]
fn an_entry_tests_the_tag_of_its_token(
    #[case] rule: Value,
    #[case] text: &str,
    #[case] want: &[&str],
) {
    assert_eq!(lint(&engine(&[rule]), text), want);
}

#[test]
fn a_group_that_spans_part_of_a_token_fails() {
    let rule = pattern(
        "part",
        r"\b(?<stem>print)s\b",
        &json!([{"group": "stem", "not_tags": ["NN"]}]),
    );
    assert_eq!(
        lint(&engine(&[rule]), "It prints files."),
        Vec::<String>::new()
    );
}

#[test]
fn an_unset_optional_group_passes_its_entry() {
    let rule = pattern(
        "optional",
        r"\b(?:(?<adverb>very)\s+)?(?<verb>prints)\b",
        &json!([
            {"group": "adverb", "tags": ["NN"]},
            {"group": "verb", "tags": ["VBZ"]},
        ]),
    );
    let engine = engine(&[rule]);
    assert_eq!(lint(&engine, "It prints files."), ["prints"]);
    assert_eq!(lint(&engine, "It very prints files."), Vec::<String>::new());
}

#[test]
fn inline_code_is_masked_before_tagging() {
    // The masked span reads as a word, so `prints` after it is read in context; the code
    // itself has no token, so a group inside it never aligns.
    let engine = engine(&[verb_in_s()]);
    assert_eq!(lint(&engine, "It prints `files`."), ["prints"]);
    assert_eq!(lint(&engine, "Run `it prints` now."), Vec::<String>::new());
}

/// A `pos` rule whose pattern has an `allowed-words` placeholder: the settings' `terms.allow`
/// words fill it, and the entries still test the groups of each match.
#[test]
fn the_allowed_words_fill_the_placeholder_of_a_pos_rule() {
    let rule = rule(
        "allowed-verb",
        &json!({
            "kind": "pattern", "ignore_case": false,
            "pattern": r"\b(?<verb>[a-z]+s)\s+ALLOWED\b",
            "placeholders": {"ALLOWED": "allowed-words"},
            "pos": [{"group": "verb", "tags": ["VBZ"]}],
        }),
        &json!({}),
    );
    let text = "It prints Acme files. It prints Other files. Read the reports Acme sent.";
    let mut allowed = settings();
    allowed.allowed_words = vec!["Acme".to_owned()];
    let with_words = Engine::new(
        vec![ruleset(vec![category("cat", std::slice::from_ref(&rule))])],
        allowed,
    )
    .unwrap();
    assert_eq!(lint(&with_words, text), ["prints Acme"]);
    // With no allowed word the placeholder never matches.
    assert_eq!(lint(&engine(&[rule]), text), Vec::<String>::new());
}

fn neighbour_visits(engine: &Engine, text: &str) -> (usize, Vec<String>) {
    let before = slopvac_engine::pos_neighbour_visits();
    let found = lint(engine, text);
    (slopvac_engine::pos_neighbour_visits() - before, found)
}

/// Every word of one block is a candidate whose entry looks back past every tag, so each
/// candidate's search would cross all the words before it. The searches read each token a
/// bounded number of times instead: doubling the block at most doubles the reads.
#[test]
fn a_neighbour_search_reads_each_token_of_a_block_a_bounded_number_of_times() {
    let all: Vec<&str> = PennTag::ALL.iter().map(|t| t.as_str()).collect();
    let engine = engine(&[pattern(
        "look-back",
        r"\b(?<word>word)\b",
        &json!([{"group": "word", "token": "previous", "skip": all, "tags": ["NN"]}]),
    )]);
    let (short, found) = neighbour_visits(&engine, &"word ".repeat(200));
    assert_eq!(found, Vec::<String>::new());
    let (long, found) = neighbour_visits(&engine, &"word ".repeat(400));
    assert_eq!(found, Vec::<String>::new());
    assert!(short >= 200, "{short} reads for 200 candidates");
    assert!(
        long <= 2 * short + 2,
        "{long} reads at 400 words, {short} at 200"
    );
}

/// The neighbour tables built and the tokens read for them while linting `text`.
fn neighbour_work(engine: &Engine, text: &str) -> (usize, usize, Vec<String>) {
    let before = slopvac_engine::pos_neighbour_tables();
    let (visits, found) = neighbour_visits(engine, text);
    (
        slopvac_engine::pos_neighbour_tables() - before,
        visits,
        found,
    )
}

/// A rule whose scope cuts one paragraph into sentences or lines reads the neighbours of the
/// paragraph's tagged tokens. Each sentence or line holds one candidate, and the table of the
/// paragraph is built once for all of them: doubling the paragraph at most doubles the reads.
#[rstest]
#[case::sentence("sentence", "It is supported. ")]
#[case::body_sentence("body-sentence", "It is supported. ")]
#[case::raw_with_soft_breaks("raw", "It is supported.\n")]
fn a_paragraph_builds_one_neighbour_table_for_all_its_match_units(
    #[case] scope: &str,
    #[case] sentence: &str,
) {
    let engine = engine(&[rule(
        "passive",
        &json!({
            "kind": "pattern", "ignore_case": false, "pattern": r"\b(?<be>is)\b",
            "pos": [{"group": "be", "token": "next", "tags": ["VBN"]}],
        }),
        &json!({"scope": scope}),
    )]);
    let (short_tables, short, found) = neighbour_work(&engine, &sentence.repeat(100));
    assert_eq!(found, vec!["is"; 100]);
    let (long_tables, long, found) = neighbour_work(&engine, &sentence.repeat(200));
    assert_eq!(found, vec!["is"; 200]);
    assert_eq!((short_tables, long_tables), (1, 1));
    assert!(
        long <= 2 * short + 2,
        "{long} reads at 200 sentences, {short} at 100"
    );
}

/// Two paragraphs of five lines: each rule reads both.
fn two_paragraphs() -> String {
    let lines = "It is supported.\n".repeat(5);
    format!("{lines}\n{lines}")
}

/// Each rule builds the table of a paragraph once, for all its match units and for all its
/// entries that look the same way past the same tags, and drops it when it finishes: rules of
/// three scopes with two such entries each build one table for each rule and paragraph.
#[test]
fn each_rule_builds_one_neighbour_table_of_a_paragraph_for_its_entries() {
    let passive_in = |id: &str, scope: &str| {
        rule(
            id,
            &json!({
                "kind": "pattern", "ignore_case": false,
                "pattern": r"\b(?<subject>It)\s+(?<be>is)\b",
                "pos": [
                    {"group": "subject", "token": "next", "tags": ["VBZ"]},
                    {"group": "be", "token": "next", "tags": ["VBN"]},
                ],
            }),
            &json!({"scope": scope}),
        )
    };
    let engine = engine(&[
        passive_in("in-prose", "prose"),
        passive_in("in-sentence", "sentence"),
        passive_in("in-raw", "raw"),
    ]);
    let (tables, _, found) = neighbour_work(&engine, &two_paragraphs());
    assert_eq!(found.len(), 3 * 10);
    assert_eq!(tables, 3 * 2);
}

/// Rules whose entries skip different tags each build their own table of each paragraph. The
/// tables of one rule are dropped before the next rule builds its own, so the tables alive at
/// once never exceed the two tables of one rule, and none outlives the run.
#[test]
fn the_neighbour_tables_of_a_rule_are_dropped_before_the_next_rule_builds_its_own() {
    let skips = ["RB", "RBR", "RBS", "JJ", "DT", "CC", "IN", "NN"];
    let rules: Vec<Value> = skips
        .iter()
        .map(|skip| {
            pattern(
                &format!("passive-past-{}", skip.to_lowercase()),
                r"\b(?<be>is)\b",
                &json!([{"group": "be", "token": "next", "skip": [skip], "tags": ["VBN"]}]),
            )
        })
        .collect();
    let engine = engine(&rules);
    assert_eq!(slopvac_engine::pos_neighbour_tables_alive().0, 0);
    let (tables, _, found) = neighbour_work(&engine, &two_paragraphs());
    assert_eq!(found.len(), skips.len() * 10);
    assert_eq!(tables, skips.len() * 2);
    assert_eq!(slopvac_engine::pos_neighbour_tables_alive(), (0, 2));
}

/// One prose block of about 1 MB, cut into sentences that each hold one candidate. Its one
/// neighbour table reads each token once, and a token is at least one byte, so the reads stay
/// within the length of the text.
#[test]
fn heavy_a_one_megabyte_block_reads_its_neighbours_once() {
    let engine = engine(&[rule(
        "passive",
        &json!({
            "kind": "pattern", "ignore_case": false, "pattern": r"\b(?<be>is)\b",
            "pos": [{"group": "be", "token": "next", "tags": ["VBN"]}],
        }),
        &json!({"scope": "sentence"}),
    )]);
    let sentence = "It is supported. ";
    let sentences = 1024 * 1024 / sentence.len();
    let text = sentence.repeat(sentences);
    let (tables, visits, found) = neighbour_work(&engine, &text);
    assert_eq!(found.len(), sentences);
    assert_eq!(tables, 1);
    assert!(
        visits <= text.len(),
        "{visits} reads for {} bytes",
        text.len()
    );
}

fn tag_passes(engine: &Engine, text: &str) -> usize {
    let before = slopvac_engine::pos_tag_passes();
    engine.lint(&Input::markdown("a.md", text)).unwrap();
    slopvac_engine::pos_tag_passes() - before
}

#[test]
fn a_document_is_tagged_once_for_every_pos_rule() {
    let engine = engine(&[verb_in_s(), only_verb(), passive()]);
    let text = "It only prints the plan.\n\nIt is not supported.\n\nIt reads files.\n";
    assert_eq!(tag_passes(&engine, text), 1);
    let mut found = lint(&engine, text);
    found.sort();
    // `is` is a verb in `-s` too.
    assert_eq!(found, ["is", "is", "only prints", "prints", "reads"]);
}

#[test]
fn a_run_without_a_pos_rule_never_tags() {
    let engine = engine(&[common::tokens("plain", "prints", &json!({}))]);
    assert_eq!(tag_passes(&engine, "It only prints the plan."), 0);
}

#[test]
fn a_document_without_a_candidate_is_not_tagged() {
    let engine = engine(&[passive()]);
    assert_eq!(tag_passes(&engine, "It was not supported."), 0);
}

#[test]
fn the_vocabulary_sweep_reads_the_same_tags() {
    let vocabulary = rule(
        "word-outside-controlled-vocabulary",
        &json!({"kind": "vocabulary", "check": "word-outside-controlled-vocabulary"}),
        &json!({}),
    );
    let blocklist = slopvac_terms::Blocklist::parse(
        "b.toml",
        "toml",
        "schema_version = 3\n[[entries]]\nword = \"prints\"\npos = \"verb\"\nreason = \"r\"\n",
    )
    .unwrap();
    let engine = Engine::new(
        vec![ruleset(vec![
            category("cat", &[verb_in_s()]),
            category("ste-words", &[vocabulary]),
        ])],
        settings(),
    )
    .unwrap()
    .with_blocklist(&blocklist)
    .unwrap();
    let text = "It prints files.";
    assert_eq!(tag_passes(&engine, text), 1);
    assert_eq!(lint(&engine, text), ["prints", "prints"]);
}

/// The rule schema's tag set is the set of tags the shipped model can give, so no rule names
/// a tag that never occurs and no token carries a tag a rule cannot name.
#[test]
fn the_tag_set_is_the_models() {
    let names: Vec<&str> = PennTag::ALL.iter().map(|t| t.as_str()).collect();
    assert_eq!(names, slopvac_pos::Tagger::english().tagset());
}
