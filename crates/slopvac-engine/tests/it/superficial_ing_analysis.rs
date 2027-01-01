//! `core:ai-tells-content-shape.superficial-ing-analysis` from the shipped core data: the decided
//! edge cases of its tag condition, one row each. The rule flags a trailing `-ing` clause: a
//! finite or base verb earlier in the sentence, then a comma, optional adverbs and a token the
//! tagger reads as `VBG`.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use std::path::{Path, PathBuf};

use serde_json::Value;
use slopvac_engine::{Engine, Input};
use slopvac_model::PluginId;
use slopvac_rules::{CompileOptions, RuleSet};

const RULE: &str = "core:ai-tells-content-shape.superficial-ing-analysis";

/// The shipped `ai-tells-content-shape` category with only this rule left in it.
fn shipped_rule() -> RuleSet {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../slopvac-plugin-loader/core/categories/ai-tells-content-shape.json");
    let mut category: Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    category["rules"]
        .as_array_mut()
        .unwrap()
        .retain(|r| r["id"] == "superficial-ing-analysis");
    assert_eq!(category["rules"].as_array().unwrap().len(), 1);
    RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        vec![(
            PathBuf::from("ai-tells-content-shape.json"),
            category.to_string(),
        )],
        // As in the embedded core load (`CompileOptions`).
        &CompileOptions {
            trusted_patterns: true,
            jit: true,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

/// The matched texts of the rule on `markdown`.
fn matches(engine: &Engine, markdown: &str) -> Vec<String> {
    engine
        .lint(&Input::markdown("a.md", markdown))
        .unwrap()
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str() == RULE)
        .map(|f| f.matched_text().to_owned())
        .collect()
}

/// The decided edge cases: each input and the texts it must match. One test runs them all on
/// one engine, and the rows that fire show that the rule is loaded, so a silent row fails only
/// on its own exclusion.
const EDGE_CASES: &[(&str, &[&str])] = &[
    // A present (`VBZ`), past (`VBD`), modal (`MD`) or imperative (`VB`) verb before the comma,
    // whether or not the `-ing` word was on the old list.
    (
        "The gate reads one config file, ensuring reliability.",
        &[", ensuring"],
    ),
    (
        "The job runs every night, keeping the cache warm.",
        &[", keeping"],
    ),
    (
        "The job runs every night, showcasing the new scheduler.",
        &[", showcasing"],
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
    ("The check strips the path, trailing dots or spaces.", &[]),
    (
        "The logs grow every day, leading to a full disk.",
        &[", leading"],
    ),
    // A coordinated finite verb is no participle clause.
    ("The gate reads one file, and keeps the cache warm.", &[]),
    // A gerund that is the subject of the next verb, after a fronted clause.
    ("Once the run ends, cleaning can start.", &[]),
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
fn edge_cases() {
    let engine = Engine::new(vec![shipped_rule()], common::settings()).unwrap();
    let failures: Vec<String> = EDGE_CASES
        .iter()
        .filter_map(|(input, want)| {
            let got = matches(&engine, input);
            (got != *want).then(|| format!("{input:?}: want {want:?}, got {got:?}"))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
