//! What the server asks of the lint engine, and the adapter for `slopvac-engine`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use frontmatter_spans::detect;
use slopvac_engine::discover::FileKind;
use slopvac_engine::{Engine, EngineError, Input, Kind, Preparsed, Settings};
use slopvac_model::{BomMode, Finding, Notice, PositionEncoding, RuleId, SourceIndex, Span};
use slopvac_parse::{BlockKind, parse_markdown};
use slopvac_rules::RuleSet;

use crate::binary_host::{is_binary_host, unchecked_notice};

/// Why a buffer could not be linted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct LintError(pub String);

/// What linting a buffer produced.
#[derive(Debug, Clone, Default)]
pub struct Linted {
    /// Findings, with spans and fixes.
    pub findings: Vec<Finding>,
    /// What did not run, and why (`Document.unchecked`). An editor must not show a buffer
    /// as clean when part of the check was skipped.
    pub unchecked: Vec<Notice>,
    /// Root notices of the run, which leave it complete. The server publishes only
    /// `extract-unsupported` (a diagram type the engine does not read), at the start of the
    /// document because a notice has no position. It drops any other code when it builds
    /// diagnostics, so this field can hold more than the editor shows.
    pub notices: Vec<Notice>,
}

/// Lints the text of one editor buffer.
///
/// `path` is the document path for the report and picks the file kind. `text` is the buffer
/// exactly as the client sent it, so every span is a byte offset into that string, with a
/// leading U+FEFF counted (`docs/contract/positions.md`, LSP section).
pub trait Linter: Send + Sync {
    /// Findings for `text`, with spans and fixes, and the notices about what did not run.
    fn lint(&self, path: &str, text: &str) -> Result<Linted, LintError>;

    /// The exception names `rule` lists, which `reason=` in an allow directive may use, for
    /// a directive inserted on its own line at byte offset `site` of `text`, the start of
    /// the line it would cover. Empty when the engine would not read a directive there:
    /// the document's format has no directive syntax the engine reads (only Markdown does),
    /// or `site` is in front matter or a fenced code block.
    fn allow_reasons(&self, path: &str, text: &str, site: usize, rule: &RuleId) -> Vec<String>;

    /// Read the config again. The server calls it after a config file was saved or changed
    /// on disk, then lints every open buffer again. `changed` holds the absolute paths of the
    /// files whose change caused the reload, so a linter that caches what it built from each
    /// file drops only what they touch. `open` holds the paths of the buffers that are open
    /// now, so a reload checks the config of those folders and no others. The default has no
    /// config to read.
    fn reload(&self, _changed: &[PathBuf], _open: &[String]) -> Reloaded {
        Reloaded::default()
    }

