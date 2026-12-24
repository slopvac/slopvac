//! Context gates on rules, one table of documents per rule.
//!
//! Each `fixtures/contexts/*.md` file holds the cases for one rule. Rule PRs that gate a
//! rule with `contexts` add a file, or cases, here instead of writing a Rust test. The
//! format is Markdown with directives in single-line HTML comments:
//!
//! - `<!-- rule: <plugin>:<category>.<rule> -->` (once, first): the rule under test.
//! - `<!-- synthetic: {json} -->` (optional): the rule is a test-only rule. The object holds
//!   a `match` and any other rule keys (`contexts`, `scope`, ...). It becomes the rule `<rule>`
//!   in an engine of its own. Without it, the rule comes from the shipped core rules.
//! - `<!-- terms: A, B -->` (optional): declared project terms, each spelled as written. The
//!   engine reads them as it does a project terms file.
//! - `<!-- fires: <name> -->` or `<!-- silent: <name> -->`: starts a case. The lines up to
//!   the next case directive are the document. The rule must report at least one finding
//!   on a `fires` document and none on a `silent` document.
//! - `<!-- matches: a | b -->` (optional, inside a case): the matched texts of the rule's
//!   findings, in order, are exactly these. It pins the span of a `fires` case and counts
//!   its findings; `matches: ` with nothing after it expects none. A case holds at most one
//!   `matches` directive, and every element between the `|` separators is non-empty.
//!
//! The harness checks the rule's own findings only; other rules may fire on the document.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use std::path::{Path, PathBuf};

use common::{engine, rule, settings};
use serde_json::Value;
use slopvac_engine::{Engine, Input};
use slopvac_model::PackId;
use slopvac_rules::{CompileOptions, RuleSet};

struct Case {
    name: String,
    fires: bool,
    document: String,
    matches: Option<Vec<String>>,
}

struct Fixture {
    file: String,
    rule: String,
    synthetic: Option<Value>,
    terms: Vec<String>,
    cases: Vec<Case>,
}

fn directive(line: &str) -> Option<(&str, &str)> {
    line.strip_prefix("<!-- ")?
        .strip_suffix(" -->")?
        .split_once(": ")
}

fn parse(file: &str, text: &str) -> Fixture {
    let mut fixture = Fixture {
        file: file.to_owned(),
        rule: String::new(),
        synthetic: None,
        terms: Vec::new(),
        cases: Vec::new(),
    };
    for line in text.lines() {
        match directive(line) {
            Some(("rule", id)) => id.clone_into(&mut fixture.rule),
            Some(("terms", list)) => {
                fixture.terms = list.split(", ").map(str::to_owned).collect();
            }
            Some(("synthetic", json)) => {
                fixture.synthetic =
                    Some(serde_json::from_str(json).unwrap_or_else(|e| panic!("{file}: {e}")));
            }
            Some((verb @ ("fires" | "silent"), name)) => fixture.cases.push(Case {
                name: name.to_owned(),
                fires: verb == "fires",
                document: String::new(),
                matches: None,
            }),
            Some(("matches", list)) => {
                let case = fixture
                    .cases
                    .last_mut()
                    .unwrap_or_else(|| panic!("{file}: `matches` before a case"));
                assert!(
                    case.matches.is_none(),
                    "{file} / {}: a second `matches` directive",
                    case.name
                );
                case.matches = Some(if list.is_empty() {
                    Vec::new()
                } else {
                    list.split(" | ")
                        .map(|m| {
                            assert!(
                                !m.trim().is_empty(),
                                "{file} / {}: an empty element in `matches: {list}`",
                                case.name
                            );
                            m.to_owned()
                        })
                        .collect()
                });
            }
            _ => {
                if let Some(case) = fixture.cases.last_mut() {
                    case.document.push_str(line);
                    case.document.push('\n');
                }
            }
        }
    }
    assert!(!fixture.rule.is_empty(), "{file}: no `rule` directive");
    assert!(!fixture.cases.is_empty(), "{file}: no cases");
    fixture
}

fn fixtures() -> Vec<Fixture> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/contexts");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            parse(&name, &std::fs::read_to_string(p).unwrap())
        })
        .collect()
}

