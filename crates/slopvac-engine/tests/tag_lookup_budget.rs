//! Context lookups on a wrapped table cell are bounded by a budget, so a pack cannot make a
//! document cost kinds times matches.
//!
//! A left cell wraps over many lines. Many taggers of distinct kinds each tag the whole
//! cell, and the engine splits each tag over the cell's lines. Rules that match across the
//! line break then look up the tags that cover a match that spans two lines, and each such
//! lookup looks at every kind on the cell, even when the context gate leaves no finding. The
//! tests count the looks, not the time.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]
#![allow(missing_docs, reason = "test crate: nothing public to document")]

mod common;

use common::{wrapped_rst, wrapped_table};
use serde_json::json;
use slopvac_context::{TagRegistry, TaggerSpec, take_lookup_steps};
use slopvac_engine::{Engine, EngineError, Input};

/// `kinds` taggers, each tagging a table cell that holds `Must` with a kind of its own.
fn taggers(kinds: usize) -> TagRegistry {
    let mut registry = TagRegistry::new();
    for i in 0..kinds {
        let yaml = format!(
            "schema_version: 3\nid: t{i}\ntag: k{i}\nunit: table-cell\nmatch:\n  - pattern: 'Must'\n"
        );
        let tagger = TaggerSpec::from_yaml(&yaml).unwrap().compile().unwrap();
        registry.register(Box::new(tagger)).unwrap();
    }
    registry
}

/// `rules` document-scope rules that each match the break between two lines of the cell, with
/// the context gate `gate`. A gate on `k0`, a kind the cell has, makes each lookup reach a real
/// kind.
fn engine(
    kinds: usize,
    rules: usize,
    lines: usize,
    gate: &serde_json::Value,
) -> (Engine, common::WrappedDir) {
    let rules: Vec<_> = (0..rules)
        .map(|i| {
            common::rule(
                &format!("r{i}"),
                &json!({"kind": "pattern", "pattern": r"go\.\s+Must"}),
                &json!({"scope": "document", "contexts": gate}),
            )
        })
        .collect();
    let (rst, dir) = wrapped_rst(lines);
    let engine = common::engine(&rules)
        .with_rst(rst)
        .with_taggers(taggers(kinds));
    (engine, dir)
}

/// The looks one run makes, and whether it finished. The gate skips `k0`, so the rules have no
/// findings.
fn run(kinds: usize, rules: usize, lines: usize) -> (usize, Result<usize, EngineError>) {
    run_gated(kinds, rules, lines, &json!({"skip": ["k0"]}))
}

fn run_gated(
    kinds: usize,
    rules: usize,
    lines: usize,
    gate: &serde_json::Value,
) -> (usize, Result<usize, EngineError>) {
    let (engine, _dir) = engine(kinds, rules, lines, gate);
    let source = wrapped_table(lines);
    let _ = take_lookup_steps();
    let result = engine
        .lint(&Input::rst("t.rst", &source))
        .map(|doc| doc.findings.len());
    (take_lookup_steps(), result)
}

#[test]
fn a_document_with_a_few_kinds_on_a_wrapped_cell_is_checked() {
    let (steps, result) = run(3, 4, 60);
    assert_eq!(result, Ok(0));
    // 60 lines give 59 breaks for each of 4 rules, and each lookup looks at the 3 kinds. All
    // the steps of the run, tree walks included, are under the looks the budget allows.
    assert!(steps > 0, "no steps counted");
    let limit = 8 * wrapped_table(60).len() + 16_384;
    assert!(steps < limit, "{steps} steps for a budget of {limit} looks");
}

#[test]
fn many_kinds_on_a_wrapped_cell_with_rules_across_its_lines_are_checked_in_linear_work() {
    let (kinds, rules, lines) = (400, 40, 60);
    let (steps, result) = run(kinds, rules, lines);
    // Each gate names `k0` alone, so a lookup asks about that kind and the other 399 kinds
    // on the cell cost it nothing. Looking at every kind took over nine
    // hundred thousand looks and stopped at the budget.
    assert_eq!(result, Ok(0));
    // Building the indexes is linear in the 24,000 pieces (about 66,000 steps, three
    // structures each), and the 2,360 lookups take a few steps each. The old code stopped
    // at the budget after about 270,000 steps, so this cap sits well under that.
    let cap = 100_000;
    assert!(steps < cap, "{steps} steps for a cap of {cap}");
}

#[test]
fn a_kind_that_both_gate_lists_name_is_looked_up_once() {
    // One tagger and 400 rules whose gates name `k0` in `only` and in `skip`. Each lookup
    // visits the cell's piece of `k0` once: 400 rules x 59 breaks, about 23,600 visits, under
    // the budget of 26,800. A lookup per list would visit twice and pass the budget.
    let gate = json!({"only": ["k0"], "skip": ["k0"]});
    let (_, result) = run_gated(1, 400, 60, &gate);
    assert_eq!(result, Ok(0));
}

