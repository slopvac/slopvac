//! A diagram fence that no diagram checker reads leaves the run incomplete with one
//! `diagram-unchecked` entry, and a checker that runs on the document keeps it complete.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

mod common;

use common::{category, rule, ruleset, settings};
use rstest::rstest;
use serde_json::json;
use slopvac_context::GenreAssignment;
use slopvac_engine::{
    CORE_PACK, DiagramChecker, DiagramHit, DiagramInput, DiagramRule, Engine, Input, Level,
    Settings, diagram_rule_set,
};
use slopvac_model::{
    CategoryName, Document, GenreId, GenreResult, GenreSource, NonEmptyString, Notice, NoticeLevel,
    PackId, RuleId, Severity,
};

const DIAGRAM_UNCHECKED: &str = "diagram-unchecked";

/// Prose, then a supported Mermaid flowchart whose opening fence is on line 3.
const BODY: &str = "Intro.\n\n```mermaid\nflowchart TD\n  A[Start] --> B[End]\n```\n";

/// A checker that names no rules, so no genre limits it, and that reports nothing.
struct Quiet;

impl DiagramChecker for Quiet {
    fn rules(&self) -> Vec<DiagramRule> {
        Vec::new()
    }

    fn check(&self, _input: &DiagramInput<'_>) -> Vec<DiagramHit> {
        Vec::new()
    }
}

fn diagram_unchecked(doc: &Document) -> Vec<&Notice> {
    doc.unchecked
        .iter()
        .filter(|n| n.code.as_str() == DIAGRAM_UNCHECKED)
        .collect()
}

/// Settings that choose a genre per document, from its declared genre.
fn per_document() -> Settings {
    let mut settings = Settings::new(
        NonEmptyString::new("normal").unwrap(),
        GenreResult {
            id: GenreId::new("informal").unwrap(),
            source: GenreSource::Default,
            reasons: Vec::new(),
        },
    );
    settings.genre_assignments = Some(Vec::<GenreAssignment>::new());
    settings
}

/// D9: a checker runs on the fence, so the diagram is read and the run stays complete.
#[test]
fn a_fence_that_a_diagram_checker_reads_adds_no_diagram_unchecked_entry() {
    let engine = Engine::new(vec![ruleset(vec![category("cat", &[])])], settings())
        .unwrap()
        .with_diagram_checker(Box::new(Quiet));
    let doc = engine.lint(&Input::markdown("a.md", BODY)).unwrap();
    assert_eq!(diagram_unchecked(&doc), Vec::<&Notice>::new());
    assert!(doc.gate.is_passed(), "{:?}", doc.gate.reasons());
}

/// D10: the only diagram rule is limited to the `reference` genre. In a `consumer` document
/// no checker runs, so its fence is one `diagram-unchecked` warning at the fence line. In a
/// `reference` document the rule runs and there is none.
#[rstest]
#[case::the_genre_runs_the_rule("reference", false)]
#[case::the_genre_excludes_the_rule("consumer", true)]
fn a_diagram_rule_the_genre_excludes_leaves_the_fence_unchecked(
    #[case] genre: &str,
    #[case] unchecked: bool,
) {
    let run_on = rule(
        "label-run-on",
        &json!({"kind": "structure", "check": "diagram-label-run-on"}),
        &json!({"applies_to": {"genres": ["reference"]}}),
    );
    let set = ruleset(vec![category("diagram", &[run_on])]);
    let engine = Engine::new(vec![set], per_document()).unwrap();
    // Three lines of front matter put the opening fence of BODY on line 6.
    let source = format!("---\ngenre: {genre}\n---\n{BODY}");
    let doc = engine
        .lint(&Input::markdown("a.md", &source).with_declared_genre(genre))
        .unwrap();
    let entries = diagram_unchecked(&doc);
    if !unchecked {
        assert_eq!(entries, Vec::<&Notice>::new());
        assert!(doc.unchecked.is_empty(), "{:?}", doc.unchecked);
        assert!(doc.gate.is_passed(), "{:?}", doc.gate.reasons());
        return;
    }
    assert_eq!(entries.len(), 1, "{:?}", doc.unchecked);
    assert_eq!(doc.unchecked.len(), 1, "{:?}", doc.unchecked);
    let entry = entries[0];
    assert_eq!(entry.level, NoticeLevel::Warning);
    assert_eq!(entry.path.as_deref(), Some("a.md"));
    assert_eq!(
        serde_json::Value::Object(entry.data.clone()),
        json!({"kind": "mermaid", "line": 6})
    );
    assert!(!doc.gate.is_passed());
    assert!(
        doc.gate
            .reasons()
            .iter()
            .any(|r| r.starts_with("incomplete check:")),
        "{:?}",
        doc.gate.reasons()
    );
}

