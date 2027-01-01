//! The metric rules that read part-of-speech tags, from the shipped core data:
//! `core:ste-nouns.multiword-noun-too-long`, `core:ste-sentences.complex-text-not-in-vertical-list`,
//! `core:prose-format.prose-block` and `core:ai-tells-content-shape.adjective-per-noun-spray`.
//! Each case is a sentence from the survey of the rules (slopvac-2jwf), where the tags and the
//! old word lists disagree.
//!
//! The expected results are linguistic facts worked out apart from the code: which words of
//! a sentence are nouns and adjectives, and which comma items are clauses with their own
//! subject and verb.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use std::path::{Path, PathBuf};

use rstest::rstest;
use serde_json::Value;
use slopvac_engine::{Engine, Input};
use slopvac_model::PluginId;
use slopvac_rules::{CompileOptions, RuleSet};

const STACK: (&str, &str) = ("ste-nouns", "multiword-noun-too-long");
const SERIES: (&str, &str) = ("ste-sentences", "complex-text-not-in-vertical-list");
const SPRAY: (&str, &str) = ("ai-tells-content-shape", "adjective-per-noun-spray");
const PROSE_BLOCK: (&str, &str) = ("prose-format", "prose-block");
const SENTENCE_WORDS: (&str, &str) = ("prose-craft", "sentence-length");

/// The shipped core category `file` with only the rules `ids` left in it.
fn shipped(file: &str, ids: &[&str]) -> (PathBuf, String) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../slopvac-plugin-loader/core/categories/{file}.json"
    ));
    let mut category: Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    category["rules"]
        .as_array_mut()
        .unwrap()
        .retain(|r| ids.iter().any(|id| r["id"] == *id));
    assert_eq!(category["rules"].as_array().unwrap().len(), ids.len());
    (PathBuf::from(format!("{file}.json")), category.to_string())
}

/// One engine over the shipped `rules`, each a category file and a rule id.
fn engine(rules: &[(&str, &str)]) -> Engine {
    let files: Vec<_> = rules
        .iter()
        .map(|&(file, id)| shipped(file, &[id]))
        .collect();
    let set = RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        files,
        // As in the embedded core load (`CompileOptions`).
        &CompileOptions {
            trusted_patterns: true,
            jit: true,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    Engine::new(vec![set], common::settings()).unwrap()
}

/// `(matched text, message)` of each finding of `rule` on `markdown`.
fn found(engine: &Engine, rule: (&str, &str), markdown: &str) -> Vec<(String, String)> {
    let id = format!("core:{}.{}", rule.0, rule.1);
    engine
        .lint(&Input::markdown("a.md", markdown))
        .unwrap()
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str() == id)
        .map(|f| (f.matched_text().to_owned(), f.message().as_str().to_owned()))
        .collect()
}

/// The matched text of each finding of `rule` on `markdown`.
fn matched(engine: &Engine, rule: (&str, &str), markdown: &str) -> Vec<String> {
    found(engine, rule, markdown)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

/// A stack is a run of nouns and adjectives that ends in a noun. Adjectives count, so a run
/// the old suffix test missed is found; a verb breaks the run, so a verb the old word list
/// let in is not counted.
#[rstest]
#[case::adjective_and_nouns_with_no_suffix(
    "Set the default cache key prefix.",
    &["default cache key prefix"]
)]
#[case::leading_adjective("Use the global request timeout value here.", &["global request timeout value"])]
#[case::adjective_before_a_name(
    "We load the custom Cassandra seed provider.",
    &["custom Cassandra seed provider"]
)]
#[case::a_plural_ends_the_stack(
    "Open the cluster node pool autoscaler settings page.",
    &["cluster node pool autoscaler settings"]
)]
#[case::a_verb_read_as_a_plural_ends_the_stack(
    "A term with an uppercase letter flags wrong case by default.",
    &[]
)]
#[case::a_verb_and_an_adverb_end_the_run(
    "The file watcher registration also covers new paths.",
    &[]
)]
#[case::a_verb_in_ing_ends_the_run("The build server running tests is slow.", &[])]
#[case::a_verb_before_the_run("We measure water quality monitoring systems here.", &[])]
#[case::three_nouns("The parser reads the configuration file.", &[])]
fn a_stack_is_a_run_of_nouns_and_adjectives(#[case] text: &str, #[case] want: &[&str]) {
    assert_eq!(matched(&engine(&[STACK]), STACK, text), want);
}

/// A known false positive, kept on purpose: the tagger reads a verb in `-s` at the end of a
/// sentence with no other verb as a plural noun, so the verb joins the stack before it.
/// slopvac-2jwf.8 measured a guard for a final plural noun in a sentence with no finite verb:
/// it removed 33 findings of which 21 were real stacks, so the guard does not ship.
#[test]
fn a_final_verb_read_as_a_plural_noun_joins_the_stack() {
    assert_eq!(
        matched(&engine(&[STACK]), STACK, "The config file parser fails."),
        ["config file parser fails"]
    );
}

#[test]
fn a_stack_reports_its_words() {
    let found = found(
        &engine(&[STACK]),
        STACK,
        "Set the default cache key prefix.",
    );
    assert_eq!(found.len(), 1);
    assert!(
        found[0].1.starts_with("noun stack has 4 words"),
        "{found:?}"
    );
}

