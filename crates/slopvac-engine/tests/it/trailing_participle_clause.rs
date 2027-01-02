//! `core:prose-discipline.trailing-participle-clause` from the shipped core data: the decided
//! edge cases of its tag condition, one row each, and its level. The rule flags a trailing `-ing`
//! clause: a finite or base verb earlier in the sentence, then a comma, optional adverbs and a
//! token the tagger reads as `VBG`. It skips the verbs that superficial-ing-analysis lists.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use slopvac_engine::Engine;
use slopvac_model::Severity;

const RULE: &str = "core:prose-discipline.trailing-participle-clause";

/// The decided edge cases: each input and the texts it must match, each at `suggestion`. One
/// test runs them all on one engine, and the rows that fire show that the rule is loaded, so a
/// silent row fails only on its own exclusion.
const EDGE_CASES: &[(&str, &[&str])] = &[
    // A present (`VBZ`), past (`VBD`), modal (`MD`) or imperative (`VB`) verb before the comma.
    (
        "The job runs every night, keeping the cache warm.",
        &[", keeping"],
    ),
    (
        "We moved the job to a worker, freeing the main host.",
        &[", freeing"],
    ),
    (
        "The team will ship the fix, closing the gap.",
        &[", closing"],
    ),
    (
        "Run the tests first, keeping the cache warm.",
        &[", keeping"],
    ),
    // A verb that superficial-ing-analysis lists is that rule's finding, so this rule is silent.
    ("The gate reads one config file, ensuring reliability.", &[]),
    (
        "The job runs every night, showcasing the new scheduler.",
        &[],
    ),
    (
        "The team will ship the fix, paving the way for plugins.",
        &[],
    ),
    // `making it` is on the list; `making` alone is not.
    ("The step adds a cache, making it faster.", &[]),
    (
        "The step adds a cache, making the build faster.",
        &[", making"],
    ),
    // Adverbs between the comma and the `-ing` word are part of the match.
    (
        "The cache cuts the build time, greatly reducing the cost.",
        &[", greatly reducing"],
    ),
    (
        "The gate reads one file, thereby ensuring that the run stays fast.",
        &[", thereby ensuring"],
    ),
    // No verb before the comma in the same sentence: an appositive or a fragment.
    ("The cache, allowing for faster builds.", &[]),
    ("The parser, reading each line, stores the result.", &[]),
    ("We moved the job. The cache, keeping the host free.", &[]),
    // The `-ing` word is a preposition, a noun, or the start of a sentence.
    ("The tool checks five files, including the README.", &[]),
    ("The gate reads one file, according to the config.", &[]),
    ("It holds the setting, nothing else.", &[]),
    ("The key holds a list, a string or a map.", &[]),
    ("Upgrading, the tool keeps your settings.", &[]),
    // A list of `-ing` words, and an example after `for example`.
    ("The tool supports reading, writing and deleting.", &[]),
    (
        "The step adds two checks, making the build slower and adding a second job.",
        &[],
    ),
    (
        "Some formats work well, for example, using JSON for the output.",
        &[],
    ),
    (
        "Some formats work well, for instance, using JSON for the output.",
        &[],
    ),
    // `example` and `instance` as plain nouns do not stop the rule.
    (
        "The script starts an instance, keeping it idle until a job arrives.",
        &[", keeping"],
    ),
    (
        "The guide gives an example, keeping it short.",
        &[", keeping"],
    ),
    (
        "The guide gives a counterexample, keeping it short.",
        &[", keeping"],
    ),
    ("The check strips the path, trailing dots or spaces.", &[]),
    (
        "The logs grow every day, leading to a full disk.",
        &[", leading"],
    ),
    // A coordinated finite verb is no participle clause.
    ("The gate reads one file, and keeps the cache warm.", &[]),
    // A gerund that is the subject of the next verb, after a fronted clause, with or without a
    // bare noun object.
    ("Once the run ends, cleaning can start.", &[]),
    (
        "When the queue grows, adding workers can reduce latency.",
        &[],
    ),
    // A clause whose own clause has a subject and a verb is still a trailing clause.
    (
        "They restarted the job, hoping it would finish.",
        &[", hoping"],
    ),
    (
        "The cache was cleared, meaning the build fails.",
        &[", meaning"],
    ),
    // An `-ing` word right before `or`, `and` or a comma is an item of a list of nouns.
    (
        "The check runs before parsing, registering or budget checks.",
        &[],
    ),
    (
        "It permits the listed update, registry, reporting and provider traffic.",
        &[],
    ),
    // An `-ing` list whose items hold code.
    (
        "The limit is bypassed by deleting the record, redirecting `XDG_STATE_HOME` or running in parallel.",
        &[],
    ),
    // A capitalised `-ing` word starts a title or a name, not a clause.
    (
        "When the plugin works, [Publishing a plugin](p.md) covers the release.",
        &[],
    ),
];

#[test]
fn edge_cases_at_suggestion() {
    let engine = Engine::new(
        vec![common::shipped_rule(
            "prose-discipline",
            "trailing-participle-clause",
        )],
        common::settings(),
    )
    .unwrap();
    let failures: Vec<String> = EDGE_CASES
        .iter()
        .filter_map(|(input, want)| {
            let got = common::rule_matches(&engine, RULE, input);
            let want: Vec<(String, Severity)> = want
                .iter()
                .map(|m| ((*m).to_owned(), Severity::Suggestion))
                .collect();
            (got != want).then(|| format!("{input:?}: want {want:?}, got {got:?}"))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
