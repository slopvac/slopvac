//! The built-in exception detectors `code-span`, `negated-antecedent` and `proper-noun` behave as
//! docs/contract/rules.md, section Exceptions, states. The vectors are the `cases` of the
//! rule corpus files `schemas/v3/conformance/rule/valid/detector-*.json`, so the schema
//! checks them as rules and this test runs them through the engine.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use std::fmt::Write as _;

use rstest::rstest;
use slopvac_engine::cases::{Outcome, run_cases};

#[rstest]
#[case::code_span("detector-code-span.json")]
#[case::negated_antecedent("detector-negated-antecedent.json")]
#[case::proper_noun("detector-proper-noun.json")]
#[case::proper_noun_raw("detector-proper-noun-raw.json")]
fn every_case_of_a_detector_vector_file_passes(#[case] file: &str) {
    let path = common::root()
        .join("schemas/v3/conformance/rule/valid")
        .join(file);
    let mut rule = common::read_json(&path);
    let cases = rule["cases"].as_array().map_or(0, Vec::len);
    assert!(cases > 0, "{file} has no cases");
    // A standalone rule file carries `schema_version`; a rule inside a category does not.
    rule.as_object_mut().unwrap().remove("schema_version");
    let report = run_cases(&common::engine(&[rule]), None).unwrap();
    assert_eq!(report.results.len(), cases, "{report}");
    let failed: Vec<String> = report
        .results
        .iter()
        .filter(|r| r.outcome != Outcome::Passed)
        .map(|r| format!("{:?}: {:?}", r.origin, r.outcome))
        .collect();
    assert!(failed.is_empty(), "{file}:\n{}", failed.join("\n"));
}

/// With `n` matches inside names in one paragraph, `proper-noun` scans that paragraph (or,
/// for a `raw` rule, its line) once, not once per match.
#[rstest]
#[case::prose("detector-proper-noun.json")]
#[case::raw("detector-proper-noun-raw.json")]
fn the_name_scan_runs_once_per_block_not_once_per_match(#[case] file: &str) {
    let n: usize = 256;
    let path = common::root()
        .join("schemas/v3/conformance/rule/valid")
        .join(file);
    let mut rule = common::read_json(&path);
    let object = rule.as_object_mut().unwrap();
    object.remove("schema_version");
    object.remove("cases");
    let engine = common::engine(&[rule]);
    let text = format!("{}\n", "We sell the Value-Added Reseller plan. ".repeat(n));
    let before = slopvac_engine::proper_noun_scans();
    let doc = engine
        .lint(&slopvac_engine::Input::markdown("a.md", &text))
        .unwrap();
    let scans = slopvac_engine::proper_noun_scans() - before;
    assert!(doc.findings.is_empty(), "{:?}", common::matched(&doc));
    assert!(scans <= 1, "{scans} scans for {n} matches in one block");
}

/// Two rules that use `proper-noun` read each block of one document. The run's scratch keeps
/// the name spans of a block between the rules, so the blocks are scanned once each. A cache
/// that held only the last text would scan every block again for the second rule.
#[test]
fn the_name_scan_runs_once_per_block_across_rules() {
    let blocks: usize = 32;
    let path = common::root()
        .join("schemas/v3/conformance/rule/valid")
        .join("detector-proper-noun.json");
    let mut first = common::read_json(&path);
    let object = first.as_object_mut().unwrap();
    object.remove("schema_version");
    object.remove("cases");
    let mut second = first.clone();
    second["id"] = "detector-proper-noun-twice".into();
    let engine = common::engine(&[first, second]);
    // Each block differs, so a cache keyed on equal text cannot serve one block for another.
    let mut text = String::new();
    for i in 0..blocks {
        writeln!(text, "We sell the Value-Added Reseller plan number {i}.\n").unwrap();
    }
    let before = slopvac_engine::proper_noun_scans();
    let doc = engine
        .lint(&slopvac_engine::Input::markdown("a.md", &text))
        .unwrap();
    let scans = slopvac_engine::proper_noun_scans() - before;
    assert!(doc.findings.is_empty(), "{:?}", common::matched(&doc));
    assert_eq!(
        scans, blocks,
        "{scans} scans for {blocks} blocks and 2 rules"
    );
}

/// With many matches on one line, `quotation` scans that line for quotations once, not once
/// per match (slopvac-8l4.23.229): a scan per match made a long line of matches cost time
/// quadratic in its length. The two paragraphs have the same length and their quotations in
/// other places, so a scan kept for one text and read for the other drops the wrong match.
#[test]
fn the_quotation_scan_runs_once_per_text_not_once_per_match() {
    let n: usize = 128;
    let rule = common::tokens(
        "pin",
        "pin",
        &serde_json::json!({"exceptions": [{"name": "quoted", "detector": "quotation"}]}),
    );
    let engine = common::engine(&[rule]);
    let (quoted, repeated) = ("\"pin\" ", "pin it ".repeat(n));
    let first = format!("{quoted}{repeated}");
    let second = format!("{repeated}{quoted}");
    assert_eq!(first.len(), second.len());
    let text = format!("{first}\n\n{second}\n");
    let before = slopvac_engine::quotation_scans();
    let doc = engine
        .lint(&slopvac_engine::Input::markdown("a.md", &text))
        .unwrap();
    let scans = slopvac_engine::quotation_scans() - before;
    let found: Vec<(usize, usize)> = doc
        .findings
        .iter()
        .map(|f| {
            let span = f.extent().unwrap().span;
            (span.start(), span.end())
        })
        .collect();
    let second_at = first.len() + 2;
    let expected: Vec<(usize, usize)> = (0..n)
        .map(|i| quoted.len() + 7 * i)
        .chain((0..n).map(|i| second_at + 7 * i))
        .map(|at| (at, at + 3))
        .collect();
    assert_eq!(found, expected);
    assert_eq!(scans, 2, "one scan for each paragraph");
}
