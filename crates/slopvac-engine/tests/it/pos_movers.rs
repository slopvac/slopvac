//! The rules of slopvac-2jwf.5, from the shipped core data: the forms that moved onto
//! part-of-speech tags, and the checked rules that took forms of meta-narration-remainder.
//! Each row is an input and the texts the rule must match.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::path::{Path, PathBuf};

use serde_json::Value;
use slopvac_engine::{Engine, Input, Level};
use slopvac_model::{PluginId, RuleId, Severity};
use slopvac_rules::{CompileOptions, RuleSet};

use crate::common;

/// An engine over the shipped `rule` of `category` alone, turned on even where a profile
/// leaves it off. One rule per engine keeps each test fast.
fn engine(category: &str, rule: &str) -> Engine {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../slopvac-plugin-loader/core/categories")
        .join(format!("{category}.json"));
    let mut json: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    json["rules"]
        .as_array_mut()
        .unwrap()
        .retain(|r| r["id"] == rule);
    let rules = RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        vec![(PathBuf::from(format!("{category}.json")), json.to_string())],
        // As in the embedded core load (`CompileOptions`).
        &CompileOptions {
            trusted_patterns: true,
            jit: true,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let id = RuleId::new(format!("core:{category}.{rule}")).unwrap();
    let mut settings = common::settings();
    settings
        .rule_levels
        .insert(id.clone(), Level::On(Severity::Warning));
    settings.named_rules.insert(id);
    Engine::new(vec![rules], settings).unwrap()
}

/// The matched texts of `rule` on `markdown`.
fn matches(engine: &Engine, rule: &str, markdown: &str) -> Vec<String> {
    engine
        .lint(&Input::markdown("a.md", markdown))
        .unwrap()
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str().ends_with(rule))
        .map(|f| f.matched_text().to_owned())
        .collect()
}

