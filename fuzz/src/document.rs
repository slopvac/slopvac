//! One document of any text kind, linted by an engine over the shipped core rules.
//!
//! The `lint_document` and `fix_document` targets use it.
//!
//! A fuzz input is a [`Case`]: its first byte picks the [`Form`], and the rest is the
//! document. See [`Form::from_byte`] for the byte values, which the committed seeds in
//! `fuzz/seeds/lint_document/` and `fuzz/seeds/fix_document/` use.

use std::sync::OnceLock;

use libfuzzer_sys::arbitrary::{self, Arbitrary};
use slopvac_comments::Language;
use slopvac_engine::{Engine, EngineError, FixError, Input, Mode, Settings};
use slopvac_model::{Document, GenreRef, GenreResult, GenreSource, NonEmptyString};
use slopvac_plugin_loader::Packs;

/// The number of prose forms before the first comment language in [`Form::from_byte`].
const PROSE_FORMS: usize = 4;

/// One fuzz input: a form byte, then the document text.
///
/// The text keeps the longest valid UTF-8 prefix of the rest of the input.
#[derive(Debug, Arbitrary)]
pub struct Case<'a> {
    /// Picks the form through [`Form::from_byte`].
    pub form: u8,
    /// The document.
    pub text: &'a str,
}

/// How the engine reads the text, and in which mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// Markdown prose.
    Markdown,
    /// MDX prose.
    Mdx,
    /// A standalone HTML file.
    Html,
    /// Plain text, which the CLI reads as Markdown.
    Text,
    /// The comments of a source file in this language, in code-comment mode.
    Comments(Language),
}

impl Form {
    /// The form for a seed's first byte, taken modulo the number of forms:
    /// 0 is Markdown, 1 MDX, 2 HTML, 3 plain text, and `4 + n` the comments of the `n`-th
    /// language of [`Language::all`], counting from 0.
    #[must_use]
    pub fn from_byte(byte: u8) -> Self {
        let languages = Language::all().count();
        match usize::from(byte) % (PROSE_FORMS + languages) {
            0 => Self::Markdown,
            1 => Self::Mdx,
            2 => Self::Html,
            3 => Self::Text,
            n => Language::all()
                .nth(n - PROSE_FORMS)
                .map_or(Self::Markdown, Self::Comments),
        }
    }

    /// The engine input for `source` read in this form.
    #[must_use]
    pub const fn input(self, source: &str) -> Input<'_> {
        match self {
            Self::Markdown => Input::markdown("fuzz.md", source),
            Self::Mdx => Input::mdx("fuzz.mdx", source),
            Self::Html => Input::html("fuzz.html", source),
            Self::Text => Input::markdown("fuzz.txt", source),
            Self::Comments(language) => Input::comments("fuzz.src", source, language),
        }
    }

    /// The engine for this form: prose mode, or code-comment mode for a source file. Each is
    /// built once per process.
    ///
    /// # Panics
    /// When the embedded core rules do not load, which is a bug in the build.
    #[must_use]
    pub fn engine(self) -> &'static Engine {
        static PROSE: OnceLock<Engine> = OnceLock::new();
        static COMMENTS: OnceLock<Engine> = OnceLock::new();
        match self {
            Self::Comments(_) => COMMENTS.get_or_init(|| core_engine(Mode::CodeComments)),
            _ => PROSE.get_or_init(|| core_engine(Mode::Prose)),
        }
    }
}

/// An engine over the embedded core rules, with the default profile, in `mode`. The
/// `term_pattern_work` target builds one for each case, since setting terms patterns takes
/// the engine by value.
///
/// # Panics
/// When the embedded core rules do not load, which is a bug in the build.
#[must_use]
pub fn core_engine(mode: Mode) -> Engine {
    // The rules load once per process; each engine shares their compiled sets.
    static PACKS: OnceLock<Packs> = OnceLock::new();
    let packs = PACKS.get_or_init(|| Packs::core().expect("the embedded core rules load"));
    let mut settings = Settings::new(
        NonEmptyString::new("normal").expect("the profile name is not empty"),
        GenreResult {
            id: GenreRef::new("reference").expect("the genre id is valid"),
            source: GenreSource::Default,
            reasons: Vec::new(),
        },
    );
    settings.mode = mode;
    Engine::new_shared(packs.shared_rule_sets(), settings).expect("the core engine builds")
}

/// Whether `text` is within the document cap of `docs/contract/policies.md` section 1.9.
/// The CLI refuses a larger document before any parser reads it, so a target returns early.
#[must_use]
pub fn within_cap(text: &str) -> bool {
    u64::try_from(text.len()).is_ok_and(|len| len <= slopvac_fs::MAX_DOCUMENT_BYTES)
}

/// Lint `input` with the engine of `form`.
///
/// `None` when the engine refused the document with a typed error, such as a budget. An
/// error that the engine documents as a bug panics.
///
/// # Panics
/// On [`EngineError::Internal`], [`EngineError::Span`] or [`EngineError::Finding`].
#[must_use]
pub fn lint(form: Form, input: &Input<'_>) -> Option<Document> {
    match form.engine().lint(input) {
        Ok(document) => Some(document),
        Err(err) => {
            assert_not_a_bug(&err);
            None
        }
    }
}

/// Panic on an engine error that the engine documents as a bug.
///
/// # Panics
/// On [`EngineError::Internal`], [`EngineError::Span`] or [`EngineError::Finding`].
pub fn assert_not_a_bug(err: &EngineError) {
    assert!(
        !matches!(
            err,
            EngineError::Internal(_) | EngineError::Span(_) | EngineError::Finding(_)
        ),
        "{err:?}"
    );
}

/// Panic on a fix error that the engine documents as a bug.
///
/// # Panics
/// On [`FixError::Edit`], and on an engine error that [`assert_not_a_bug`] rejects.
pub fn assert_fix_not_a_bug(err: &FixError) {
    match err {
        FixError::Edit(_) => panic!("{err:?}"),
        FixError::Engine(engine) => assert_not_a_bug(engine),
        _ => {}
    }
}

/// Every finding with a byte range lies inside `source`, on character boundaries.
///
/// # Panics
/// On the first finding that does not.
pub fn assert_spans_inside(source: &str, document: &Document) {
    for finding in &document.findings {
        if let Some(extent) = finding.extent() {
            let span = extent.span;
            assert!(span.start() <= span.end(), "{finding:?}");
            assert!(span.end() <= source.len(), "{finding:?}");
            assert!(source.is_char_boundary(span.start()), "{finding:?}");
            assert!(source.is_char_boundary(span.end()), "{finding:?}");
        }
    }
}
