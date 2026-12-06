//! A fix run lints a file the way the caller did: with the root-relative path that `[[genres]]`
//! blocks match and the genre the document declares. The fix then acts on the findings that
//! lint run reports, and on none that a run without that context would report.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(missing_docs, reason = "test crate: nothing public to document")]

mod common;

use std::path::Path;

use common::{category, matched, ruleset, settings};
use serde_json::json;
use slopvac_context::GenreAssignment;
use slopvac_engine::{Engine, FileContext, FileFix, Input, Kind, Root, fix_file_in};

const DOC: &str = "Use delta and gamma.\n";

/// `delta` is swapped only in the `reference` genre, `gamma` only in `consumer`.
fn engine_by_genre() -> Engine {
    let swap = |id: &str, from: &str, to: &str, genre: &str| {
        common::rule(
            id,
            &json!({"kind": "substitution", "substitutions": {from: to}}),
            &json!({"applies_to": {"genres": [genre]}}),
        )
    };
    let rules = [
        swap("delta", "delta", "d", "reference"),
        swap("gamma", "gamma", "g", "consumer"),
    ];
    let mut settings = settings();
    settings.genre_assignments = Some(vec![GenreAssignment {
        files: vec!["docs/ref/*.md".to_owned()],
        genre: "reference".to_owned(),
    }]);
    Engine::new(vec![ruleset(vec![category("cat", &rules)])], settings).unwrap()
}

/// Lint `DOC` with `context`'s path and genre, fix it through the same context, and return
/// the lint findings and the fixed text.
fn lint_then_fix(context: &FileContext<'_>) -> (Vec<String>, String) {
    let engine = engine_by_genre();
    let mut input = Input::markdown("doc.md", DOC);
    if let Some(path) = context.relative_path {
        input = input.with_relative_path(path);
    }
    if let Some(genre) = context.declared_genre {
        input = input.with_declared_genre(genre);
    }
    let found = matched(&engine.lint(&input).unwrap())
        .into_iter()
        .map(str::to_owned)
        .collect();

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("doc.md"), DOC).unwrap();
    let root = Root::open(dir.path()).unwrap();
    let out = fix_file_in(
        &engine,
        &root,
        Path::new("doc.md"),
        context,
        false,
        None,
        &mut |_| Ok(()),
    )
    .unwrap();
    assert!(matches!(out, FileFix::Done(_)));
    (
        found,
        std::fs::read_to_string(dir.path().join("doc.md")).unwrap(),
    )
}

#[test]
fn the_fix_acts_on_the_findings_of_a_lint_run_with_the_same_context() {
    let by_path = FileContext::new(Kind::Markdown).with_relative_path(Some("docs/ref/doc.md"));
    let declared = FileContext::new(Kind::Markdown).with_declared_genre(Some("consumer"));
    // The run-wide default genre is neither, so no rule applies.
    let other = FileContext::new(Kind::Markdown).with_declared_genre(Some("informal"));

    let (found, fixed) = lint_then_fix(&by_path);
    assert_eq!(
        (found, fixed.as_str()),
        (vec!["delta".to_owned()], "Use d and gamma.\n")
    );

    let (found, fixed) = lint_then_fix(&declared);
    assert_eq!(
        (found, fixed.as_str()),
        (vec!["gamma".to_owned()], "Use delta and g.\n")
    );

    let (found, fixed) = lint_then_fix(&other);
    assert_eq!((found, fixed.as_str()), (Vec::new(), DOC));
}