    /// Absolute paths of the files the active configs were read from, which the server
    /// watches: every config in use, the files they extend and an extended file that does
    /// not exist yet. The default has none. The list can change after a reload or after a
    /// buffer is linted, and the server registers the new list. A path is not always text:
    /// the server registers a name that is not UTF-8 as a glob that matches it with `*` for
    /// each byte run that is not text, because the protocol carries strings only.
    fn watched(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    /// Warnings found since the last call, about configs the linter loaded while it linted,
    /// such as the config of a nested folder. The server shows each as a warning message.
    /// The default has none.
    fn take_notices(&self) -> Vec<Notice> {
        Vec::new()
    }

    /// Config failures found since the last call, about configs the linter loaded while it
    /// linted, such as a nested config whose plugins do not load, with the load they belong
    /// to (see [`Reloaded::load`]). The server shows each on the file that failed, beside the
    /// failures of the last reload, until the next reload. The default has none.
    fn take_failures(&self) -> Drained {
        Drained::default()
    }

    /// The files the linter watches, or that its builds read, whose state on disk differs
    /// from what they held when they joined the watch list or the build began, as absolute
    /// paths. The server calls it each time the client answers the file watcher registration
    /// it holds, the first one or a replacement, with the files that registration watches as
    /// `covered`, or none when the client refused it: a change made before the watch covered a
    /// file sends no event, so the server reloads for the files named here. A change of a
    /// covered file from then on sends one. The default has none.
    fn reconcile(&self, covered: &[PathBuf]) -> Vec<PathBuf> {
        let _ = covered;
        Vec::new()
    }

    /// Forget the files that the last [`Linter::reconcile`] named as covered. The server calls
    /// it before it asks the client to remove the registration that covered them: the client
    /// may remove that one before it takes the replacement, so no change is sure to send an
    /// event until the client acknowledges the replacement and [`Linter::reconcile`] names what
    /// it covers. The default has nothing to forget.
    fn uncover(&self) {}

    /// Whether a change to the file at `path`, an absolute path as the client names it,
    /// concerns a config file the linter reads. The default compares with
    /// [`Linter::watched`] by equality. An implementation that knows how paths relate, such
    /// as `a/../b` and `b`, overrides it.
    fn watches(&self, path: &Path) -> bool {
        self.watched().iter().any(|w| w == path)
    }
}

/// Why the project config could not be read on a reload.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConfigFailure {
    /// The stable error code, the one `slopvac lint` reports for the same failure.
    pub code: String,
    /// The error text, without the source excerpt.
    pub message: String,
    /// The config file that failed, as an absolute path. It is not always text.
    pub path: PathBuf,
    /// Where the error is in that file, when it has a position, in each encoding a client can
    /// negotiate. It holds no text of the file, so a queued failure stays small.
    pub position: Option<FailurePosition>,
}

/// A zero-based position in a config file, with its column counted in each encoding a client
/// can negotiate, computed once from the text of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FailurePosition {
    line: usize,
    utf8: usize,
    utf16: usize,
    utf32: usize,
}

impl FailurePosition {
    /// The position of byte `offset` of `text`; `None` when the offset is not a character
    /// boundary of the text.
    #[must_use]
    pub fn of(text: &str, offset: usize) -> Option<Self> {
        let index = SourceIndex::buffer(text);
        let at = |encoding| index.lsp_position(offset, encoding).ok();
        let (line, utf8) = at(PositionEncoding::Utf8)?;
        let (_, utf16) = at(PositionEncoding::Utf16)?;
        let (_, utf32) = at(PositionEncoding::Utf32)?;
        Some(Self {
            line,
            utf8,
            utf16,
            utf32,
        })
    }

    /// The zero-based line and the column in `encoding`.
    #[must_use]
    pub const fn lsp(&self, encoding: PositionEncoding) -> (usize, usize) {
        let column = match encoding {
            PositionEncoding::Utf8 => self.utf8,
            PositionEncoding::Utf16 => self.utf16,
            PositionEncoding::Utf32 => self.utf32,
        };
        (self.line, column)
    }
}

impl ConfigFailure {
    /// A failure in the file at `path` with no position.
    #[must_use]
    pub fn new(
        code: impl Into<String>,
        message: impl Into<String>,
        path: impl Into<PathBuf>,
    ) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            path: path.into(),
            position: None,
        }
    }

    /// The same failure at byte `offset` of `text`, the text of the file. Only the position
    /// is kept, not the text.
    #[must_use]
    pub fn at_offset(self, text: &str, offset: usize) -> Self {
        self.at(FailurePosition::of(text, offset))
    }

    /// The same failure at `position`.
    #[must_use]
    pub const fn at(mut self, position: Option<FailurePosition>) -> Self {
        self.position = position;
        self
    }
}

/// What a [`Linter::reload`] found.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Reloaded {
    /// Warnings about the config that was read, such as an unknown rule id.
    pub notices: Vec<Notice>,
    /// Each config that could not be read. Until a later reload reads it, the linter reports
    /// the buffers under it as not linted.
    pub failures: Vec<ConfigFailure>,
    /// The load this reload began, which counts the loads of the linter. Each
    /// [`Linter::take_failures`] names the load it drained under, and a failure drained under
    /// an earlier load than the last reload is stale. Zero for a linter that does not count.
    pub load: u64,
}