/// A comma item that holds its own subject and finite verb is a clause, not an item of the
/// series, so it is not counted; every other item still is.
#[rstest]
#[case::clause_items(
    "When the build starts, it reads the file, it checks the lock, and it writes the plan.",
    false
)]
#[case::noun_items(
    "The manifest sets the image tag, the replica count, the resource limits, the liveness probe, and the service account.",
    true
)]
#[case::a_clause_inside_the_last_item(
    "Open the client config, set the retry limit to five, set the backoff to two seconds, and then restart every worker in the pool before you deploy.",
    true
)]
#[case::four_names("Supported formats are CSV, TSV, JSON, NDJSON and Parquet.", true)]
#[case::one_clause_among_five_items(
    "We ship the parser, the loader, it runs the checks, the cache, and the report.",
    true
)]
#[case::two_clauses_among_five_items(
    "We ship the parser, it loads the rules, it runs the checks, and the report.",
    false
)]
#[case::clauses_whose_subjects_open_with_possessives(
    "The build started, our server stopped, their worker restarted, and its cache failed.",
    false
)]
#[case::clauses_whose_subjects_open_with_numerals(
    "We ship the parser, two workers stopped, three tests broke, and the report.",
    false
)]
fn a_clause_is_no_item_of_the_series(#[case] text: &str, #[case] fires: bool) {
    assert_eq!(
        !matched(&engine(&[SERIES]), SERIES, text).is_empty(),
        fires,
        "{text}"
    );
}

/// Sentences with no series, 81 words, so that three short series sentences after them put
/// the paragraph over the 100 words of `prose-block`.
const NO_SERIES: &str = "The release team met on Monday to review the plan for the next version. \
    Each reviewer read the notes before the meeting began. The lead walked through the open \
    questions one at a time. Nobody raised a blocker during the review. The notes from the \
    meeting went to the shared folder that evening. The team will meet again next week to \
    check the progress of the work. The plan stays the same until then. The next review \
    follows the same steps.";

/// `prose-block` counts a sentence as a series with the counter of
/// `complex-text-not-in-vertical-list`: a last item that is a clause leaves two items, a
/// clause inside a middle item leaves the three, and clauses whose subjects open with
/// possessives leave one.
#[rstest]
#[case::three_series("We keep the logs, the traces, and the metrics.", true)]
#[case::a_last_item_that_is_a_clause(
    "We ship a parser, a loader, and the new worker stopped.",
    false
)]
#[case::a_clause_inside_a_middle_item(
    "We ship the parser, a loader that it invokes, and the report.",
    true
)]
#[case::clauses_whose_subjects_open_with_possessives(
    "The build started, our server stopped, their worker restarted, and its cache failed.",
    false
)]
fn a_paragraph_holds_a_series_in_each_sentence_whose_items_are_no_clauses(
    #[case] third: &str,
    #[case] fires: bool,
) {
    let text = format!(
        "{NO_SERIES} We ship the parser, the loader, and the report. \
         We test the cache, the index, and the queue. {third}\n"
    );
    assert_eq!(
        !matched(&engine(&[PROSE_BLOCK]), PROSE_BLOCK, &text).is_empty(),
        fires,
        "{third}"
    );
}

/// The spray counts the words tagged as adjectives against the words tagged as nouns, not
/// words by their suffix: a noun in `-ary` or `-ive` is no adjective, and `big` is one. Each
/// sentence is repeated ten times, as ten paragraphs, so the document holds the 10 nouns the
/// ratio needs and keeps the ratio of the sentence.
#[rstest]
#[case::short_adjectives("The big red fast car hits the old slow truck.", true)]
#[case::nouns_with_adjective_suffixes(
    "The library archive summary lists the directive for each reader.",
    false
)]
#[case::rule_example(
    "The powerful, flexible loader reads each large, nested config file.",
    true
)]
#[case::plain("The loader reads each nested config file.", false)]
fn the_spray_counts_tagged_adjectives_per_tagged_noun(#[case] sentence: &str, #[case] fires: bool) {
    let text = [sentence; 10].join("\n\n");
    assert_eq!(
        !matched(&engine(&[SPRAY]), SPRAY, &text).is_empty(),
        fires,
        "{sentence}"
    );
}

fn tag_passes(engine: &Engine, text: &str) -> usize {
    let before = slopvac_engine::pos_tag_passes();
    engine.lint(&Input::markdown("a.md", text)).unwrap();
    slopvac_engine::pos_tag_passes() - before
}

const TEXT: &str = "Set the default cache key prefix.\n\n\
                    We ship the parser, it loads the rules, it runs the checks, and the report.\n";

#[test]
fn a_run_whose_metrics_read_no_tags_never_tags() {
    assert_eq!(tag_passes(&engine(&[SENTENCE_WORDS]), TEXT), 0);
}

#[rstest]
#[case::stack(&[STACK])]
#[case::series(&[SERIES])]
#[case::spray(&[SPRAY])]
#[case::all_three(&[STACK, SERIES, SPRAY, SENTENCE_WORDS])]
fn a_document_is_tagged_once_for_every_metric_that_reads_tags(#[case] rules: &[(&str, &str)]) {
    assert_eq!(tag_passes(&engine(rules), TEXT), 1);
}
