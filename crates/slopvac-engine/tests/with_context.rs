//! `Engine::with_context` takes the genres and the taggers of a run, such as those of its
//! synced plugins, in place of the built-in ones.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(missing_docs, reason = "test crate: nothing public to document")]

use std::sync::Arc;

use slopvac_context::{
    DocumentView, GenreAssignment, GenreRegistry, Tag, TagRegistry, Tagger, builtin_genres,
    builtin_registry, parse_genres,
};
use slopvac_engine::{Engine, EngineError, Input, Settings};
use slopvac_model::{GenreRef, GenreResult, GenreSource, NonEmptyString};

/// A genre that only a plugin supplies.
const PLUGIN_GENRE: &str = "- schema_version: 3
  id: plugin-notes
  description: Notes that a plugin genre claims by path.
  detect:
    min_score: 1
    signals:
      - { kind: path, glob: '**/plugin/**', weight: 5 }
";

const BODY: &str = "# Notes\n\nWe refactored the parser.\n";

/// Settings whose run genre is `genre`, for every document.
fn run_genre(genre: &str) -> Settings {
    Settings::new(
        NonEmptyString::new("normal").unwrap(),
        GenreResult {
            id: GenreRef::new(genre).unwrap(),
            source: GenreSource::Default,
            reasons: Vec::new(),
        },
    )
}

/// A registry that holds the plugin's genre.
fn with_plugin_genre() -> GenreRegistry {
    GenreRegistry::new(parse_genres(PLUGIN_GENRE).unwrap(), "plugin-notes").unwrap()
}

/// A tagger that refuses every document, so a run that uses it fails.
struct Refuses;

impl Tagger for Refuses {
    fn id(&self) -> &'static str {
        "plugin-refuses"
    }

    fn tag(&self, _: &dyn DocumentView) -> Result<Vec<Tag>, slopvac_context::Error> {
        Err(slopvac_context::Error::Parse("refused".into()))
    }
}

#[test]
fn a_genre_that_only_a_plugin_supplies_is_detected_with_the_plugin_genres() {
    let mut settings = run_genre("plugin-notes");
    settings.genre_assignments = Some(Vec::<GenreAssignment>::new());
    let input = Input::markdown("plugin/a.md", BODY);

    // The built-in genres have no genre that claims the path.
    let built_in = Engine::new_shared(Vec::new(), settings.clone()).unwrap();
    assert!(!matches!(
        built_in.lint(&input),
        Ok(d) if d.genre.id.as_str() == "plugin-notes" && d.genre.source == GenreSource::Detected
    ));

    let engine = Engine::with_context(
        Vec::new(),
        settings,
        Arc::new(with_plugin_genre()),
        Arc::new(builtin_registry().unwrap()),
    )
    .expect("the plugin genre is in the registry");
    let linted = engine.lint(&input).unwrap();

    assert_eq!(linted.genre.id.as_str(), "plugin-notes");
    assert_eq!(linted.genre.source, GenreSource::Detected);
}

#[test]
fn engines_that_share_a_tagger_registry_run_its_taggers() {
    let mut registry = builtin_registry().unwrap();
    registry.register(Box::new(Refuses)).unwrap();
    let shared = Arc::new(registry);
    let engine = |shared: &Arc<TagRegistry>| {
        Engine::with_context(
            Vec::new(),
            run_genre("consumer"),
            Arc::new(builtin_genres().unwrap()),
            Arc::clone(shared),
        )
        .unwrap()
    };

    for engine in [engine(&shared), engine(&shared)] {
        assert!(matches!(
            engine.lint(&Input::markdown("a.md", BODY)),
            Err(EngineError::Context(_))
        ));
    }
}