fn core_engine() -> Engine {
    let core =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../slopvac-plugin-loader/core/categories");
    let set = RuleSet::load_dir(
        &PackId::new("core").unwrap(),
        &core,
        // The core patterns are trusted, as in the embedded core load (`CompileOptions`).
        &CompileOptions {
            trusted_patterns: true,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    Engine::new(vec![set], settings()).unwrap()
}

/// The engine for a fixture: its own for a synthetic rule, the core rules otherwise.
fn engine_for(fixture: &Fixture) -> Engine {
    let engine = base_engine_for(fixture);
    if fixture.terms.is_empty() {
        return engine;
    }
    engine.with_term_entries(
        fixture
            .terms
            .iter()
            .map(|term| slopvac_terms::TermEntry {
                term: term.clone(),
                variants: Vec::new(),
                kind: None,
                ignore_case: false,
                case_sensitive: false,
            })
            .collect(),
    )
}

fn base_engine_for(fixture: &Fixture) -> Engine {
    let Some(synthetic) = &fixture.synthetic else {
        return core_engine();
    };
    // The shared builder puts the rule in category `cat`, so the fixture names it `<plugin>:cat.<id>`.
    let local = fixture
        .rule
        .strip_prefix("core:cat.")
        .unwrap_or_else(|| panic!("{}: a synthetic rule is `core:cat.<id>`", fixture.file));
    let mut extra = synthetic.clone();
    let matcher = extra
        .as_object_mut()
        .and_then(|o| o.remove("match"))
        .unwrap_or_else(|| panic!("{}: synthetic rule has no `match`", fixture.file));
    engine(&[rule(local, &matcher, &extra)])
}

#[test]
fn every_context_fixture_case_holds() {
    let fixtures = fixtures();
    assert!(!fixtures.is_empty());
    let mut failures = Vec::new();
    for fixture in &fixtures {
        let engine = engine_for(fixture);
        for case in &fixture.cases {
            let doc = engine
                .lint(&Input::markdown("a.md", &case.document))
                .unwrap();
            let matched: Vec<&str> = doc
                .findings
                .iter()
                .filter(|f| f.rule_id().as_str() == fixture.rule)
                .map(slopvac_model::Finding::matched_text)
                .collect();
            let count = matched.len();
            if let Some(want) = &case.matches
                && matched != *want
            {
                failures.push(format!(
                    "{} / {}: expected the matches {want:?}, rule matched {matched:?}",
                    fixture.file, case.name,
                ));
            }
            if (count > 0) != case.fires {
                failures.push(format!(
                    "{} / {}: expected {}, rule reported {count} finding(s)",
                    fixture.file,
                    case.name,
                    if case.fires { "a finding" } else { "silence" },
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The message of the one finding `rule` reports on `markdown`, under the shipped core rules.
fn finding_message(rule: &str, markdown: &str) -> String {
    let doc = core_engine()
        .lint(&Input::markdown("a.md", markdown))
        .unwrap();
    let mut messages = doc
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str() == rule)
        .map(|f| f.message().to_owned());
    let message = messages
        .next()
        .unwrap_or_else(|| panic!("{rule} reported nothing on {markdown:?}"));
    assert!(messages.next().is_none(), "{rule} reported twice");
    message.to_string()
}

/// The matcher cannot see enforcement in a sentence before the match, so the message must not
/// call the promise unbacked; it asks for the enforcement only when the text leaves it unclear.
#[test]
fn the_negative_guarantee_message_does_not_claim_the_promise_is_unbacked() {
    let message = finding_message(
        "core:ai-tells-structure.negative-guarantee-core",
        "SET handlers are always terminal. They never cascade to more deletes.\n",
    );
    assert!(
        message.contains("if that is not already clear"),
        "{message}"
    );
    assert!(!message.contains("unbacked"), "{message}");
    assert!(message.contains("the clause states"), "{message}");
    assert!(!message.contains("leads"), "{message}");
}

/// The match can start in a clause after a positive one, so the message describes the clause.
#[test]
fn the_negative_guarantee_message_describes_the_matched_clause_after_a_positive_one() {
    let message = finding_message(
        "core:ai-tells-structure.negative-guarantee-core",
        "The importer appends rows; it never deletes one.\n",
    );
    assert!(message.contains("it never deletes"), "{message}");
    assert!(message.contains("the clause states"), "{message}");
    assert!(!message.contains("leads"), "{message}");
}

/// For "A, not B" the message asks for the exclusion in A, never for an A that implies B.
#[test]
fn the_appositive_message_asks_for_the_exclusion_in_a() {
    let message = finding_message(
        "core:ai-tells-structure.contrastive-appositive",
        "The parser reads JSON; it does not read YAML.\n",
    );
    assert!(
        message.contains("make the exclusion clear in A"),
        "{message}"
    );
    assert!(!message.contains("imply"), "{message}");
    assert!(
        message.contains("reads JSON and rejects YAML input"),
        "{message}"
    );
    assert!(
        message.contains("only if nothing else is accepted"),
        "{message}"
    );
}

#[test]
#[should_panic(expected = "a second `matches` directive")]
fn a_second_matches_directive_is_rejected() {
    parse(
        "t.md",
        "<!-- rule: core:x.y -->\n<!-- fires: a -->\n<!-- matches: one -->\n<!-- matches: two -->\nText.\n",
    );
}

#[rstest::rstest]
#[case::leading("<!-- matches:  | two -->")]
#[case::middle("<!-- matches: one |  | two -->")]
#[case::trailing("<!-- matches: one |  -->")]
#[should_panic(expected = "an empty element")]
fn an_empty_matches_element_is_rejected(#[case] directive: &str) {
    parse(
        "t.md",
        &format!("<!-- rule: core:x.y -->\n<!-- fires: a -->\n{directive}\nText.\n"),
    );
}

#[test]
fn an_empty_matches_directive_expects_no_finding() {
    let fixture = parse(
        "t.md",
        "<!-- rule: core:x.y -->\n<!-- silent: a -->\n<!-- matches:  -->\nText.\n",
    );
    assert_eq!(fixture.cases[0].matches, Some(Vec::new()));
}
