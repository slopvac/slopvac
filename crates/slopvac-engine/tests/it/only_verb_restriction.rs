//! `core:ai-tells-structure.only-verb-restriction` from the shipped core data: the decided
//! edge cases of its matcher, one row each, and its level in each genre and legacy profile.
//! The cases from the docs that prompted the rule are in
//! `fixtures/contexts/only-verb-restriction.md`, and the 120 labelled `only <word>s` sites of
//! the docs before their rewrite are in `fixtures/only-verb-sites.json`.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use std::path::{Path, PathBuf};

use rstest::rstest;
use serde_json::Value;
use slopvac_engine::{Engine, Input, Settings};
use slopvac_model::{PluginId, Severity};
use slopvac_rules::{CompileOptions, RuleSet};

const RULE: &str = "core:ai-tells-structure.only-verb-restriction";

/// The shipped `ai-tells-structure` category with only the new rule left in it.
fn shipped_rule() -> RuleSet {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../slopvac-plugin-loader/core/categories/ai-tells-structure.json");
    let mut category: Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    category["rules"]
        .as_array_mut()
        .unwrap()
        .retain(|r| r["id"] == "only-verb-restriction");
    assert_eq!(category["rules"].as_array().unwrap().len(), 1);
    RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        vec![(
            PathBuf::from("ai-tells-structure.json"),
            category.to_string(),
        )],
        // As in the embedded core load (`CompileOptions`).
        &CompileOptions {
            trusted_patterns: true,
            jit: true,
            ..CompileOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

fn engine_with(settings: Settings) -> Engine {
    Engine::new(vec![shipped_rule()], settings).unwrap()
}

/// One engine over the new rule.
fn engine() -> Engine {
    engine_with(common::settings())
}

/// The matched texts of the rule on `markdown`.
fn matches(engine: &Engine, markdown: &str) -> Vec<String> {
    engine
        .lint(&Input::markdown("a.md", markdown))
        .unwrap()
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str() == RULE)
        .map(|f| f.matched_text().to_owned())
        .collect()
}

/// The decided edge cases of the matcher: each input and the texts it must match. One test
/// runs them all on one engine, and the rows that fire show that the rule is loaded, so a
/// silent row fails only on its own exclusion.
const EDGE_CASES: &[(&str, &[&str])] = &[
    // A restrictive `only` before a word in -s, -es or -ies that the tagger reads as a verb
    // (`VBZ`), when the token before `only` is no verb and the token after the word is no
    // base, past or present verb or modal.
    (
        "With no other flag it only prints the plan.",
        &["only prints"],
    ),
    ("The load only reads the record.", &["only reads"]),
    ("The gate only passes a clean run.", &["only passes"]),
    ("The notice only says that the file moved.", &["only says"]),
    ("This workflow only reads.", &["only reads"]),
    (
        "It only reads the file and only reports the count.",
        &["only reads", "only reports"],
    ),
    ("This only reads the record.", &["only reads"]),
    ("The status only shows the count.", &["only shows"]),
    ("The load\nonly reads the record.", &["only reads"]),
    (
        "| Mode | Effect |\n| --- | --- |\n| `--check` | The run only reports. |\n",
        &["only reports"],
    ),
    ("It only edits the record.", &["only edits"]),
    ("It only runs on Linux.", &["only runs"]),
    (
        "The list of hooks only contains enabled entries.",
        &["only contains"],
    ),
    ("This role only needs read access.", &["only needs"]),
    (
        "The mode, which only reports violations, is safe.",
        &["only reports"],
    ),
    (
        "Run `check` first: `check` only reports the drift.",
        &["only reports"],
    ),
    (
        "A match that only overlaps a recorded span stays.",
        &["only overlaps"],
    ),
    (
        "The release gate only reports its status.",
        &["only reports"],
    ),
    ("So this block only creates the parent.", &["only creates"]),
    ("(The load only reads the record.)", &["only reads"]),
    ("(This way only admins see the page.)", &[]),
    // `only` before a noun, a determiner or a number.
    ("Only the root config grants trust.", &[]),
    ("It reads only the root config.", &[]),
    ("It keeps only one entry.", &[]),
    ("The hook sees only its own files.", &[]),
    ("The rule covers only this case.", &[]),
    ("It lints only files under docs.", &[]),
    (
        "Descriptor 1 points at standard error so that only frames reach the host.",
        &[],
    ),
    ("The flag affects only class names.", &[]),
    ("It reads only status lines.", &[]),
    // An imperative or a base verb before `only`, which then scopes its object.
    ("Keep only dates after 2020.", &[]),
    ("## Keep only folders", &[]),
    ("Select only files the user names.", &[]),
    ("To save space, keep only files on disk.", &[]),
    ("Lint the docs and keep only files on disk.", &[]),
    ("You can keep only files on disk.", &[]),
    ("You can  keep only files on disk.", &[]),
    // A noun phrase after `only`: after an object, a determiner phrase or inline code that does
    // not open the clause, after a comma, and before a preposition or a verb.
    ("Show me only files on disk.", &[]),
    ("## Show me only files on disk", &[]),
    ("- Show me only files on disk.", &[]),
    ("With this option only files are included.", &[]),
    ("In `src` only modules are included.", &[]),
    (
        "For each section, only titles on the first page are indexed.",
        &[],
    ),
    // A word that continues into an identifier.
    ("Use only spaces-delimited values.", &[]),
    ("Enable only reads.enabled in the config.", &[]),
    // `only` that scopes a noun after a verb, a determiner, a preposition, `be` or `have`.
    ("Slopvac writes only reports.", &[]),
    ("The branch carries only fixes.", &[]),
    ("The tool selects only files the user names.", &[]),
    ("These are the only switches.", &[]),
    ("The only switches are these.", &[]),
    ("The check runs for only builds of main.", &[]),
    ("The entry has only ids.", &[]),
    // `not only`, with any space before `only`, `if only` and a capitalised `Only`.
    ("It not only prints the plan but also applies it.", &[]),
    ("It not  only prints the plan but also applies it.", &[]),
    ("It not\nonly prints the plan but also applies it.", &[]),
    ("Not only prints the plan.", &[]),
    ("If only reads were free.", &[]),
    ("Only runs created within ten minutes count.", &[]),
    // A verb after a comma or `and`, before a preposition or `or`, and with a bare object.
    ("By default, only prints the plan.", &["only prints"]),
    (
        "It counts the items and only prints the total.",
        &["only prints"],
    ),
    ("The style only applies to Markdown.", &["only applies"]),
    ("The card only lists or shows help.", &["only lists"]),
    (
        "Run `check` first: `check` only reports drift.",
        &["only reports"],
    ),
    // Known false positives: the tagger reads the plural noun as a verb.
    ("Use only folders below the root.", &["only folders"]),
    (
        "Make sure that only files the user owns are listed.",
        &["only files"],
    ),
    (
        "This time only files the user owns are linted.",
        &["only files"],
    ),
    (
        "This way only files changed recently are read.",
        &["only files"],
    ),
    // A clause-initial adverbial or a head noun before `only` and a noun phrase with a verb
    // after it.
    ("This way only admins see the page.", &[]),
    ("These days only teams use it.", &[]),
    ("The reason only admins see it is policy.", &[]),
    // A pronoun after a preposition or an auxiliary, where it is an object or opens a question.
    ("A mode in which only files on disk are scanned.", &[]),
    ("Is it only files on disk that count?", &[]),
    // Base and past forms, hyphenated forms, inline code, quotations and `Expect` lines.
    ("They only print the plan.", &[]),
    ("It only printed the plan.", &[]),
    ("It prints only when asked.", &[]),
    ("The read-only reads stay.", &[]),
    ("An only-reads flag.", &[]),
    ("Run `it only prints` as the probe.", &[]),
    ("The notice says \"it only prints the plan\" here.", &[]),
    ("- **Expect:** the command only prints the plan.", &[]),
];

#[test]
fn edge_cases() {
    let engine = engine();
    let wrong: Vec<_> = EDGE_CASES
        .iter()
        .map(|&(markdown, want)| (markdown, want, matches(&engine, markdown)))
        .filter(|(_, want, got)| got != want)
        .collect();
    assert!(wrong.is_empty(), "(input, want, got): {wrong:#?}");
}

/// The labelled sites of the docs before their rewrite: 48 restrictive verbs and 72 nouns or
/// `-only` compounds, each the sentence that holds it. The fixture records whether the rule
/// fires at each site, so a change of the tagger or the pattern shows as a diff there. Each
/// sentence is its own paragraph, so no tag reads across sites.
#[test]
fn labelled_sites() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/only-verb-sites.json");
    let sites: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let text = sites
        .iter()
        .map(|s| s["text"].as_str().unwrap())
        .collect::<Vec<_>>()
        .join("\n\n");
    let doc = engine().lint(&Input::markdown("a.md", &text)).unwrap();
    let fired: std::collections::BTreeSet<(usize, usize)> = doc
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str() == RULE)
        .map(|f| (f.start().line(), f.start().column()))
        .collect();
    let count = |label: &str| {
        sites
            .iter()
            .enumerate()
            .filter(|(_, s)| s["label"] == label)
            .filter(|(i, s)| {
                let at = usize::try_from(s["at"].as_u64().unwrap()).unwrap();
                fired.contains(&(2 * i + 1, at + 1))
            })
            .count()
    };
    assert_eq!((count("verb"), count("noun")), (42, 2));
    let wrong: Vec<&str> = sites
        .iter()
        .enumerate()
        .filter(|(i, s)| {
            let at = usize::try_from(s["at"].as_u64().unwrap()).unwrap();
            fired.contains(&(2 * i + 1, at + 1)) != s["fires"].as_bool().unwrap()
        })
        .map(|(_, s)| s["site"].as_str().unwrap())
        .collect();
    assert!(wrong.is_empty(), "{wrong:?}");
    assert_eq!(fired.len(), 44, "a finding off the labelled sites");
}

