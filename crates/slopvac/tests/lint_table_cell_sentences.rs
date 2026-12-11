//! How the core rules `prose-craft.sentence-length` and `prose-discipline.run-on` read a
//! Markdown table. A cell ends a sentence, and a cell of several sentences counts as one
//! sentence (`docs/contract/policies.md`: "A cell of two or more sentences counts as one
//! sentence until a later release"). These tests pin that 2.x-compatible behaviour.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

const SENTENCE_LENGTH: &str = "core:prose-craft.sentence-length";
const RUN_ON: &str = "core:prose-discipline.run-on";

/// Lint `source` as `doc.md` with the shipped core rules and return its findings.
fn findings(source: &str) -> Vec<Value> {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("write config");
    fs::write(dir.path().join("doc.md"), source).expect("write doc");
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    let out = cmd
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args(["lint", "--format", "json", "doc.md"])
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("a JSON report ({e}): {out:?}"));
    report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .clone()
}

/// The rule ids of `findings`, in report order.
fn rule_ids(findings: &[Value]) -> Vec<&str> {
    findings
        .iter()
        .map(|f| f["rule_id"].as_str().expect("rule_id"))
        .collect()
}

#[test]
fn a_row_of_short_one_sentence_cells_passes_both_rules_although_the_row_is_long() {
    // Five cells of ten words: 50 words in the row, over the 34-word limit if the cells merged.
    // The cells carry no full stop: written as one paragraph the same text is a 50-word
    // sentence and fires, so only the table cell boundary keeps this row clean.
    let cell = "Alpha beta gamma delta epsilon zeta eta theta iota kappa";
    let source = format!(
        "# Title\n\n|H1|H2|H3|H4|H5|\n|-|-|-|-|-|\n|{}|\n",
        [cell; 5].join("|")
    );
    let found = findings(&source);
    assert_eq!(rule_ids(&found), Vec::<&str>::new(), "{found:?}");
}

#[test]
fn a_cell_of_several_short_sentences_counts_as_one_sentence_of_the_summed_words() {
    // Today's deliberate behaviour per policies.md (a multi-sentence cell counts as one sentence
    // until a later release), not a desired end state: five sentences of eight words are one
    // sentence of 40 words, over the limit of 34.
    let sentence = "One two three four five six seven eight.";
    let source = format!("# Title\n\n|H|\n|-|\n|{}|\n", [sentence; 5].join(" "));
    let found = findings(&source);
    assert_eq!(rule_ids(&found), [SENTENCE_LENGTH], "{found:?}");
    assert_eq!(
        found[0]["message"],
        "sentence of 40 words > 34 -- split it, or convert the enumeration to a list"
    );
}

#[test]
fn a_row_of_cells_with_one_clause_boundary_each_is_no_run_on() {
    // Five boundaries in the row, over the limit of three if the cells merged. The cells carry
    // no full stop: written as one paragraph the same text is one sentence and fires run-on,
    // so only the table cell boundary keeps this row clean.
    let source = "# Title\n\n|A|B|C|D|E|\n|-|-|-|-|-|\n|He ran, and she hid|They left, and it ended|You won, and they lost|Go, and stop|Sit, and wait|\n";
    let found = findings(source);
    assert_eq!(rule_ids(&found), Vec::<&str>::new(), "{found:?}");
}

#[test]
fn a_single_cell_with_four_clause_boundaries_is_a_run_on() {
    // Two sentences with two boundaries each: as ordinary prose neither fires, so the finding
    // shows the cell counts as one sentence with four boundaries (the 2.x behaviour).
    let source = "# Title\n\n|H|\n|-|\n|He ran, and she hid, and they left. It slept, and they hid, and it ended.|\n";
    let found = findings(source);
    assert_eq!(rule_ids(&found), [RUN_ON], "{found:?}");
}