#[test]
fn a_gate_that_names_every_kind_on_a_wrapped_cell_is_checked_in_linear_work() {
    // 400 kinds on the cell, and 40 rules whose gates name every kind. Asking each kind of the
    // gate in turn looked at all 400 kinds for each of the 59 breaks of each rule, about
    // 944,000 looks, and passed the budget of 8 per byte of the document plus 16,384. A gate
    // that wide asks the merged index once, and the kinds on the cell share one visit.
    let (rules, lines) = (40, 60);
    let gated = |kinds: usize| {
        let every_kind: Vec<String> = (0..kinds).map(|i| format!("k{i}")).collect();
        run_gated(kinds, rules, lines, &json!({"only": every_kind}))
    };
    let (steps, result) = gated(400);
    assert_eq!(result, Ok(rules * (lines - 1)));
    // A gate of 10 kinds already asks the merged index. The 390 more kinds cost each rule three
    // steps a kind, once: two to prepare its gate and mark the kinds `only` names, and one the
    // first time a lookup meets the tag that answers for the kinds on the cell. The 59 lookups
    // of each rule cost what they cost for 10 kinds.
    let (few, few_result) = gated(10);
    assert_eq!(few_result, Ok(rules * (lines - 1)));
    assert_eq!(
        steps - few,
        3 * rules * 390,
        "steps for 400 kinds and for 10"
    );
}

/// The contexts of each finding of `rules` ungated rules across the breaks of a 60-line cell
/// that `kinds` taggers tag, and the looks the run made.
fn recorded(kinds: usize, rules: usize) -> (usize, Result<Vec<Vec<String>>, EngineError>) {
    let rules: Vec<_> = (0..rules)
        .map(|i| {
            common::rule(
                &format!("r{i}"),
                &json!({"kind": "pattern", "pattern": r"go\.\s+Must"}),
                &json!({"scope": "document"}),
            )
        })
        .collect();
    let (rst, _dir) = wrapped_rst(60);
    let engine = common::engine(&rules)
        .with_rst(rst)
        .with_taggers(taggers(kinds));
    let source = wrapped_table(60);
    let _ = take_lookup_steps();
    let result = engine.lint(&Input::rst("t.rst", &source)).map(|doc| {
        doc.findings
            .iter()
            .map(|f| {
                f.contexts()
                    .as_slice()
                    .iter()
                    .map(|c| c.as_str().to_string())
                    .collect()
            })
            .collect()
    });
    (take_lookup_steps(), result)
}

#[test]
fn finding_contexts_on_a_cell_of_many_kinds_cost_looks_that_grow_with_findings_not_kinds() {
    // 10 rules match each of the 59 breaks of a cell that 400 taggers tag: 590 findings that
    // each record all 400 kinds. Looking at every kind for each finding passed the budget
    // after about 430,000 looks, and the document was refused.
    let (steps, result) = recorded(400, 10);
    let contexts = result.expect("the document is checked");
    assert_eq!(contexts.len(), 590);
    // Every kind covers every match, so each finding records all of them, in name order, as
    // a lookup that looks at each kind in turn records them.
    let mut every_kind: Vec<String> = (0..400).map(|i| format!("k{i}")).collect();
    every_kind.sort();
    assert!(contexts.iter().all(|c| *c == every_kind));
    // The looks for 400 kinds equal those for 10, and four times the findings cost four times
    // the looks: the looks grow with the findings alone.
    let (few_kinds, _) = recorded(10, 10);
    assert_eq!(steps, few_kinds, "looks for 400 kinds and for 10");
    let (more_findings, _) = recorded(400, 40);
    assert_eq!(
        more_findings,
        4 * steps,
        "looks for 2,360 findings and for 590"
    );
}

#[test]
fn a_wide_only_gate_of_kinds_the_text_lacks_costs_each_match_the_same_whatever_its_width() {
    // 3 kinds on the cell, and 40 rules whose `only` gates name `width` kinds that no tagger
    // emits, so each of the 59 breaks of each rule finds no kind of its gate. Each rule prepares
    // its gate once, two steps for each kind it names; each match then costs the same for a
    // gate of 16 kinds and for one of 512, so the steps differ by the preparation alone.
    let (rules, lines) = (40, 60);
    let gated = |width: usize| {
        let absent: Vec<String> = (0..width).map(|i| format!("z{i}")).collect();
        run_gated(3, rules, lines, &json!({"only": absent}))
    };
    let (narrow, narrow_result) = gated(16);
    let (wide, wide_result) = gated(512);
    assert_eq!(narrow_result, Ok(0));
    assert_eq!(wide_result, Ok(0));
    assert_eq!(
        wide - narrow,
        2 * rules * (512 - 16),
        "steps for 512 kinds and for 16"
    );
}
