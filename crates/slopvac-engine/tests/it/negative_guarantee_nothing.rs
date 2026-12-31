//! `core:ai-tells-structure.negative-guarantee-nothing` from the shipped core data: the
//! decided edge cases of its matcher, one row each, and its level in each genre and legacy
//! profile. The cases from the docs that prompted the rule are in
//! `fixtures/contexts/negative-guarantee-nothing.md`.

use crate::common;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rstest::rstest;
use serde_json::Value;
use slopvac_engine::{Engine, Input, Settings};
use slopvac_model::{PluginId, Severity};
use slopvac_rules::{CompileOptions, RuleSet};

const RULE: &str = "core:ai-tells-structure.negative-guarantee-nothing";
const CORE_RULE: &str = "core:ai-tells-structure.negative-guarantee-core";

/// The shipped `ai-tells-structure` category with only `ids` left in it.
#[expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]
fn shipped_rules(ids: &[&str]) -> RuleSet {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../slopvac-plugin-loader/core/categories/ai-tells-structure.json");
    let mut category: Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    category["rules"]
        .as_array_mut()
        .unwrap()
        .retain(|r| ids.contains(&r["id"].as_str().unwrap()));
    assert_eq!(category["rules"].as_array().unwrap().len(), ids.len());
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

/// One engine over the new rule and the core rule, shared by the cases.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let set = shipped_rules(&["negative-guarantee-nothing", "negative-guarantee-core"]);
        Engine::new(vec![set], common::settings()).unwrap()
    })
}

/// The matched texts of `rule` on `markdown`.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn matches(engine: &Engine, rule: &str, markdown: &str) -> Vec<String> {
    engine
        .lint(&Input::markdown("a.md", markdown))
        .unwrap()
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str() == rule)
        .map(|f| f.matched_text().to_owned())
        .collect()
}