/// A category that ships off runs none of its rules, so the fence is unchecked. A rule level
/// or a category level turns its rules back on, and the fence is read.
#[rstest]
#[case::off_by_default(None, None, true)]
#[case::a_rule_level(Some("core:diagram.label-run-on"), None, false)]
#[case::a_category_level(None, Some(Level::On(Severity::Warning)), false)]
#[case::a_category_set_off(None, Some(Level::Off), true)]
fn a_category_that_ships_off_runs_only_when_a_level_names_it(
    #[case] rule: Option<&str>,
    #[case] category: Option<Level>,
    #[case] unchecked: bool,
) {
    let diagram = CategoryName::new("diagram").unwrap();
    let mut settings = settings();
    settings.off_by_default.insert(diagram.clone());
    if let Some(id) = rule {
        settings
            .rule_levels
            .insert(RuleId::new(id).unwrap(), Level::On(Severity::Warning));
    }
    if let Some(level) = category {
        let dials = slopvac_engine::CategoryDials::default().with_level(Some(level));
        settings.categories.insert(diagram, dials);
    }
    let set = diagram_rule_set(&PackId::new(CORE_PACK).unwrap()).unwrap();
    let engine = Engine::new(vec![set], settings).unwrap();
    let doc = engine.lint(&Input::markdown("a.md", BODY)).unwrap();
    assert_eq!(
        diagram_unchecked(&doc).len(),
        usize::from(unchecked),
        "{doc:?}"
    );
}

/// Prose, then a Mermaid fence whose node label has nine words, so `label-run-on` flags it.
const RUN_ON_BODY: &str = "Intro.\n\n```mermaid\nflowchart TD\n  \
A[Start the build and then wait for it to finish] --> B[End]\n```\n";

/// Genres `reference`, which sets the shipped-off `label-run-on` to a warning, and `consumer`,
/// which sets nothing.
fn genre_turning_on_run_on() -> slopvac_context::GenreRegistry {
    let reference = "schema_version: 3\nid: reference\nrules:\n  \
                     \"core:diagram.label-run-on\": warning\n";
    let consumer = "schema_version: 3\nid: consumer\n";
    slopvac_context::GenreRegistry::new(
        vec![
            slopvac_context::GenreSpec::from_yaml(reference).unwrap(),
            slopvac_context::GenreSpec::from_yaml(consumer).unwrap(),
        ],
        "consumer",
    )
    .unwrap()
}

/// Under per-document genres, a genre level wins over a category that ships off: the genre
/// that sets the rule to a warning gets its finding and reads the fence. A genre that gives it
/// no level leaves the rule off and the fence unchecked.
#[rstest]
#[case::the_genre_turns_the_rule_on("reference", true)]
#[case::the_genre_leaves_it_off("consumer", false)]
fn a_genre_level_turns_on_a_rule_that_ships_off(#[case] genre: &str, #[case] on: bool) {
    let mut settings = per_document();
    settings
        .off_by_default
        .insert(CategoryName::new("diagram").unwrap());
    let set = diagram_rule_set(&PackId::new(CORE_PACK).unwrap()).unwrap();
    let engine = Engine::new(vec![set], settings)
        .unwrap()
        .with_genres(genre_turning_on_run_on())
        .unwrap();
    let source = format!("---\ngenre: {genre}\n---\n{RUN_ON_BODY}");
    let doc = engine
        .lint(&Input::markdown("a.md", &source).with_declared_genre(genre))
        .unwrap();
    let found: Vec<(&str, Severity)> = doc
        .findings
        .iter()
        .map(|f| (f.rule_id.as_str(), f.severity))
        .collect();
    if on {
        assert_eq!(
            found,
            [("core:diagram.label-run-on", Severity::Warning)],
            "{doc:?}"
        );
        assert_eq!(diagram_unchecked(&doc), Vec::<&Notice>::new());
    } else {
        assert_eq!(found, Vec::<(&str, Severity)>::new(), "{doc:?}");
        assert_eq!(diagram_unchecked(&doc).len(), 1, "{doc:?}");
    }
}
