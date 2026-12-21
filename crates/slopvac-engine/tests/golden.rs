//! The engine's output for the golden inputs (`tests/golden/v3/inputs.toml`), pinned as
//! `insta` snapshots.
//!
//! Each input is linted at each profile, with the profile thresholds and the
//! `core:legacy-<profile>` style, and reduced to a small projection: for each finding the rule
//! id, severity, positions, byte span, matched text and fix, and for the document its tallies,
//! gate verdict and score. The projection holds no path, timing or version, so a snapshot
//! changes only when the engine
//! reports something else. One snapshot per input and profile lives in `tests/snapshots/`;
//! review a change with `cargo insta review`.
//!
//! The rule examples, issue samples and format samples are the pull request tier. The stacklok
//! pages and the human corpus documents are the same binary and run nightly: nextest excludes
//! the `golden` binary from pull request runs.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(
    clippy::print_stderr,
    reason = "test code: it prints diagnostics to the test log"
)]

use std::path::PathBuf;

mod common;

use common::{core_set, legacy_engine, legacy_settings, root};

use serde_json::{Value, json};
use slopvac_comments::Language;
use slopvac_engine::locale::spelling_rules;
use slopvac_engine::rst::{RstAdapter, RstOptions};
use slopvac_engine::{Engine, Input, Level};
use slopvac_model::{Document, PackId};
use slopvac_rules::{CompileOptions, MatchKind};

/// The repository is the project: an interpreter inside it is never used.
fn rst_options() -> RstOptions {
    let mut options = RstOptions::default();
    options.project_roots = vec![root()];
    options
}

/// The engine for one profile. The inputs run with an empty config, so the project locale is
/// the default (`en-US`, no `locale.allow`) and the spelling rule comes from it. The core
/// ships no blocklist and the empty config sets none, so the vocabulary rules are off; a
/// vocabulary rule that is on would report a notice instead.
fn golden_engine(profile: &str) -> Engine {
    let base = core_set();
    let locale = spelling_rules(
        &PackId::new("core").unwrap(),
        &base,
        slopvac_engine::locale::Locale::default_locale().tag(),
        &[],
        &CompileOptions::default(),
    )
    .unwrap()
    .expect("the default locale checks spelling");
    // The generated set comes after the core data: it replaces any `spelling` rule there.
    let mut settings = legacy_settings(profile);
    for rule in base.rules().filter(|r| r.kind() == MatchKind::Vocabulary) {
        settings.rule_levels.insert(rule.id().clone(), Level::Off);
    }
    Engine::new(vec![base, locale], settings)
        .unwrap()
        .with_rst(rst_options())
}

struct Entry {
    id: String,
    tier: String,
    path: PathBuf,
    language: String,
}

fn inputs() -> Vec<Entry> {
    let inputs: toml::Table = std::fs::read_to_string(root().join("tests/golden/v3/inputs.toml"))
        .unwrap()
        .parse()
        .unwrap();
    inputs["input"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            let text = |k: &str| i[k].as_str().unwrap().to_owned();
            Entry {
                id: text("id"),
                tier: text("tier"),
                path: root().join(text("path")),
                language: text("language"),
            }
        })
        .collect()
}

/// The engine's document for one input, or `None` for RST without docutils.
fn lint(engine: &Engine, entry: &Entry) -> Option<Document> {
    // A corpus file ends in `.corpus`, so it is staged under a Markdown name.
    let staged = format!("{}.md", entry.id);
    let name = if entry.tier == "corpus" {
        staged.as_str()
    } else {
        entry.path.file_name().unwrap().to_str().unwrap()
    };
    let text = std::fs::read_to_string(&entry.path).unwrap();
    let input = match entry.language.as_str() {
        "markdown" => Input::markdown(name, &text),
        "mdx" => Input::mdx(name, &text),
        "html" => Input::html(name, &text),
        "rst" => {
            // RST needs docutils. CI sets the variable, so a missing interpreter fails there.
            if let Err(error) = RstAdapter::new(rst_options()).interpreter() {
                assert!(
                    std::env::var_os("SLOPVAC_RST_LIVE").is_none(),
                    "SLOPVAC_RST_LIVE is set but there is no usable docutils: {error}"
                );
                eprintln!("skipped {}: {error}", entry.id);
                return None;
            }
            Input::rst(name, &text)
        }
        // A source file whose comments are the prose (`--mode code-comments`).
        other => match Language::from_name(other) {
            Some(language) => Input::comments(name, &text, language),
            None => panic!("{}: no entry point for {other}", entry.id),
        },
    };
    Some(
        engine
            .lint(&input)
            .unwrap_or_else(|e| panic!("{}: {e}", entry.id)),
    )
}

