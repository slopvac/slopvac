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
use serde_json::{Value, json};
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
    // The fix offers a limit in more than one form, and it still asks to delete a negation
    // that limits nothing.
    for form in ["the scope (", "the outcome (", "the way around it ("] {
        assert!(fix.contains(form), "{form:?} missing from {fix}");
    }
    assert!(fix.ends_with("Otherwise, delete it."), "{fix}");
}

/// A table cell that points below its table carries the `table-pointer` tag. The tag silences
/// the directional finding, and the findings that other rules keep in that sentence list it in
/// their contexts.
#[test]
fn a_finding_in_a_table_pointer_sentence_lists_the_tag() {
    let doc = core_engine()
        .lint(&Input::markdown(
            "a.md",
            "| Notice | Detail |\n| --- | --- |\n| Denial | See below for a very short overview. |\n",
        ))
        .unwrap();
    let rules: Vec<&str> = doc.findings.iter().map(|f| f.rule_id().as_str()).collect();
    assert!(
        !rules.contains(&"core:prose-craft.directional-ref"),
        "{rules:?}"
    );
    let kept = doc
        .findings
        .iter()
        .find(|f| f.rule_id().as_str() == "core:prose-inflation.intensifier")
        .unwrap_or_else(|| panic!("no intensifier finding: {rules:?}"));
    assert!(
        kept.contexts()
            .iter()
            .any(|c| c.as_str() == "table-pointer"),
        "{:?}",
        kept.contexts()
    );
}

const ONE_INSTRUCTION: &str = "multiple-instructions-per-sentence";

const HISTORY_NARRATION: &str = "core:docs-discipline.history-narration";

/// `At first,` before any subject and verb. The rule is error severity, and every earlier
/// `At first,` branch also reported ordinary current-behaviour prose (a modal `had better`, a
/// hyphenated subject, present tense, participles, adverbials such as `one by one`), so the rule
/// has no `At first,` branch and each sentence here is silent.
const AT_FIRST_SILENT: &[&str] = &[
    "At first, the loader reads cached responses.",
    "At first, the cache keeps stale entries.",
    "At first, the parser accepted values are empty.",
    "At first, the client receives a challenge.",
    "At first, the server sends a signed nonce.",
    "At first, the cached response is stale.",
    "At first, the failed job is retried.",
    "At first, the closed issue is hidden.",
    "At first, the named file is the config.",
    "At first, a signed nonce is required.",
    "At first, our parsed config is empty.",
    "At first, this cached value is empty.",
    "At first, the file named config is read.",
    "At first, the old cached index file is stale.",
    "At first, the rows skipped by the loader are logged.",
    "At first, the importer stores parsed rows.",
    "At first, the tool uses cached tokens.",
    "At first, the builds run in parallel.",
    "At first, the tests seed the database.",
    "At first, the checks need a token.",
    "At first, the users see an empty list.",
    "At first, the queue holds queued jobs.",
    "At first, the index lists added files.",
    "At first, every request carries a signed header.",
    "At first, the logs show skipped rows.",
    "At first, the daemon watches changed paths.",
    "At first, the project used by most teams looks empty.",
    "At first, the team required for launch is small.",
    "At first, the code we wrote is kept.",
    "At first, the files people wrote are kept.",
    "At first, the dashboard is empty.",
    "At first, each worker reads its own queue.",
    "At first, the shared cache is cold.",
    "At first, the wrapped error hides the cause.",
    "At first, the builder has no inputs.",
    "At first, the team reviews each change.",
    "At first, the maintainers triage new issues.",
    "At first, we read the config.",
    "At first, the option set by the flag wins.",
    "At first, the editor shows staged changes.",
    "At first, the cached response was stale.",
    "At first, the loader skipped blank lines.",
    "At first, the team shipped to each site consists of two technicians.",
    "At first, the team shipped yesterday consists of two people.",
    "At first, the team kept in reserve is small.",
    "At first, the maintainers made redundant are rehired.",
    "At first, the developers migrated one by one keep their existing permissions.",
    "At first, the team switched the week before rollout sees the legacy dashboard.",
    "At first, the team shipped a stub.",
    "At first, the response was stale.",
    "At first, the loader took every file.",
    "At first, this was a single binary.",
    "At first, the maintainers made every flag global.",
    "At first, the developers switched the loader to events.",
    "At first, our importer ran once a day.",
    "At first, the rows were unsorted.",
    "At first, you needed a token for each call.",
    "At first, you see the welcome screen.",
    "At first, we need a token.",
    "At first, they see an empty list.",
    "At first, it reads the config.",
    "At first, I run the setup script.",
    "At first, he has read-only access.",
    "At first, she gets a welcome email.",
    "At first, it is empty.",
    "At first, we're offline.",
    "At first, its cache is cold.",
    "At first, Alice kept the keys.",
    "At first, Bob and Carol share a key.",
    "At first, everyone sees the default theme.",
    "At first, nobody has write access.",
    "At first, users kept on the old plan see the legacy price.",
    "At first, rows kept by the filter are logged.",
    "At first, migrated accounts keep their roles.",
    "At first, the clients connected one by one share a lease.",
    "At first, the jobs queued the day before run first.",
    "At first, the users moved the week before see the old menu.",
    "At first, the team switched to the new plan keeps its quota.",
    "At first, the developers migrated last keep read-only access.",
    "At first, the maintainers added in March review docs only.",
    "At first, the developers who switched report fewer errors.",
    "At first, the person who wrote the file owns it.",
    "At first, items that they archived are hidden.",
    "At first, the files we kept are listed.",
    "At first, Kubernetes schedules one pod.",
    "At first, we found clubs for new members.",
    "The cache is empty at first, and the loader fills it.",
    "It is slow at first, but the cache warms up.",
    "Nothing is cached at first, so we read every file.",
    "Each node is idle at first, then it takes a shard.",
    "At first, we had better keep both keys, or the importer will refuse the file.",
    "At first, we used-car dealers receive the preliminary quote.",
];

