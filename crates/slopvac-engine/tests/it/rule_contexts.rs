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

fn core_set() -> RuleSet {
    let core =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../slopvac-plugin-loader/core/categories");
    RuleSet::load_dir(
        &PackId::new("core").unwrap(),
        &core,
        // The core patterns are trusted, as in the embedded core load (`CompileOptions`).
        &CompileOptions {
            trusted_patterns: true,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

fn core_engine() -> Engine {
    Engine::new(vec![core_set()], settings()).unwrap()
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

/// The failures of one case: its matched texts against `matches`, and fires against silent.
fn case_failures(fixture: &Fixture, case: &Case, engine: &Engine) -> Vec<String> {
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
    let mut failures = Vec::new();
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
    failures
}

#[test]
fn every_context_fixture_case_holds() {
    let fixtures = fixtures();
    assert!(!fixtures.is_empty());
    let mut failures = Vec::new();
    // Building the core engine dominates the run, so the fixtures that use it unchanged share one.
    let shared = core_engine();
    for fixture in &fixtures {
        let own;
        let engine = if fixture.synthetic.is_none() && fixture.terms.is_empty() {
            &shared
        } else {
            own = engine_for(fixture);
            &own
        };
        for case in &fixture.cases {
            failures.extend(case_failures(fixture, case, engine));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

const NEGATIVE_GUARANTEE: &str = "core:ai-tells-structure.negative-guarantee-core";

/// The matched text and message of the one finding `rule` reports on `markdown`, under the
/// shipped core rules.
fn only_finding(rule: &str, markdown: &str) -> (String, String) {
    let doc = core_engine()
        .lint(&Input::markdown("a.md", markdown))
        .unwrap();
    let found: Vec<(String, String)> = doc
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str() == rule)
        .map(|f| (f.matched_text().to_owned(), f.message().to_string()))
        .collect();
    assert_eq!(found.len(), 1, "{rule} on {markdown:?}: {found:?}");
    found.into_iter().next().unwrap()
}

/// The shipped `what` and `fix` of a core rule.
fn what_and_fix(rule: &str) -> (String, String) {
    let set = core_set();
    let loaded = set
        .rules()
        .find(|r| r.id().as_str() == rule)
        .unwrap_or_else(|| panic!("no rule {rule}"));
    let spec = loaded.rule();
    (
        spec.what
            .as_ref()
            .map_or_else(String::new, ToString::to_string),
        spec.fix.clone().unwrap_or_default(),
    )
}

/// The matcher does not see enforcement in the sentence before the match. Here that sentence
/// states it, so the guidance must ask for enforcement only where the text names none.
#[test]
fn the_negative_guarantee_guidance_does_not_ask_again_for_enforcement_already_stated() {
    let (matched, message) = only_finding(
        NEGATIVE_GUARANTEE,
        "SET handlers are always terminal. They never cascade to more deletes.\n",
    );
    assert!(matched.contains("never cascade"), "{matched:?}");
    assert!(
        message.ends_with("that stops it, unless the text already names one."),
        "{message}"
    );
    let (what, fix) = what_and_fix(NEGATIVE_GUARANTEE);
    assert!(
        what.ends_with("with nothing named in that sentence or the next that enforces it."),
        "{what}"
    );
    assert!(
        fix.contains("Where the limit matters and the text names nothing that enforces it"),
        "{fix}"
    );
}

/// The match can start in a clause after a positive one, so the guidance speaks of the clause.
#[test]
fn the_negative_guarantee_matches_the_clause_after_a_positive_one() {
    let (matched, message) = only_finding(
        NEGATIVE_GUARANTEE,
        "The importer appends rows; it never deletes one.\n",
    );
    assert!(matched.starts_with("it never deletes"), "{matched:?}");
    assert!(message.contains(&matched), "{message}");
    let (what, _) = what_and_fix(NEGATIVE_GUARANTEE);
    assert!(what.starts_with("Flags a clause "), "{what}");
}

/// For "A, not B" the message keeps the negation only where it limits the reader.
#[test]
fn the_appositive_message_keeps_a_negation_only_as_a_limit() {
    let (matched, message) = only_finding(
        "core:ai-tells-structure.contrastive-appositive",
        "The parser reads JSON; it does not read YAML.\n",
    );
    assert!(message.contains(&matched), "{message}");
    assert!(
        message.ends_with("Keep it only if it limits what the reader can do"),
        "{message}"
    );
    let (_, fix) = what_and_fix("core:ai-tells-structure.contrastive-appositive");
    assert!(
        fix.starts_with(
            "If a reader would assume the negated thing, state the limit as its own sentence."
        ),
        "{fix}"
    );
}

const ONE_INSTRUCTION: &str = "multiple-instructions-per-sentence";

/// An engine that runs only the shipped rule `ste-procedural.<rule>`.
fn procedural_rule_engine(rule: &str) -> Engine {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../slopvac-plugin-loader/core/categories/ste-procedural.json");
    let mut category: Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let rules = category["rules"].as_array_mut().unwrap();
    rules.retain(|r| r["id"] == rule);
    assert_eq!(rules.len(), 1, "no rule {rule}");
    let set = RuleSet::from_sources(
        &PackId::new("core").unwrap(),
        vec![(PathBuf::from("ste-procedural.json"), category.to_string())],
        &CompileOptions {
            trusted_patterns: true,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    Engine::new(vec![set], settings()).unwrap()
}

/// The rule flags "and then" between two commands and, since the owner rule review of rule 54,
/// leaves a comma plus "then" silent. Its fix recommends the two-sentence rewrite, which the
/// rule does not flag.
#[test]
fn the_one_instruction_fix_recommends_only_a_form_the_rule_does_not_flag() {
    let engine = procedural_rule_engine(ONE_INSTRUCTION);
    let id = format!("core:ste-procedural.{ONE_INSTRUCTION}");
    let count = |markdown: &str| {
        engine
            .lint(&Input::markdown("a.md", markdown))
            .unwrap()
            .findings
            .iter()
            .filter(|f| f.rule_id().as_str() == id)
            .count()
    };
    assert_eq!(
        count("Delete the stale branch and then push the new tag.\n"),
        1
    );
    assert_eq!(
        count("Delete the stale branch, then push the new tag.\n"),
        0
    );
    assert_eq!(
        count("Delete the stale branch. Then push the new tag.\n"),
        0
    );
    // A comma plus then allows one more command, not two, whatever the verbs are.
    assert_eq!(
        count("Open the dialog, then select Save, then confirm.\n"),
        1
    );
    assert_eq!(count("Open the dialog, then select Save,\n"), 0);
    assert_eq!(count("Run then verify the job.\n"), 1);
    let (_, fix) = what_and_fix(&id);
    assert_eq!(fix, "Give each instruction its own sentence or step.");
}

/// Owner rule review of rule 54: the one exception is exactly two commands joined by a comma
/// plus "then". A third command after any further connector (a comma, another "then", an
/// "and" or a semicolon) fires once, whatever its verb; a description without a second
/// connector stays silent.
#[test]
fn the_one_instruction_rule_allows_exactly_two_commands_joined_by_a_comma_and_then() {
    const CASES: &[(&str, usize)] = &[
        // Two commands joined by a comma plus then: the approved exception.
        ("Open the dialog, then select Save.", 0),
        ("Delete the stale branch, then push the new tag.", 0),
        ("Run the job, then verify it.", 0),
        ("Select Save, then click Close.", 0),
        ("Type the name, then confirm.", 0),
        ("Open the dialog, then select Save,", 0),
        ("Delete the stale branch. Then push the new tag.", 0),
        (
            "Set the retry limit and the backoff in the client config.",
            0,
        ),
        // Present-tense descriptions.
        ("The loader parses the file, then validates it.", 0),
        (
            "Reviewers recommend a change, then provide guidance on the fix.",
            0,
        ),
        ("The worker stops and restarts the queue.", 0),
        ("The service reads the config and the cache.", 0),
        ("The job runs nightly.", 0),
        // A third command after the comma plus then, whatever its verb.
        ("Open the dialog, then select Save, close the dialog.", 1),
        ("Open the dialog, then select Save, then confirm.", 1),
        ("Open the dialog, then select Save then confirm.", 1),
        ("Open the dialog, then select Save and confirm.", 1),
        ("Open the dialog, then select Save and close the dialog.", 1),
        ("Open the dialog, then select Save, and then confirm.", 1),
        ("Open the dialog, then select Save; close the dialog.", 1),
        ("Select Save, then type the name, save.", 1),
        ("Open the dialog, then click Save, type the name.", 1),
        ("Type the name, then click Save, confirm the prompt.", 1),
        ("Open the dialog, then select Save, click OK.", 1),
        (
            "Open the dialog, then select Save, then confirm, then close.",
            1,
        ),
        // A third command before the comma plus then.
        ("Open the dialog, select Save, then close it.", 1),
        ("Select the file, confirm the name, then save it.", 1),
        (
            "Open the dialog, click Save, type the name, then confirm.",
            1,
        ),
        // Other connectors between two commands.
        ("Run then verify the job.", 1),
        ("Delete the stale branch and then push the new tag.", 1),
        ("Edit the manifest and restart the worker.", 1),
        ("Edit the manifest, restart the worker, run the tests.", 1),
    ];
    let engine = procedural_rule_engine(ONE_INSTRUCTION);
    let id = format!("core:ste-procedural.{ONE_INSTRUCTION}");
    let got: Vec<(&str, usize)> = CASES
        .iter()
        .map(|&(sentence, _)| {
            let findings = engine
                .lint(&Input::markdown("a.md", &format!("{sentence}\n")))
                .unwrap()
                .findings;
            let count = findings
                .iter()
                .filter(|f| f.rule_id().as_str() == id)
                .count();
            (sentence, count)
        })
        .collect();
    assert_eq!(got, CASES);
}

/// Rule 98's exit-code rewrite states what the exit codes mean, so it uses the words of the
/// lint report contract: exit 1 is a failed gate, which a score below a minimum is too.
#[test]
fn the_meta_narration_exit_code_rewrite_uses_the_contract_wording() {
    let contract = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/contract/lint-report.md"),
    )
    .unwrap()
    .replace("\n  ", " ");
    let clauses = [
        "1 means that a gate failed",
        "2 means that the run was incomplete",
    ];
    let set = core_set();
    let rule = set
        .rules()
        .find(|r| r.id().as_str() == "core:ai-tells-structure.meta-narration-frames")
        .unwrap();
    let good = rule
        .rule()
        .examples()
        .iter()
        .find(|e| e.bad == "Let's take a look at the exit codes.")
        .and_then(|e| e.good.clone())
        .unwrap();
    for clause in clauses {
        assert!(contract.contains(clause), "the contract lost {clause:?}");
        assert!(good.contains(clause), "{good:?} lacks {clause:?}");
    }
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
