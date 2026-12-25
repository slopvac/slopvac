//! Genre tolerances reach the findings: `docs-discipline.history-internal-reference` is off in
//! change-comms, a suggestion in internal and a warning in consumer and reference. Explicit
//! configuration sits above a genre default (`docs/contract/config.md`, section 1.1).
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use std::error::Error;

use common::{category, id, ruleset, tokens};
use serde_json::json;
use slopvac_context::GenreAssignment;
use slopvac_engine::{CategoryDials, Engine, Input, Level, Settings};
use slopvac_model::{
    CategoryName, Document, GenreRef, GenreResult, GenreSource, NonEmptyString, Severity,
};

const BODY: &str = "We refactored the parser.\n";

/// Settings that choose the genre of each document. `genre` is the run's fallback.
fn settings() -> Settings {
    let mut settings = Settings::new(
        NonEmptyString::new("normal").unwrap(),
        GenreResult {
            id: GenreRef::new("informal").unwrap(),
            source: GenreSource::Default,
            reasons: Vec::new(),
        },
    );
    settings.genre_assignments = Some(vec![GenreAssignment {
        files: vec!["notes/**".to_owned()],
        genre: "internal".to_owned(),
    }]);
    settings
}

fn engine(settings: Settings) -> Engine {
    // The rule ships as an error so that any genre level shows up as a change.
    let rules = [tokens(
        "history-internal-reference",
        "refactored",
        &json!({"severity": "error"}),
    )];
    let set = ruleset(vec![category("docs-discipline", &rules)]);
    Engine::new(vec![set], settings).unwrap()
}

fn lint_genre(settings: Settings, genre: &str) -> Document {
    let source = format!("---\ngenre: {genre}\n---\n{BODY}");
    engine(settings)
        .lint(&Input::markdown("a.md", &source).with_declared_genre(genre))
        .unwrap()
}

fn severities(doc: &Document) -> Vec<Severity> {
    doc.findings
        .iter()
        .map(slopvac_model::Finding::severity)
        .collect()
}

#[test]
fn the_history_rule_reports_at_the_level_of_the_genre() {
    for (genre, want) in [
        ("change-comms", vec![]),
        ("internal", vec![Severity::Suggestion]),
        ("consumer", vec![Severity::Warning]),
        ("reference", vec![Severity::Warning]),
    ] {
        let doc = lint_genre(settings(), genre);
        assert_eq!(doc.genre.id.as_str(), genre);
        assert_eq!(doc.genre.source, GenreSource::Explicit);
        assert_eq!(severities(&doc), want, "{genre}");
    }
}

#[test]
fn documents_of_one_run_get_the_levels_of_their_own_genres() {
    let engine = engine(settings());
    let front = format!("---\ngenre: change-comms\n---\n{BODY}");
    let detected = format!("# Usage\n\n{BODY}");
    let inputs = [
        Input::markdown("docs/readme.md", &front).with_declared_genre("change-comms"),
        Input::markdown("docs/readme.md", &detected),
        Input::markdown("notes/a.md", BODY),
        Input::markdown("plain.md", BODY),
    ];
    let docs: Vec<Document> = engine
        .lint_all(&inputs)
        .into_iter()
        .map(Result::unwrap)
        .collect();
    let got: Vec<(&str, GenreSource, Vec<Severity>)> = docs
        .iter()
        .map(|d| (d.genre.id.as_str(), d.genre.source, severities(d)))
        .collect();
    assert_eq!(
        got,
        [
            ("change-comms", GenreSource::Explicit, vec![]),
            ("consumer", GenreSource::Detected, vec![Severity::Warning]),
            (
                "internal",
                GenreSource::Explicit,
                vec![Severity::Suggestion]
            ),
            ("consumer", GenreSource::Default, vec![Severity::Warning]),
        ]
    );
}

#[test]
fn without_per_document_genres_the_run_genre_applies_to_every_document() {
    let mut settings = settings();
    settings.genre_assignments = None;
    settings.genre = GenreResult {
        id: GenreRef::new("change-comms").unwrap(),
        source: GenreSource::Explicit,
        reasons: Vec::new(),
    };
    let doc = lint_genre(settings, "consumer");
    assert_eq!(doc.genre.id.as_str(), "change-comms");
    assert_eq!(severities(&doc), []);
}

/// A listed `core:legacy-*` style sets `genre_settings` to `false` (`docs/contract/config.md`,
/// section 1.1). The run's genre then gives no level, so the rule keeps the `error` it ships
/// with, where `change-comms` turns it off.
#[test]
fn without_genre_settings_the_run_genre_leaves_the_shipped_severity() {
    let mut settings = settings();
    settings.genre_assignments = None;
    settings.genre = GenreResult {
        id: GenreRef::new("change-comms").unwrap(),
        source: GenreSource::Explicit,
        reasons: Vec::new(),
    };
    settings.genre_settings = false;
    let doc = lint_genre(settings, "consumer");
    assert_eq!(doc.genre.id.as_str(), "change-comms");
    assert_eq!(severities(&doc), [Severity::Error]);
}

