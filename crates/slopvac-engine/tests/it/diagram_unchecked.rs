//! A diagram fence that no diagram checker reads leaves the run incomplete with one
//! `diagram-unchecked` entry, and a checker that runs on the document keeps it complete.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use common::{category, rule, ruleset, settings};
use rstest::rstest;
use serde_json::json;
use slopvac_context::GenreAssignment;
use slopvac_engine::{
    CORE_PLUGIN, DiagramChecker, DiagramHit, DiagramInput, DiagramRule, Engine, Input, Level,
    Settings, diagram_rule_set,
};
use slopvac_model::{
    CategoryName, Document, GenreRef, GenreResult, GenreSource, NonEmptyString, Notice,
    NoticeLevel, PluginId, RuleId, Severity,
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
            id: GenreRef::new("informal").unwrap(),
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
        &json!({"scope": "diagram-label", "applies_to": {"genres": ["reference"]}}),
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
    let set = diagram_rule_set(&PluginId::new(CORE_PLUGIN).unwrap()).unwrap();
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

/// A genre `reference` that sets the shipped-off `label-run-on` to a warning.
fn genre_naming_run_on() -> slopvac_context::GenreRegistry {
    let reference = "schema_version: 3\nid: reference\nrules:\n  \
                     \"core:diagram.label-run-on\": warning\n";
    slopvac_context::GenreRegistry::new(
        vec![slopvac_context::GenreSpec::from_yaml(reference).unwrap()],
        "reference",
    )
    .unwrap()
}

/// A genre level does not turn on a rule that ships off: only a rule or category level does.
/// Genre opt-in is follow-up slopvac-8l4.12.121. The rule stays off, so the document has no
/// finding and its fence stays unchecked, with a run-wide genre and with per-document genres.
#[rstest]
#[case::run_wide_genre(false)]
#[case::per_document_genre(true)]
fn a_genre_level_does_not_turn_on_a_rule_that_ships_off(#[case] per_doc: bool) {
    let mut settings = if per_doc { per_document() } else { settings() };
    settings
        .off_by_default
        .insert(CategoryName::new("diagram").unwrap());
    if !per_doc {
        settings.genre_levels.insert(
            RuleId::new("core:diagram.label-run-on").unwrap(),
            Level::On(Severity::Warning),
        );
    }
    let set = diagram_rule_set(&PluginId::new(CORE_PLUGIN).unwrap()).unwrap();
    let mut engine = Engine::new(vec![set], settings).unwrap();
    let source = if per_doc {
        format!("---\ngenre: reference\n---\n{RUN_ON_BODY}")
    } else {
        RUN_ON_BODY.to_owned()
    };
    let mut input = Input::markdown("a.md", &source);
    if per_doc {
        engine = engine.with_genres(genre_naming_run_on()).unwrap();
        input = input.with_declared_genre("reference");
    }
    let doc = engine.lint(&input).unwrap();
    assert!(doc.findings.is_empty(), "{doc:?}");
    assert_eq!(diagram_unchecked(&doc).len(), 1, "{doc:?}");
}