impl Reloaded {
    /// What a reload found: the config `notices`, and the `failures` of the configs that
    /// could not be read, at load zero.
    #[must_use]
    pub fn new(notices: Vec<Notice>, failures: Vec<ConfigFailure>) -> Self {
        Self {
            notices,
            failures,
            load: 0,
        }
    }

    /// The same result, of the reload that began `load`.
    #[must_use]
    pub const fn at_load(mut self, load: u64) -> Self {
        self.load = load;
        self
    }
}

/// What a [`Linter::take_failures`] took: the config `failures` found since the last call, the
/// files whose failure a later read of the same config `cleared`, and the `load` of the linter
/// they were taken under (see [`Reloaded::load`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Drained {
    /// The load the failures were taken under.
    pub load: u64,
    /// The failures, about configs the linter loaded while it linted.
    pub failures: Vec<ConfigFailure>,
    /// The config files that showed a failure of reading them and have since been read
    /// without one, as absolute paths. The server clears their diagnostic before it shows
    /// `failures`, so a failure found after the read shows.
    pub cleared: Vec<PathBuf>,
}

impl Drained {
    /// The `failures` taken under `load`.
    #[must_use]
    pub const fn new(load: u64, failures: Vec<ConfigFailure>) -> Self {
        Self {
            load,
            failures,
            cleared: Vec::new(),
        }
    }

    /// The same result, with the files in `cleared` read without a failure since.
    #[must_use]
    pub fn with_cleared(mut self, cleared: Vec<PathBuf>) -> Self {
        self.cleared = cleared;
        self
    }
}

/// A problem found by a [`Check`], shown as a diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Byte range in the buffer text.
    pub span: Span,
    /// Severity.
    pub severity: slopvac_model::Severity,
    /// Stable code, shown as the diagnostic code.
    pub code: String,
    /// Message.
    pub message: String,
}

/// An extra check that runs next to the linter on each buffer, such as the terms check or
/// front-matter schema validation.
pub trait Check: Send + Sync {
    /// Problems in `text`. Spans are byte offsets into `text`.
    fn check(&self, path: &str, text: &str) -> Vec<Problem>;
}

/// [`Linter`] over a [`slopvac_engine::Engine`].
pub struct EngineLinter {
    engine: Engine,
    reasons: HashMap<RuleId, Vec<String>>,
}

/// The exception names of each rule in `sets`, for the allow-directive code action.
#[must_use]
pub fn exception_names<'a>(
    sets: impl IntoIterator<Item = &'a RuleSet>,
) -> HashMap<RuleId, Vec<String>> {
    sets.into_iter()
        .flat_map(RuleSet::rules)
        .map(|loaded| {
            let names = loaded
                .rule()
                .exceptions()
                .iter()
                .map(|e| e.name.to_string())
                .collect();
            (loaded.id().clone(), names)
        })
        .collect()
}

impl EngineLinter {
    /// Build the engine from `sets` and `settings`, and record the exception names of each
    /// rule for the allow-directive code action.
    pub fn new(sets: Vec<RuleSet>, settings: Settings) -> Result<Self, EngineError> {
        let reasons = exception_names(&sets);
        Ok(Self {
            engine: Engine::new(sets, settings)?,
            reasons,
        })
    }

    /// Serve an engine that the caller built, with the exception names of its rules (see
    /// [`exception_names`]). The caller sets everything the engine needs, such as terms and
    /// the blocklist.
    #[must_use]
    pub fn from_engine(engine: Engine, reasons: HashMap<RuleId, Vec<String>>) -> Self {
        Self { engine, reasons }
    }

    /// The engine behind the linter.
    #[must_use]
    pub const fn engine(&self) -> &Engine {
        &self.engine
    }
}

