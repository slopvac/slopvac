//! How the core rules `prose-craft.sentence-length` and `prose-discipline.run-on` read a
//! Markdown table. A cell is split into sentences like any other block, and a sentence never
//! crosses a cell boundary (`docs/contract/policies.md`, the `table-cells` budget).
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

const SENTENCE_LENGTH: &str = "core:prose-craft.sentence-length";
const RUN_ON: &str = "core:prose-discipline.run-on";
/// The rules that count the words or clauses of one sentence.
const SENTENCE_RULES: [&str; 4] = [
    SENTENCE_LENGTH,
    RUN_ON,
    "core:ste-descriptive.sentence-too-long-descriptive",
    "core:ste-procedural.sentence-too-long-procedural",
];
/// The repository's own config turns these STE categories on, as suggestions.
const STE_CONFIG: &str = "schema_version = 3\n[categories]\n\"core:ste-descriptive\" = \"suggestion\"\n\"core:ste-procedural\" = \"suggestion\"\n";

/// Lint `source` as `doc.md` with the shipped core rules and return its findings.
fn findings(source: &str) -> Vec<Value> {
    findings_with(source, "schema_version = 3\n")
}

/// Lint `source` as `doc.md` with the config `config` and return its findings.
fn findings_with(source: &str, config: &str) -> Vec<Value> {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("write config");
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
fn a_cell_of_several_short_sentences_is_several_sentences() {
    // Five sentences of eight words: 40 words in the cell, over the limit of 34 if the cell
    // were one sentence.
    let sentence = "One two three four five six seven eight.";
    let source = format!("# Title\n\n|H|\n|-|\n|{}|\n", [sentence; 5].join(" "));
    let found = findings(&source);
    assert_eq!(rule_ids(&found), Vec::<&str>::new(), "{found:?}");
}

#[test]
fn a_single_long_sentence_in_a_cell_still_fires() {
    let sentence = format!("{}.", ["word"; 40].join(" "));
    let source = format!("# Title\n\n|H|\n|-|\n|{sentence}|\n");
    let found = findings(&source);
    assert_eq!(rule_ids(&found), [SENTENCE_LENGTH], "{found:?}");
    assert_eq!(
        found[0]["message"],
        "sentence of 40 words > 34 -- split it, or convert the enumeration to a list"
    );
}

/// Rows of the repository's own docs, each with its table header. Before cells were split,
/// each fired `sentence-length` or a STE sentence-length rule on a cell of many sentences
/// counted as one. `want` is the count for each rule in [`SENTENCE_RULES`]: what is left are
/// single sentences over the limit. `plugin-protocol-666` was one finding of a single
/// 24-word sentence before and stays so.
#[rstest]
#[case::engineering_258("engineering-258.md", [0, 0, 4, 0])]
#[case::engineering_119("engineering-119.md", [0, 0, 0, 0])]
#[case::engineering_216("engineering-216.md", [0, 0, 0, 0])]
#[case::engineering_251("engineering-251.md", [2, 0, 2, 1])]
#[case::policies_45("policies-45.md", [0, 0, 1, 0])]
#[case::plugin_protocol_290("plugin-protocol-290.md", [0, 0, 1, 0])]
#[case::plugin_protocol_666("plugin-protocol-666.md", [0, 0, 0, 1])]
fn a_docs_row_fires_only_on_its_long_single_sentences(
    #[case] name: &str,
    #[case] want: [usize; 4],
) {
    let path = format!(
        "{}/tests/fixtures/table_cells/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    let source = fs::read_to_string(&path).expect("read fixture");
    let found = findings_with(&source, STE_CONFIG);
    let ids = rule_ids(&found);
    let got = SENTENCE_RULES.map(|rule| ids.iter().filter(|id| **id == rule).count());
    assert_eq!(got, want, "{found:?}");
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
fn a_cell_of_two_sentences_with_two_clause_boundaries_each_is_no_run_on() {
    // Four boundaries in the cell, over the limit of three if the cell were one sentence.
    let source = "# Title\n\n|H|\n|-|\n|He ran, and she hid, and they left. It slept, and they hid, and it ended.|\n";
    let found = findings(source);
    assert_eq!(rule_ids(&found), Vec::<&str>::new(), "{found:?}");
}