#[test]
fn a_genre_without_a_tolerance_keeps_the_shipped_severity() {
    assert_eq!(
        severities(&lint_genre(settings(), "informal")),
        [Severity::Error]
    );
}

#[test]
fn an_explicit_rule_level_beats_the_genre() {
    let mut settings = settings();
    settings.rule_levels.insert(
        id("core:docs-discipline.history-internal-reference"),
        Level::On(Severity::Error),
    );
    assert_eq!(
        severities(&lint_genre(settings, "change-comms")),
        [Severity::Error]
    );
}

#[test]
fn an_explicit_category_level_beats_the_genre() {
    for genre in ["consumer", "change-comms"] {
        let mut settings = settings();
        settings.categories.insert(
            CategoryName::new("docs-discipline").unwrap(),
            CategoryDials::default().with_level(Some(Level::On(Severity::Error))),
        );
        assert_eq!(
            severities(&lint_genre(settings, genre)),
            [Severity::Error],
            "{genre}"
        );
    }
}

#[test]
fn a_rule_that_is_not_the_history_rule_ignores_the_genre() {
    let rules = [tokens("other", "refactored", &json!({"severity": "error"}))];
    let set = ruleset(vec![category("docs-discipline", &rules)]);
    let source = format!("---\ngenre: change-comms\n---\n{BODY}");
    let doc = Engine::new(vec![set], settings())
        .unwrap()
        .lint(&Input::markdown("a.md", &source).with_declared_genre("change-comms"))
        .unwrap();
    assert_eq!(severities(&doc), [Severity::Error]);
}

#[test]
fn the_severity_shift_moves_the_level_of_the_document_genre() {
    // consumer is a warning, internal a suggestion; the shift moves one step and clamps.
    for (genre, shift, want) in [
        ("consumer", 1, Severity::Error),
        ("consumer", -1, Severity::Suggestion),
        ("internal", 1, Severity::Warning),
        ("internal", -1, Severity::Suggestion),
        ("consumer", 5, Severity::Error),
    ] {
        let mut settings = settings();
        settings.severity_shift = shift;
        assert_eq!(
            severities(&lint_genre(settings, genre)),
            [want],
            "{genre} shifted by {shift}"
        );
    }
}

#[test]
fn the_severity_shift_keeps_a_genre_that_turns_the_rule_off_off() {
    let mut settings = settings();
    settings.severity_shift = 1;
    assert_eq!(severities(&lint_genre(settings, "change-comms")), []);
}

#[test]
fn the_severity_shift_does_not_move_an_explicit_rule_level() {
    let mut settings = settings();
    settings.severity_shift = 1;
    settings.rule_levels.insert(
        id("core:docs-discipline.history-internal-reference"),
        Level::On(Severity::Warning),
    );
    assert_eq!(
        severities(&lint_genre(settings, "consumer")),
        [Severity::Warning]
    );
}

/// A rule set of the plugin `alpha` whose category `docs-discipline` flags `parser` as an error.
fn alpha_set() -> slopvac_rules::RuleSet {
    let rules = [tokens(
        "history-internal-reference",
        "parser",
        &json!({"severity": "error"}),
    )];
    slopvac_rules::RuleSet::from_sources(
        &slopvac_model::PackId::new("alpha").unwrap(),
        vec![category("docs-discipline", &rules)],
        &slopvac_rules::CompileOptions::default(),
    )
    .unwrap()
}

/// `core` and `alpha` both ship a category `docs-discipline`. The genre `internal` lowers the
/// history rule of `core` only, so a category level protects the rules of its own plugin and
/// no others.
#[rstest::rstest]
#[case::alpha_dial("alpha:docs-discipline", Severity::Suggestion, Severity::Warning)]
#[case::core_dial("docs-discipline", Severity::Warning, Severity::Error)]
fn a_category_level_protects_only_its_own_plugins_rules_from_the_genre(
    #[case] dial: &str,
    #[case] core_severity: Severity,
    #[case] alpha_severity: Severity,
) {
    let mut settings = settings();
    settings.categories.insert(
        CategoryName::new(dial).unwrap(),
        CategoryDials::default().with_level(Some(Level::On(Severity::Warning))),
    );
    let rules = [tokens(
        "history-internal-reference",
        "refactored",
        &json!({"severity": "error"}),
    )];
    let core = ruleset(vec![category("docs-discipline", &rules)]);
    let source = format!("---\ngenre: internal\n---\n{BODY}");
    let doc = Engine::new(vec![core, alpha_set()], settings)
        .unwrap()
        .lint(&Input::markdown("a.md", &source).with_declared_genre("internal"))
        .unwrap();
    let got: Vec<(&str, Severity)> = doc
        .findings
        .iter()
        .map(|f| (f.rule_id().as_str(), f.severity()))
        .collect();
    assert_eq!(
        got,
        [
            (
                "core:docs-discipline.history-internal-reference",
                core_severity
            ),
            (
                "alpha:docs-discipline.history-internal-reference",
                alpha_severity
            ),
        ]
    );
}

