//! `core:ai-tells-structure.only-verb-restriction` from the shipped core data: the decided
//! edge cases of its matcher, one row each, and its level in each genre and legacy profile.
//! The cases from the docs that prompted the rule are in
//! `fixtures/contexts/only-verb-restriction.md`.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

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

/// One engine over the new rule, shared by the cases.
fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(|| engine_with(common::settings()))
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

#[rstest]
// A restrictive `only` before a verb in -s, -es or -ies fires.
#[case::prints("With no other flag it only prints the plan.", &["only prints"])]
#[case::reads("The load only reads the record.", &["only reads"])]
#[case::passes("The gate only passes a clean run.", &["only passes"])]
#[case::applies("The style only applies to Markdown.", &["only applies"])]
#[case::says("The notice only says that the file moved.", &["only says"])]
#[case::bare_end("This workflow only reads.", &["only reads"])]
#[case::two("It only reads the file and only reports the count.", &["only reads", "only reports"])]
#[case::after_comma("By default, only prints the plan.", &["only prints"])]
#[case::after_and("It counts the items and only prints the total.", &["only prints"])]
#[case::after_this("This only reads the record.", &["only reads"])]
#[case::after_status("The status only shows the count.", &["only shows"])]
#[case::line_break("The load\nonly reads the record.", &["only reads"])]
#[case::table_cell(
    "| Mode | Effect |\n| --- | --- |\n| `--check` | The run only reports. |\n",
    &["only reports"]
)]
// `only` before a noun, a determiner or a number.
#[case::determiner("Only the root config grants trust.", &[])]
#[case::determiner_lower("It reads only the root config.", &[])]
#[case::number("It keeps only one entry.", &[])]
#[case::its("The hook sees only its own files.", &[])]
#[case::this_("The rule covers only this case.", &[])]
#[case::plural_noun("It lints only files under docs.", &[])]
#[case::noun_frames("Descriptor 1 points at standard error so that only frames reach the host.", &[])]
#[case::noun_ending_ss("The flag affects only class names.", &[])]
#[case::noun_ending_us("It reads only status lines.", &[])]
// `only` that scopes a noun after a verb, a determiner, a preposition, `be` or `have`.
#[case::after_verb("Slopvac writes only reports.", &[])]
#[case::after_verb_es("The branch carries only fixes.", &[])]
#[case::after_the("These are the only switches.", &[])]
#[case::after_the_capital("The only switches are these.", &[])]
#[case::after_for("The check runs for only builds of main.", &[])]
#[case::after_has("The entry has only ids.", &[])]
// `not only`, `if only` and a capitalised `Only`.
#[case::not_only("It not only prints the plan but also applies it.", &[])]
#[case::not_only_capital("Not only prints the plan.", &[])]
#[case::if_only("If only reads were free.", &[])]
#[case::sentence_start("Only runs created within ten minutes count.", &[])]
// Forms left to review, hyphenated forms, inline code, quotations and `Expect` lines.
#[case::base_form("They only print the plan.", &[])]
#[case::past_form("It only printed the plan.", &[])]
#[case::only_adverb_after("It prints only when asked.", &[])]
#[case::hyphenated("The read-only reads stay.", &[])]
#[case::hyphen_after("An only-reads flag.", &[])]
#[case::inline_code("Run `it only prints` as the probe.", &[])]
#[case::quotation("The notice says \"it only prints the plan\" here.", &[])]
#[case::expect_line("- **Expect:** the command only prints the plan.", &[])]
fn edge_case(#[case] markdown: &str, #[case] want: &[&str]) {
    assert_eq!(matches(engine(), markdown), want, "{markdown}");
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
