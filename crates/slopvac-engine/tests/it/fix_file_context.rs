//! A fix run lints a file the way the caller did: with the root-relative path that `[[genres]]`
//! blocks match and the genre the document declares. The fix then acts on the findings that
//! lint run reports, and on none that a run without that context would report.
use crate::common;

use std::path::Path;

use common::{category, matched, ruleset, settings};
use serde_json::json;
use slopvac_config::frontmatter::{self, Policy};
use slopvac_config::{LoadedConfig, PluginFile, Presets, Setting};
use slopvac_context::GenreAssignment;
use slopvac_engine::{Engine, FileContext, FileFix, Input, Kind, Root, fix_file_in};
use slopvac_model::{GenreRef, GenreResult, GenreSource};

const BODY: &str = "Use delta and gamma.\n";
/// The same text, declaring its genre in its own front matter.
const DECLARING: &str = "---\nslopvac:\n  v: 3\n  genre: reference\n---\nUse delta and gamma.\n";
const CONFIG: &str =
    "schema_version = 3\n\n[[genres]]\ngenre = \"reference\"\nfiles = [\"docs/ref/*.md\"]\n";

/// No plugins behind the loader: the guard covers the config reader, not the plugin host.
struct NoPresets;

impl Presets for NoPresets {
    fn style(&self, _name: &str) -> Option<Vec<Setting>> {
        None
    }

    fn genre_chain(&self, _name: &str) -> Vec<Vec<Setting>> {
        Vec::new()
    }

    fn plugin_config(&self, _name: &str) -> Option<PluginFile> {
        None
    }
}

/// `delta` is swapped only in the `reference` genre, `gamma` only in `consumer`, which is the
/// run-wide default. The `[[genres]]` blocks come from the loaded `config`.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn engine_for(config: &LoadedConfig) -> Engine {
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
    settings.genre = GenreResult {
        id: GenreRef::new("consumer").unwrap(),
        source: GenreSource::Default,
        reasons: Vec::new(),
    };
    // As `slopvac::lint_settings::genre_assignments` builds them from the loaded config.
    settings.genre_assignments = Some(
        config
            .genre_assignments()
            .into_iter()
            .map(|(files, genre)| GenreAssignment {
                files: files.to_vec(),
                genre: genre.to_owned(),
            })
            .collect(),
    );
    Engine::new(vec![ruleset(vec![category("cat", &rules)])], settings).unwrap()
}

/// The genre `text` declares in its front matter, read as `DocumentBlocks::declared_genre`
/// in the `slopvac` crate does, under the policy of `config`.
fn declared_genre(config: &LoadedConfig, text: &str) -> Option<String> {
    frontmatter::read(text, "doc.md", &Policy::from_config(config))
        .settings
        .iter()
        .rfind(|s| s.path == ["genre"])
        .and_then(|s| s.value.as_str().map(str::to_owned))
}

/// Lint `text` with `context`, then dry-run the fix through the same context. Returns the
/// findings, the fixed text and whether the file on disk is unchanged.
#[expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
fn lint_then_fix(
    engine: &Engine,
    text: &str,
    context: &FileContext<'_>,
) -> (Vec<String>, String, bool) {
    let mut input = Input::markdown("doc.md", text);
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
    std::fs::write(dir.path().join("doc.md"), text).unwrap();
    let root = Root::open(dir.path()).unwrap();
    let FileFix::Done(done) = fix_file_in(
        engine,
        &root,
        Path::new("doc.md"),
        context,
        true,
        None,
        &mut |_| Ok(()),
    )
    .unwrap() else {
        panic!("a dry run is never refused for a plain file");
    };
    let on_disk = std::fs::read_to_string(dir.path().join("doc.md")).unwrap();
    (found, done.report.text, on_disk == text)
}

#[test]
fn the_fix_acts_on_the_findings_of_a_lint_run_with_the_same_context() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("slopvac.toml");
    std::fs::write(&path, CONFIG).unwrap();
    let config = slopvac_config::load(&path, &NoPresets).unwrap();
    let engine = engine_for(&config);

    // A path that a loaded `[[genres]]` block matches.
    let by_path = FileContext::new(Kind::Markdown).with_relative_path(Some("docs/ref/doc.md"));
    let bare = FileContext::new(Kind::Markdown);
    let (found, fixed, unchanged) = lint_then_fix(&engine, BODY, &by_path);
    assert_eq!(
        (found, fixed.as_str(), unchanged),
        (vec!["delta".to_owned()], "Use d and gamma.\n", true)
    );
    // Without the context the default genre applies, and the other rule fires.
    let (found, fixed, _) = lint_then_fix(&engine, BODY, &bare);
    assert_eq!(
        (found, fixed.as_str()),
        (vec!["gamma".to_owned()], "Use delta and g.\n")
    );

    // A genre the document declares in its front matter.
    let declared = declared_genre(&config, DECLARING);
    assert_eq!(declared.as_deref(), Some("reference"));
    let declaring = FileContext::new(Kind::Markdown).with_declared_genre(declared.as_deref());
    let (found, fixed, unchanged) = lint_then_fix(&engine, DECLARING, &declaring);
    assert_eq!(
        (found, fixed.as_str(), unchanged),
        (
            vec!["delta".to_owned()],
            "---\nslopvac:\n  v: 3\n  genre: reference\n---\nUse d and gamma.\n",
            true
        )
    );
    let (found, fixed, _) = lint_then_fix(&engine, DECLARING, &bare);
    assert_eq!(
        (found, fixed.as_str()),
        (
            vec!["gamma".to_owned()],
            "---\nslopvac:\n  v: 3\n  genre: reference\n---\nUse delta and g.\n"
        )
    );
}

#[test]
fn a_declared_genre_wins_over_a_path_assignment_and_the_fix_acts_on_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("slopvac.toml");
    std::fs::write(&path, CONFIG).unwrap();
    let config = slopvac_config::load(&path, &NoPresets).unwrap();
    let engine = engine_for(&config);

    // The path matches the `reference` block, but the document declares `consumer`. Front
    // matter wins (`GenreRegistry::resolve`), so `gamma` is linted and `delta` is not.
    let text = "---\nslopvac:\n  v: 3\n  genre: consumer\n---\nUse delta and gamma.\n";
    let declared = declared_genre(&config, text);
    assert_eq!(declared.as_deref(), Some("consumer"));
    let both = FileContext::new(Kind::Markdown)
        .with_relative_path(Some("docs/ref/doc.md"))
        .with_declared_genre(declared.as_deref());
    let (found, fixed, unchanged) = lint_then_fix(&engine, text, &both);
    assert_eq!(
        (found, fixed.as_str(), unchanged),
        (
            vec!["gamma".to_owned()],
            "---\nslopvac:\n  v: 3\n  genre: consumer\n---\nUse delta and g.\n",
            true
        )
    );
    // The path alone would have chosen `reference`.
    let by_path = FileContext::new(Kind::Markdown).with_relative_path(Some("docs/ref/doc.md"));
    let (found, _, _) = lint_then_fix(&engine, text, &by_path);
    assert_eq!(found, vec!["delta".to_owned()]);
}
