//! How the core rules `prose-craft.sentence-length` and `prose-discipline.run-on` read a
//! Markdown table. A cell is split into sentences like any other block, and a sentence never
//! crosses a cell boundary (`docs/contract/policies.md`, the `table-cells` budget).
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
    findings_of(&[("doc.md", source)], config).remove(0)
}

/// Lint every `(name, source)` in one run with the config `config` and return the findings of
/// each document, in the order given.
fn findings_of(docs: &[(&str, &str)], config: &str) -> Vec<Vec<Value>> {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("write config");
    for (name, source) in docs {
        fs::write(dir.path().join(name), source).expect("write doc");
    }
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
        .args(["lint", "--format", "json"])
        .args(docs.iter().map(|(name, _)| name))
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("a JSON report ({e}): {out:?}"));
    let documents = report["documents"].as_array().expect("documents");
    docs.iter()
        .map(|(name, _)| {
            let doc = documents
                .iter()
                .find(|d| d["path"].as_str().is_some_and(|p| p.ends_with(name)))
                .unwrap_or_else(|| panic!("a document for {name}: {report:?}"));
            doc["findings"].as_array().expect("findings").clone()
        })
        .collect()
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
fn standalone_html_cells_on_one_line_are_separate_sentences() {
    // The same row as Markdown: five cells of ten words with no full stop, all on one line. The
    // row is one 50-word sentence if the cells merge, so only the cell boundary keeps it clean.
    let cell = "Alpha beta gamma delta epsilon zeta eta theta iota kappa";
    let cells = format!("<td>{cell}</td>").repeat(5);
    let source = format!("<h1>Title</h1>\n<table><tr>{cells}</tr></table>\n");
    let found = findings_of(&[("doc.html", &source)], "schema_version = 3\n").remove(0);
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
        "sentence of 40 words, over 34 -- the reader holds too many clauses at once. Split it, or \
         turn the series into a list."
    );
}

/// Rows of the repository's own docs, each with its table header. Before cells were split,
/// each fired `sentence-length` or a STE sentence-length rule on a cell of many sentences
/// counted as one. `want` is the count for each rule in [`SENTENCE_RULES`]: what is left are
/// single sentences over the limit. `plugin-protocol-666` was one finding of a single
/// 24-word sentence before and stays so.
/// One run lints all of the rows; `want` is the count for each rule in [`SENTENCE_RULES`].
#[test]
fn a_docs_row_fires_only_on_its_long_single_sentences() {
    let rows: [(&str, [usize; 4]); 7] = [
        ("engineering-258.md", [0, 0, 4, 0]),
        ("engineering-119.md", [0, 0, 0, 0]),
        ("engineering-216.md", [0, 0, 0, 0]),
        ("engineering-251.md", [2, 0, 2, 1]),
        ("policies-45.md", [0, 0, 1, 0]),
        ("plugin-protocol-290.md", [0, 0, 1, 0]),
        ("plugin-protocol-666.md", [0, 0, 0, 1]),
    ];
    let sources: Vec<String> = rows
        .iter()
        .map(|(name, _)| {
            let path = format!(
                "{}/tests/fixtures/table_cells/{name}",
                env!("CARGO_MANIFEST_DIR")
            );
            fs::read_to_string(&path).expect("read fixture")
        })
        .collect();
    let docs: Vec<(&str, &str)> = rows
        .iter()
        .zip(&sources)
        .map(|((name, _), source)| (*name, source.as_str()))
        .collect();
    let found = findings_of(&docs, STE_CONFIG);
    for (((name, want), found), _) in rows.iter().zip(&found).zip(&sources) {
        let ids = rule_ids(found);
        let got = SENTENCE_RULES.map(|rule| ids.iter().filter(|id| **id == rule).count());
        assert_eq!(got, *want, "{name}: {found:?}");
    }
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
