//! The pattern rules that read part-of-speech tags next to, or in place of, their word lists
//! (slopvac-2jwf.3): `passive-voice` and `complex-tense` in `ste-verbs`,
//! `unclear-demonstrative-this` in `ste-practices`, `unclear-antecedent` in `prose-craft` and
//! `hyphen-missing-in-compound-modifier` in `ste-punctuation`, each from the shipped core data.
//! Each table holds the decided cases of one rule: matches its word list finds and keeps,
//! matches the tags add, and the ones the tags drop.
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

/// An engine over the one shipped rule `rule` of the core category `category`.
fn engine(category: &str, rule: &str) -> Engine {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../slopvac-plugin-loader/core/categories/{category}.json"
    ));
    let mut doc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    doc["rules"]
        .as_array_mut()
        .unwrap()
        .retain(|r| r["id"] == rule);
    assert_eq!(doc["rules"].as_array().unwrap().len(), 1);
    let rules = RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        vec![(PathBuf::from(format!("{category}.json")), doc.to_string())],
        // As in the embedded core load (`CompileOptions`).
        &CompileOptions {
            trusted_patterns: true,
            jit: true,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    Engine::new(vec![rules], common::settings()).unwrap()
}

/// The rows of `cases` whose matched texts differ from the texts they must match.
fn wrong<'a>(
    category: &str,
    rule: &str,
    cases: &[(&'a str, &'a [&'a str])],
) -> Vec<(&'a str, Vec<&'a str>, Vec<String>)> {
    let engine = engine(category, rule);
    let id = format!("core:{category}.{rule}");
    cases
        .iter()
        .map(|&(markdown, want)| {
            let got: Vec<String> = engine
                .lint(&Input::markdown("a.md", markdown))
                .unwrap()
                .findings
                .iter()
                .filter(|f| f.rule_id().as_str() == id)
                .map(|f| f.matched_text().trim_end().to_owned())
                .collect();
            (markdown, want.to_vec(), got)
        })
        .filter(|(_, want, got)| got != want)
        .collect()
}

const PASSIVE: &[(&str, &[&str])] = &[
    // The word list: a participle by its ending or from the irregular list, with one listed
    // adverb at most, and the `by` branch.
    (
        "The manifest is validated by the admission controller.",
        &["is validated by"],
    ),
    (
        "The stale branches were deleted last night.",
        &["were deleted"],
    ),
    ("The retry limit is set in the client config.", &["is set"]),
    ("The event is emitted once.", &["is emitted"]),
    ("The port is bound at start.", &["is bound"]),
    ("The file was rewritten.", &["was rewritten"]),
    // The tags: a form of `be`, any adverbs or `not`, and a token tagged `VBN`.
    ("The input is not checked.", &["is not checked"]),
    ("The step was not run on Windows.", &["was not run"]),
    (
        "The rule is not always applied.",
        &["is not always applied"],
    ),
    ("The work is done by the worker.", &["is done"]),
    ("The fee is paid at checkout.", &["is paid"]),
    ("The value isn't stored.", &["isn't stored"]),
    // Not a passive: a progressive, an adjective, a noun, and the participles the list keeps
    // out as adjectival predicates.
    ("The queue is running.", &[]),
    ("The build is green.", &[]),
    ("It is often useful.", &[]),
    ("The step is not ready.", &[]),
    ("This is not a problem.", &[]),
    ("The flag is not required.", &[]),
    ("The API is not deprecated.", &[]),
    ("The list is not limited to these.", &[]),
];

const COMPLEX: &[(&str, &[&str])] = &[
    // A form of `have`, any adverbs or `not`, and a token tagged `VBN`.
    (
        "The migration has completed, so the worker has started.",
        &["has completed", "has started"],
    ),
    ("The job has already read the file.", &["has already read"]),
    ("It has not run yet.", &["has not run"]),
    ("The job hasn't run.", &["hasn't run"]),
    ("They have written the file.", &["have written"]),
    ("The team has read the file.", &["has read"]),
    ("The flag has been removed.", &["has been"]),
    ("The check has been running for an hour.", &["has been"]),
    ("The check has been slow.", &["has been"]),
    // A form of `be`, any adverbs or `not`, and a token tagged `VBG`.
    (
        "The scheduler is draining the queue while the node is restarting.",
        &["is draining", "is restarting"],
    ),
    ("The step was not running.", &["was not running"]),
    // A participle the tagger reads as an adjective, listed instead.
    ("The API has undergone testing.", &["has undergone"]),
    // The future perfect.
    (
        "By the next release, the flag will have been removed.",
        &["will have been"],
    ),
    (
        "The job will have finished by then.",
        &["will have finished"],
    ),
    // No participle: a number, a noun, `have to` and a base verb.
    ("The service has eleven nodes.", &[]),
    ("The job has one step.", &[]),
    ("The answer is nothing.", &[]),
    ("The item is something else.", &[]),
    ("You would have to restart it.", &[]),
    ("The release has open issues.", &[]),
    // A participle that names a permission, where `has` is possession.
    ("The installer has read access.", &[]),
    ("The installer will have read access.", &[]),
    (
        "The team will have read access logs by noon.",
        &["will have read"],
    ),
    ("The team has read access logs.", &["has read"]),
    // The allowlist.
    ("The team has released the fix.", &[]),
];

const DEMONSTRATIVE: &[(&str, &[&str])] = &[
    // The word list: a demonstrative that opens a sentence or a parenthesis, before a
    // listed verb.
    (
        "The worker writes to the same table as the exporter. This can cause a deadlock.",
        &["This can"],
    ),
    (
        "Don't delete the lease file (this breaks the leader election).",
        &["(this breaks"],
    ),
    (
        "Set the flag. This makes the trace verbose.",
        &["This makes"],
    ),
    // The tags: any adverbs, then a token tagged `VBZ`, `VBP`, `VBD` or `MD`.
    (
        "Set the flag. This increases the log level.",
        &["This increases"],
    ),
    ("Run it twice. That keeps the cache warm.", &["That keeps"]),
    ("This often fails on Windows.", &["This often fails"]),
    ("These also should run first.", &["These also should"]),
    ("This removed the cache.", &["This removed"]),
    // Known misses: the tagger reads the plural verb as a base verb or a noun.
    ("These often fail on Windows.", &[]),
    ("These rarely change.", &[]),
    // A demonstrative with its noun, or not at the start.
    ("This document tells you how to deploy.", &[]),
    ("This flag controls retries.", &[]),
    ("Set this value in the config.", &[]),
    ("Use the flag that is required.", &[]),
    ("These tests run nightly.", &[]),
    ("This way, the run stays short.", &[]),
    // A noun the tagger reads as a verb: before the verb of the clause, or in the plural
    // form after a singular demonstrative.
    ("That run builds the tag.", &[]),
    ("That step runs only on main.", &[]),
    ("That run plans the job.", &[]),
    ("That read usually takes a second.", &[]),
];

const ANTECEDENT: &[(&str, &[&str])] = &[
    // The word list: a capitalised demonstrative that opens a sentence, an item or a quote,
    // before a listed verb.
    ("This is why it fails.", &["This is"]),
    ("That means the cache is stale.", &["That means"]),
    ("These are the defaults.", &["These are"]),
    ("- Those cause the delay.", &["Those cause"]),
    // The tags: any adverbs, then a token tagged `VBZ`, `VBP`, `VBD` or `MD`.
    ("This increases the load.", &["This increases"]),
    ("Set the flag. That keeps the cache warm.", &["That keeps"]),
    ("This often fails on Windows.", &["This often fails"]),
    ("This should run first.", &["This should"]),
    ("This removed the cache.", &["This removed"]),
    // Known misses: the tagger reads the verb as a base verb or a noun.
    ("These rarely change.", &[]),
    ("This rarely changes.", &[]),
    // A demonstrative with its noun, lowercase, or not at the start.
    ("This lookahead is why it fails.", &[]),
    ("This flag controls retries.", &[]),
    ("Then this increases the load.", &[]),
    ("These tests run nightly.", &[]),
    ("This way, the run stays short.", &[]),
    // A noun the tagger reads as a verb: before the verb of the clause, or in the plural
    // form after a singular demonstrative.
    ("That run builds the tag.", &[]),
    ("That step runs only on main.", &[]),
    ("That run plans the job.", &[]),
    ("That read usually takes a second.", &[]),
];

const HYPHEN: &[(&str, &[&str])] = &[
    // A listed pair before a token tagged as a noun or an adjective.
    (
        "The replica serves read only traffic during the migration.",
        &["read only"],
    ),
    (
        "Use the command line client for the first run.",
        &["command line"],
    ),
    ("Start with the high level design.", &["high level"]),
    ("A cross region backup runs nightly.", &["cross region"]),
    ("The server side rendering is slow.", &["server side"]),
    // A comparative or superlative before the noun, or a degree adverb before an adjective
    // and a noun.
    (
        "Apply the high level best practices first.",
        &["high level"],
    ),
    ("Use a long term more robust strategy.", &["long term"]),
    // The pair before a word of another kind, where it is no modifier.
    ("Read the first line that the tool prints.", &[]),
    ("Once you're ready to post, run the check.", &[]),
    ("Type it on the command line and press enter.", &[]),
    ("The first line is blank.", &[]),
    ("Read the second line carefully.", &[]),
    ("Read the first line more carefully.", &[]),
];

#[rstest]
#[case::passive_voice("ste-verbs", "passive-voice", PASSIVE)]
#[case::complex_tense("ste-verbs", "complex-tense", COMPLEX)]
#[case::unclear_demonstrative_this("ste-practices", "unclear-demonstrative-this", DEMONSTRATIVE)]
#[case::unclear_antecedent("prose-craft", "unclear-antecedent", ANTECEDENT)]
#[case::hyphen_missing_in_compound_modifier(
    "ste-punctuation",
    "hyphen-missing-in-compound-modifier",
    HYPHEN
)]
fn decided_cases(#[case] category: &str, #[case] rule: &str, #[case] cases: &[(&str, &[&str])]) {
    let wrong = wrong(category, rule, cases);
    assert!(wrong.is_empty(), "(input, want, got): {wrong:#?}");
}