/// The matched texts of the shipped history-narration rule on one sentence.
fn history_narration_matches(engine: &Engine, sentence: &str) -> Vec<String> {
    engine
        .lint(&Input::markdown("a.md", &format!("{sentence}\n")))
        .unwrap()
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str() == HISTORY_NARRATION)
        .map(|f| f.matched_text().to_owned())
        .collect()
}

/// No sentence that starts with `At first,` reports history narration.
#[test]
fn at_first_reports_no_history_narration() {
    let engine = core_engine();
    let reported: Vec<(&str, Vec<String>)> = AT_FIRST_SILENT
        .iter()
        .map(|s| (*s, history_narration_matches(&engine, s)))
        .filter(|(_, m)| !m.is_empty())
        .collect();
    assert_eq!(reported, Vec::<(&str, Vec<String>)>::new());
}

/// A known recall gap (slopvac-sc49.33): a pronoun subject and a past verb after `At first,`
/// narrate a change, and the rule does not report them.
#[test]
fn at_first_before_a_pronoun_and_a_past_verb_is_a_known_miss() {
    let engine = core_engine();
    assert_eq!(
        history_narration_matches(&engine, "At first, we kept every row."),
        Vec::<String>::new()
    );
}

/// An engine with the shipped history-narration matcher and no contexts, so the change-note tag
/// of a version sentence does not hide what the pattern itself matches.
fn raw_history_narration_engine() -> Engine {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../slopvac-plugin-loader/core/categories/docs-discipline.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let shipped = doc["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "history-narration")
        .unwrap();
    let set = RuleSet::from_sources(
        &PackId::new("core").unwrap(),
        vec![common::category(
            "cat",
            &[rule("history-narration", &shipped["match"], &json!({}))],
        )],
        // The shipped pattern is a core pattern, so it compiles as trusted, as in `core_set`.
        &CompileOptions {
            trusted_patterns: true,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    Engine::new(vec![set], settings()).unwrap()
}

/// `until` reads a number only after a version marker (v, version, release) or as a semver with
/// two dots, so a bare decimal before a unit is not a version.
#[test]
fn until_reads_a_marked_version_and_not_a_bare_decimal() {
    let engine = raw_history_narration_engine();
    let matched = |sentence: &str| -> Vec<String> {
        engine
            .lint(&Input::markdown("a.md", &format!("{sentence}\n")))
            .unwrap()
            .findings
            .iter()
            .map(|f| f.matched_text().to_owned())
            .collect()
    };
    let got: Vec<(&str, Vec<String>)> = [
        "The receiver buffers until 2.5 MiB of data is available.",
        "Until 2.5.1, the flag took a path.",
        "Until v2.5, the flag took a path.",
    ]
    .iter()
    .map(|s| (*s, matched(s)))
    .collect();
    assert_eq!(
        got,
        vec![
            (
                "The receiver buffers until 2.5 MiB of data is available.",
                Vec::<String>::new()
            ),
            (
                "Until 2.5.1, the flag took a path.",
                vec!["Until 2.5.1".to_owned()]
            ),
            (
                "Until v2.5, the flag took a path.",
                vec!["Until v2.5".to_owned()]
            ),
        ]
    );
}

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

/// The rule flags a third command after a comma and "then", so its fix must not recommend that
/// form: it recommends the two-sentence rewrite, which the rule does not flag. Two commands
/// joined by a comma and "then" are allowed.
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
        count("Delete the stale branch. Then push the new tag.\n"),
        0
    );
    let (_, fix) = what_and_fix(&id);
    assert_eq!(fix, "Give each instruction its own sentence or step.");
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
