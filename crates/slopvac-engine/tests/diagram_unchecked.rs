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
    DiagramChecker, DiagramHit, DiagramInput, DiagramRule, Engine, Input, Settings,
};
use slopvac_model::{
    Document, GenreRef, GenreResult, GenreSource, NonEmptyString, Notice, NoticeLevel,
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