/// Run every row of `cases` for `rule` on one engine, and report all rows that differ.
pub(crate) fn check(category: &str, rule: &str, cases: &[(&str, &[&str])]) {
    let engine = engine(category, rule);
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|&(input, expected)| {
            let found = matches(&engine, rule, input);
            (found != expected).then(|| format!("{input:?}: {found:?}, expected {expected:?}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{rule}:\n{}", wrong.join("\n"));
}

#[test]
fn instruction_not_imperative_takes_a_longer_subject() {
    check(
        "ste-procedural",
        "instruction-not-imperative",
        &[
            // Added: up to six adjectives and nouns between the determiner and the modal.
            (
                "The retry budget policy must be reviewed.",
                &["The retry budget policy must"],
            ),
            (
                "The new default timeout value should be documented.",
                &["The new default timeout value should"],
            ),
            (
                "A read-only replica needs to lag behind.",
                &["A read-only replica needs to"],
            ),
            // The sixth word is the last that the subject takes.
            (
                "The new default cache size limit value must be set.",
                &["The new default cache size limit value must"],
            ),
            // Inline code fills a slot of the subject.
            (
                "The `whenScaled` policy must be set.",
                &["The `whenScaled` policy must"],
            ),
            // Kept: the subject of one or two words and the other two forms.
            (
                "The operator must rotate the signing key each quarter.",
                &["The operator must"],
            ),
            (
                "The token should be revoked after the audit.",
                &["The token should"],
            ),
            // Silent: a determiner, verb or preposition breaks the noun phrase.
            ("The files the loader reads must exist.", &[]),
            ("The key of the old index must match.", &[]),
            ("The worker drains the queue.", &[]),
            // Silent: a seventh word.
            (
                "The new default cache size limit value setting must be set.",
                &[],
            ),
        ],
    );
}

#[test]
fn nominalized_verb_needs_a_noun_that_no_noun_follows() {
    check(
        "prose-inflation",
        "nominalized-verb",
        &[
            // Kept.
            (
                "The gate performs validation of each field.",
                &["performs validation"],
            ),
            (
                "Do a verification of the checksum after the download.",
                &["Do a verification"],
            ),
            (
                "The team conducted an investigation of the outage.",
                &["conducted an investigation"],
            ),
            // Kept: the noun starts with the letters of a determiner.
            ("It lets you make assertions on them.", &["make assertions"]),
            (
                "Hear when I make announcements or ship.",
                &["make announcements"],
            ),
            (
                "The team is available to provide assistance.",
                &["provide assistance"],
            ),
            ("The job does a cleanup before removal.", &[]),
            ("The loader will perform removal.", &["perform removal"]),
            // Filtered: an adjective that ends like a noun.
            ("We make traditional bread.", &[]),
            ("The library provides optional settings.", &[]),
            // Filtered: the suffix word modifies the noun after it.
            ("Run it to make a configuration change.", &[]),
            ("The guide gives installation instructions.", &[]),
        ],
    );
}

#[test]
fn omitted_subject_reads_any_past_participle() {
    check(
        "ste-sentences",
        "omitted-subject",
        &[
            // Added: a participle outside the list.
            ("If provided, the value wins.", &["If provided,"]),
            ("When expanded, the panel shows more.", &["When expanded,"]),
            // Kept: the list, also where the tagger reads the word otherwise.
            ("Once installed, the hook runs.", &["Once installed,"]),
            ("If configured, the proxy rewrites it.", &["If configured,"]),
            // Silent.
            ("If you set it, the value wins.", &[]),
            ("If possible, use a file.", &[]),
            ("When unsure, ask.", &[]),
        ],
    );
}

#[test]
fn no_longer_change_reads_a_verb_that_ends_like_a_state() {
    check(
        "docs-discipline",
        "no-longer-change",
        &[
            // Added: a verb that ends in -ent or -en.
            (
                "Gates that no longer prevent a push are dead.",
                &["no longer prevent"],
            ),
            (
                "Headers which no longer represent the body are stale.",
                &["no longer represent"],
            ),
            (
                "Events that no longer happen stay in the schema.",
                &["no longer happen"],
            ),
            // Kept.
            (
                "The folder holds the layout, which benchhand no longer opens.",
                &["no longer opens"],
            ),
            (
                "The loader no longer supports globs.",
                &["no longer supports"],
            ),
            // Silent: a state.
            ("A token that no longer reachable stays.", &[]),
            ("A lease which no longer consistent stays.", &[]),
            ("A run which no longer valid stays.", &[]),
        ],
    );
}

#[test]
fn document_preamble_takes_the_tutorial_forms() {
    check(
        "prose-inflation",
        "document-preamble",
        &[
            (
                "This tutorial explains the loader.",
                &["This tutorial explains"],
            ),
            (
                "In this tutorial you build a loader.",
                &["In this tutorial"],
            ),
            (
                "Start the server. In this tutorial, it listens on port 8080.",
                &["In this tutorial"],
            ),
            // A closing quote after the terminal mark still ends the sentence.
            (
                "He said “Ready.” In this tutorial you configure the loader.",
                &["In this tutorial"],
            ),
            // A lowercase word after the closing quote continues the sentence.
            ("Select “Ready!” in this tutorial’s example.", &[]),
            ("The code in this tutorial is old.", &[]),
            ("This tutorial assumes a running server.", &[]),
        ],
    );
}

#[test]
fn meta_narration_frames_takes_we_will_dive_into_explore_and_walk_through() {
    check(
        "ai-tells-structure",
        "meta-narration-frames",
        &[
            ("We will dive into the flags later.", &["We will dive into"]),
            ("We'll dive into errors next.", &["We'll dive into"]),
            ("We will explore the loader.", &["We will explore"]),
            ("We will walk through each step.", &["We will walk through"]),
            // Silent: a verb that also commits to an action is left to
            // meta-narration-remainder.
            ("We will cover the flags later.", &[]),
            (
                "If the deployment fails, we will cover the recovery costs.",
                &[],
            ),
            ("We'll introduce a delay between retries.", &[]),
            ("We will discuss the terms with your team.", &[]),
            ("We'll explain the outage to each customer.", &[]),
            ("We will go through the logs tonight.", &[]),
            ("We will go over the budget.", &[]),
            ("We'll look at your ticket today.", &[]),
            ("We will use the token.", &[]),
        ],
    );
}