/// A genre `internal` that lowers the history rule of `alpha` and of `beta` to a suggestion.
fn genre_for_two_plugins() -> Result<slopvac_context::GenreRegistry, Box<dyn Error>> {
    let yaml = "schema_version: 3\nid: internal\nrules:\n  \
                \"alpha:docs-discipline.history-internal-reference\": suggestion\n  \
                \"beta:docs-discipline.history-internal-reference\": suggestion\n";
    Ok(slopvac_context::GenreRegistry::new(
        vec![slopvac_context::GenreSpec::from_yaml(yaml)?],
        "internal",
    )?)
}

/// A rule set of `plugin` whose category `docs-discipline` flags `refactored` as an error.
fn plugin_set_of(plugin: &str) -> Result<slopvac_rules::RuleSet, Box<dyn Error>> {
    let rules = [tokens(
        "history-internal-reference",
        "refactored",
        &json!({"severity": "error"}),
    )];
    Ok(slopvac_rules::RuleSet::from_sources(
        &slopvac_model::PackId::new(plugin)?,
        vec![category("docs-discipline", &rules)],
        &slopvac_rules::CompileOptions::default(),
    )?)
}

/// Both plugins ship `docs-discipline`, and the genre lowers the history rule of each. A
/// category level for `alpha:docs-discipline` keeps alpha's rule at that level, and beta's
/// rule, in a category of the same bare name, still follows the genre.
#[test]
fn a_category_level_blocks_the_genre_for_its_own_plugin_only() -> Result<(), Box<dyn Error>> {
    let mut settings = settings();
    settings.categories.insert(
        CategoryName::new("alpha:docs-discipline")?,
        CategoryDials::default().with_level(Some(Level::On(Severity::Warning))),
    );
    let source = format!("---\ngenre: internal\n---\n{BODY}");
    let doc = Engine::new(
        vec![plugin_set_of("alpha")?, plugin_set_of("beta")?],
        settings,
    )?
    .with_genres(genre_for_two_plugins()?)?
    .lint(&Input::markdown("a.md", &source).with_declared_genre("internal"))?;
    let got: Vec<(&str, Severity)> = doc
        .findings
        .iter()
        .map(|f| (f.rule_id().as_str(), f.severity()))
        .collect();
    assert_eq!(
        got,
        [
            (
                "alpha:docs-discipline.history-internal-reference",
                Severity::Warning
            ),
            (
                "beta:docs-discipline.history-internal-reference",
                Severity::Suggestion
            ),
        ]
    );
    Ok(())
}

/// The shipped core rules, as the binary loads them.
fn core_rules() -> slopvac_rules::RuleSet {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../slopvac-plugin-loader/core/categories");
    slopvac_rules::RuleSet::load_dir(
        &slopvac_model::PackId::new("core").unwrap(),
        &dir,
        &slopvac_rules::CompileOptions {
            trusted_patterns: true,
            ..slopvac_rules::CompileOptions::default()
        },
    )
    .unwrap()
}

/// A PR description is detected as change-comms, which turns the shipped history-narration
/// rule off. The same sentence in a consumer document reports at the shipped level. The
/// sentence sits under `Summary`, outside the `Breaking changes` section that the
/// change-note context covers, so only the genre keeps it silent. The `Breaking changes`
/// heading (3) reaches the genre's `min_score` of 3 on its own; `Summary` (1.5) and a
/// `Testing` or `Test plan` heading (1.5) reach it only as a pair, so a document with one
/// of them stays a consumer document.
#[test]
fn the_shipped_history_narration_rule_is_off_in_a_detected_pr_description() {
    const SENTENCE: &str = "Originally, the loader read every file.";
    let engine = Engine::new(vec![core_rules()], settings()).unwrap();
    let rule = "core:docs-discipline.history-narration";
    let got: Vec<(String, Vec<Severity>)> = [
        format!(
            "## Summary\n\n{SENTENCE}\n\n## Breaking changes\n\nNone.\n\n## Testing\n\nThe unit tests pass.\n"
        ),
        format!("## Summary\n\n{SENTENCE}\n\n## Testing\n\nThe unit tests pass.\n"),
        format!("## Summary\n\n{SENTENCE}\n\n## Test plan\n\nRun the unit tests.\n"),
        format!("## Summary\n\n{SENTENCE}\n"),
        format!("# Usage\n\n{SENTENCE}\n\n## Testing\n\nThe unit tests pass.\n"),
        format!("# Usage\n\n{SENTENCE}\n"),
    ]
    .iter()
    .map(|source| {
        let doc = engine.lint(&Input::markdown("docs/a.md", source)).unwrap();
        let levels = doc
            .findings
            .iter()
            .filter(|f| f.rule_id().as_str() == rule)
            .map(slopvac_model::Finding::severity)
            .collect();
        (doc.genre.id.as_str().to_owned(), levels)
    })
    .collect();
    assert_eq!(
        got,
        [
            ("change-comms".to_owned(), vec![]),
            ("change-comms".to_owned(), vec![]),
            ("change-comms".to_owned(), vec![]),
            ("consumer".to_owned(), vec![Severity::Error]),
            ("consumer".to_owned(), vec![Severity::Error]),
            ("consumer".to_owned(), vec![Severity::Error]),
        ]
    );
}