/// Whether the directive scanner reads a directive on the line that starts at `site`: not
/// in front matter and not in a code block, where directives are examples.
fn scanner_reads_line(text: &str, site: usize) -> bool {
    let front = detect(text);
    let body_start = front.as_ref().map_or(0, |b| b.body_start);
    if site < body_start {
        return false;
    }
    let Ok(body) = Span::new(body_start, text.len()) else {
        return false;
    };
    // A document that does not parse has no findings to allow.
    let Ok(parsed) = parse_markdown(text, body) else {
        return false;
    };
    !parsed.blocks.iter().any(|block| {
        matches!(block.kind, BlockKind::CodeBlock { .. })
            && block.span.start() <= site
            && site < block.span.end()
    })
}

/// The engine kind of the buffer at `path`, by its file name as discovery in `slopvac lint`
/// classifies it, whatever the case of the extension. A buffer of any other kind is read as
/// Markdown.
#[must_use]
pub fn buffer_kind(path: &str) -> Kind {
    let name = Path::new(path)
        .file_name()
        .map_or_default(|n| n.to_string_lossy().into_owned());
    match FileKind::from_file_name(&name) {
        Some(FileKind::Mdx) => Kind::Mdx,
        Some(FileKind::Rst) => Kind::Rst,
        // A standalone HTML file, read as the CLI reads it: its findings carry no fix.
        Some(FileKind::Html) => Kind::Html,
        _ => Kind::Markdown,
    }
}

/// Whether the buffer at `path` is a source or TOML file, whose comments the CLI reads in
/// code-comment mode. The server reads such a buffer as Markdown, so a fix could edit code:
/// it drops the fixes of its findings (the diagnostics stay).
fn comment_only(path: &str) -> bool {
    let name = Path::new(path)
        .file_name()
        .map_or_default(|n| n.to_string_lossy().into_owned());
    FileKind::from_file_name(&name).is_some_and(|kind| !kind.is_prose())
}

impl EngineLinter {
    /// Lint `text` as `Linter::lint` does, for a document whose path relative to its config
    /// root is `relative` and whose front matter declares `genre`. The relative path is what
    /// the `files` globs of `[[genres]]` blocks match, and the declared genre outranks them.
    /// `preparsed` is the read of `text` that the genre choice made, read by an engine of this
    /// project's RST roots; the lint then does not read the text again. A read of other text is
    /// refused as an error.
    pub fn lint_resolved(
        &self,
        path: &str,
        text: &str,
        relative: Option<&str>,
        genre: Option<&str>,
        preparsed: Option<&Preparsed>,
    ) -> Result<Linted, LintError> {
        if is_binary_host(path) {
            return Ok(Linted {
                findings: Vec::new(),
                unchecked: unchecked_notice().into_iter().collect(),
                notices: Vec::new(),
            });
        }
        let mut input = Input::new(path, text)
            .with_kind(buffer_kind(path))
            .with_bom(BomMode::Buffer);
        if let Some(relative) = relative {
            input = input.with_relative_path(relative);
        }
        if let Some(genre) = genre {
            input = input.with_declared_genre(genre);
        }
        if let Some(preparsed) = preparsed {
            input = input.with_preparsed(preparsed);
        }
        self.engine
            .lint_with_notices(&input)
            .map(|(mut document, notices)| {
                if comment_only(path) {
                    document.findings.iter_mut().for_each(Finding::clear_fix);
                }
                Linted {
                    findings: document.findings,
                    unchecked: document.unchecked,
                    notices,
                }
            })
            .map_err(|e| LintError(e.to_string()))
    }
}

impl Linter for EngineLinter {
    fn lint(&self, path: &str, text: &str) -> Result<Linted, LintError> {
        self.lint_resolved(path, text, None, None, None)
    }

    fn allow_reasons(&self, path: &str, text: &str, site: usize, rule: &RuleId) -> Vec<String> {
        // The engine's directive scanner reads `<!-- slopvac-allow: ... -->` only. MDX
        // rejects that comment and RST has no equivalent, so no action is offered there.
        if buffer_kind(path) != Kind::Markdown || !scanner_reads_line(text, site) {
            return Vec::new();
        }
        self.reasons.get(rule).cloned().unwrap_or_default()
    }
}