#[rstest]
// Side-effect verbs fire.
#[case::writes("The preview writes nothing.", &["writes nothing"])]
#[case::changes("The migration changes nothing.", &["changes nothing"])]
#[case::installs_and_sends("It installs nothing and sends nothing.", &["installs nothing", "sends nothing"])]
#[case::touches("The check touches nothing on disk.", &["touches nothing"])]
#[case::deletes("The cleanup deletes nothing.", &["deletes nothing"])]
#[case::grants("A nested config grants nothing.", &["grants nothing"])]
#[case::records("The dry run records nothing.", &["records nothing"])]
// `does nothing` fires, also with an object, and skips its idioms and tails.
#[case::does("The flag does nothing.", &["does nothing"])]
#[case::does_to("The flag does nothing to the file.", &["does nothing"])]
#[case::does_but("The flag does nothing but print a notice.", &[])]
#[case::does_except("The flag does nothing except print a notice.", &[])]
#[case::does_more("The flag does nothing more than print a notice.", &[])]
#[case::does_else("The flag does nothing else.", &[])]
#[case::does_for("The flag does nothing for a plain file.", &[])]
#[case::does_about("The flag does nothing about the cache.", &[])]
#[case::does_wrong("The flag does nothing wrong.", &[])]
#[case::does_useful("The flag does nothing useful.", &[])]
#[case::does_special("The flag does nothing special.", &[])]
#[case::does_until("The flag does nothing until you run the hook.", &[])]
#[case::does_other_than("The worker does nothing other than check the cache.", &[])]
#[case::does_comma_unless("The worker does nothing, unless the cache is stale.", &[])]
#[case::undoes("The command undoes nothing.", &[])]
// `leaves nothing` fires at a clause end or before a place preposition only.
#[case::leaves_end("The run leaves nothing.", &["leaves nothing"])]
#[case::leaves_comma("The run leaves nothing, and exits 0.", &["leaves nothing"])]
#[case::leaves_in("The run leaves nothing in the cache.", &["leaves nothing"])]
#[case::leaves_outside("The run leaves nothing outside the project.", &["leaves nothing"])]
#[case::leaves_comma_except("The run leaves nothing, except a log file.", &[])]
#[case::leaves_unclear("The guide leaves nothing unclear.", &[])]
#[case::leaves_behind("The run leaves nothing behind.", &[])]
// Result verbs name the specified output.
#[case::returns("The query returns nothing.", &[])]
#[case::prints("A refusal prints nothing on stdout.", &[])]
#[case::outputs("The command outputs nothing.", &[])]
#[case::emits("The hook emits nothing.", &[])]
#[case::reports("The check reports nothing.", &[])]
#[case::finds("The search finds nothing.", &[])]
#[case::matches_("The pattern matches nothing.", &[])]
#[case::shows("The list shows nothing.", &[])]
#[case::lists("The command lists nothing.", &[])]
#[case::yields("The walk yields nothing.", &[])]
#[case::produces("The build produces nothing.", &[])]
// Epistemic verbs and idioms.
#[case::says("The dry run says nothing about the plugin.", &[])]
#[case::claims("The page claims nothing.", &[])]
#[case::proves("The test proves nothing.", &[])]
#[case::adds("The sentence adds nothing to it.", &[])]
#[case::has("The flag has nothing to do with the cache.", &[])]
#[case::is("The default is nothing.", &[])]
#[case::costs("The check costs nothing.", &[])]
#[case::means("The flag means nothing here.", &[])]
#[case::nothing_to_do("There is nothing to do.", &[])]
// An exceptive or conditional tail names the positive or the trigger.
#[case::but("The plugin writes nothing but frames to standard output.", &[])]
#[case::except("The plugin writes nothing except frames.", &[])]
#[case::comma_except("The plugin writes nothing, except a log line.", &[])]
#[case::other_than("The plugin writes nothing other than frames.", &[])]
#[case::else_("The plugin writes nothing else.", &[])]
#[case::beyond("The plugin writes nothing beyond its cache.", &[])]
#[case::until("`migrate` writes nothing until the user removes that setting.", &[])]
#[case::comma_until("`migrate` writes nothing, until the user removes that setting.", &[])]
#[case::unless("The hook writes nothing unless it runs with `--apply`.", &[])]
#[case::comma_unless("The hook writes nothing, unless it runs with `--apply`.", &[])]
#[case::without("The hook writes nothing without `--apply`.", &[])]
#[case::if_("The hook writes nothing if the file is clean.", &[])]
#[case::when("The hook writes nothing when the file is clean.", &[])]
#[case::while_("The hook writes nothing while the lock is held.", &[])]
#[case::once("The hook writes nothing once the file is clean.", &[])]
// A capitalised fragment in a table cell fires.
#[case::table_fragment(
    "| Mode | Effect |\n| --- | --- |\n| `--dry-run` | Writes nothing. |\n",
    &["Writes nothing"]
)]
#[case::table_fragment_unpunctuated(
    "| Mode | Effect |\n| --- | --- |\n| Dry run | Leaves nothing |\n",
    &["Leaves nothing"]
)]
// Forms that other rules or review own.
#[case::passive("Nothing is written.", &[])]
#[case::no_noun("The command writes no file.", &[])]
#[case::plural_subject("They write nothing.", &[])]
#[case::past("The run wrote nothing.", &[])]
#[case::does_not("It does not write anything.", &[])]
#[case::domain_verb("The pass lints nothing.", &[])]
// Inline code, an `Expect` line and a word that ends in a listed verb stay silent.
#[case::inline_code("Run `it writes nothing` as the probe.", &[])]
#[case::expect_line("- **Expect (negative):** the server writes nothing to stderr.", &[])]
#[case::hyphenated("The pre-writes nothing step runs first.", &[])]
fn edge_case(#[case] markdown: &str, #[case] want: &[&str]) {
    assert_eq!(matches(engine(), RULE, markdown), want, "{markdown}");
}

/// The core rule keeps its own verb list: it still reports `writes no file` and stays silent
/// on `writes nothing`, which the new rule reports.
#[test]
fn the_core_rule_keeps_its_forms() {
    let markdown = "The command writes no file. The preview writes nothing.\n";
    assert_eq!(
        (
            matches(engine(), CORE_RULE, markdown),
            matches(engine(), RULE, markdown),
        ),
        (
            vec!["The command writes no file".to_owned()],
            vec!["writes nothing".to_owned()],
        )
    );
}

/// The levels of the rule on `BODY` under `engine`, in a document of `genre`.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn levels(engine: &Engine, genre: &str) -> Vec<Severity> {
    const BODY: &str = "The preview writes nothing.";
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

#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn engine_with(settings: Settings) -> Engine {
    Engine::new(
        vec![shipped_rules(&["negative-guarantee-nothing"])],
        settings,
    )
    .unwrap()
}

/// The rule ships as a suggestion. The genre of each document moves it: a warning in
/// reference docs (profile strict), a suggestion in consumer docs (normal), off in informal
/// text (relaxed).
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
            ("consumer", vec![Severity::Suggestion]),
            ("informal", vec![]),
        ]
    );
}

/// Each legacy style turns the rule off: it reproduces 2.x, which had no such rule.
#[rstest]
fn each_legacy_style_turns_it_off(#[values("strict", "normal", "relaxed")] profile: &str) {
    let engine = engine_with(common::legacy_settings(profile));
    assert_eq!(levels(&engine, "consumer"), []);
}
