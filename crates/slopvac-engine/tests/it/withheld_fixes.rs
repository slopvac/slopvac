//! Core fixes that changed what a sentence says are withheld (bead slopvac-sc49.32).
//!
//! `tests/fixtures/withheld-fixes.json` lists, for each withheld substitution of the
//! `durable-vocabulary-habits`, `directional-ref`, `wordiness` and both `phrasal-verb` rules, a
//! sentence, the text the old `--fix` wrote and why that text meant something else. Each
//! finding still reports, with no fix. `kept` lists sentences whose fix reads the same in
//! every sentence, so the narrowed `wordiness` rule still fixes them.

use crate::common;

use common::{root, settings};
use serde::Deserialize;
use slopvac_engine::{Engine, Input, Level, fix_document};
use slopvac_model::{PluginId, RuleId, Severity};
use slopvac_rules::{CompileOptions, RuleSet};

#[derive(Deserialize)]
struct Withheld {
    rule: String,
    text: String,
    matched: String,
}

#[derive(Deserialize)]
struct Kept {
    text: String,
    fixed: String,
}

#[derive(Deserialize)]
struct Fixture {
    withheld: Vec<Withheld>,
    kept: Vec<Kept>,
}

const RULES: [&str; 5] = [
    "core:ai-tells-content-shape.durable-vocabulary-habits",
    "core:prose-craft.directional-ref",
    "core:prose-craft.wordiness",
    "core:prose-discipline.phrasal-verb",
    "core:ste-practices.phrasal-verb",
];

#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn fixture() -> Fixture {
    let path = root().join("crates/slopvac-engine/tests/fixtures/withheld-fixes.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The four core categories that hold the five rules, with the five rules on. Loading only
/// these categories keeps the test fast.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn engine() -> Engine {
    let dir = root().join("crates/slopvac-plugin-loader/core/categories");
    let sources = [
        "ai-tells-content-shape",
        "prose-craft",
        "prose-discipline",
        "ste-practices",
    ]
    .map(|name| {
        let path = dir.join(format!("{name}.json"));
        let text = std::fs::read_to_string(&path).unwrap();
        (path, text)
    });
    let set = RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        sources.to_vec(),
        &CompileOptions {
            trusted_patterns: true,
            jit: true,
            ..CompileOptions::default()
        },
    )
    .unwrap();
    let mut settings = settings();
    for id in RULES {
        settings
            .rule_levels
            .insert(RuleId::new(id).unwrap(), Level::On(Severity::Warning));
    }
    Engine::new(vec![set], settings).unwrap()
}

/// Each withheld case reports its finding with no fix, and each kept case is fixed.
#[test]
fn a_fix_that_changed_the_meaning_is_withheld_and_one_that_reads_the_same_applies() {
    let engine = engine();
    let fixture = fixture();
    let mut problems = Vec::new();
    for case in fixture.withheld {
        let text = format!("{}\n", case.text);
        let input = Input::markdown("case.md", &text);
        let doc = engine.lint(&input).unwrap();
        let found: Vec<_> = doc
            .findings
            .iter()
            .filter(|f| f.rule_id().as_str() == case.rule && f.matched_text() == case.matched)
            .collect();
        match found.as_slice() {
            [finding] if finding.fix().is_none() => {}
            [_] => problems.push(format!(
                "{}: {:?} still carries a fix",
                case.rule, case.text
            )),
            _ => problems.push(format!(
                "{}: {:?} reports {} findings of {:?}",
                case.rule,
                case.text,
                found.len(),
                case.matched
            )),
        }
    }
    for case in fixture.kept {
        let text = format!("{}\n", case.text);
        let input = Input::markdown("case.md", &text);
        let doc = engine.lint(&input).unwrap();
        let report = fix_document(&engine, &input, &doc, None).unwrap();
        if report.text != format!("{}\n", case.fixed) {
            problems.push(format!("{:?} fixed to {:?}", case.text, report.text));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