/// The snapshot projection of a document: its tallies, gate verdict and reason count, and score,
/// and for each finding, in the engine's order, the rule id, severity, start and end line and
/// column, byte span, matched text and fix. The gate reasons are rendered prose, so only their
/// count is pinned.
fn project(doc: &Document) -> Value {
    let value = serde_json::to_value(doc).unwrap();
    let findings: Vec<Value> = value["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            json!({
                "rule_id": f["rule_id"],
                "severity": f["severity"],
                "line": f["line"],
                "column": f["column"],
                "end_line": f["end_line"],
                "end_column": f["end_column"],
                "span": f["span"],
                "matched_text": f["matched_text"],
                "fix": f["fix"],
            })
        })
        .collect();
    json!({
        "words": value["words"],
        "sentences": value["sentences"],
        "paragraphs": value["paragraphs"],
        "total_findings": value["total_findings"],
        "errors": value["errors"],
        "warnings": value["warnings"],
        "suggestions": value["suggestions"],
        "gate": {
            "passed": value["gate"]["passed"],
            "reason_count": value["gate"]["reasons"].as_array().unwrap().len(),
        },
        "score": value["score"],
        "findings": findings,
    })
}

/// Snapshot every input of `tier` at `profile`, as `<profile>__<input id>`.
fn snapshot_tier(tier: &str, profile: &str) {
    let entries: Vec<Entry> = inputs().into_iter().filter(|e| e.tier == tier).collect();
    assert!(!entries.is_empty(), "no golden input has the tier {tier}");
    let engine = golden_engine(profile);
    for entry in &entries {
        if let Some(doc) = lint(&engine, entry) {
            insta::assert_json_snapshot!(format!("{profile}__{}", entry.id), project(&doc));
        }
    }
}

/// One test per tier and profile, so that nextest runs the profiles in parallel.
mod golden {
    use super::snapshot_tier;
    use rstest::rstest;

    #[rstest]
    fn rule_examples(#[values("strict", "normal", "relaxed")] profile: &str) {
        snapshot_tier("rule-examples", profile);
    }

    #[rstest]
    fn issue_samples(#[values("strict", "normal", "relaxed")] profile: &str) {
        snapshot_tier("issues", profile);
    }

    #[rstest]
    fn format_samples(#[values("strict", "normal", "relaxed")] profile: &str) {
        snapshot_tier("formats", profile);
    }

    #[rstest]
    fn stacklok_pages(#[values("strict", "normal", "relaxed")] profile: &str) {
        snapshot_tier("stacklok", profile);
    }

    #[rstest]
    fn corpus_documents(#[values("strict", "normal", "relaxed")] profile: &str) {
        snapshot_tier("corpus", profile);
    }
}

/// Every finding that the markup does not change reads back from its byte span as its matched
/// text.
#[test]
fn findings_point_at_their_matched_text() {
    let engine = legacy_engine("normal");
    let mut checked = 0;
    for entry in inputs().iter().filter(|e| e.language == "markdown") {
        let text = std::fs::read_to_string(&entry.path).unwrap();
        let doc = engine.lint(&Input::markdown(&entry.id, &text)).unwrap();
        for f in &doc.findings {
            // A metric finding has a line and no range.
            let Some(extent) = f.extent() else { continue };
            let source = &text[extent.span.start()..extent.span.end()];
            // Projected text differs from the source for entities, markup and soft wraps.
            if !f.matched_text().contains(['\n', '\0', '&', '*', '[', '`'])
                && !source.contains(['\n', '&', '*', '[', '`'])
            {
                assert_eq!(source, f.matched_text(), "{} {}", entry.id, f.rule_id());
                checked += 1;
            }
        }
    }
    assert!(checked > 500, "only {checked} findings were checked");
}