/// The levels of the rule on `BODY` under `engine`, in a document of `genre`.
fn levels(engine: &Engine, genre: &str) -> Vec<Severity> {
    const BODY: &str = "With no other flag it only prints the plan.";
    let source = format!("---\ngenre: {genre}\n---\n{BODY}\n");
    engine
        .lint(&Input::markdown("a.md", &source).with_declared_genre(genre))
        .unwrap()
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str() == RULE)
        .map(slopvac_model::Finding::severity)
        .collect()
}

/// The rule ships as a warning. The genre of each document moves it: a warning in reference
/// docs (profile strict) and consumer docs (normal), a suggestion in informal text (relaxed).
#[test]
fn the_level_follows_the_document_genre() {
    let mut settings = common::settings();
    // Per-document genres: each document gets the levels of its own declared genre.
    settings.genre_assignments = Some(Vec::new());
    let engine = engine_with(settings);
    let got: Vec<_> = ["reference", "consumer", "informal"]
        .map(|genre| (genre, levels(&engine, genre)))
        .into();
    assert_eq!(
        got,
        [
            ("reference", vec![Severity::Warning]),
            ("consumer", vec![Severity::Warning]),
            ("informal", vec![Severity::Suggestion]),
        ]
    );
}

/// Each legacy style turns the rule off: it reproduces 2.x, which had no such rule.
#[rstest]
fn each_legacy_style_turns_it_off(#[values("strict", "normal", "relaxed")] profile: &str) {
    let engine = engine_with(common::legacy_settings(profile));
    assert_eq!(levels(&engine, "consumer"), []);
}
