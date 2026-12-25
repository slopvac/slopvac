//! The all-caps exemption of `docs-discipline.internal-refs` covers only the bare `ADR`.
//!
//! The rule sets `match_all_caps` so that the bare abbreviation `ADR` fires, and each other
//! alternative of its pattern refuses the all-caps forms that the engine's all-caps filter
//! dropped before. This test lints every casing of each alternative under the shipped rule
//! and under the 2.x pattern, which runs with the filter on. The two report the same
//! findings, apart from the bare `ADR` that only the shipped rule reports.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common::settings;

use std::path::{Path, PathBuf};

use serde_json::Value;
use slopvac_engine::{Engine, Input};
use slopvac_model::PackId;
use slopvac_rules::{CompileOptions, RuleSet};

/// The pattern of the rule before it set `match_all_caps`, as the 2.x rule data has it.
const LEGACY_PATTERN: &str = r"(\bspecs?/|\.specify/|\bADRs?\b|\bADR[- ]?\d+|\bconstitution\b|\bdesign doc(ument)?\b|per the spec\b|as specified in\b|extracted from\b|mirrors (the )?\w+ (package|repo)|aligned with\b)";

/// One phrase per alternative of the pattern, and the numbered and plural ADR forms.
const PHRASES: &[&str] = &[
    "specs/",
    "spec/",
    ".specify/",
    "ADRs",
    "ADR-12",
    "ADR 12",
    "ADR12",
    "constitution",
    "design doc",
    "design document",
    "design documents",
    "per the spec",
    "as specified in",
    "has specified in",
    "extracted from",
    "mirrors the foo package",
    "mirrors the 12 package",
    "mirrors foo repo",
    "mirrors the the repo",
    "aligned with",
];

/// The sentences that hold a phrase: in prose, in an all-caps sentence and in parentheses.
const FRAMES: &[(&str, &str)] = &[
    ("Read ", " now."),
    ("", ""),
    ("READ ", " NOW."),
    ("See (", ") here."),
];

/// The shipped rule, alone in its category, with its `match` replaced when `legacy`.
fn engine(legacy: bool) -> Engine {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../slopvac-plugin-loader/core/categories/docs-discipline.json");
    let mut category: Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let rules = category["rules"].as_array_mut().unwrap();
    rules.retain(|r| r["id"] == "internal-refs");
    assert_eq!(rules.len(), 1, "the core category holds internal-refs once");
    let matcher = rules[0]["match"].as_object_mut().unwrap();
    assert_eq!(matcher.get("match_all_caps"), Some(&Value::Bool(true)));
    if legacy {
        matcher.remove("match_all_caps");
        matcher.insert("pattern".into(), LEGACY_PATTERN.into());
    }
    let set = RuleSet::from_sources(
        &PackId::new("core").unwrap(),
        vec![(PathBuf::from("docs-discipline.json"), category.to_string())],
        &CompileOptions {
            trusted_patterns: true,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    Engine::new(vec![set], settings()).unwrap()
}

/// Each word of `phrase` in lower case, upper case or title case, in every combination.
fn casings(phrase: &str) -> Vec<String> {
    let words: Vec<&str> = phrase.split(' ').collect();
    let mut out = vec![String::new()];
    for (at, word) in words.iter().enumerate() {
        let title = word
            .char_indices()
            .map(|(i, c)| {
                if i == word.find(char::is_alphabetic).unwrap_or(0) {
                    c.to_ascii_uppercase()
                } else {
                    c.to_ascii_lowercase()
                }
            })
            .collect::<String>();
        let forms = [word.to_lowercase(), word.to_uppercase(), title];
        out = out
            .iter()
            .flat_map(|head| {
                forms.iter().map(move |form| {
                    if at == 0 {
                        form.clone()
                    } else {
                        format!("{head} {form}")
                    }
                })
            })
            .collect();
    }
    out.sort();
    out.dedup();
    out
}

/// `(line, column, matched text)` of each finding.
fn findings(engine: &Engine, markdown: &str) -> Vec<(usize, usize, String)> {
    engine
        .lint(&Input::markdown("a.md", markdown))
        .unwrap()
        .findings
        .iter()
        .map(|f| {
            (
                f.start().line(),
                f.start().column(),
                f.matched_text().to_owned(),
            )
        })
        .collect()
}

#[test]
fn only_the_bare_adr_is_exempt_from_the_all_caps_filter() {
    let shipped = engine(false);
    let legacy = engine(true);
    let mut sentences = 0;
    let mut legacy_total = 0;
    for phrase in PHRASES {
        // One paragraph per sentence keeps each casing in a unit of its own.
        let markdown: String = casings(phrase)
            .iter()
            .flat_map(|form| {
                FRAMES
                    .iter()
                    .map(move |(before, after)| format!("{before}{form}{after}\n\n"))
            })
            .collect();
        sentences += markdown.matches("\n\n").count();
        let old = findings(&legacy, &markdown);
        let new: Vec<_> = findings(&shipped, &markdown)
            .into_iter()
            .filter(|(_, _, text)| text != "ADR")
            .collect();
        assert_eq!(new, old, "{phrase}: the shipped rule differs from 2.x");
        legacy_total += old.len();
    }
    // Both sides fire on the mixed-case forms, so equal lists are not two empty ones.
    assert!(
        legacy_total > 100,
        "2.x reported only {legacy_total} findings"
    );
    assert!(sentences > 1000, "only {sentences} sentences linted");
}
