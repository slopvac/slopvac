//! The term-casing rule beyond the basics: fixes, isolation, rule-contract controls and
//! terms files. Expected spellings are worked out from the term lists, not the matcher.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(
    clippy::allow_attributes_without_reason,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]
#![allow(clippy::assert_is_empty)]

use crate::common;

use common::{matched, settings};
use serde_json::{Value, json};
use slopvac_engine::{CORE_PACK, Engine, Input, fix_document, terms_rule_set};
use slopvac_model::PackId;

const PROJECT_TERMS: &str = "schema_version = 3\n\n[[terms]]\nterm = \"AcmeCloud\"\n\n[[terms]]\nterm = \"Zorbix\"\nvariants = [\"Zx\"]\n";

fn pack() -> PackId {
    PackId::new(CORE_PACK).unwrap()
}

fn base() -> Engine {
    Engine::new(vec![terms_rule_set(&pack()).unwrap()], settings()).unwrap()
}

fn project_engine() -> Engine {
    let dir = common::private_dir("terms");
    let path = dir.path().join("terms.toml");
    std::fs::write(&path, PROJECT_TERMS).unwrap();
    base().with_term_files(&[path]).unwrap()
}

fn lint_text(engine: &Engine, text: &str) -> Vec<String> {
    let doc = engine.lint(&Input::markdown("a.md", text)).unwrap();
    matched(&doc).into_iter().map(str::to_owned).collect()
}

#[test]
fn a_fix_writes_the_canonical_spelling_whatever_the_case_found() {
    let engine = project_engine();
    let input = Input::markdown("a.md", "Buy an Acmecloud from GITHUB.\n");
    let doc = engine.lint(&input).unwrap();
    let report = fix_document(&engine, &input, &doc, None).unwrap();
    assert_eq!(report.text, "Buy an AcmeCloud from GitHub.\n");
    assert_eq!(lint_text(&engine, &report.text), Vec::<String>::new());
}

#[test]
fn isolating_a_rule_keeps_the_project_terms() {
    let engine = project_engine();
    let id = terms_rule_set(&pack())
        .unwrap()
        .rules()
        .next()
        .unwrap()
        .id()
        .clone();
    let isolated = engine.isolate(&id).unwrap();
    // `Acmecloud` exists only in the project file; `Zx` is an accepted variant of Zorbix.
    assert_eq!(
        lint_text(&isolated, "An Acmecloud runs Zx and zx.\n"),
        ["Acmecloud", "zx"]
    );
}

#[test]
fn project_terms_files_come_before_the_built_in_list() {
    let dir = common::private_dir("terms");
    let path = dir.path().join("terms.toml");
    std::fs::write(
        &path,
        "schema_version = 3\n\n[[terms]]\nterm = \"Github\"\n",
    )
    .unwrap();
    let engine = base().with_term_files(&[path]).unwrap();
    // The project spells it `Github`, so the built-in `GitHub` is the miscased one.
    assert_eq!(lint_text(&engine, "See Github and GitHub.\n"), ["GitHub"]);
}

#[test]
fn entries_given_parsed_enforce_casing_and_come_before_the_built_in_list() {
    // No file is read: the caller validated and parsed the entries already.
    let entry = slopvac_terms::TermEntry {
        term: "Github".to_owned(),
        variants: Vec::new(),
        kind: None,
        ignore_case: false,
        case_sensitive: false,
    };
    let engine = base().with_term_entries(vec![entry]);
    assert_eq!(lint_text(&engine, "See Github and GitHub.\n"), ["GitHub"]);
}

#[test]
fn a_missing_terms_file_is_an_error() {
    let dir = common::private_dir("terms");
    let missing = dir.path().join("nope.toml");
    assert!(base().with_term_files(&[missing]).is_err());
}

fn engine_with_rule(extra: &Value) -> Engine {
    let mut pack: Value = serde_json::from_str(include_str!("../../data/terms-pack.json")).unwrap();
    for (k, v) in extra.as_object().unwrap() {
        pack["rules"][0][k] = v.clone();
    }
    let set = common::ruleset(vec![(
        std::path::PathBuf::from("terms.json"),
        pack.to_string(),
    )]);
    Engine::new(vec![set], settings()).unwrap()
}

#[test]
fn a_heading_scoped_rule_does_not_read_the_body() {
    let engine = engine_with_rule(&json!({"scope": "heading"}));
    let doc = engine
        .lint(&Input::markdown(
            "a.md",
            "# Using Github\n\nBody about Github.\n",
        ))
        .unwrap();
    let lines: Vec<usize> = doc.findings.iter().map(|f| f.start().line()).collect();
    assert_eq!(lines, [1]);
}

#[test]
fn the_rule_allowlist_exempts_a_spelling() {
    let engine = engine_with_rule(&json!({"allowlist": ["Github"]}));
    assert_eq!(
        lint_text(&engine, "See Github and Javascript.\n"),
        ["Javascript"]
    );
}

#[test]
fn a_rule_limited_to_a_text_type_skips_other_sentences() {
    let engine = engine_with_rule(&json!({"text_type": "procedural"}));
    assert_eq!(
        lint_text(
            &engine,
            "Open Github quickly.\n\nGithub opens quickly in the summer heat.\n"
        ),
        ["Github"]
    );
}

#[test]
fn a_typed_document_casing_rule_finds_the_sentence_of_each_match_in_log_work() {
    // As for a lexical rule: one match in each heading, and a binary search for its sentence.
    let headings = 2000;
    let engine = engine_with_rule(&json!({"scope": "document", "text_type": "procedural"}));
    let text = "# Use Github\n\n".repeat(headings);
    let before = slopvac_engine::sentence_probes();
    let found = lint_text(&engine, &text);
    let probes = slopvac_engine::sentence_probes() - before;
    assert!(
        probes <= 16 * headings,
        "{probes} sentence probes for {headings} matches"
    );
    assert_eq!(found.len(), headings);
}

#[test]
fn a_term_inside_a_public_identifier_is_not_a_casing_finding() {
    // `ECMA 262` is an Ecma standard, so the public-identifier tag covers its `ECMA`; the body
    // name elsewhere in the sentence is still checked against the declared `Ecma`.
    let engine = base().with_term_entries(vec![slopvac_terms::TermEntry {
        term: "Ecma".to_owned(),
        variants: Vec::new(),
        kind: None,
        ignore_case: false,
        case_sensitive: false,
    }]);
    let text = "The parser follows ECMA 262, which ECMA International publishes.\n";
    let doc = engine.lint(&Input::markdown("a.md", text)).unwrap();
    // One-based columns of an ASCII line.
    let columns: Vec<usize> = doc.findings.iter().map(|f| f.start().column()).collect();
    assert_eq!(columns, [text.rfind("ECMA").unwrap() + 1]);
}
