//! The engine: rules in, a scored document out.
//!
//! One [`Engine`] holds the loaded rules, the resolved [`Settings`], the exception
//! detectors, the context taggers and any diagram checkers. [`Engine::lint`] runs them over
//! one [`Input`] and returns the `slopvac-model` [`Document`] that the report contract
//! describes. [`Engine::lint_all`] runs many inputs in parallel and keeps their order.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::num::NonZeroUsize;
use std::ops::{Range, RangeInclusive};
use std::rc::Rc;
use std::sync::Arc;

use frontmatter_spans::{FrontMatter, detect};
use rayon::prelude::*;
use slopvac_comments::Language;
use slopvac_context::{
    DeclaredContextTagger, DeclaredGenre, GenreAssignment, GenreRegistry, ResolveOptions, TagIndex,
    TagRegistry, WantedKinds,
};
use slopvac_diagrams::{
    Extraction, ExtractionStatus, Format as DiagramFormat, Signal, extract, extract_fenced,
};
use slopvac_model::{
    AiSignal, BomMode, CategoryId, CategoryName, ContextTag, Contexts, Document, Edit, Extent,
    Finding, FindingError, Fix, GenreId, GenreReason, GenreRef, GenreResult, GenreSource,
    KebabName, LineCol, NonEmptyString, Notice, NoticeData, NoticeLevel, PluginId, PositionError,
    RuleId, RuleProvenance, Severity, SourceIndex, Span, SpanError,
};
use slopvac_parse::{BlockKind, Document as Parsed, ParseError, parse_markdown, parse_mdx};
use slopvac_rules::{LoadedRule, Match, MatchKind, MetricMatch, RuleSet, Scope};
use slopvac_terms::{Blocklist, TermSet};
use slopvac_text::{Sentence, TextError, TextType};

use crate::capitalization::{self, SentenceCase};
use crate::comments;
use crate::diagrams::{self, DiagramChecker, DiagramHit, DiagramInput, DiagramRule, SignalChecker};
use crate::directives::{Directives, Lines, Target, scan};
use crate::exceptions::{DetectorScratch, Detectors, MatchSite, TextOrigin};
use crate::matcher_work;
use crate::matching::{
    Allowlist, LazyReplacements, allowlisted, format_message, is_all_caps, is_single_replacement,
};
use crate::messages::EngineNotice;
use crate::metrics::{self, Subject};
use crate::prepare::{Frame, Prepared, ProseBlock, Sentences, Unit, html_file, with_html_prose};
use crate::rst::{RstAdapter, RstError, RstOptions};
use crate::score::{CategoryInfo, score_document_counting};
use crate::settings::{Level, Settings};
use crate::skip::{self, SkipRanges};
use crate::structure::{self, Check};
use crate::tagging;
use crate::terms;

mod casing;
mod vocabulary;

use vocabulary::Vocabulary;
pub(crate) use vocabulary::masks as vocabulary_masks;

/// The id of the finding for a directive that does not hold.
const INVALID_SUPPRESSION: &str = "meta.invalid-suppression";
/// The plugin that owns the findings of the engine itself.
const ENGINE_PLUGIN: &str = crate::CORE_PLUGIN;

/// What kind of file an [`Input`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Kind {
    /// Markdown.
    Markdown,
    /// MDX.
    Mdx,
    /// reStructuredText, read through docutils (see [`crate::rst`]).
    Rst,
    /// A standalone HTML file. As in 2.x, the visible text of each source line is one
    /// paragraph, and front matter is not read: see [`Input::html`].
    Html,
    /// A source file in this language. Only its comments are prose: see
    /// [`Input::comments`].
    Comments(Language),
    /// A diagram file. Only diagram rules read it.
    Diagram(DiagramFormat),
}

/// One file to lint.
///
/// Build one with [`Input::new`] and the `with_*` setters, or with a shortcut such as
/// [`Input::markdown`]. The struct is `#[non_exhaustive]`, so a new field is not a
/// breaking change for callers.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Input<'a> {
    /// The path, as shown in the report.
    pub path: &'a str,
    /// The file text.
    pub source: &'a str,
    /// The kind of file.
    pub kind: Kind,
    /// How a leading byte order mark counts in columns.
    pub bom: BomMode,
    /// The path relative to the project root, for matching `[[genres]]` file patterns. When
    /// unset, patterns match against [`Input::path`].
    pub relative_path: Option<&'a str>,
    /// The genre the document declares for itself, as the config reader validated it and the
    /// project's front matter policy allows. The engine never reads a genre from the raw
    /// front matter; without this, a document declares none.
    pub declared_genre: Option<&'a str>,
    /// The changed lines of the document, one-based and inclusive, as
    /// [`crate::diff_scope::ChangedLines::ranges_for`] returns them. When set, the report
    /// keeps only the findings [`crate::diff_scope::finding_in_scope`] accepts, and the
    /// score and gate count only those. When unset, every finding counts.
    pub changed_lines: Option<&'a [RangeInclusive<u32>]>,
    /// The document read already, for the same text and kind. The engine reads it again
    /// when unset.
    pub(crate) preparsed: Option<&'a Preparsed>,
    /// The genre chosen already for the container this text is a segment of. Every segment
    /// of a binary host takes the one genre of its container.
    pub(crate) genre: Option<&'a ChosenGenre>,
    /// The context tag of the binary segment this text is: it holds over the whole text.
    pub(crate) segment_context: Option<&'a ContextTag>,
    /// The scorer hooks do not run over this text: it is a segment of a file that the host
    /// scores once, as a whole.
    pub(crate) skip_scorers: bool,
}

/// A document's genre and, when front matter chose another one, the genre a `[[genres]]`
/// assignment gave.
pub(crate) type ChosenGenre = (GenreResult, Option<String>);

impl<'a> Input<'a> {
    /// A Markdown file read from disk. Change the rest with the `with_*` setters.
    #[must_use]
    pub const fn new(path: &'a str, source: &'a str) -> Self {
        Self {
            path,
            source,
            kind: Kind::Markdown,
            bom: BomMode::Disk,
            relative_path: None,
            declared_genre: None,
            changed_lines: None,
            preparsed: None,
            genre: None,
            segment_context: None,
            skip_scorers: false,
        }
    }

    /// The same input with the document read already, so the engine does not read it again.
    #[must_use]
    pub const fn with_preparsed(mut self, preparsed: &'a Preparsed) -> Self {
        self.preparsed = Some(preparsed);
        self
    }

    /// The same input with the genre its front matter declares, already validated against
    /// the project's policy.
    #[must_use]
    pub const fn with_declared_genre(mut self, genre: &'a str) -> Self {
        self.declared_genre = Some(genre);
        self
    }

    /// The same input scoped to `ranges`, the changed lines of the document: findings outside
    /// them are dropped before the document is scored.
    #[must_use]
    pub const fn with_changed_lines(mut self, ranges: &'a [RangeInclusive<u32>]) -> Self {
        self.changed_lines = Some(ranges);
        self
    }

    /// The same input with its path relative to the project root.
    #[must_use]
    pub const fn with_relative_path(mut self, relative_path: &'a str) -> Self {
        self.relative_path = Some(relative_path);
        self
    }

    /// The same input with another file kind.
    #[must_use]
    pub const fn with_kind(mut self, kind: Kind) -> Self {
        self.kind = kind;
        self
    }

    /// The same input with another byte order mark mode.
    #[must_use]
    pub const fn with_bom(mut self, bom: BomMode) -> Self {
        self.bom = bom;
        self
    }

    /// The same input with other file text, for a re-lint after an edit.
    #[must_use]
    pub const fn with_source(mut self, source: &'a str) -> Self {
        self.source = source;
        self
    }

    /// The same input with another path.
    #[must_use]
    pub const fn with_path(mut self, path: &'a str) -> Self {
        self.path = path;
        self
    }

    /// A Markdown file read from disk.
    #[must_use]
    pub const fn markdown(path: &'a str, source: &'a str) -> Self {
        Self::new(path, source)
    }

    /// An MDX file read from disk.
    #[must_use]
    pub const fn mdx(path: &'a str, source: &'a str) -> Self {
        Self {
            kind: Kind::Mdx,
            ..Self::markdown(path, source)
        }
    }

    /// An RST file read from disk.
    #[must_use]
    pub const fn rst(path: &'a str, source: &'a str) -> Self {
        Self {
            kind: Kind::Rst,
            ..Self::markdown(path, source)
        }
    }

    /// A standalone HTML file read from disk.
    ///
    /// The visible text of each source line is one paragraph, whatever elements it comes
    /// from, so a sentence never runs over a line end. The text of all the elements on one line
    /// joins, and a tag or comment between two words adds a space that maps to no source
    /// bytes. `<pre>` is a code block, and inline `<code>`, `<kbd>` and `<samp>` are code
    /// spans that add no words. `<script>`, `<style>`, `<noscript>`, `<template>`, `<head>`
    /// and `<title>` give no prose. A decoded entity maps to the whole entity. Front matter
    /// is not read.
    #[must_use]
    pub const fn html(path: &'a str, source: &'a str) -> Self {
        Self {
            kind: Kind::Html,
            ..Self::markdown(path, source)
        }
    }

    /// A source file read from disk, linted in code-comment mode.
    ///
    /// Only the prose of the comments is read, and a finding points at its exact bytes in
    /// `source`. As in 2.x `--mode code-comments`:
    ///
    /// - The tokens, pattern, substitution and term-casing rules run, and the capitalization
    ///   rules the engine runs. A comment is the unit for every one of them, whatever the `scope` of
    ///   the rule, and its text carries the context `code-comment`.
    /// - Every other active rule is listed in one `info` notice, `comment-rules-not-run`,
    ///   with their ids in `data.rules`. The run stays complete. A rule the user enabled by name
    ///   goes into a `warning` notice, `comment-rule-named-not-run`, and the run is incomplete.
    /// - An inline directive in a comment covers the comment block it starts or precedes. A
    ///   directive indented as a Markdown code example is an example and does nothing.
    ///
    /// A docstring is read: a Python string that opens a module, class or function body, an
    /// Elixir `@moduledoc`, `@doc` or `@typedoc` string, and a Julia string right before a
    /// definition. Other strings are code. See [`slopvac_comments`] for what a comment is, and
    /// [`EngineError::Comments`] for the work limits.
    #[must_use]
    pub const fn comments(path: &'a str, source: &'a str, language: Language) -> Self {
        Self {
            kind: Kind::Comments(language),
            ..Self::markdown(path, source)
        }
    }

    /// A diagram file read from disk.
    #[must_use]
    pub const fn diagram(path: &'a str, source: &'a str, format: DiagramFormat) -> Self {
        Self {
            kind: Kind::Diagram(format),
            ..Self::markdown(path, source)
        }
    }
}

/// Why a document could not be linted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum EngineError {
    /// The document did not parse.
    #[error(transparent)]
    Parse(#[from] ParseError),
    /// A pattern failed while matching, for example on a match limit.
    #[error(transparent)]
    Text(#[from] TextError),
    /// A rule's pattern failed while matching, for example on a match limit. The text names the
    /// rule by its qualified id and gives the reason, never the pattern or the document text.
    #[error("{}", crate::messages::rule_match(.rule, .source))]
    RuleMatch {
        /// The qualified id of the rule that was matching.
        rule: RuleId,
        /// The failure.
        source: TextError,
    },
    /// A context tagger failed. The text is raw: it can hold a pattern, an id or a path, so
    /// `Display` escapes it and a caller that builds its own output escapes it once there.
    #[error("{}", crate::messages::context(&slopvac_sanitize::line(.0)))]
    Context(String),
    /// A computed position was not valid for the file.
    #[error(transparent)]
    Position(#[from] PositionError),
    /// A diagram checker returned a range that is reversed or outside the file and the
    /// prose it was given.
    #[error("{}", crate::messages::bad_range(.0))]
    BadRange(String),
    /// Context lookups looked at more tags than the document allows, so the findings that
    /// depend on them cannot be trusted and the document is not checked. A plugin that puts many
    /// kinds of tag on one table cell, with rules that match across the cell's lines, causes
    /// it.
    #[error("{}", crate::messages::EngineText::TagLookupBudget { limit: *.limit })]
    TagLookupBudget {
        /// The looks the document was allowed.
        limit: usize,
    },
    /// The document holds more context tags than its size allows, so no index was built and
    /// the document is not checked. A very large document of very short sentences causes it.
    #[error("{}", crate::messages::EngineText::TagBuildBudget { limit: *.limit })]
    TagBuildBudget {
        /// The tags the document was allowed.
        limit: usize,
    },
    /// The terms files of the engine hold more patterns than
    /// [`MAX_GROUP_TERM_PATTERNS`](crate::MAX_GROUP_TERM_PATTERNS), so the engine is not built.
    /// It names the first pattern past the count by its place among the engine's patterns,
    /// one-based; that pattern and the later ones are not compiled.
    #[error("{}", crate::messages::EngineText::TermPatternCount { limit: *.limit, pattern: *.pattern })]
    TermPatternCount {
        /// The patterns the engine may hold.
        limit: usize,
        /// The place of the first pattern past the count, one-based.
        pattern: usize,
    },
    /// The compiled terms patterns of the engine would take more bytes than their budget, so the
    /// engine is not built. It names the first pattern past the budget by its place among the
    /// engine's patterns, one-based; that pattern is not kept and no later one compiles.
    #[error("{}", crate::messages::EngineText::TermPatternBytes { limit: *.limit, pattern: *.pattern })]
    TermPatternBytes {
        /// The compiled bytes the patterns were allowed.
        limit: usize,
        /// The place of the first pattern past the budget, one-based.
        pattern: usize,
    },
    /// A terms pattern failed while matching, for example at the match limit, so the lexical
    /// exemptions of the text are unknown and the document is not checked. It names the pattern
    /// by its terms file and its place there, never by its text.
    #[error("{}", crate::messages::term_pattern_match(.place, .source))]
    TermPatternMatch {
        /// Where the pattern comes from.
        place: crate::TermPatternPlace,
        /// The failure.
        source: TextError,
    },
    /// The terms patterns matched the document more often than its budget allows, so its
    /// lexical exemptions are unknown and the document is not checked. Many patterns that each
    /// match one character cause it.
    #[error("{}", crate::messages::EngineText::TermPatternBudget { limit: *.limit })]
    TermPatternBudget {
        /// The matches the document was allowed.
        limit: usize,
    },
    /// A terms pattern's search spent the work budget that the terms patterns share on the
    /// document, so its lexical exemptions are unknown and the document is not checked. It names
    /// the pattern whose search spent the last unit by its terms file and its place there. A
    /// pattern whose backtracking grows fast with the text causes it
    /// ([`work_budget`](crate::term_pattern_work_budget)).
    #[error("{}", crate::messages::term_pattern_work(.place, *.limit))]
    TermPatternWorkBudget {
        /// Where the pattern comes from.
        place: crate::TermPatternPlace,
        /// The work units the searches of the document were allowed.
        limit: u64,
    },
    /// The document holds more sentences than its size allows, so it was not split and the
    /// document is not checked. A very large document of very short sentences causes it.
    #[error("{}", crate::messages::EngineText::SentenceBudget { limit: *.limit })]
    SentenceBudget {
        /// The sentences the document was allowed.
        limit: usize,
    },
    /// The document holds more table cells than its size allows, so no cell record was
    /// built and the document is not checked. A table of very short cells causes it.
    #[error("{}", crate::messages::EngineText::CellBudget { limit: *.limit })]
    CellBudget {
        /// The table cells the document was allowed.
        limit: usize,
    },
    /// A terms file could not be read or is not valid.
    #[error("{}", crate::messages::terms(.0))]
    Terms(String),
    /// The comments of a source file could not be extracted within the work limits of
    /// `slopvac-comments`, so the file is incomplete. The source is the extraction error.
    #[error("{}", crate::messages::comments(.0))]
    Comments(#[source] slopvac_comments::ExtractError),
    /// A binary input that the engine does not lint. `format` is the format id the file was
    /// detected as, such as `docx`, `epub` or `pdf`, for a format no extractor of this engine
    /// reads or one slopvac does not read at all: the host reports `input-unsupported` with
    /// `data.format` (plugin-protocol.md section 5.5.1). `None` means the name is in no row of
    /// the format table, so the file is not a binary input and the text pipeline decides.
    #[error("{}", crate::messages::binary_unsupported(*.format))]
    Unsupported {
        /// The detected format id, or `None` for a name that gives no binary format.
        format: Option<&'static str>,
    },
    /// The host resolved a binary format to an extractor that does not list the format, so
    /// the engine installed nothing (plugin-protocol.md section 5.5.1).
    #[error("{}", crate::messages::binary_resolved_not_read(.format))]
    ResolvedExtractorNotRead {
        /// The resolved format id.
        format: &'static str,
    },
    /// A value the engine built broke a model invariant. This is a bug.
    #[error("{}", crate::messages::internal(.0))]
    Internal(String),
    /// A rule's pattern does not compile with the settings' `terms.allow` words behind its
    /// `allowed-words` placeholder, for example because the words make it longer than the PCRE2
    /// pattern cap, so the document is not checked. It names the rule and the reason, never the
    /// pattern or the words.
    #[error("{}", crate::messages::EngineText::AllowedWordsCompile {
        rule: ToString::to_string(.rule),
        reason: ToString::to_string(.reason),
    })]
    AllowedWordsCompile {
        /// The rule whose pattern does not compile.
        rule: RuleId,
        /// Why it does not compile, such as a length over the pattern cap.
        reason: String,
    },
    /// A span the engine built from its own read was reversed. This is a bug, and the span
    /// error stays the source.
    #[error("{}", crate::messages::internal(.0))]
    Span(#[from] SpanError),
    /// A finding the engine built broke a model invariant. This is a bug, and the finding
    /// error stays the source.
    #[error("{}", crate::messages::internal(.0))]
    Finding(#[from] FindingError),
}

/// A rule that runs.
struct Active {
    pub(crate) set: usize,
    pub(crate) category: usize,
    pub(crate) rule: usize,
    severity: Severity,
    replacements: LazyReplacements,
    /// The rule's pattern compiled with the settings' allowed words, when its `allowed-words`
    /// placeholder takes them (rules.md, "PCRE2 patterns"). The loaded matcher holds `(?!)` there.
    words: Option<slopvac_rules::LexicalMatcher>,
    /// Why the pattern does not compile with the settings' allowed words. Each document that the
    /// rule applies to is then refused with [`EngineError::AllowedWordsCompile`].
    words_refused: Option<String>,
}

impl Active {
    fn new(set: usize, category: usize, rule: usize, severity: Severity) -> Self {
        Self {
            set,
            category,
            rule,
            severity,
            replacements: LazyReplacements::default(),
            words: None,
            words_refused: None,
        }
    }

    /// Refuse the document when the rule's pattern, `loaded`, does not compile with the
    /// settings' allowed words.
    fn check_words(&self, loaded: &slopvac_rules::LoadedRule) -> Result<(), EngineError> {
        if let Some(reason) = &self.words_refused {
            return Err(EngineError::AllowedWordsCompile {
                rule: loaded.id().clone(),
                reason: reason.clone(),
            });
        }
        Ok(())
    }

    /// Byte ranges of every match of `loaded`, this rule as the set holds it, in `text`: through
    /// the pattern with the settings' allowed words when the rule has one.
    fn find_all(
        &self,
        loaded: &slopvac_rules::LoadedRule,
        text: &str,
    ) -> Result<Vec<Range<usize>>, TextError> {
        self.words
            .as_ref()
            .map_or_else(|| loaded.find_all(text), |words| words.find_all(text))
    }

    /// Every match of `loaded`, a pattern rule with a `pos` list, in `text`, with the range of
    /// each entry's group: through the pattern with the settings' allowed words when the rule
    /// has one.
    fn find_pos_candidates(
        &self,
        loaded: &slopvac_rules::LoadedRule,
        text: &str,
    ) -> Result<Vec<slopvac_rules::PosCandidate>, TextError> {
        self.words.as_ref().map_or_else(
            || loaded.find_pos_candidates(text),
            |words| loaded.find_pos_candidates_with(words, text),
        )
    }
}

/// A diagram rule that runs.
struct ActiveDiagram {
    severity: Severity,
    /// Where the loaded rule is, as set, category and rule. A rule of a custom checker has no
    /// loaded rule.
    at: Option<(usize, usize, usize)>,
}

/// An active rule of a kind, style or metric the engine does not run.
struct NotRun {
    kind: &'static str,
    /// The qualified id of the rule.
    id: RuleId,
    /// The genres the rule is limited to, if any.
    genres: Option<Vec<GenreId>>,
}

impl NotRun {
    fn of(kind: &'static str, id: &RuleId, rule: &slopvac_rules::Rule) -> Self {
        Self {
            kind,
            id: id.clone(),
            genres: rule
                .applies_to
                .as_ref()
                .and_then(|a| a.genres.as_ref())
                .map(|g| g.iter().cloned().collect()),
        }
    }
}

/// Where a rule id points.
enum Catalog {
    Loaded(usize),
    Diagram,
}

/// The engine.
pub struct Engine {
    pub(crate) sets: Vec<Arc<RuleSet>>,
    /// The blocklist the vocabulary rules enforce, kept to rebuild a restricted engine.
    pub(crate) blocklist: Blocklist,
    pub(crate) settings: Settings,
    detectors: Detectors,
    tagger: Arc<TagRegistry>,
    /// The genres a document is matched to, when the settings ask for per-document genres.
    genres: Option<Arc<GenreRegistry>>,
    /// The contexts the run's genre declares, when documents do not choose their own genre.
    run_declared: Option<DeclaredContextTagger>,
    /// The diagram checkers, each with the ids of the rules it reports.
    checkers: Vec<(Box<dyn DiagramChecker>, Vec<RuleId>)>,
    /// Lexical rules that run.
    active: Vec<Active>,
    /// Vocabulary rules that run. They share one sweep over the word blocklist.
    vocabulary_rules: Vec<Active>,
    /// The blocklist sweep and the notices about it.
    vocabulary: Vocabulary,
    /// Term-casing rules that run.
    casing_rules: Vec<Active>,
    /// The terms the casing rules enforce. Their occurrences also exempt lexical matches.
    pub(crate) terms: TermSet,
    /// The `patterns` of the terms files. Their matches also exempt lexical matches.
    pub(crate) term_patterns: crate::term_patterns::TermPatterns,
    /// The project, plugin and style term spellings that exempt nothing, trimmed and sorted.
    refused_terms: BTreeSet<String>,
    /// Metric rules that run.
    metrics: Vec<Active>,
    /// Structure rules that run, with their checks.
    structure: Vec<(Active, Check)>,
    /// Diagram rules that run, by id.
    diagram_rules: HashMap<RuleId, ActiveDiagram>,
    /// The rules that run a signal of `slopvac-diagrams`.
    signal_rules: Vec<(Signal, DiagramRule)>,
    /// Every known rule id.
    catalog: HashMap<String, Catalog>,
    /// Ids of rules that run, including the ones that produce no finding here.
    pub(crate) running: HashSet<String>,
    /// Active rules the engine cannot run. Each document is told about those that apply to it.
    not_run: Vec<NotRun>,
    categories: std::collections::BTreeMap<CategoryName, CategoryInfo>,
    /// The categories with no active rule after resolution, each with the weight it would
    /// carry: they weigh 0 in the score. A diagram checker's active rule restores its weight.
    idle: std::collections::BTreeMap<CategoryName, f64>,
    /// How RST files are read, and the adapter built from it. The adapter finds its
    /// interpreter on the first file.
    rst_options: RstOptions,
    rst: RstAdapter,
    /// The binary extractors, at most one per format.
    pub(crate) binary: crate::binary::Extractors,
    /// The tagger hooks of code plugins, in config order.
    code_taggers: Vec<Arc<dyn crate::hooks::CodeTagger>>,
    /// The scorer hooks of code plugins, in config order.
    pub(crate) code_scorers: Vec<Arc<dyn crate::hooks::CodeScorer>>,
}

/// Whether the engine matches rules of this kind in the text of a unit.
fn runs_lexically(kind: MatchKind, m: &Match) -> bool {
    match kind {
        MatchKind::Tokens | MatchKind::Pattern | MatchKind::Substitution => true,
        MatchKind::Capitalization => {
            matches!(m, Match::Capitalization(c) if capitalization::runs(c.style))
        }
        _ => false,
    }
}

pub use crate::messages::extract_code;

/// A linted document and its run-level notices, or why the input could not be linted.
pub type LintOutcome = Result<(Document, Vec<Notice>), EngineError>;

/// The `data.kind` of an `extract-unsupported` notice: the format of the diagram that was
/// not read.
const fn format_name(format: DiagramFormat) -> &'static str {
    match format {
        DiagramFormat::Mermaid => "mermaid",
        DiagramFormat::PlantUml => "plantuml",
        DiagramFormat::Excalidraw => "excalidraw",
        DiagramFormat::Drawio => "drawio",
        DiagramFormat::DrawioSvg => "drawio-svg",
        DiagramFormat::DrawioPng => "drawio-png",
        DiagramFormat::ExcalidrawPng => "excalidraw-png",
        DiagramFormat::PlantUmlPng => "plantuml-png",
    }
}

/// What the diagram pass found in one input.
#[derive(Default)]
struct DiagramResult {
    findings: Vec<Finding>,
    /// Warnings for diagrams that were malformed, over a limit or read by no rule.
    unchecked: Vec<Notice>,
    /// Info notices for diagrams of an unsupported type.
    notices: Vec<Notice>,
    /// The diagrams extracted in full.
    read: usize,
    /// The diagrams handed to the checkers, extracted in full or not.
    dispatched: usize,
}

/// Term occurrences sorted by start, with the largest end of each prefix, so whether a range
/// lies wholly inside one of them takes a binary search. Overlapping occurrences stay apart:
/// merging them would exempt a range that no single occurrence holds.
struct TermIndex {
    starts: Vec<usize>,
    max_ends: Vec<usize>,
    /// The scan of a terms pattern that did not complete: a match error, the work budget or
    /// the span budget.
    failed: Option<crate::term_patterns::ScanError>,
}

impl TermIndex {
    /// Whether the scan that built the index completed. A pattern that failed to match, as at
    /// a match limit, that spent the work budget or that passed the span budget leaves
    /// exemptions unknown, so the caller must not read the index. `patterns` name the pattern.
    fn complete(&self, patterns: &crate::term_patterns::TermPatterns) -> Result<(), EngineError> {
        use crate::term_patterns::ScanError;
        match &self.failed {
            None => Ok(()),
            Some(ScanError::Match { pattern, source }) => Err(EngineError::TermPatternMatch {
                place: patterns.place(*pattern),
                source: source.clone(),
            }),
            Some(ScanError::Spans(limit)) => Err(EngineError::TermPatternBudget { limit: *limit }),
            Some(ScanError::Work { pattern, limit }) => Err(EngineError::TermPatternWorkBudget {
                place: patterns.place(*pattern),
                limit: *limit,
            }),
        }
    }

    fn new(mut spans: Vec<Range<usize>>) -> Self {
        spans.sort_unstable_by_key(|r| r.start);
        let max_ends = spans
            .iter()
            .scan(0, |max, r| {
                *max = r.end.max(*max);
                Some(*max)
            })
            .collect();
        Self {
            starts: spans.iter().map(|r| r.start).collect(),
            max_ends,
            failed: None,
        }
    }

    /// Whether `range` lies wholly inside one occurrence, so a declared term exempts the
    /// match. Of the occurrences that start at or before `range`, the one that ends last holds
    /// it if any does.
    fn holds(&self, range: &Range<usize>) -> bool {
        let before = self.starts.partition_point(|&start| {
            count_term_probe();
            start <= range.start
        });
        before > 0 && self.max_ends[before - 1] >= range.end
    }
}

#[cfg(feature = "test-counters")]
thread_local! {
    /// Term occurrences compared on this thread to decide whether a match is exempt.
    static TERM_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The engine error for a refused pattern of the terms file shown as `shown`.
fn term_pattern_refusal(shown: &str, refusal: crate::TermPatternRefusal) -> EngineError {
    match refusal {
        crate::TermPatternRefusal::Pattern { entry, problem } => EngineError::Terms(
            slopvac_terms::TermsError::pattern(shown, entry, problem).to_string(),
        ),
        crate::TermPatternRefusal::Count { limit, pattern } => {
            EngineError::TermPatternCount { limit, pattern }
        }
        crate::TermPatternRefusal::Bytes { limit, pattern } => {
            EngineError::TermPatternBytes { limit, pattern }
        }
    }
}

/// The term occurrences compared so far on this thread to decide whether a lexical match lies
/// inside a declared term. A test that lints many matches, each inside a term, and reads the
/// difference shows whether the lookup grows with the matches or with their square.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn term_probes() -> usize {
    TERM_PROBES.get()
}

#[cfg(feature = "test-counters")]
fn count_term_probe() {
    TERM_PROBES.set(TERM_PROBES.get() + 1);
}

#[cfg(not(feature = "test-counters"))]
const fn count_term_probe() {}

/// The notice for rules that code-comment mode cannot run, with their ids in `data.rules`.
fn comment_not_run(level: NoticeLevel, ids: &[&str], named: bool) -> Notice {
    let (count, rules) = (ids.len(), ids.join(", "));
    let ids = ids.iter().copied();
    if named {
        notice_with_data(
            level,
            &EngineNotice::CommentRuleNamed { count, rules },
            NoticeData::comment_rule_named_not_run(ids),
        )
    } else {
        notice_with_data(
            level,
            &EngineNotice::CommentRules { count, rules },
            NoticeData::comment_rules_not_run(ids),
        )
    }
}

/// The `unrun` key of metric rules.
const METRIC: &str = "metric";

/// Whether a document of `input` never reaches the checkers of rule kind `rule_kind`, so a
/// rule of that kind is not applicable to it.
///
/// Metric dispatch and the not-run notices both ask this, so a kind that dispatch skips on a
/// standalone diagram cannot also warn that it did not run. A kind that is not listed may have
/// a diagram checker, so its not-run warning stays.
fn skips_rule_kind(input: Kind, rule_kind: &str) -> bool {
    matches!(input, Kind::Diagram(_)) && matches!(rule_kind, METRIC | CAPITALIZATION)
}

/// The `unrun` key of capitalization rules in a style the engine does not run.
const CAPITALIZATION: &str = "capitalization";

fn not_run_notice(kind: &str, rules: &[&RuleId]) -> Notice {
    let count = rules.len();
    let mut ids: Vec<&str> = rules.iter().map(|id| id.as_str()).collect();
    ids.sort_unstable();
    // A rule that should have run and did not makes the run incomplete, so the level is a
    // warning. A style that cannot run would otherwise pass in silence.
    if kind == CAPITALIZATION {
        notice_with_data(
            NoticeLevel::Warning,
            &EngineNotice::RuleStyle {
                count,
                kind: kind.into(),
            },
            NoticeData::rule_style_not_implemented(ids),
        )
    } else {
        notice_with_data(
            NoticeLevel::Warning,
            &EngineNotice::RuleKind {
                count,
                kind: kind.into(),
            },
            NoticeData::rule_kind_not_implemented(ids),
        )
    }
}

fn level_of(settings: &Settings, id: &RuleId, category: &CategoryName, shipped: Severity) -> Level {
    settings
        .rule_levels
        .get(id)
        .copied()
        .or_else(|| settings.categories.get(category).and_then(|d| d.level))
        // The genre chain and the rule definition are the levels the profile shifts. A rule of
        // a category that ships off stays off: only a rule or category level turns it on, and a
        // genre level does not (slopvac-8l4.12.121 tracks genre opt-in).
        .unwrap_or_else(|| {
            if settings.off_by_default.contains(category) {
                return Level::Off;
            }
            settings
                .genre_levels
                .get(id)
                .copied()
                .unwrap_or(Level::On(shipped))
                .shifted(settings.severity_shift)
        })
}

#[expect(
    clippy::expect_used,
    reason = "EngineNotice is a private derived catalog with validated codes and bundled nonempty summaries"
)]
pub(crate) fn notice(level: NoticeLevel, message: &EngineNotice) -> Notice {
    let message = slopvac_model::NoticeMessage::try_from_catalog(message)
        .expect("the private engine catalog supplies valid notice messages");
    Notice::from_catalog(level, message)
}

/// The counts a document report holds.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Counts {
    pub(crate) words: usize,
    pub(crate) sentences: usize,
    pub(crate) paragraphs: usize,
    /// The Unicode em and en dashes in the source, when the document's text is at hand.
    pub(crate) unicode_dashes: Option<usize>,
}

/// The result of one lint run, as [`Engine::lint_outcome`] returns it.
pub(crate) struct Linted<'a> {
    /// The report of the document.
    pub(crate) document: Document,
    /// The run-level notices, as [`Engine::lint_with_notices`] returns them.
    pub(crate) notices: Vec<Notice>,
    /// How many diagrams of the input the diagram pass read in full, so a caller can tell a
    /// diagram rule that ran on labels from one that met only unsupported or broken diagrams.
    pub(crate) diagrams_read: usize,
    /// How many fenced blocks of a recognized diagram language the diagram pass handed to its
    /// checkers, read in full or not. A check of the prose beside a fence runs on each one.
    pub(crate) diagrams_dispatched: usize,
    /// How many reported findings had a fix that the run dropped, because the input is a
    /// standalone HTML file. A fix run reports `fix-html-unavailable` when this is not zero.
    /// A fix dropped because its text is unsafe does not count: no file kind would carry it.
    pub(crate) withheld_fixes: usize,
    /// How many reported findings in a source file had a comment fix that the run dropped
    /// because it could not show that the fix keeps the code as it was. A fix run reports
    /// `fix-comment-unverified` when this, or the count of its own fix pass, is not zero.
    pub(crate) unverified_fixes: usize,
    /// The line index of the source the run built, so a caller that maps a line back to an
    /// offset does not scan the source again.
    pub(crate) lines: Lines<'a>,
}

/// Drop the fix of every finding that must not carry one, and return how many fixes it
/// dropped because the input is a standalone HTML file, and how many comment fixes it dropped
/// because it could not check them.
///
/// Three rules drop a fix, and they live only here, so the fix run, every report format and
/// the language server's quick fixes all see no edit for such a finding:
///
/// - In every kind, the engine drops a fix whose final text holds a character that
///   `slopvac-sanitize` treats as unsafe, other than a newline or a tab (policies section 1.8).
/// - A standalone HTML file keeps no fix. Only the fixes that pass the first rule count, so
///   the `fix-html-unavailable` count names fixes that another file kind keeps.
/// - A source file read in code-comment mode keeps no fix in a language that is not
///   [`slopvac_comments::Language::fix_safe`]: its comment reader can take code for a comment.
///   In a language that is, a fix that a fix run would refuse on its own is dropped: one that
///   edits a link, an address, code or a comment a tool reads, or changes the file beyond
///   its comment text. That drop is silent. A fix that the run cannot check, because the
///   file does not read cleanly or the checks ran past their budget, is dropped and counted,
///   and a fix run reports `fix-comment-unverified` for it.
///
/// It runs on the findings the report keeps, after suppressions and genre settings, so the
/// count covers only findings the user sees.
///
/// # Errors
/// Returns [`EngineError::Comments`] when a limit is hit while the comments are read.
fn withhold_fixes(
    input: &Input<'_>,
    findings: &mut [Finding],
) -> Result<(usize, usize), EngineError> {
    let kind = input.kind;
    for finding in findings.iter_mut() {
        if finding
            .fix()
            .is_some_and(|fix| !crate::fix::writes_safe_text(fix))
        {
            finding.clear_fix();
        }
    }
    let unverified = match kind {
        Kind::Comments(language) => withhold_comment_fixes(input.source, language, findings)?,
        _ => 0,
    };
    if kind != Kind::Html {
        return Ok((0, unverified));
    }
    let mut withheld = 0;
    for finding in findings.iter_mut().filter(|f| f.fix().is_some()) {
        finding.clear_fix();
        withheld += 1;
    }
    Ok((withheld, unverified))
}

/// Drop the fixes of the comment findings of `source` that a fix run would refuse: every fix
/// in a language that is not [`slopvac_comments::Language::fix_safe`], and in one that is,
/// each fix that `fix_document` would refuse on its own.
fn withhold_comment_fixes(
    source: &str,
    language: slopvac_comments::Language,
    findings: &mut [Finding],
) -> Result<usize, EngineError> {
    if !language.fix_safe() {
        findings.iter_mut().for_each(Finding::clear_fix);
        return Ok(0);
    }
    crate::fix::withhold_unsafe_comment_fixes(source, language, findings)
}

/// A notice for a typed code. The code comes from `data`, which only a constructor of one
/// code builds, and the text from the catalog `message`. The two name the same code at every
/// call site, and the public-path engine tests assert the code, message and data together.
#[expect(
    clippy::expect_used,
    reason = "EngineNotice is a private derived catalog with validated codes and bundled nonempty summaries"
)]
pub(crate) fn notice_with_data(
    level: NoticeLevel,
    message: &EngineNotice,
    data: NoticeData,
) -> Notice {
    let message = slopvac_model::NoticeMessage::try_from_catalog(message)
        .expect("the private engine catalog supplies valid notice messages");
    Notice::from_catalog_data(level, message, data)
}

impl Engine {
    /// An engine for `sets` under `settings`, with the built-in taggers and detectors and
    /// no diagram checker.
    ///
    /// Rules of kinds the engine does not run yet (capitalization styles and metrics it does
    /// not measure, and structure checks it does not know) are skipped, and each document says
    /// so in an `info` notice.
    pub fn new(sets: Vec<RuleSet>, settings: Settings) -> Result<Self, EngineError> {
        Self::new_shared(sets.into_iter().map(Arc::new).collect(), settings)
    }

    /// Like [`Engine::new`], over rule sets that other engines share.
    pub fn new_shared(sets: Vec<Arc<RuleSet>>, settings: Settings) -> Result<Self, EngineError> {
        let genres =
            slopvac_context::builtin_genres().map_err(|e| EngineError::from_context(&e))?;
        let tagger =
            slopvac_context::builtin_registry().map_err(|e| EngineError::from_context(&e))?;
        Self::with_context(sets, settings, Arc::new(genres), Arc::new(tagger))
    }

    /// Like [`Engine::new_shared`], with `genres` and `tagger` in place of the built-in genres
    /// and taggers, such as the registries that hold a run's synced plugins after the core's.
    /// `genres` decides the genre levels and declared contexts of the run, or the genre of each
    /// document when the settings choose one per document. Engines that share one `tagger`
    /// tag every document alike, and engines that share one `genres` match documents alike.
    ///
    /// # Errors
    /// As [`Engine::new`], and [`EngineError::Internal`] when `genres` does not hold the genre
    /// the settings name for the run.
    pub fn with_context(
        sets: Vec<Arc<RuleSet>>,
        mut settings: Settings,
        genres: Arc<GenreRegistry>,
        tagger: Arc<TagRegistry>,
    ) -> Result<Self, EngineError> {
        // Per-document genres apply their levels to each document's findings. Otherwise the
        // run's genre sets the genre levels now. Levels the caller already filled stay.
        let (genres, run_declared) = if settings.genre_assignments.is_some() {
            (Some(genres), None)
        } else {
            settings
                .apply_genre_levels(&genres)
                .map_err(|e| EngineError::Internal(e.to_string()))?;
            let declared = declared_tagger(&genres, settings.genre.id.as_str(), None)?;
            (None, declared)
        };
        let mut engine = Self {
            sets,
            blocklist: Blocklist::default(),
            settings,
            detectors: Detectors::builtin(),
            tagger,
            genres,
            run_declared,
            checkers: Vec::new(),
            active: Vec::new(),
            vocabulary_rules: Vec::new(),
            vocabulary: Vocabulary::default(),
            casing_rules: Vec::new(),
            terms: TermSet::default(),
            term_patterns: crate::term_patterns::TermPatterns::default(),
            refused_terms: BTreeSet::new(),
            metrics: Vec::new(),
            structure: Vec::new(),
            diagram_rules: HashMap::new(),
            signal_rules: Vec::new(),
            catalog: HashMap::new(),
            running: HashSet::new(),
            not_run: Vec::new(),
            categories: std::collections::BTreeMap::new(),
            idle: std::collections::BTreeMap::new(),
            rst_options: RstOptions::from_env(),
            rst: RstAdapter::new(RstOptions::from_env()),
            binary: crate::binary::Extractors::builtin(),
            code_taggers: Vec::new(),
            code_scorers: Vec::new(),
        };
        engine.resolve();
        engine.fill_allowed_words();
        // The built-in terms also exempt their spans, so they load even when no casing rule
        // runs. They never raise a refusal notice.
        engine.terms = TermSet::builtin();
        engine.add_signal_checker();
        engine.plan_vocabulary(&Blocklist::default());
        Ok(engine)
    }

    /// Set the word blocklist that the vocabulary rules enforce. Without one, or with an
    /// empty one, they have nothing to check and each document says so in an `info` notice.
    pub fn with_blocklist(mut self, blocklist: &Blocklist) -> Result<Self, EngineError> {
        self.plan_vocabulary(blocklist);
        self.blocklist = blocklist.clone();
        Ok(self)
    }

    /// Set the terms that the term-casing rules enforce, replacing the built-in list. Build
    /// the set from the project's terms files, the built-in list or both. Words in
    /// `Settings::allowed_words` are never flagged.
    #[must_use]
    pub fn with_terms(mut self, terms: TermSet) -> Self {
        self.detectors.with_terms(&terms);
        self.terms = terms;
        self
    }

    /// Set the terms from project terms files, then the built-in list. A spelling in an
    /// earlier file wins over a later file and over the built-in list. The paths are the
    /// resolved `terms.files` of the configuration and the `terms` of the active styles. The
    /// `patterns` of every file add up, each checked and compiled once against the byte budget
    /// of [`with_term_patterns`](Self::with_term_patterns).
    ///
    /// # Errors
    /// A file cannot be read or is not a valid terms file, or one of its patterns is refused;
    /// the refusal names the file and the pattern's place in it.
    /// [`EngineError::TermPatternBytes`] when the patterns of every file together pass the byte
    /// budget. No pattern after the refused one compiles.
    pub fn with_term_files<P: AsRef<std::path::Path>>(
        self,
        files: &[P],
    ) -> Result<Self, EngineError> {
        let mut entries = Vec::new();
        let mut patterns =
            crate::CompiledTermPatterns::with_byte_budget(self.term_patterns.byte_budget());
        for path in files {
            let shown = path.as_ref().display().to_string();
            let file = slopvac_terms::TermsFile::load(path.as_ref())
                .map_err(|e| EngineError::Terms(e.to_string()))?;
            patterns
                .add_file(&shown, &file.patterns)
                .map_err(|refusal| term_pattern_refusal(&shown, refusal))?;
            entries.extend(file.terms);
        }
        Ok(self
            .with_term_entries(entries)
            .with_compiled_term_patterns(patterns))
    }

    /// Set the terms from entries the caller has already read and validated, then the
    /// built-in list. An entry that comes earlier wins over a later one and over the built-in
    /// list. No file is read, so a caller that validated its files reads each only once.
    #[must_use]
    pub fn with_term_entries(mut self, mut entries: Vec<slopvac_terms::TermEntry>) -> Self {
        self.refused_terms = entries
            .iter()
            .flat_map(|e| std::iter::once(&e.term).chain(&e.variants))
            .filter(|s| !slopvac_terms::exempts_spans(s))
            .map(|s| s.trim().to_owned())
            .collect();
        entries.extend(slopvac_terms::TermsFile::builtin().terms);
        self.terms = TermSet::new(entries);
        self.detectors.with_terms(&self.terms);
        self
    }

    /// Set the `patterns` of the terms files, whose matches exempt their span from the lexical
    /// rules as an occurrence of a term does, compiled as one file shown as `file`.
    ///
    /// The compiled patterns together may take at most
    /// [`MAX_TERM_PATTERN_BYTES`](crate::MAX_TERM_PATTERN_BYTES), or the limit of
    /// [`with_term_pattern_byte_budget`](Self::with_term_pattern_byte_budget).
    ///
    /// # Errors
    /// [`EngineError::Terms`] naming the first refused pattern by its place and problem, or
    /// [`EngineError::TermPatternBytes`] naming the first pattern past the byte budget. No
    /// pattern after it compiles.
    pub fn with_term_patterns(
        self,
        file: &str,
        patterns: &[slopvac_terms::TermPattern],
    ) -> Result<Self, EngineError> {
        let mut compiled =
            crate::CompiledTermPatterns::with_byte_budget(self.term_patterns.byte_budget());
        compiled
            .add_file(file, patterns)
            .map_err(|refusal| term_pattern_refusal(file, refusal))?;
        Ok(self.with_compiled_term_patterns(compiled))
    }

    /// Set the `patterns` of the terms files from a set the caller compiled, as
    /// [`with_term_patterns`](Self::with_term_patterns) does, under the set's own byte budget.
    #[must_use]
    pub fn with_compiled_term_patterns(mut self, patterns: crate::CompiledTermPatterns) -> Self {
        self.term_patterns = self.term_patterns.with_compiled(patterns);
        self
    }

    /// Set how many bytes the compiled terms patterns may take together, in place of
    /// [`MAX_TERM_PATTERN_BYTES`](crate::MAX_TERM_PATTERN_BYTES). It applies to the patterns
    /// that [`with_term_patterns`](Self::with_term_patterns) or
    /// [`with_term_files`](Self::with_term_files) set after it.
    #[must_use]
    pub fn with_term_pattern_byte_budget(mut self, limit: usize) -> Self {
        self.term_patterns = self.term_patterns.with_byte_budget(limit);
        self
    }

    /// Set how many work units the terms patterns may spend on one document, whatever its size,
    /// in place of [`term_pattern_work_budget`](crate::term_pattern_work_budget). A document
    /// whose patterns would spend more is not checked: its lint fails with
    /// [`EngineError::TermPatternWorkBudget`].
    #[must_use]
    pub fn with_term_pattern_work_budget(mut self, limit: u64) -> Self {
        self.term_patterns = self.term_patterns.with_work_limit(limit);
        self
    }

    /// The terms patterns of the engine with a shape whose search work can grow fast with a
    /// document, in rank order, for the `term-pattern-slow` warning. A run with several engines
    /// reports each pattern once ([`SlowTermPattern::notice`](crate::SlowTermPattern::notice)).
    #[must_use]
    pub fn slow_term_patterns(&self) -> &[crate::SlowTermPattern] {
        self.term_patterns.slow()
    }

    /// Set how many terms-pattern matches one document may hold, in place of
    /// [`MAX_TERM_PATTERN_SPANS`](crate::MAX_TERM_PATTERN_SPANS). A document whose patterns
    /// match more often is not checked: its lint fails with
    /// [`EngineError::TermPatternBudget`].
    #[must_use]
    pub fn with_term_pattern_span_budget(mut self, limit: usize) -> Self {
        self.term_patterns = self.term_patterns.with_span_budget(limit);
        self
    }

    /// The project, plugin and style term spellings that exempt no span, because each is a
    /// lowercase single word, trimmed and sorted. Built-in terms are never listed.
    #[must_use]
    pub const fn refused_terms(&self) -> &BTreeSet<String> {
        &self.refused_terms
    }

    /// The run-level notices about this engine's terms: the
    /// [`term_exemption_notice`](Self::term_exemption_notice) of its
    /// [`refused_terms`](Self::refused_terms), or none.
    #[must_use]
    pub fn term_notices(&self) -> Vec<Notice> {
        Self::term_exemption_notice(&self.refused_terms)
            .into_iter()
            .collect()
    }

    /// The one `info` `term-exemption-refused` notice that lists `refused`, or `None` when it
    /// is empty. A run with several engines joins their [`refused_terms`](Self::refused_terms)
    /// and reports this notice once.
    #[must_use]
    pub fn term_exemption_notice(refused: &BTreeSet<String>) -> Option<Notice> {
        if refused.is_empty() {
            return None;
        }
        let terms: Vec<&str> = refused.iter().map(String::as_str).collect();
        Some(notice_with_data(
            NoticeLevel::Info,
            &EngineNotice::TermExemptionRefused {
                count: terms.len(),
                terms: terms.join(", "),
            },
            NoticeData::term_exemption_refused(terms),
        ))
    }

    /// Replace the exception detectors.
    #[must_use]
    pub fn with_detectors(mut self, detectors: Detectors) -> Self {
        self.detectors = detectors;
        self
    }

    /// Replace the context taggers.
    #[must_use]
    pub fn with_taggers(mut self, tagger: TagRegistry) -> Self {
        self.tagger = Arc::new(tagger);
        self
    }

    /// Add the tagger hooks of code plugins. Each runs over every document, after the built-in
    /// and genre taggers, and its tags count against the same ceiling.
    #[must_use]
    pub fn with_code_taggers(mut self, taggers: Vec<Arc<dyn crate::hooks::CodeTagger>>) -> Self {
        self.code_taggers = taggers;
        self
    }

    /// Add the scorer hooks of code plugins, in config order. Each scores every document after
    /// its findings are final.
    #[must_use]
    pub fn with_code_scorers(mut self, scorers: Vec<Arc<dyn crate::hooks::CodeScorer>>) -> Self {
        self.code_scorers = scorers;
        self
    }

    /// Replace how RST files are read: the interpreter, the project roots it must stay
    /// out of, and the limits. The default reads `SLOPVAC_RST_CONVERTER`.
    #[must_use]
    pub fn with_rst(mut self, options: RstOptions) -> Self {
        self.rst = RstAdapter::new(options.clone());
        self.rst_options = options;
        self
    }

    /// The adapter that reads RST files.
    pub(crate) const fn rst_adapter(&self) -> &RstAdapter {
        &self.rst
    }

    /// Tell the engine where the project is: the repository and the targets of the run.
    /// An RST interpreter is never taken from inside these directories. Until they are
    /// given, no interpreter is found on `PATH` and RST files are an incomplete check.
    #[must_use]
    pub fn with_project_roots(mut self, roots: Vec<std::path::PathBuf>) -> Self {
        self.rst_options.project_roots = roots;
        self.rst = RstAdapter::new(self.rst_options.clone());
        self
    }

    /// Add a checker for diagram rules.
    #[must_use]
    pub fn with_diagram_checker(mut self, checker: Box<dyn DiagramChecker>) -> Self {
        let mut ids = Vec::new();
        for DiagramRule { id, severity } in checker.rules() {
            ids.push(id.clone());
            let category = category_of(&id);
            let key = id.as_str().to_owned();
            self.catalog.insert(key.clone(), Catalog::Diagram);
            if let Level::On(severity) = level_of(&self.settings, &id, &category, severity) {
                if let Some(weight) = self.idle.remove(&category)
                    && let Some(info) = self.categories.get_mut(&category)
                {
                    info.weight = weight;
                }
                self.running.insert(key);
                self.diagram_rules
                    .insert(id, ActiveDiagram { severity, at: None });
            }
        }
        self.checkers.push((checker, ids));
        self
    }

    /// One checker for the signal rules that run.
    fn add_signal_checker(&mut self) {
        if !self.signal_rules.is_empty() {
            let rules = std::mem::take(&mut self.signal_rules);
            let ids = rules.iter().map(|(_, rule)| rule.id.clone()).collect();
            self.checkers
                .push((Box::new(SignalChecker::from_rules(rules)), ids));
        }
    }

    /// Compile again, with the settings' allowed words, each active pattern whose
    /// `allowed-words` placeholder takes them. Each engine serves one settings group, so a
    /// document's own `terms.allow` list, from an `[[overrides]]` block or front matter, fills
    /// the placeholder for that document (config.md, section 1.2). A pattern that does not
    /// compile with them refuses each document it applies to, so the other settings groups of
    /// the run keep their results.
    fn fill_allowed_words(&mut self) {
        if self.settings.allowed_words.is_empty() {
            return;
        }
        for active in &mut self.active {
            let loaded = &self.sets[active.set].categories()[active.category].rules()[active.rule];
            match loaded.with_allowed_words(&self.settings.allowed_words) {
                Ok(words) => active.words = words,
                Err(error) => active.words_refused = Some(error.reason().to_owned()),
            }
        }
    }

    /// Decide which rules run: level, `applies_to`, and whether the engine runs the kind.
    #[allow(clippy::too_many_lines)]
    fn resolve(&mut self) {
        // A rule id defined by several sets belongs to the last one: a set added later
        // replaces the same id in an earlier set.
        let mut owner: HashMap<&RuleId, usize> = HashMap::new();
        for (s, set) in self.sets.iter().enumerate() {
            for rule in set.rules() {
                owner.insert(rule.id(), s);
            }
        }
        let mut active: HashSet<CategoryName> = HashSet::new();
        // The categories whose weight a style or config sets: an explicit weight wins over
        // inactivity, so the `core:legacy-*` styles keep the 2.x weights.
        let mut weighted: HashSet<CategoryName> = HashSet::new();
        for (s, set) in self.sets.iter().enumerate() {
            for (c, category) in set.categories().iter().enumerate() {
                let name = CategoryName::of(set.plugin(), category.id());
                let meta = self.settings.categories.get(&name);
                if meta.is_some_and(|d| d.weight.is_some()) {
                    weighted.insert(name.clone());
                }
                let info = CategoryInfo {
                    weight: match meta.and_then(|d| d.level) {
                        Some(Level::Off) => 0.0,
                        _ => meta
                            .and_then(|d| d.weight)
                            .unwrap_or(category.weight().get()),
                    },
                    budget: if meta.is_some_and(|d| d.budget_cleared) {
                        None
                    } else {
                        meta.and_then(|d| d.max_per_100_words).or_else(|| {
                            category
                                .max_per_100_words()
                                .and_then(|m| {
                                    m.iter()
                                        .find(|(p, _)| p.as_str() == self.settings.profile.as_str())
                                })
                                .map(|(_, d)| d.get())
                        })
                    },
                };
                self.categories.insert(name.clone(), info);
                for (r, loaded) in category.rules().iter().enumerate() {
                    if owner.get(loaded.id()) != Some(&s) {
                        continue;
                    }
                    let rule = loaded.rule();
                    let Level::On(severity) =
                        level_of(&self.settings, loaded.id(), &name, rule.severity)
                    else {
                        continue;
                    };
                    // Active after the style, profile and per-rule levels: `applies_to`
                    // narrows where it runs, not whether its category counts.
                    active.insert(name.clone());
                    if let Some(applies) = &rule.applies_to {
                        let mode = self.settings.mode.apply_mode();
                        if applies.modes.as_ref().is_some_and(|m| !m.contains(&mode))
                            || (self.genres.is_none()
                                && applies
                                    .genres
                                    .as_ref()
                                    .is_some_and(|g| !lists_genre(g, &self.settings.genre.id)))
                        {
                            continue;
                        }
                    }
                    self.running.insert(loaded.id().as_str().to_owned());
                    match loaded.kind() {
                        kind if runs_lexically(kind, &rule.match_) => {
                            self.active.push(Active::new(s, c, r, severity));
                        }
                        MatchKind::Judgement
                        | MatchKind::Tokens
                        | MatchKind::Pattern
                        | MatchKind::Substitution => {}
                        MatchKind::Metric => {
                            let supported = matches!(
                                &rule.match_,
                                Match::Metric(m) if metrics::supported(m.metric.as_str())
                            );
                            if supported {
                                self.metrics.push(Active::new(s, c, r, severity));
                            } else {
                                self.not_run.push(NotRun::of(METRIC, loaded.id(), rule));
                            }
                        }
                        MatchKind::Structure => {
                            if let Some(signal) = signal_of_rule(loaded) {
                                let id = loaded.id().clone();
                                let rule = DiagramRule {
                                    id: id.clone(),
                                    severity,
                                };
                                let at = Some((s, c, r));
                                self.diagram_rules
                                    .insert(id, ActiveDiagram { severity, at });
                                self.signal_rules.push((signal, rule));
                            } else {
                                let check = match &rule.match_ {
                                    Match::Structure(m) => Check::named(m.check.as_str()),
                                    _ => None,
                                };
                                if let Some(check) = check {
                                    self.structure.push((Active::new(s, c, r, severity), check));
                                } else {
                                    self.not_run
                                        .push(NotRun::of("structure", loaded.id(), rule));
                                }
                            }
                        }
                        MatchKind::Vocabulary => {
                            let casing =
                                matches!(&rule.match_, Match::Vocabulary(v) if terms::is_casing(v));
                            let list = if casing {
                                &mut self.casing_rules
                            } else {
                                &mut self.vocabulary_rules
                            };
                            list.push(Active::new(s, c, r, severity));
                        }
                        MatchKind::Capitalization => {
                            self.not_run
                                .push(NotRun::of(CAPITALIZATION, loaded.id(), rule));
                        }
                    }
                }
            }
        }
        self.weigh_idle_categories(&active, &weighted);
        for (s, set) in self.sets.iter().enumerate() {
            for rule in set.rules() {
                self.catalog
                    .insert(rule.id().as_str().to_owned(), Catalog::Loaded(s));
            }
        }
    }

    /// Give each category with no rule in `active` weight 0, unless it is in `weighted`.
    ///
    /// A category with no active rule counts for nothing in the score, as an off category
    /// does: it would lift every score through the denominator (docs/contract/config.md,
    /// section 1.2). This holds for core and plugin categories alike, the generated spelling
    /// rule's category included. A weight that a style or config sets explicitly stands.
    fn weigh_idle_categories(
        &mut self,
        active: &HashSet<CategoryName>,
        weighted: &HashSet<CategoryName>,
    ) {
        for (name, info) in &mut self.categories {
            if !active.contains(name) && !weighted.contains(name) && info.weight > 0.0 {
                self.idle.insert(name.clone(), info.weight);
                info.weight = 0.0;
            }
        }
    }

    /// Why the engine does not execute `rule`, or `None` when it does.
    ///
    /// A rule that is switched off, limited by `applies_to` to another genre or mode, of a
    /// kind the engine does not implement, or of a capitalization style or metric it does
    /// not run is not executed. A vocabulary rule runs only with a blocklist it can use. A
    /// diagram rule runs in the diagram dispatch, on each diagram of a document.
    #[must_use]
    pub fn unexecuted(&self, rule: &LoadedRule) -> Option<&'static str> {
        let id = rule.id();
        let at = |a: &&crate::lint::Active| {
            self.sets[a.set].categories()[a.category].rules()[a.rule].id() == id
        };
        if !self.running.contains(id.as_str()) {
            return Some(crate::messages::EnginePhrase::RuleInactive.as_static());
        }
        let owns =
            |plan: &vocabulary::Plan| plan.owner.is_some_and(|i| at(&&self.vocabulary_rules[i]));
        let executes = self.active.iter().any(|a| at(&a))
            || self.structure.iter().any(|(a, _)| at(&a))
            || self.metrics.iter().any(|a| at(&a))
            || self.casing_rules.iter().any(|a| at(&a))
            || self.diagram_rules.contains_key(id)
            || self.vocabulary.plans().any(owns);
        if executes {
            None
        } else if rule.kind() == MatchKind::Vocabulary {
            Some(crate::messages::EnginePhrase::RuleNeedsBlocklist.as_static())
        } else {
            Some(crate::messages::EnginePhrase::RuleNotRun.as_static())
        }
    }

    /// Whether `id` is a rule of the diagram dispatch.
    pub(crate) fn runs_diagram_rule(&self, id: &RuleId) -> bool {
        self.diagram_rules.contains_key(id)
    }

    /// The rules that code-comment mode runs: the lexical and term-casing rules.
    fn comment_rules(&self) -> impl Iterator<Item = &RuleId> {
        self.active
            .iter()
            .chain(&self.casing_rules)
            .map(|a| self.sets[a.set].categories()[a.category].rules()[a.rule].id())
    }

    /// Whether code-comment mode runs `id`.
    pub(crate) fn runs_on_comments(&self, id: &RuleId) -> bool {
        self.comment_rules().any(|rule| rule == id)
    }

    /// The loaded rule for a qualified id.
    fn loaded(&self, id: &str) -> Option<&LoadedRule> {
        let Catalog::Loaded(set) = self.catalog.get(id)? else {
            return None;
        };
        let rule_id = RuleId::new(id).ok()?;
        self.sets[*set].get(&rule_id)
    }

    /// Lint many inputs in parallel. Results keep the order of `inputs`.
    #[must_use]
    pub fn lint_all(&self, inputs: &[Input<'_>]) -> Vec<Result<Document, EngineError>> {
        inputs.par_iter().map(|input| self.lint(input)).collect()
    }

    /// Like [`Engine::lint_all`], with the run-level notices of each input as
    /// [`Engine::lint_with_notices`] returns them.
    #[must_use]
    pub fn lint_all_with_notices(&self, inputs: &[Input<'_>]) -> Vec<LintOutcome> {
        inputs
            .par_iter()
            .map(|input| self.lint_with_notices(input))
            .collect()
    }

    /// Read `input` once, with this engine's own RST adapter, so that [`Engine::lint`] over the
    /// result sees what a lint without it would.
    ///
    /// # Errors
    /// The parse errors that [`Engine::lint`] reports for the same input.
    pub fn preparse(&self, input: &Input<'_>) -> Result<Preparsed, EngineError> {
        Preparsed::read(input, &self.rst)
    }

    /// [`Engine::preparse`] for each of `inputs`, in parallel.
    #[must_use]
    pub fn preparse_all(&self, inputs: &[Input<'_>]) -> Vec<Result<Preparsed, EngineError>> {
        inputs
            .par_iter()
            .map(|input| self.preparse(input))
            .collect()
    }

    /// The genre that [`Engine::detect_genre`] chooses for `input`, as the genre registry
    /// reports it: with the score of every genre, for `slopvac genre`. `None` when the engine
    /// chooses no genre per document (the input carries its genre, the settings carry no
    /// assignments, or the document is a diagram).
    ///
    /// # Errors
    /// As [`Engine::detect_genre`].
    pub fn explain_genre(
        &self,
        input: &Input<'_>,
        pre: &Preparsed,
    ) -> Result<Option<slopvac_context::GenreResult>, EngineError> {
        pre.check(input)?;
        let (None, Some(registry), Some(assignments), false) = (
            input.genre,
            &self.genres,
            &self.settings.genre_assignments,
            matches!(input.kind, Kind::Diagram(_)),
        ) else {
            return Ok(None);
        };
        let (front_matter, prepared) = genre_read(input, pre)?;
        resolve_genre(
            registry,
            assignments,
            input,
            &pre.parsed,
            &prepared,
            front_matter.as_ref(),
        )
        .map(Some)
    }

    /// The genre of `input` as this engine chooses it for the document: what the document
    /// declares, then a `[[genres]]` block, then detection, over this engine's own genres. An
    /// engine whose settings carry no per-document assignments uses the genre of its settings.
    /// A diagram has none.
    ///
    /// # Errors
    /// [`EngineError`] when `pre` was read from another input or the choice fails.
    pub fn detect_genre(
        &self,
        input: &Input<'_>,
        pre: &Preparsed,
    ) -> Result<Option<GenreResult>, EngineError> {
        pre.check(input)?;
        if matches!(input.kind, Kind::Diagram(_)) {
            return Ok(None);
        }
        let (front_matter, prepared) = genre_read(input, pre)?;
        self.genre_of(input, &pre.parsed, &prepared, front_matter.as_ref())
            .map(|(genre, _)| Some(genre))
    }

    /// The genre `input` gets, as [`Engine::lint`] chooses it, with the assignment's genre when
    /// front matter chose another. It reads the text only when the settings choose a genre per
    /// document.
    pub(crate) fn choose_genre(&self, input: &Input<'_>) -> Result<ChosenGenre, EngineError> {
        if self.genres.is_none() || self.settings.genre_assignments.is_none() {
            return Ok((self.settings.genre.clone(), None));
        }
        let pre = Preparsed::read(input, &self.rst)?;
        let front_matter = pre.front_matter(input.source);
        let prepared = Prepared::new(input.source, &pre.parsed)?;
        self.genre_of(input, &pre.parsed, &prepared, front_matter.as_ref())
    }

    /// Use `registry` for the genres of documents, such as one that holds the genres of
    /// plugins. Call it right after [`Engine::new`], and only for settings that choose a genre
    /// per document (`genre_assignments` set).
    ///
    /// # Errors
    /// [`EngineError::Internal`] when the settings choose one genre for the run.
    pub fn with_genres(mut self, registry: GenreRegistry) -> Result<Self, EngineError> {
        if self.settings.genre_assignments.is_none() {
            return Err(EngineError::Internal(
                crate::messages::EnginePhrase::GenresNeedAssignments.text(),
            ));
        }
        self.genres = Some(Arc::new(registry));
        Ok(self)
    }

    /// Lint one input.
    pub fn lint(&self, input: &Input<'_>) -> Result<Document, EngineError> {
        self.lint_with_notices(input).map(|(document, _)| document)
    }

    /// Lint one input and also return its run-level notices.
    ///
    /// A finding in a standalone HTML file carries no fix. A finding whose replacement holds a
    /// character that `slopvac-sanitize` treats as unsafe, other than a newline or a tab,
    /// carries none either.
    ///
    /// The notices are about the run, not about a check that failed to run. An extractor
    /// emits one at level `info` for unsupported content inside a supported input: the
    /// content is not read, and the run is still complete. A caller adds them to the root
    /// `notices` of the report, where they never make the run incomplete. Input that is
    /// malformed or over a limit is reported in [`Document::unchecked`] instead, and makes
    /// the run incomplete.
    pub fn lint_with_notices(
        &self,
        input: &Input<'_>,
    ) -> Result<(Document, Vec<Notice>), EngineError> {
        self.lint_outcome(input)
            .map(|linted| (linted.document, linted.notices))
    }

    /// [`Engine::lint_with_notices`], with the number of fixes the run withheld.
    pub(crate) fn lint_outcome<'a>(&self, input: &Input<'a>) -> Result<Linted<'a>, EngineError> {
        let owned;
        let pre = if let Some(pre) = input.preparsed {
            pre.check(input)?;
            pre
        } else {
            owned = Preparsed::read(input, &self.rst)?;
            &owned
        };
        let front_span = pre.front_span();
        let front_matter = pre.front_matter(input.source);
        let mut extra = pre.extra.clone();
        let masked = &pre.masked;
        let parsed = &pre.parsed;
        let text = masked
            .as_ref()
            .map_or(input.source, |(_, lexical)| lexical.as_str());
        let index = SourceIndex::new(input.source, input.bom);
        let prepared = Prepared::new(text, parsed)?;
        let (genre, tags, hook_notices) =
            self.genre_and_tags(input, parsed, &prepared, front_matter.as_ref())?;
        extra.extend(hook_notices);
        let lines = Lines::new(input.source);
        let lookup = |id: &str| self.directive_target(id);
        let directives = match input.kind {
            Kind::Diagram(_) => Directives::default(),
            Kind::Comments(_) => comments::directives(
                input.source,
                masked.as_ref().map_or("", |(masked, _)| masked.as_str()),
                lookup,
            )?,
            Kind::Markdown | Kind::Mdx | Kind::Rst | Kind::Html => {
                scan(parsed, &lines, front_span, lookup)
            }
        };
        let subject = Subject::new(&prepared, parsed, &lines, front_span);
        let run = Run {
            engine: self,
            input,
            parsed,
            prepared: &prepared,
            tags: &tags,
            lines: &lines,
            directives: &directives,
            front_matter: front_span,
            subject: &subject,
            index,
            genre: &genre,
            memo: Memo::default(),
            scratch: DetectorScratch::default(),
        };
        let mut findings = run.lexical()?;
        // Code-comment mode runs the lexical and term-casing rules only; `comment_notices`
        // lists the rest.
        findings.extend(run.term_casing()?);
        let mut diagram_notices = Vec::new();
        let mut diagrams_read = 0;
        let mut diagrams_dispatched = 0;
        let mut seen = tags.kinds_seen();
        seen.extend(input.segment_context.map(ContextTag::as_str));
        if !matches!(input.kind, Kind::Comments(_)) {
            findings.extend(run.vocabulary()?);
            findings.extend(run.metrics()?);
            findings.extend(run.structure()?);
            let diagrams = run.diagrams()?;
            findings.extend(diagrams.findings);
            extra.extend(diagrams.unchecked);
            diagram_notices = diagrams.notices;
            diagrams_read = diagrams.read;
            diagrams_dispatched = diagrams.dispatched;
            seen.extend(run.holds_diagram().then_some(slopvac_diagrams::CONTEXT));
        }
        findings.extend(run.invalid_directives()?);
        diagram_notices.extend(run.renamed_directive_notices()?);
        // Lookups that passed their budget answered nothing, so nothing found above stands.
        if tags.lookup_budget_exceeded() {
            return Err(EngineError::TagLookupBudget {
                limit: tagging::lookup_budget(input.source.len()),
            });
        }
        findings.sort_by(|a, b| {
            (a.start(), a.rule_id().as_str()).cmp(&(b.start(), b.rule_id().as_str()))
        });
        self.apply_genre(&genre, &mut findings);
        // A changed-line scope drops the rest before the count of withheld fixes and the
        // score, so both cover only the findings the report keeps.
        if let Some(ranges) = input.changed_lines {
            crate::diff_scope::retain_in_scope(&mut findings, ranges);
        }
        let (withheld_fixes, unverified_fixes) = withhold_fixes(input, &mut findings)?;
        // Notices about rules that cannot run come first, then the ones the parse raised.
        // Code-comment mode lists every rule it cannot read in one notice of its own.
        let mut notices = if matches!(input.kind, Kind::Comments(_)) {
            self.comment_notices(&genre.id)
        } else {
            self.not_run_notices(&genre.id, input.kind)
        };
        notices.extend(extra);
        let document = self.document_with_scores(input, &prepared, seen, genre, findings, notices);
        Ok(Linted {
            document,
            notices: diagram_notices,
            diagrams_read,
            diagrams_dispatched,
            withheld_fixes,
            unverified_fixes,
            lines,
        })
    }

    /// The report of one document, after the scorer hooks of the run have scored its final
    /// findings. A scorer that failed puts its entry in `unchecked` before the gate is built.
    fn document_with_scores(
        &self,
        input: &Input<'_>,
        prepared: &Prepared<'_>,
        seen: Vec<&str>,
        genre: GenreResult,
        findings: Vec<Finding>,
        mut notices: Vec<Notice>,
    ) -> Document {
        let scored = (!self.code_scorers.is_empty() && !input.skip_scorers).then(|| {
            let scored =
                crate::hooks::run_scorers(&self.code_scorers, input.path, input.source, &findings);
            notices.extend(scored.notices.iter().cloned());
            scored
        });
        let mut document = self.document(input, prepared, seen, genre, findings, notices);
        crate::hooks::apply_scores(&mut document, scored);
        document
    }

    /// The genre of one document and its context tags. The genre comes first: the contexts
    /// it declares are tags of the document.
    fn genre_and_tags(
        &self,
        input: &Input<'_>,
        parsed: &Parsed,
        prepared: &Prepared<'_>,
        front_matter: Option<&FrontMatter<'_>>,
    ) -> Result<(GenreResult, TagIndex, Vec<Notice>), EngineError> {
        let (genre, assigned) = self.genre_of(input, parsed, prepared, front_matter)?;
        let declared = match (&self.genres, &self.run_declared) {
            (Some(registry), _) => {
                declared_tagger(registry, genre.id.as_str(), assigned.as_deref())?
            }
            (None, run) => run.clone(),
        };
        // A standalone diagram has no structure to tag, but its genre's contexts still hold.
        let none = TagRegistry::new();
        let registry = if matches!(input.kind, Kind::Diagram(_)) {
            &none
        } else {
            &self.tagger
        };
        let failures = std::sync::Mutex::new(Vec::new());
        let live = if matches!(input.kind, Kind::Diagram(_)) {
            Vec::new()
        } else {
            crate::hooks::live_taggers(&self.code_taggers, input.path, input.source, &failures)
        };
        let charge = input
            .segment_context
            .map(|_| crate::hooks::SegmentContextCharge);
        // The segment's context, the genre-declared contexts, then the code taggers, over the
        // same view and sink.
        let extra: Vec<&dyn slopvac_context::Tagger> = charge
            .iter()
            .map(|c| c as &dyn slopvac_context::Tagger)
            .chain(declared.iter().map(|d| d as &dyn slopvac_context::Tagger))
            .chain(live.iter().map(|r| r as &dyn slopvac_context::Tagger))
            .collect();
        let tags = tagging::tag(
            registry,
            input.path,
            input.source,
            parsed,
            prepared,
            front_matter,
            &extra,
        )
        .map_err(EngineError::from_tag)?;
        drop(extra);
        drop(live);
        let hook_notices = failures
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok((genre, tags, hook_notices))
    }

    /// The notices about active rules the engine does not run and that apply to a document of
    /// `genre`.
    fn not_run_notices(&self, genre: &GenreRef, kind: Kind) -> Vec<Notice> {
        let mut ids: std::collections::BTreeMap<&str, Vec<&RuleId>> =
            std::collections::BTreeMap::new();
        for n in &self.not_run {
            if n.genres.as_ref().is_none_or(|g| lists_genre(g, genre))
                && !skips_rule_kind(kind, n.kind)
            {
                ids.entry(n.kind).or_default().push(&n.id);
            }
        }
        ids.into_iter()
            .map(|(kind, rules)| not_run_notice(kind, &rules))
            .collect()
    }

    /// The genre of one document: chosen from the document when the settings ask for it,
    /// else the run's genre. The second value is the genre a `[[genres]]` assignment gave
    /// when front matter chose another one.
    fn genre_of(
        &self,
        input: &Input<'_>,
        parsed: &Parsed,
        prepared: &Prepared<'_>,
        front_matter: Option<&FrontMatter<'_>>,
    ) -> Result<(GenreResult, Option<String>), EngineError> {
        if let Some(chosen) = input.genre {
            return Ok(chosen.clone());
        }
        let (Some(registry), Some(assignments), false) = (
            &self.genres,
            &self.settings.genre_assignments,
            matches!(input.kind, Kind::Diagram(_)),
        ) else {
            return Ok((self.settings.genre.clone(), None));
        };
        choose_genre(registry, assignments, input, parsed, prepared, front_matter)
    }

    /// Give the findings of one document the levels of its genre. A rule or category level
    /// from the configuration stays above a genre level, as in `level_of`. A rule that
    /// `applies_to` other genres does not report.
    fn apply_genre(&self, genre: &GenreResult, findings: &mut Vec<Finding>) {
        let Some(registry) = &self.genres else {
            return;
        };
        // An unreadable genre key leaves the document at the shipped levels. A listed style
        // that turns the genre settings off leaves them there too.
        let levels = if self.settings.genre_settings {
            crate::settings::genre_levels(registry, genre.id.as_str()).unwrap_or_default()
        } else {
            std::collections::BTreeMap::new()
        };
        findings.retain_mut(|f| {
            let loaded = self.loaded(f.rule_id().as_str());
            if loaded
                .and_then(|l| l.rule().applies_to.as_ref()?.genres.as_ref())
                .is_some_and(|g| !lists_genre(g, &genre.id))
            {
                return false;
            }
            let category = category_of(f.rule_id());
            let explicit = self.settings.rule_levels.contains_key(f.rule_id())
                || self
                    .settings
                    .categories
                    .get(&category)
                    .is_some_and(|d| d.level.is_some());
            if explicit {
                return true;
            }
            // The profile shifts a genre level as it shifts the shipped one.
            match levels
                .get(f.rule_id())
                .map(|l| l.shifted(self.settings.severity_shift))
            {
                Some(Level::Off) => false,
                Some(Level::On(severity)) => {
                    f.set_severity(severity);
                    true
                }
                None => true,
            }
        });
    }

    /// What an inline directive naming `id` points at.
    fn directive_target(&self, id: &str) -> Target<'_> {
        match self.catalog.get(id) {
            None => Target::Unknown,
            Some(_) if !self.running.contains(id) => Target::Inactive,
            Some(Catalog::Loaded(_)) => Target::Active(self.loaded(id).map_or_default(|r| {
                r.rule()
                    .exceptions()
                    .iter()
                    .map(|e| e.name.as_str())
                    .collect()
            })),
            Some(Catalog::Diagram) => Target::Active(Vec::new()),
        }
    }

    /// The notices for the active rules that code-comment mode does not run on a `genre`
    /// document, none when it runs them all. A rule that `applies_to` other genres is not
    /// applicable, so it is not listed. As in 2.x, only the lexical rules read comments. Every other active
    /// checker is listed in `data.rules`, diagram rules and the rules of a custom checker
    /// included, so none passes in silence. A judgement rule never produces a finding, so it
    /// is not listed.
    ///
    /// A rule that is on by default goes into one `info` notice, so the run stays complete:
    /// it cannot apply to comments, which is not a failed check. A rule the user enabled by
    /// name (`Settings::named_rules`) goes into a `warning` notice, so the run is incomplete.
    fn comment_notices(&self, genre: &GenreRef) -> Vec<Notice> {
        let runs: HashSet<&RuleId> = self.comment_rules().collect();
        let mut skipped: Vec<&str> = Vec::new();
        for set in &self.sets {
            for rule in set.rules() {
                let id = rule.id();
                if self.running.contains(id.as_str())
                    && !runs.contains(id)
                    && rule.kind() != MatchKind::Judgement
                    && rule
                        .rule()
                        .applies_to
                        .as_ref()
                        .and_then(|a| a.genres.as_ref())
                        .is_none_or(|g| lists_genre(g, genre))
                    && !skipped.contains(&id.as_str())
                {
                    skipped.push(id.as_str());
                }
            }
        }
        // The rules of a custom checker have no loaded rule, so no genre limits them. Every
        // other diagram rule went through the genre filter above.
        let mut custom: Vec<&str> = self
            .diagram_rules
            .iter()
            .filter(|(_, active)| active.at.is_none())
            .map(|(id, _)| id.as_str())
            .filter(|id| !skipped.contains(id))
            .collect();
        custom.sort_unstable();
        skipped.extend(custom);
        skipped.sort_unstable();
        let (named, by_default): (Vec<&str>, Vec<&str>) = skipped.into_iter().partition(|id| {
            RuleId::new(*id).is_ok_and(|id| self.settings.named_rules.contains(&id))
        });
        let mut out = Vec::new();
        if !by_default.is_empty() {
            out.push(comment_not_run(NoticeLevel::Info, &by_default, false));
        }
        if !named.is_empty() {
            out.push(comment_not_run(NoticeLevel::Warning, &named, true));
        }
        out
    }

    fn document(
        &self,
        input: &Input<'_>,
        prepared: &Prepared<'_>,
        mut seen: Vec<&str>,
        genre: GenreResult,
        findings: Vec<Finding>,
        extra: Vec<Notice>,
    ) -> Document {
        let words = prepared.words();
        if matches!(input.kind, Kind::Comments(_)) && !prepared.blocks().is_empty() {
            seen.push(COMMENT_CONTEXT);
        }
        seen.sort_unstable();
        seen.dedup();
        let mut unchecked = extra;
        // Code-comment mode runs no vocabulary rule, so it has no vocabulary notice.
        if !matches!(input.kind, Kind::Comments(_)) {
            unchecked.extend(self.vocabulary.plan(&genre.id).notices().iter().cloned());
        }
        self.scored(
            input.path,
            genre,
            contexts(seen),
            Counts {
                words,
                sentences: prepared.sentence_count(),
                paragraphs: prepared.paragraph_count(),
                // The characters the `no-unicode-dash` rule matches, counted over the source
                // as that raw-scope rule scans it, so the ceiling holds when the rule is off.
                // A changed-line scope counts only the characters on those lines.
                unicode_dashes: Some(count_unicode_dashes(input.source, input.changed_lines)),
            },
            findings,
            unchecked,
        )
    }

    /// The report of one document, scored once over its findings, words and `unchecked`.
    pub(crate) fn scored(
        &self,
        path: &str,
        genre: GenreResult,
        contexts_seen: Contexts,
        counts: Counts,
        findings: Vec<Finding>,
        unchecked: Vec<Notice>,
    ) -> Document {
        let Counts {
            words,
            sentences,
            paragraphs,
            unicode_dashes,
        } = counts;
        let scoring = score_document_counting(
            &findings,
            words,
            &self.categories,
            &self.settings.thresholds,
            &unchecked,
            unicode_dashes,
        );
        Document {
            path: NonEmptyString::new(path).unwrap_or_else(|_| {
                NonEmptyString::new("<stdin>").expect("a literal is not empty")
            }),
            profile: self.settings.profile.clone(),
            genre,
            contexts_seen,
            config_sources: self.settings.config_sources.clone(),
            words,
            sentences,
            paragraphs,
            findings,
            categories: scoring.categories,
            total_findings: scoring.total_findings,
            errors: scoring.errors,
            warnings: scoring.warnings,
            suggestions: scoring.suggestions,
            per_100_words: scoring.per_100_words,
            score: scoring.score,
            gate: scoring.gate,
            unchecked,
            ai_register: scoring.ai_register,
            prose: scoring.prose,
            plugin_scores: None,
            warning_budget: self.settings.thresholds.max_total_per_100_words,
            gated_weight: scoring.gated_weight,
        }
    }
}

/// The context kinds that hold at a match: those of the tags that cover every source range it
/// is made of, or the tags around its span when it has one range.
fn kinds_of<'t>(tags: &'t TagIndex, span: Span, covering: &[Range<usize>]) -> Vec<&'t str> {
    if covering.len() > 1 {
        tags.kinds_covering(covering)
    } else {
        tags.kinds_at(&(span.start()..span.end()))
    }
}

/// [`kinds_of`] restricted to the kinds in `wanted`.
fn kinds_among<'w>(
    tags: &TagIndex,
    span: Span,
    covering: &[Range<usize>],
    wanted: &'w WantedKinds,
) -> Vec<&'w str> {
    if covering.len() > 1 {
        tags.kinds_covering_in(covering, wanted)
    } else {
        tags.kinds_at_in(&(span.start()..span.end()), wanted)
    }
}

/// The context tag of comment text in a source file (`docs/contract/lint-report.md`).
const COMMENT_CONTEXT: &str = "code-comment";

/// The signal a loaded rule runs, if it runs one.
fn signal_of_rule(loaded: &LoadedRule) -> Option<Signal> {
    match &loaded.rule().match_ {
        Match::Structure(m) => diagrams::signal_of(m),
        _ => None,
    }
}

/// The category of a rule that reports without a category of its own.
#[expect(
    clippy::expect_used,
    reason = "`meta` is a literal that is a valid category id"
)]
fn meta_category() -> CategoryId {
    CategoryId::new("meta").expect("meta is a category id")
}

/// Whether a rule's `applies_to.genres` lists `genre`. The list holds bare genre ids, so it
/// names core genres only: a plugin genre, reported as `<plugin>:<genre>`, is never listed.
fn lists_genre(genres: &[GenreId], genre: &GenreRef) -> bool {
    genres.iter().any(|g| g.as_str() == genre.as_str())
}

/// The category a rule id names, as a report names it: the plugin of the rule id and the
/// category part of its local id. A local id with no category part reports in `meta`.
fn category_of(id: &RuleId) -> CategoryName {
    let local = id.local();
    let category = CategoryId::new(local.split_once('.').map_or(local, |(c, _)| c))
        .unwrap_or_else(|_| meta_category());
    PluginId::new(id.plugin()).map_or_else(
        |_| CategoryName::from(category.clone()),
        |plugin| CategoryName::of(&plugin, &category),
    )
}

/// The tagger for the contexts the genre `id` declares, plus those of the `assigned` genre.
/// `None` when it declares none. A genre the registry does not know declares none: a custom
/// run genre is accepted without a definition.
fn declared_tagger(
    registry: &GenreRegistry,
    id: &str,
    assigned: Option<&str>,
) -> Result<Option<DeclaredContextTagger>, EngineError> {
    if registry.spec(id).is_none() {
        return Ok(None);
    }
    DeclaredContextTagger::for_genre_parts(registry, id, assigned)
        .map_err(|e| EngineError::from_context(&e))
}

fn contexts(kinds: Vec<&str>) -> Contexts {
    Contexts::new(
        kinds
            .into_iter()
            .filter_map(|k| ContextTag::new(k).ok())
            .collect(),
    )
    .unwrap_or_default()
}

/// The state of one document run.
struct Run<'a> {
    engine: &'a Engine,
    input: &'a Input<'a>,
    parsed: &'a Parsed,
    prepared: &'a Prepared<'a>,
    tags: &'a TagIndex,
    lines: &'a Lines<'a>,
    directives: &'a Directives,
    front_matter: Option<Span>,
    subject: &'a Subject<'a>,
    index: SourceIndex<'a>,
    genre: &'a GenreResult,
    /// What the run works out once for the document and reads again.
    memo: Memo,
    /// What the exception detectors keep between the matches of this document.
    scratch: DetectorScratch,
}

/// What a [`Run`] works out once for its document, on the first read.
#[derive(Default)]
struct Memo {
    /// The kinds each rule's context gate names, prepared once for each tag index the rule
    /// asks, by the addresses of the index and the rule.
    gates: RefCell<HashMap<(usize, usize), Rc<PreparedGate>>>,
    /// The part-of-speech tags of the document.
    pos_tags: std::cell::OnceCell<crate::pos::DocumentTags>,
}

/// A rule's context gate, prepared for one tag index.
struct PreparedGate {
    /// The kinds that `only` and `skip` name, for the lookups of the gate.
    wanted: WantedKinds,
    /// For each kind of `wanted`, by its position, whether `only` names it. `None` when the
    /// gate has no `only` list.
    only: Option<Vec<bool>>,
    /// The same for `skip`.
    skip: Option<Vec<bool>>,
}

impl PreparedGate {
    fn new(tags: &TagIndex, gate: &slopvac_rules::ContextGate) -> Self {
        let wanted = tags.wanted(
            [&gate.only, &gate.skip]
                .into_iter()
                .flatten()
                .flat_map(|names| names.iter().map(ContextTag::as_str)),
        );
        let marks = |list: &Option<slopvac_rules::UniqueVec<ContextTag>>| {
            list.as_ref().map(|names| {
                let mut marks = vec![false; wanted.len()];
                for p in names.iter().filter_map(|n| wanted.position(n.as_str())) {
                    marks[p] = true;
                }
                marks
            })
        };
        let (only, skip) = (marks(&gate.only), marks(&gate.skip));
        Self { wanted, only, skip }
    }

    /// Whether the gate drops a match whose text carries `kinds`, in a segment of context
    /// `segment`: `skip` names one of them, or `only` names none. Each costs one probe of the
    /// gate, whatever its width.
    fn drops(&self, kinds: &[&str], segment: Option<&str>) -> bool {
        let names = |marks: &Option<Vec<bool>>| {
            marks.as_ref().map(|marks| {
                kinds
                    .iter()
                    .copied()
                    .chain(segment)
                    .any(|h| self.wanted.position(h).is_some_and(|p| marks[p]))
            })
        };
        names(&self.skip) == Some(true) || names(&self.only) == Some(false)
    }
}

/// A paragraph next to a fenced diagram, and where a checker sees it.
#[derive(Clone, Copy)]
struct NearbyProse<'a> {
    /// Where the paragraph's text starts in the coordinates the checker gets.
    base: usize,
    block: &'a slopvac_parse::Block,
    projection: &'a slopvac_parse::Projection,
    /// The sentences of the projection, in its offsets, for a rule limited to a text type.
    sentences: &'a [Sentence],
    /// What the prose checks read from the paragraph, shared by every diagram beside it.
    analysis: &'a slopvac_diagrams::ProseAnalysis<'a>,
}

/// Whether the sentence at `at` is of the `wanted` text type. `any` limits nothing; any
/// other type needs a sentence there, and the same type. Lexical, term-casing and structure
/// rules share it.
pub(crate) fn has_text_type(wanted: TextType, sentences: Option<Sentences<'_>>, at: usize) -> bool {
    wanted == TextType::Any
        || sentences
            .and_then(|all| all.at(at))
            .is_some_and(|s| s.text_type == wanted)
}

/// The sentence that opens a heading: where it starts in the source, the heading's sentences,
/// and where it starts in them.
type HeadingOpening<'p> = (usize, &'p [Sentence], usize);

/// The opening sentence of every heading in `blocks`, in source order.
fn heading_openings<'p>(blocks: &'p [ProseBlock<'_>]) -> Vec<HeadingOpening<'p>> {
    let mut openings: Vec<HeadingOpening<'p>> = blocks
        .iter()
        .filter(|b| matches!(b.kind, BlockKind::Heading { .. }))
        .inspect(|_| count_heading_visit())
        .filter_map(|b| {
            let first = b.sentences.first()?;
            let start = b.projection.span_for_bytes(first.start, first.end).start();
            Some((start, b.sentences.as_slice(), first.start))
        })
        .collect();
    // Block order is source order for headings; the stable sort keeps that true regardless.
    openings.sort_by_key(|&(start, _, _)| start);
    openings
}

/// The heading openings `rule` reads, built into `cache` the first time a typed rule asks. An
/// `any` rule needs none, and a raw rule gets none: raw units carry no sentences.
fn rule_openings<'c, 'p>(
    rule: &slopvac_rules::Rule,
    cache: &'c mut Option<Vec<HeadingOpening<'p>>>,
    blocks: &'p [ProseBlock<'_>],
) -> &'c [HeadingOpening<'p>] {
    if rule.text_type == TextType::Any || rule.scope == Scope::Raw {
        return &[];
    }
    cache.get_or_insert_with(|| heading_openings(blocks))
}

/// Whether the heading on `line` is of `wanted` text type, read from the sentence that opens
/// the heading, as a lexical match reads the sentence it starts in. A heading with no sentence
/// has no type, so a rule limited to one type skips it.
///
/// `next` is the first opening not yet passed. The lines come in source order, so one rule
/// passes each opening once and the lookup is linear in the headings and the lines.
fn heading_has_text_type(
    wanted: TextType,
    openings: &[HeadingOpening<'_>],
    next: &mut usize,
    line: &Range<usize>,
) -> bool {
    while openings
        .get(*next)
        .is_some_and(|&(start, _, _)| start < line.start)
    {
        count_heading_visit();
        *next += 1;
    }
    let opening = openings
        .get(*next)
        .filter(|&&(start, _, _)| line.contains(&start));
    has_text_type(
        wanted,
        opening.map(|&(_, sentences, _)| Sentences::Block(sentences)),
        opening.map_or(line.start, |&(_, _, at)| at),
    )
}

/// A parsed paragraph that has prose, with its analysis. Built once per paragraph, so every
/// [`NearbyProse`] for the paragraph shares the same text and analysis.
struct Paragraph<'a> {
    block: &'a slopvac_parse::Block,
    projection: &'a slopvac_parse::Projection,
    sentences: &'a [Sentence],
    analysis: slopvac_diagrams::ProseAnalysis<'a>,
}

impl NearbyProse<'_> {
    fn text(&self) -> &str {
        self.projection.text()
    }
}

/// The paragraph of `nearby` that holds a checker's range in the projected prose, and where the
/// range starts in the paragraph's text. `None` for a range in the source, such as a label.
fn prose_at<'n, 'p>(
    hit: &Range<usize>,
    nearby: &'n [NearbyProse<'p>],
) -> Option<(&'n NearbyProse<'p>, usize)> {
    nearby
        .iter()
        .find(|n| n.base <= hit.start && hit.end <= n.base + n.text().len())
        .map(|n| (n, hit.start - n.base))
}

/// The paragraphs next to a diagram and the analysis of each, one for one in the same order.
fn prose_inputs<'a>(
    nearby: &'a [NearbyProse<'a>],
) -> (
    Vec<slopvac_diagrams::ProseBlock<'a>>,
    Vec<&'a slopvac_diagrams::ProseAnalysis<'a>>,
) {
    nearby
        .iter()
        .map(|n| {
            (
                slopvac_diagrams::ProseBlock {
                    span: n.base..n.base + n.text().len(),
                    text: n.text(),
                },
                n.analysis,
            )
        })
        .unzip()
}

/// A finding before it gets its position.
struct Candidate<'r> {
    rule_id: &'r RuleId,
    plugin: &'r PluginId,
    category: CategoryName,
    severity: Severity,
    message: String,
    /// The rule's `why`, which the finding carries.
    why: Option<&'r NonEmptyString>,
    span: Span,
    matched_text: String,
    ai_signal: AiSignal,
    fix: Option<Fix>,
    extra_context: Option<&'static str>,
    /// The source ranges the match is made of, when it reads out of source order. Empty
    /// means the span.
    covering: Vec<Range<usize>>,
}

/// Block visits made while finding the prose near each diagram in this process.
#[cfg(feature = "test-counters")]
static NEARBY_BLOCK_VISITS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The number of block visits made so far in this process to find nearby prose. A test that
/// lints a run of diagrams and reads the difference shows whether the lookup does work
/// proportional to the blocks or to the blocks times the diagrams.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn nearby_block_visits() -> usize {
    NEARBY_BLOCK_VISITS.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(feature = "test-counters")]
fn count_block_visit() {
    NEARBY_BLOCK_VISITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(not(feature = "test-counters"))]
fn count_block_visit() {}

#[cfg(feature = "test-counters")]
thread_local! {
    /// The documents read on this thread by [`Preparsed::read`].
    static PREPARSE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The number of documents read so far on the calling thread, by [`Engine::preparse`] or by a
/// lint that was given no read. A test that lints one buffer and reads the difference shows
/// whether the document was parsed once or more. The count is per thread, so tests that run in
/// parallel do not disturb each other.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn preparse_reads() -> usize {
    PREPARSE_READS.with(std::cell::Cell::get)
}

#[cfg(feature = "test-counters")]
fn count_preparse_read() {
    PREPARSE_READS.with(|reads| reads.set(reads.get() + 1));
}

#[cfg(not(feature = "test-counters"))]
const fn count_preparse_read() {}

#[cfg(feature = "test-counters")]
thread_local! {
    /// Sentences compared on this thread to find the sentence a match starts in.
    static SENTENCE_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The sentences compared so far on this thread to find the sentence a match starts in, for
/// a rule limited to a text type. A test that lints many matches and reads the difference
/// shows whether each lookup costs the log of the sentences or a scan of them.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn sentence_probes() -> usize {
    SENTENCE_PROBES.get()
}

#[cfg(feature = "test-counters")]
pub(crate) fn count_sentence_probe() {
    SENTENCE_PROBES.set(SENTENCE_PROBES.get() + 1);
}

#[cfg(not(feature = "test-counters"))]
pub(crate) const fn count_sentence_probe() {}

#[cfg(feature = "test-counters")]
thread_local! {
    /// Heading blocks read on this thread to find the text type of flagged headings.
    static HEADING_TYPE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The heading blocks read so far on this thread to find the text type of the headings a
/// structure rule flags. A test that lints many flagged headings and reads the difference
/// shows whether the lookup does work proportional to the headings or to their square.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn heading_type_visits() -> usize {
    HEADING_TYPE_VISITS.get()
}

#[cfg(feature = "test-counters")]
fn count_heading_visit() {
    HEADING_TYPE_VISITS.set(HEADING_TYPE_VISITS.get() + 1);
}

#[cfg(not(feature = "test-counters"))]
const fn count_heading_visit() {}

/// Bytes of matched text built for diagram findings on a paragraph in this process.
#[cfg(feature = "test-counters")]
static PROSE_FINDING_BYTES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The number of matched-text bytes built so far in this process for diagram findings on a
/// paragraph. A test that lints many diagrams around one paragraph and reads the difference
/// shows whether the paragraph is copied once or once per diagram.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn prose_finding_bytes() -> usize {
    PROSE_FINDING_BYTES.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(feature = "test-counters")]
fn count_prose_finding_bytes(bytes: usize) {
    PROSE_FINDING_BYTES.fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(not(feature = "test-counters"))]
fn count_prose_finding_bytes(_bytes: usize) {}

impl Run<'_> {
    fn finding(&self, c: Candidate<'_>) -> Result<Finding, EngineError> {
        let start = self.index.line_col(c.span.start())?;
        let end = self.index.line_col(c.span.end())?;
        let mut kinds = kinds_of(self.tags, c.span, &c.covering);
        if let Some(extra) = c.extra_context.or_else(|| self.ambient())
            && !kinds.contains(&extra)
        {
            kinds.push(extra);
        }
        let message =
            NonEmptyString::new(c.message).map_err(|e| EngineError::Internal(e.to_string()))?;
        Finding::new(
            c.rule_id.clone(),
            c.plugin.clone(),
            c.category,
            c.severity,
            message,
            start,
            c.ai_signal,
        )
        .with_extent(Some(Extent { span: c.span, end }))
        .with_contexts(contexts(kinds))
        .with_matched_text(c.matched_text)
        .with_provenance(Some(RuleProvenance {
            plugin: c.plugin.clone(),
            version: None,
            source: None,
        }))
        .with_why(c.why.cloned())
        .with_fix(c.fix)
        .map_err(EngineError::from)
    }

    /// Whether a directive covers a finding of `id` that starts at `span`.
    fn suppressed(&self, id: &str, exceptions: &[&str], span: Span) -> bool {
        self.directives
            .suppressed(id, exceptions, self.lines.line_of(span.start()))
    }

    /// The text context that every match in this input sits in, which no tagger gives: comment
    /// text in a source file.
    fn ambient(&self) -> Option<&'static str> {
        matches!(self.input.kind, Kind::Comments(_)).then_some(COMMENT_CONTEXT)
    }

    /// Whether the document's genre is one the rule applies to. A rule limited to other genres
    /// does not run, so it cannot fail the document.
    fn applies(&self, rule: &slopvac_rules::Rule) -> bool {
        rule.applies_to
            .as_ref()
            .and_then(|a| a.genres.as_ref())
            .is_none_or(|g| lists_genre(g, &self.genre.id))
    }

    /// Whether the diagram rule `id` runs and applies to the document's genre. A rule of a
    /// custom checker has no loaded rule, so no genre limits it.
    fn diagram_rule_applies(&self, id: &RuleId) -> bool {
        self.engine.diagram_rules.get(id).is_some_and(|active| {
            active.at.is_none_or(|(s, c, r)| {
                self.applies(self.engine.sets[s].categories()[c].rules()[r].rule())
            })
        })
    }

    fn lexical(&self) -> Result<Vec<Finding>, EngineError> {
        let engine = self.engine;
        if matches!(self.input.kind, Kind::Diagram(_)) {
            // A diagram file is not prose. Only diagram rules read it.
            return Ok(Vec::new());
        }
        let comments = matches!(self.input.kind, Kind::Comments(_));
        let inline_code = skip::build(self.parsed, &[], None, true);
        let mut out = Vec::new();
        // The term occurrences in the text each unit is cut from, built once on the first match
        // there. Each is found within one block, so a term is never assembled across blocks.
        let mut term_spans: HashMap<Frame, TermIndex> = HashMap::new();
        // The terms-pattern matches of the document, found once for each text and shared by
        // its frames.
        let pattern_scan =
            crate::term_patterns::DocumentScan::new(&engine.term_patterns, self.input.source.len());
        for active in &engine.active {
            let set = &engine.sets[active.set];
            let loaded = &set.categories()[active.category].rules()[active.rule];
            let rule = loaded.rule();
            if !self.applies(rule) {
                continue;
            }
            active.check_words(loaded)?;
            // In code-comment mode a comment is the unit whatever the scope of the rule: 2.x
            // replaced it with the comment scope of the source language.
            let scope = if comments { Scope::Prose } else { rule.scope };
            let skip = self.rule_skip(rule, scope, &inline_code);
            let skip: &SkipRanges = &skip;
            let exceptions: Vec<&str> = rule.exceptions().iter().map(|e| e.name.as_str()).collect();
            let detectors: Vec<&str> = rule
                .exceptions()
                .iter()
                .filter_map(|e| e.detector.as_ref().map(slopvac_rules::Slug::as_str))
                .collect();
            let sentence_case = match &rule.match_ {
                Match::Capitalization(m) => {
                    Some(SentenceCase::new(m, &engine.settings.allowed_words))
                }
                _ => None,
            };
            // The neighbour tables of this rule's `pos` entries, dropped when the rule finishes.
            let mut neighbours = crate::pos::Neighbours::default();
            for unit in self.prepared.units(scope)? {
                matcher_work::entered(loaded.kind());
                let ranges = self.unit_matches(
                    active,
                    loaded,
                    sentence_case.as_ref(),
                    &unit,
                    &mut neighbours,
                )?;
                if ranges.is_empty() {
                    continue;
                }
                let terms = term_spans
                    .entry(unit.frame())
                    .or_insert_with(|| self.term_index(unit.frame(), &pattern_scan));
                terms.complete(&engine.term_patterns)?;
                for range in ranges {
                    if let Some(c) = self.candidate(
                        active,
                        set,
                        loaded,
                        &unit,
                        &range,
                        (skip, terms),
                        &detectors,
                    )? {
                        if self.suppressed(loaded.id().as_str(), &exceptions, c.span) {
                            continue;
                        }
                        out.push(self.finding(c)?);
                    }
                }
            }
        }
        Ok(out)
    }

    /// The matches of a lexical or capitalization rule in `unit`, through the pattern with the
    /// settings' allowed words when `active` has one. A pattern rule with a `pos` list keeps only
    /// the matches whose tags pass it, reading and filling the rule's `neighbours`.
    fn unit_matches(
        &self,
        active: &Active,
        loaded: &LoadedRule,
        sentence_case: Option<&SentenceCase>,
        unit: &crate::prepare::Unit<'_>,
        neighbours: &mut crate::pos::Neighbours,
    ) -> Result<Vec<Range<usize>>, EngineError> {
        if !loaded.pos_conditions().is_empty() {
            return self.pos_ranges(active, loaded, unit, neighbours);
        }
        match sentence_case {
            Some(check) => check
                .find(unit.text)
                .map(|found| found.into_iter().collect()),
            None => active.find_all(loaded, unit.text),
        }
        .map_err(|source| EngineError::RuleMatch {
            rule: loaded.id().clone(),
            source,
        })
    }

    /// A reader of the document's part-of-speech tags for the metrics, which tags the document
    /// on its first call.
    fn tag_reader<'s>(
        &'s self,
    ) -> impl Fn() -> Result<&'s crate::pos::DocumentTags, EngineError> + 's {
        || self.pos_tags()
    }

    /// The part-of-speech tags of the document, tagged on the first call.
    fn pos_tags(&self) -> Result<&crate::pos::DocumentTags, EngineError> {
        if let Some(tags) = self.memo.pos_tags.get() {
            return Ok(tags);
        }
        let built = crate::pos::DocumentTags::build(self.prepared, self.input.source)?;
        Ok(self.memo.pos_tags.get_or_init(|| built))
    }

    /// The matches in `unit` of a pattern rule with a `pos` list whose tags pass every entry.
    /// The document is tagged only once a candidate is found. `neighbours` holds the rule's
    /// neighbour tables across its match units.
    fn pos_ranges(
        &self,
        active: &Active,
        loaded: &LoadedRule,
        unit: &crate::prepare::Unit<'_>,
        neighbours: &mut crate::pos::Neighbours,
    ) -> Result<Vec<Range<usize>>, EngineError> {
        let candidates = active
            .find_pos_candidates(loaded, unit.text)
            .map_err(|source| EngineError::RuleMatch {
                rule: loaded.id().clone(),
                source,
            })?;
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        let tags = self.pos_tags()?;
        Ok(candidates
            .into_iter()
            .filter(|c| tags.passes(loaded.pos_conditions(), &c.groups, unit, neighbours))
            .map(|c| c.range)
            .collect())
    }

    /// The term occurrences and terms-pattern matches in the text that `frame` is cut from,
    /// each found within one block. `scan` finds the pattern matches of each text of the
    /// document once, whichever frame reads it first. A pattern that fails to match, a search
    /// that spends the document's work budget or a match past its span budget marks the index
    /// incomplete.
    fn term_index(&self, frame: Frame, scan: &crate::term_patterns::DocumentScan<'_>) -> TermIndex {
        let engine = self.engine;
        let failed = std::cell::RefCell::new(None);
        let spans = self.prepared.block_ranges(frame, |which, text| {
            let mut spans = engine.terms.exempt_spans(text);
            let stopped = failed.borrow().is_some();
            if !stopped && let Err(e) = scan.spans_into(which, text, &mut spans) {
                *failed.borrow_mut() = Some(e);
            }
            spans
        });
        TermIndex {
            failed: failed.into_inner(),
            ..TermIndex::new(spans)
        }
    }

    /// What each active diagram rule must not report in, as [`Self::rule_skip`] builds it for
    /// a lexical rule: built once per rule for the document, not once per hit.
    /// A rule that excludes no block shares `inline_code`.
    fn diagram_skips<'s>(
        &'s self,
        inline_code: &'s SkipRanges,
    ) -> HashMap<&'s RuleId, Cow<'s, SkipRanges>> {
        let engine = self.engine;
        engine
            .diagram_rules
            .iter()
            .filter_map(|(id, active)| {
                let (s, c, r) = active.at?;
                let rule = engine.sets[s].categories()[c].rules()[r].rule();
                Some((id, self.rule_skip(rule, rule.scope, inline_code)))
            })
            .collect()
    }

    /// The source ranges a rule of `scope` must not report in: the blocks it excludes, and
    /// inline code unless the rule is `raw`. A rule that excludes no block shares
    /// `inline_code`, the skip of inline code built once for the document.
    fn rule_skip<'s>(
        &self,
        rule: &slopvac_rules::Rule,
        scope: Scope,
        inline_code: &'s SkipRanges,
    ) -> Cow<'s, SkipRanges> {
        match (&rule.exclude_blocks, scope) {
            (Some(kinds), scope) => Cow::Owned(skip::build(
                self.parsed,
                kinds,
                self.front_matter,
                scope != Scope::Raw,
            )),
            (None, Scope::Raw) => Cow::Owned(SkipRanges::default()),
            (None, _) => Cow::Borrowed(inline_code),
        }
    }

    /// Whether the rule's context gate or an exception detector drops a match: `range` in
    /// `text`, at `span` in the source.
    #[allow(clippy::too_many_arguments)]
    fn guarded(
        &self,
        rule: &slopvac_rules::Rule,
        detectors: &[&str],
        text: &str,
        range: &Range<usize>,
        origin: Option<TextOrigin<'_>>,
        span: Span,
        covering: &[Range<usize>],
    ) -> bool {
        self.guarded_with(
            self.ambient(),
            rule,
            detectors,
            text,
            range,
            origin,
            span,
            covering,
        )
    }

    /// [`Self::guarded`] for a match that sits in `extra` context, a tag the context index
    /// does not hold, such as `diagram-label`.
    #[allow(clippy::too_many_arguments)]
    fn guarded_with(
        &self,
        extra: Option<&'static str>,
        rule: &slopvac_rules::Rule,
        detectors: &[&str],
        text: &str,
        range: &Range<usize>,
        origin: Option<TextOrigin<'_>>,
        span: Span,
        covering: &[Range<usize>],
    ) -> bool {
        self.guarded_in(
            self.tags,
            self.parsed,
            extra,
            rule,
            detectors,
            text,
            range,
            origin,
            span,
            covering,
        )
    }

    /// `gate`, the context gate of `rule`, prepared for `tags` the first time the rule asks
    /// it. A kind that `only` and `skip` both name is one kind.
    fn prepared(
        &self,
        tags: &TagIndex,
        rule: &slopvac_rules::Rule,
        gate: &slopvac_rules::ContextGate,
    ) -> Rc<PreparedGate> {
        let key = (
            std::ptr::from_ref(tags).addr(),
            std::ptr::from_ref(rule).addr(),
        );
        Rc::clone(
            self.memo
                .gates
                .borrow_mut()
                .entry(key)
                .or_insert_with(|| Rc::new(PreparedGate::new(tags, gate))),
        )
    }

    /// [`Self::guarded`] for text of another parse of the file, with that parse's context
    /// tags and document.
    #[allow(clippy::too_many_arguments)]
    fn guarded_in(
        &self,
        tags: &TagIndex,
        document: &Parsed,
        extra: Option<&'static str>,
        rule: &slopvac_rules::Rule,
        detectors: &[&str],
        text: &str,
        range: &Range<usize>,
        origin: Option<TextOrigin<'_>>,
        span: Span,
        covering: &[Range<usize>],
    ) -> bool {
        let gate = rule
            .contexts
            .as_ref()
            .map(|gate| self.prepared(tags, rule, gate));
        let mut kinds = match &gate {
            // Only the kinds the gate names matter, so ask for those: the cost then does not
            // grow with the kinds a plugin's taggers put on the same text, nor with the kinds
            // the gate names.
            Some(gate) if detectors.is_empty() => kinds_among(tags, span, covering, &gate.wanted),
            _ if gate.is_some() || !detectors.is_empty() => kinds_of(tags, span, covering),
            _ => Vec::new(),
        };
        kinds.extend(extra.filter(|e| !kinds.contains(e)));
        if let Some(gate) = &gate {
            // The segment's own context gates rules here and nowhere else: it is not in the
            // tag index, so an exception detector of the same name does not read it.
            let segment = self.input.segment_context.map(ContextTag::as_str);
            if gate.drops(&kinds, segment) {
                return true;
            }
        }
        let site = MatchSite {
            text,
            range,
            span,
            origin,
            document,
            tags: &kinds,
        };
        detectors
            .iter()
            .any(|d| self.engine.detectors.detects_with(d, &site, &self.scratch))
    }

    /// `shipped` measured against `threshold`, the threshold that the settings give the rule,
    /// or as the rule defines it when they give none.
    fn with_threshold(shipped: &MetricMatch, threshold: Option<f64>) -> Cow<'_, MetricMatch> {
        threshold.map_or(Cow::Borrowed(shipped), |threshold| {
            let mut metric = shipped.clone();
            metric.threshold = threshold;
            Cow::Owned(metric)
        })
    }

    /// Findings of metric rules: one per sentence or paragraph over its threshold, or one for
    /// the document. A finding has a line and column 1 and no source range.
    fn metrics(&self) -> Result<Vec<Finding>, EngineError> {
        let engine = self.engine;
        if skips_rule_kind(self.input.kind, METRIC) {
            return Ok(Vec::new());
        }
        let inline_code = skip::build(self.parsed, &[], None, true);
        let mut out = Vec::new();
        for active in &engine.metrics {
            let set = &engine.sets[active.set];
            let loaded = &set.categories()[active.category].rules()[active.rule];
            let rule = loaded.rule();
            if !self.applies(rule) {
                continue;
            }
            let Match::Metric(shipped) = &rule.match_ else {
                continue;
            };
            let metric = Self::with_threshold(
                shipped,
                engine.settings.rule_thresholds.get(loaded.id()).copied(),
            );
            let exceptions: Vec<&str> = rule.exceptions().iter().map(|e| e.name.as_str()).collect();
            let detectors: Vec<&str> = rule
                .exceptions()
                .iter()
                .filter_map(|e| e.detector.as_ref().map(slopvac_rules::Slug::as_str))
                .collect();
            // A metric measures prose whatever its scope, so it skips what a prose rule skips.
            let skip = self.rule_skip(rule, Scope::Prose, &inline_code);
            // Only a message that shows `{lines}` keeps the lines of the matches.
            let counted = loaded.matcher().map(|pattern| metrics::Counted {
                pattern,
                lines: rule.message.as_str().contains("{lines}"),
            });
            matcher_work::entered(MatchKind::Metric);
            for hit in self
                .subject
                .measure(&metric, rule.text_type, counted, &self.tag_reader())?
            {
                // The guards read the measured sentence or paragraph. A document-wide
                // measurement has no unit to guard.
                if let Some(unit) = &hit.unit
                    && (skip.hides(unit.span)
                        || self.guarded(
                            rule,
                            &detectors,
                            unit.text,
                            &unit.range,
                            None,
                            unit.span,
                            &[],
                        ))
                {
                    continue;
                }
                let at = Span::empty(hit.at);
                if self.suppressed(loaded.id().as_str(), &exceptions, at) {
                    continue;
                }
                let line = self.index.line_col(hit.at)?.line();
                let lines = hit.lines.as_ref().map_or_else(String::new, shown_lines);
                let message = NonEmptyString::new(format_message(
                    rule.message.as_str(),
                    &hit.shown,
                    &hit.limit,
                    &[("lines", &lines)],
                ))
                .map_err(|e| EngineError::Internal(e.to_string()))?;
                let (start, extent, matched) = self.metric_place(&hit, line)?;
                out.push(
                    Finding::new(
                        loaded.id().clone(),
                        set.plugin().clone(),
                        CategoryName::of(set.plugin(), loaded.category()),
                        active.severity,
                        message,
                        start,
                        rule.ai_signal,
                    )
                    .with_extent(extent)
                    .with_matched_text(matched)
                    .measured()
                    .with_provenance(Some(RuleProvenance {
                        plugin: set.plugin().clone(),
                        version: None,
                        source: None,
                    }))
                    .with_why(rule.why.clone()),
                );
            }
        }
        Ok(out)
    }

    /// Where a metric finding sits: the span of the sentence or paragraph it measured, or of
    /// the noun stack inside the sentence, with the source text it covers. A document-wide
    /// metric is a point at column 1 of `line`.
    fn metric_place(
        &self,
        hit: &metrics::Hit<'_>,
        line: usize,
    ) -> Result<(LineCol, Option<Extent>, &str), EngineError> {
        let Some(unit) = &hit.unit else {
            let start = LineCol::new(line, 1).map_err(|e| EngineError::Internal(e.to_string()))?;
            return Ok((start, None, ""));
        };
        let span = hit.focus.unwrap_or(unit.span);
        let start = self.index.line_col(span.start())?;
        let end = self.index.line_col(span.end())?;
        let matched = self
            .input
            .source
            .get(span.start()..span.end())
            .unwrap_or_default();
        Ok((start, Some(Extent { span, end }), matched))
    }

    /// Findings of structure rules that run. A heading finding covers the heading line, as
    /// the 2.x script reported it. A finding on a front matter line or on a line that starts
    /// inside an HTML comment is dropped, unless the rule is `raw`; those lines still set the
    /// heading level that the next heading is compared with.
    fn structure(&self) -> Result<Vec<Finding>, EngineError> {
        let engine = self.engine;
        if engine.structure.is_empty() || matches!(self.input.kind, Kind::Diagram(_)) {
            return Ok(Vec::new());
        }
        let source = self.input.source;
        let skips = structure::heading_skips(source);
        let (comments, _) = structure::html_comments(source);
        let mut out = Vec::new();
        // Built the first time a typed rule needs it, then shared by every rule of the run.
        let mut openings: Option<Vec<HeadingOpening<'_>>> = None;
        for (active, check) in &engine.structure {
            let Check::HeadingHierarchy = check;
            let set = &engine.sets[active.set];
            let loaded = &set.categories()[active.category].rules()[active.rule];
            let rule = loaded.rule();
            let exceptions: Vec<&str> = rule.exceptions().iter().map(|e| e.name.as_str()).collect();
            let detectors: Vec<&str> = rule
                .exceptions()
                .iter()
                .filter_map(|e| e.detector.as_ref().map(slopvac_rules::Slug::as_str))
                .collect();
            let exclusions = rule.exclude_blocks.as_ref().map(|kinds| {
                skip::build(
                    self.parsed,
                    kinds,
                    self.front_matter,
                    rule.scope != Scope::Raw,
                )
            });
            // Front matter and comments hide a finding only from rules that are not `raw`.
            let hides_automatically = rule.scope != Scope::Raw;
            // A raw rule reads no sentences, as a raw lexical rule reads none, so it gets no
            // openings and a typed raw rule reports no heading.
            let openings = rule_openings(rule, &mut openings, self.prepared.blocks());
            let mut next_opening = 0;
            let mut next_comment = 0;
            for line in &skips.lines {
                // The lines come in order, so the comments before this one are done with.
                while comments
                    .get(next_comment)
                    .is_some_and(|c| c.end <= line.start)
                {
                    next_comment += 1;
                }
                if hides_automatically
                    && (self.front_matter.is_some_and(|f| line.start < f.end())
                        || comments
                            .get(next_comment)
                            .is_some_and(|c| c.start <= line.start))
                {
                    continue;
                }
                let span = Span::new(line.start, line.end)
                    .map_err(|e| EngineError::Internal(e.to_string()))?;
                let text = &source[line.clone()];
                if !heading_has_text_type(rule.text_type, openings, &mut next_opening, line) {
                    continue;
                }
                if exclusions.as_ref().is_some_and(|skip| skip.hides(span))
                    || self.guarded(rule, &detectors, text, &(0..text.len()), None, span, &[])
                    || self.suppressed(loaded.id().as_str(), &exceptions, span)
                {
                    continue;
                }
                out.push(
                    self.finding(Candidate {
                        rule_id: loaded.id(),
                        plugin: set.plugin(),
                        category: CategoryName::of(set.plugin(), loaded.category()),
                        severity: active.severity,
                        // The 2.x report folded the whitespace left where `{match}` was empty.
                        message: format_message(rule.message.as_str(), "", "", &[])
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" "),
                        span,
                        matched_text: text.to_owned(),
                        why: rule.why.as_ref(),
                        ai_signal: rule.ai_signal,
                        fix: None,
                        extra_context: None,
                        covering: Vec::new(),
                    })?,
                );
            }
        }
        Ok(out)
    }

    /// The finding for one match, or `None` when a filter drops it. `skip` hides masked
    /// blocks, and a match wholly inside a term occurrence of `terms` is exempt.
    #[allow(clippy::too_many_arguments)]
    fn candidate<'s>(
        &self,
        active: &Active,
        set: &'s RuleSet,
        loaded: &'s LoadedRule,
        unit: &Unit<'_>,
        range: &Range<usize>,
        (skip, terms): (&SkipRanges, &TermIndex),
        detectors: &[&str],
    ) -> Result<Option<Candidate<'s>>, EngineError> {
        let rule = loaded.rule();
        if !has_text_type(rule.text_type, unit.sentences, unit.base() + range.start) {
            return Ok(None);
        }
        let in_frame = unit.base() + range.start..unit.base() + range.end;
        if allowlisted(loaded, unit.text, range) || terms.holds(&in_frame) {
            return Ok(None);
        }
        let matched = &unit.text[range.clone()];
        let match_all_caps = loaded
            .matcher()
            .is_some_and(slopvac_rules::LexicalMatcher::match_all_caps);
        if !match_all_caps && is_all_caps(matched) {
            return Ok(None);
        }
        let span = unit.span(range);
        if skip.hides(span) {
            return Ok(None);
        }
        let covering = unit.ranges(range);
        if self.guarded(
            rule,
            detectors,
            unit.text,
            range,
            unit.origin(),
            span,
            &covering,
        ) {
            return Ok(None);
        }
        // A match that spans masked text (inline code) reports the source text.
        let source_text = &self.input.source[span.start()..span.end()];
        let shown = if matched.contains('\0') {
            source_text
        } else {
            matched
        };
        let candidate = match &rule.match_ {
            Match::Substitution(_) => active
                .replacements
                .get(loaded)
                .find(shown)
                .map(str::to_owned),
            _ => None,
        };
        let fix = match candidate.as_deref() {
            Some(text) if is_single_replacement(text) && source_text == shown => Some(
                Fix::new(vec![Edit {
                    span,
                    text: preserve_case(source_text, text),
                }])
                .map_err(|e| EngineError::Internal(e.to_string()))?,
            ),
            _ => None,
        };
        Ok(Some(Candidate {
            rule_id: loaded.id(),
            plugin: set.plugin(),
            category: CategoryName::of(set.plugin(), loaded.category()),
            severity: active.severity,
            message: format_message(
                rule.message.as_str(),
                shown,
                candidate.as_deref().unwrap_or(""),
                &[],
            ),
            span,
            matched_text: shown.to_owned(),
            why: rule.why.as_ref(),
            ai_signal: rule.ai_signal,
            fix,
            extra_context: None,
            covering,
        }))
    }

    /// Findings of diagram rules, over diagram files and fenced diagram blocks, a warning
    /// notice for each diagram that was malformed or over a limit, and an info notice for
    /// each diagram of an unsupported type.
    /// Whether the input is a diagram file or holds a fenced diagram, so its labels are a
    /// context the document has. Reads the parsed fences only, whether or not a checker runs.
    fn holds_diagram(&self) -> bool {
        matches!(self.input.kind, Kind::Diagram(_))
            || self.parsed.blocks.iter().any(|block| {
                matches!(
                    &block.kind,
                    BlockKind::CodeBlock { lang: Some(lang), fenced: true, .. }
                        if DiagramFormat::from_lang(lang).is_some()
                )
            })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one pass extracts each diagram, runs every checker and files the notices, and splitting it would copy the shared state"
    )]
    fn diagrams(&self) -> Result<DiagramResult, EngineError> {
        let engine = self.engine;
        // A checker none of whose rules applies to the document's genre does not run. One that
        // names no rules is not limited by a genre.
        let checkers: Vec<&dyn DiagramChecker> = engine
            .checkers
            .iter()
            .filter(|(_, ids)| ids.is_empty() || ids.iter().any(|id| self.diagram_rule_applies(id)))
            .map(|(checker, _)| checker.as_ref())
            .collect();
        if checkers.is_empty() {
            // No rule reads these diagrams, so their labels go unchecked. Nothing is extracted.
            return Ok(DiagramResult {
                unchecked: self.unchecked_diagrams()?,
                ..DiagramResult::default()
            });
        }
        let mut diagrams: Vec<(DiagramFormat, Extraction, Vec<NearbyProse<'_>>)> = Vec::new();
        // Parsed paragraphs and fences are in source order and do not overlap. A diagram file
        // has no paragraphs. Each paragraph is analysed lazily, and at most once.
        let paragraphs = self.paragraphs();
        if let Kind::Diagram(format) = self.input.kind {
            diagrams.push((format, extract(format, self.input.source, 0), Vec::new()));
        } else {
            // Each cursor visits each paragraph once, even when there are no neighbours.
            let mut preceding = paragraphs.iter().peekable();
            let mut following = paragraphs.iter().peekable();
            let mut before = None;
            for block in &self.parsed.blocks {
                count_block_visit();
                let BlockKind::CodeBlock {
                    lang: Some(lang),
                    body,
                    fenced: true,
                    ..
                } = &block.kind
                else {
                    continue;
                };
                let Some(format) = DiagramFormat::from_lang(lang) else {
                    continue;
                };
                while preceding
                    .peek()
                    .is_some_and(|p| p.block.span.end() <= block.span.start())
                {
                    count_block_visit();
                    before = preceding.next();
                }
                while following
                    .peek()
                    .is_some_and(|p| p.block.span.start() < block.span.end())
                {
                    count_block_visit();
                    following.next();
                }
                diagrams.push((
                    format,
                    extract_fenced(format, self.input.source, body.start()..body.end()),
                    self.nearby_prose([before, following.peek().copied()]),
                ));
            }
        }
        let inline_code = skip::build(self.parsed, &[], None, true);
        let skips = self.diagram_skips(&inline_code);
        // The allowlist of each rule, prepared once for each paragraph beside a diagram.
        let mut allowlists = HashMap::new();
        let mut reported = HashSet::new();
        let mut out = Vec::new();
        let mut unchecked = Vec::new();
        let mut notices = Vec::new();
        let mut read = 0;
        for (format, extraction, nearby) in &diagrams {
            read += usize::from(matches!(extraction.status, ExtractionStatus::Ok));
            match self.extraction_notice(*format, extraction.status) {
                Some(n) if n.level == NoticeLevel::Info => notices.push(n),
                Some(n) => unchecked.push(n),
                None => {}
            }
            let (prose, prose_analysis) = prose_inputs(nearby);
            let input = DiagramInput {
                format: *format,
                source: self.input.source,
                extraction,
                prose: &prose,
                prose_analysis: &prose_analysis,
            };
            for checker in &checkers {
                matcher_work::entered(MatchKind::Structure);
                for hit in checker.check(&input) {
                    // A hit on a paragraph belongs to the paragraph, not to the diagram that
                    // found it, so the paragraphs shared by adjacent diagrams report once.
                    // Decide that from the rule and the mapped span, before any finding with
                    // the paragraph's text is built.
                    if hit.span.start > self.input.source.len()
                        && !reported
                            .insert((hit.rule.to_string(), self.source_span(&hit.span, nearby)?))
                    {
                        continue;
                    }
                    let Some(finding) =
                        self.diagram_finding(&hit, nearby, &skips, &mut allowlists)?
                    else {
                        continue;
                    };
                    out.push(finding);
                }
            }
        }
        Ok(DiagramResult {
            findings: out,
            unchecked,
            notices,
            read,
            dispatched: diagrams.len(),
        })
    }

    /// One `diagram-unchecked` warning for each diagram of the input, when no diagram checker
    /// runs on it: the whole input for a diagram file, with no line, or each fenced diagram
    /// block, at the line of its opening fence.
    fn unchecked_diagrams(&self) -> Result<Vec<Notice>, EngineError> {
        let entry = |format: DiagramFormat, line: Option<NonZeroUsize>| {
            let mut n = notice_with_data(
                NoticeLevel::Warning,
                &EngineNotice::DiagramUnchecked {
                    kind: format_name(format).into(),
                },
                NoticeData::diagram_unchecked(format_name(format), line),
            );
            n.path = Some(self.input.path.to_owned());
            n
        };
        if let Kind::Diagram(format) = self.input.kind {
            return Ok(vec![entry(format, None)]);
        }
        let mut out = Vec::new();
        for block in &self.parsed.blocks {
            let BlockKind::CodeBlock {
                lang: Some(lang),
                fenced: true,
                ..
            } = &block.kind
            else {
                continue;
            };
            let Some(format) = DiagramFormat::from_lang(lang) else {
                continue;
            };
            let line = NonZeroUsize::try_from(self.index.line_col(block.span.start())?.line())
                .map_err(|e| EngineError::Internal(e.to_string()))?;
            out.push(entry(format, Some(line)));
        }
        Ok(out)
    }

    /// The notice for a diagram that was not read in full.
    ///
    /// A diagram that is malformed or over a limit gets a warning: the result cannot
    /// establish a pass, so the run is incomplete. A diagram of an unsupported type gets an
    /// info notice: valid content that the extractor does not read.
    fn extraction_notice(&self, format: DiagramFormat, status: ExtractionStatus) -> Option<Notice> {
        let mut n = match status {
            ExtractionStatus::Ok => return None,
            ExtractionStatus::Unsupported(r) => notice_with_data(
                NoticeLevel::Info,
                &EngineNotice::ExtractUnsupported { reason: r.into() },
                NoticeData::extract_unsupported(self.input.path, format_name(format)),
            ),
            ExtractionStatus::Malformed(r) => notice(
                NoticeLevel::Warning,
                &EngineNotice::ExtractMalformed { reason: r.into() },
            ),
            ExtractionStatus::BudgetExhausted(hit) => notice_with_data(
                NoticeLevel::Warning,
                &EngineNotice::ExtractBudget {
                    cap: hit.cap.into(),
                    limit: hit.limit,
                },
                NoticeData::extract_budget(hit.cap, hit.limit),
            ),
            // A status added later is a failure until this match learns its code.
            _ => notice(
                NoticeLevel::Warning,
                &EngineNotice::ExtractMalformed {
                    reason: crate::messages::EnginePhrase::ExtractionFailed.text(),
                },
            ),
        };
        n.path = Some(self.input.path.to_owned());
        Some(n)
    }

    /// The parsed paragraphs that have prose, each with its analysis. A diagram file has none.
    fn paragraphs(&self) -> Vec<Paragraph<'_>> {
        if matches!(self.input.kind, Kind::Diagram(_)) {
            return Vec::new();
        }
        // The prepared blocks are the parsed blocks with prose text, in the same order and
        // with the same projections, so one pass over both finds each paragraph's sentences.
        let mut prepared = self.prepared.blocks().iter();
        self.parsed
            .blocks
            .iter()
            .filter(|b| {
                count_block_visit();
                matches!(b.kind, BlockKind::Paragraph)
            })
            .filter_map(|block| {
                let projection = block.projection.as_ref()?;
                let mut sentences: &[Sentence] = &[];
                if !projection.text().is_empty() {
                    for p in prepared.by_ref() {
                        if std::ptr::eq(p.projection, projection) {
                            sentences = &p.sentences;
                            break;
                        }
                    }
                }
                Some(Paragraph {
                    block,
                    projection,
                    sentences,
                    analysis: slopvac_diagrams::ProseAnalysis::new(projection.text()),
                })
            })
            .collect()
    }

    /// The paragraphs next to a fenced block: the last one before it and the first after.
    ///
    /// Their text is projected prose, so a checker's offsets into it are not source bytes.
    /// Each paragraph gets a base past the end of the source and the paragraphs follow each
    /// other, one byte apart. [`Self::source_span`] maps a hit back through the projection.
    fn nearby_prose<'b>(&self, neighbours: [Option<&'b Paragraph<'b>>; 2]) -> Vec<NearbyProse<'b>> {
        // The first base is past the end of the source, so a range in prose never reads as a
        // source range: `hit.span.start > source.len()` marks a hit on a paragraph.
        let mut base = self.input.source.len() + 1;
        let mut out = Vec::new();
        for paragraph in neighbours.into_iter().flatten() {
            out.push(NearbyProse {
                base,
                block: paragraph.block,
                projection: paragraph.projection,
                sentences: paragraph.sentences,
                analysis: &paragraph.analysis,
            });
            base += paragraph.projection.text().len() + 1;
        }
        out
    }

    /// The source span of a checker's hit: a source range as it is, or a range in the
    /// projected prose mapped back to source bytes.
    fn source_span(
        &self,
        hit: &Range<usize>,
        nearby: &[NearbyProse<'_>],
    ) -> Result<Span, EngineError> {
        let bad = |why: &str| {
            EngineError::BadRange(
                crate::messages::EngineDetails::RangeInvalid {
                    range: format!("{hit:?}"),
                    reason: why.into(),
                }
                .to_string(),
            )
        };
        if hit.start > hit.end {
            return Err(bad(crate::messages::EnginePhrase::RangeReversed.as_static()));
        }
        let span = if hit.start <= self.input.source.len() {
            if hit.end > self.input.source.len() {
                return Err(bad(crate::messages::EnginePhrase::RangePastEnd.as_static()));
            }
            Span::new(hit.start, hit.end).map_err(|e| bad(&e.to_string()))?
        } else {
            let (prose, from) = prose_at(hit, nearby)
                .ok_or_else(|| bad(crate::messages::EnginePhrase::RangeOutside.as_static()))?;
            let to = hit.end - prose.base;
            if from == 0 && to == prose.text().len() {
                prose.block.span
            } else if prose.text().is_char_boundary(from) && prose.text().is_char_boundary(to) {
                prose.projection.span_for_bytes(from, to)
            } else {
                return Err(bad(
                    crate::messages::EnginePhrase::RangeCharacter.as_static()
                ));
            }
        };
        self.index.check_span(span)?;
        Ok(span)
    }

    /// The finding for one hit, or `None` when the rule does not run or a filter drops it.
    ///
    /// A loaded rule's fields filter the hit as they filter a lexical match: its `text_type`
    /// (read from the sentence of the paragraph the hit starts in), its `allowlist`, the blocks
    /// it excludes and inline code (`skips`), its context gate and exception detectors, and
    /// the directives. The loader gives a diagram label rule and a restatement rule no
    /// `exclude_blocks` and no `text_type` but `any`. `allowlists` holds the allowlist of each
    /// rule prepared for each paragraph, so many hits in one paragraph share one search.
    fn diagram_finding<'r, 'p>(
        &'r self,
        hit: &DiagramHit,
        nearby: &[NearbyProse<'p>],
        skips: &HashMap<&RuleId, Cow<'_, SkipRanges>>,
        allowlists: &mut HashMap<(&'r RuleId, usize), Allowlist<'p>>,
    ) -> Result<Option<Finding>, EngineError> {
        let Some((id, active)) = self.engine.diagram_rules.get_key_value(&hit.rule) else {
            return Ok(None);
        };
        if !self.diagram_rule_applies(&hit.rule) {
            return Ok(None);
        }
        let span = self.source_span(&hit.span, nearby)?;
        let loaded = active
            .at
            .map(|(s, c, r)| &self.engine.sets[s].categories()[c].rules()[r]);
        let rule = loaded.map(LoadedRule::rule);
        let exceptions: Vec<&str> = rule.map_or_else(Vec::new, |r| {
            r.exceptions().iter().map(|e| e.name.as_str()).collect()
        });
        let detectors: Vec<&str> = rule.map_or_else(Vec::new, |r| {
            r.exceptions()
                .iter()
                .filter_map(|e| e.detector.as_ref().map(slopvac_rules::Slug::as_str))
                .collect()
        });
        let matched = hit
            .matched
            .clone()
            .unwrap_or_else(|| self.input.source[span.start()..span.end()].to_owned());
        if hit.span.start > self.input.source.len() {
            count_prose_finding_bytes(matched.len());
        }
        if let Some(rule) = rule
            && rule.text_type != TextType::Any
            && !prose_at(&hit.span, nearby).is_some_and(|(prose, from)| {
                has_text_type(
                    rule.text_type,
                    Some(Sentences::Block(prose.sentences)),
                    from,
                )
            })
        {
            return Ok(None);
        }
        // A prose hit is matched against the allowlist in the projected paragraph, as a
        // lexical match is: a longer allowlisted phrase around it holds, and markup does not
        // break a phrase. A label hit is matched against its own text.
        // The allowlist of a rule is prepared once for each paragraph, keyed by where the
        // paragraph starts in the source, and every hit in the paragraph queries it.
        let allowed = loaded.is_some_and(|l| match prose_at(&hit.span, nearby) {
            Some((prose, from)) if hit.span.start > self.input.source.len() => allowlists
                .entry((id, prose.block.span.start()))
                .or_insert_with(|| Allowlist::new(l, prose.projection.text()))
                .holds(&(from..hit.span.end - prose.base)),
            _ => allowlisted(l, &matched, &(0..matched.len())),
        });
        if allowed || skips.get(&hit.rule).is_some_and(|skip| skip.hides(span)) {
            return Ok(None);
        }
        if let Some(rule) = rule
            && self.guarded_with(
                Some(slopvac_diagrams::CONTEXT),
                rule,
                &detectors,
                self.input.source,
                &(span.start()..span.end()),
                None,
                span,
                &[],
            )
        {
            return Ok(None);
        }
        if self.suppressed(hit.rule.as_str(), &exceptions, span) {
            return Ok(None);
        }
        let plugin =
            PluginId::new(hit.rule.plugin()).map_err(|e| EngineError::Internal(e.to_string()))?;
        let rule_id = hit.rule.clone();
        let message = rule.map_or_else(
            || hit.message.clone(),
            |r| format_message(r.message.as_str(), &matched, "", &[]),
        );
        self.finding(Candidate {
            rule_id: &rule_id,
            plugin: &plugin,
            category: category_of(&rule_id),
            severity: active.severity,
            message,
            span,
            matched_text: matched,
            why: rule.and_then(|r| r.why.as_ref()),
            ai_signal: rule.map_or(AiSignal::None, |r| r.ai_signal),
            fix: None,
            extra_context: Some(slopvac_diagrams::CONTEXT),
            covering: Vec::new(),
        })
        .map(Some)
    }

    /// One `config-renamed-rule` info notice for each allow directive that names a renamed id.
    fn renamed_directive_notices(&self) -> Result<Vec<Notice>, EngineError> {
        self.directives
            .renamed
            .iter()
            .map(|renamed| {
                let at = self.index.line_col(renamed.span.start())?;
                let line = NonZeroUsize::try_from(at.line())
                    .map_err(|e| EngineError::Internal(e.to_string()))?;
                let column = NonZeroUsize::try_from(at.column())
                    .map_err(|e| EngineError::Internal(e.to_string()))?;
                // The notice text comes from the config crate, which owns the code, so a
                // directive and a config key say the same thing.
                let source = slopvac_config::located_source(
                    slopvac_config::ConfigLayer::Directive,
                    Some(self.input.path.to_owned()),
                    at.line(),
                    at.column(),
                );
                let text =
                    slopvac_config::RenamedRule::new(&renamed.from, renamed.to, None, source);
                let message = slopvac_model::NoticeMessage::new(
                    KebabName::new(text.code())
                        .map_err(|e| EngineError::Internal(e.to_string()))?,
                    NonEmptyString::new(text.message())
                        .map_err(|e| EngineError::Internal(e.to_string()))?,
                );
                let mut notice = Notice::from_catalog_data(
                    NoticeLevel::Info,
                    message,
                    NoticeData::config_renamed_rule(
                        &renamed.from,
                        renamed.to,
                        Some(line),
                        Some(column),
                    ),
                );
                notice.path = Some(self.input.path.to_owned());
                Ok(notice)
            })
            .collect()
    }

    /// One `meta.invalid-suppression` error for each directive that does not hold.
    fn invalid_directives(&self) -> Result<Vec<Finding>, EngineError> {
        let plugin =
            PluginId::new(ENGINE_PLUGIN).map_err(|e| EngineError::Internal(e.to_string()))?;
        let rule_id = RuleId::new(format!("{ENGINE_PLUGIN}:{INVALID_SUPPRESSION}"))
            .map_err(|e| EngineError::Internal(e.to_string()))?;
        self.directives
            .invalid
            .iter()
            .map(|invalid| {
                self.finding(Candidate {
                    rule_id: &rule_id,
                    plugin: &plugin,
                    category: CategoryName::of(
                        &plugin,
                        &CategoryId::new("meta")
                            .map_err(|e| EngineError::Internal(e.to_string()))?,
                    ),
                    severity: Severity::Error,
                    message: invalid.message.clone(),
                    span: invalid.span,
                    matched_text: self.input.source[invalid.span.start()..invalid.span.end()]
                        .to_owned(),
                    why: None,
                    ai_signal: AiSignal::None,
                    fix: None,
                    extra_context: None,
                    covering: Vec::new(),
                })
            })
            .collect()
    }
}

/// `replacement` in the case of `original`: upper case after an upper-case match, a
/// capital first letter after a capitalised one.
fn preserve_case(original: &str, replacement: &str) -> String {
    let cased = original.chars().any(char::is_uppercase);
    if cased && !original.chars().any(char::is_lowercase) {
        return replacement.to_uppercase();
    }
    if original.chars().next().is_some_and(char::is_uppercase) {
        let mut chars = replacement.chars();
        if let Some(first) = chars.next() {
            return first.to_uppercase().chain(chars).collect();
        }
    }
    replacement.to_owned()
}

/// Read an RST file. A file that cannot be read is an empty document with a warning
/// notice, so the run is incomplete and the file is never skipped silently. The flag is true
/// when the file could not be read.
fn parse_rst(adapter: &RstAdapter, input: &Input<'_>, extra: &mut Vec<Notice>) -> (Parsed, bool) {
    let make = |level, message: &EngineNotice| {
        let mut notice = notice(level, message);
        notice.path = Some(input.path.to_owned());
        notice
    };
    match adapter.parse(input.source) {
        Ok(parsed) => {
            for n in parsed.notices {
                let level = if n.warning {
                    NoticeLevel::Warning
                } else {
                    NoticeLevel::Info
                };
                let message = if n.warning {
                    EngineNotice::RstUnplaced { message: n.message }
                } else {
                    EngineNotice::RstLinePrecise { message: n.message }
                };
                extra.push(make(level, &message));
            }
            (parsed.document, false)
        }
        Err(error) => {
            let message = RstError::message(&error, &[std::path::Path::new(input.path)]);
            let message = if error.is_missing() {
                EngineNotice::RstConverterMissing { message }
            } else {
                EngineNotice::RstUnchecked { message }
            };
            extra.push(make(NoticeLevel::Warning, &message));
            (Parsed::default(), true)
        }
    }
}

/// The genre of a document under `assignments`, with the genre a `[[genres]]` block gave when
/// the document's own declaration chose another one.
fn choose_genre(
    registry: &GenreRegistry,
    assignments: &[GenreAssignment],
    input: &Input<'_>,
    parsed: &Parsed,
    prepared: &Prepared<'_>,
    front_matter: Option<&FrontMatter<'_>>,
) -> Result<(GenreResult, Option<String>), EngineError> {
    let found = resolve_genre(registry, assignments, input, parsed, prepared, front_matter)?;
    let assigned = found.assigned.clone();
    let result = GenreResult {
        id: GenreRef::new(found.id).map_err(|e| EngineError::Internal(e.to_string()))?,
        source: match found.source {
            slopvac_context::GenreSource::Explicit => GenreSource::Explicit,
            slopvac_context::GenreSource::Detected => GenreSource::Detected,
            slopvac_context::GenreSource::Default => GenreSource::Default,
        },
        reasons: found
            .reasons
            .into_iter()
            .map(|r| {
                Ok(GenreReason {
                    signal: KebabName::new(r.signal)
                        .map_err(|e| EngineError::Internal(e.to_string()))?,
                    detail: r.detail,
                })
            })
            .collect::<Result<_, EngineError>>()?,
    };
    Ok((result, assigned))
}

/// What [`Engine::detect_genre`] and [`Engine::explain_genre`] choose a genre over: the front
/// matter of `pre`, and the text that the lint of the document detects its genre over. The
/// choice reads no sentence, so the read splits no block (see [`Prepared::unsplit`]).
fn genre_read<'a>(
    input: &Input<'a>,
    pre: &'a Preparsed,
) -> Result<(Option<FrontMatter<'a>>, Prepared<'a>), EngineError> {
    // A block that does not parse declares nothing here, as in `Engine::lint`: the host reads
    // and reports the `slopvac:` block's errors itself.
    let front_matter = pre.front_matter(input.source);
    let text = pre
        .masked
        .as_ref()
        .map_or(input.source, |(_, lexical)| lexical.as_str());
    let prepared = Prepared::unsplit(text, &pre.parsed)?;
    Ok((front_matter, prepared))
}

/// The genre registry's choice for a document under `assignments`, with its scores: what
/// [`choose_genre`] and [`Engine::explain_genre`] both read.
fn resolve_genre(
    registry: &GenreRegistry,
    assignments: &[GenreAssignment],
    input: &Input<'_>,
    parsed: &Parsed,
    prepared: &Prepared<'_>,
    front_matter: Option<&FrontMatter<'_>>,
) -> Result<slopvac_context::GenreResult, EngineError> {
    let opts = ResolveOptions {
        assignments,
        relative_path: input.relative_path,
        declared: DeclaredGenre::Given(input.declared_genre),
    };
    tagging::genre(
        registry,
        &opts,
        input.path,
        input.source,
        parsed,
        prepared,
        front_matter,
    )
    .map_err(|e| EngineError::from_context(&e))
}

/// A digest of `text`, to tell that a read belongs to the text it is used with. It is not a
/// security boundary.
fn digest(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// A document read once: its front matter block, its parse and the notices the parse raised.
/// Build it with [`Engine::preparse`], choose the genre from it with [`Engine::detect_genre`],
/// and hand it to the engine with [`Input::with_preparsed`], so the engine does not read the
/// text again. It is valid only for the text and kind it was read from: [`Engine::lint`]
/// refuses any other input.
#[derive(Debug)]
pub struct Preparsed {
    /// What the document was read from, so a read can be refused for another input.
    kind: Kind,
    len: usize,
    digest: u64,
    front: Option<frontmatter_spans::Block>,
    /// The tree of `front`, parsed once. `None` when there is no block or it is malformed.
    front_root: Option<frontmatter_spans::Node>,
    parsed: Parsed,
    /// The text of a code-comment file with all but comment text blanked, and the same with
    /// directive text kept.
    masked: Option<(String, String)>,
    extra: Vec<Notice>,
    /// The file is RST and its read failed.
    failed: bool,
}

impl Preparsed {
    /// Read `input`. `rst` reads reStructuredText files.
    ///
    /// # Errors
    /// The parse errors that [`Engine::lint`] reports for the same input.
    fn read(input: &Input<'_>, rst: &RstAdapter) -> Result<Self, EngineError> {
        count_preparse_read();
        // Front matter is metadata, not prose: the parser reads only what follows it.
        let front = match input.kind {
            Kind::Diagram(_) | Kind::Rst | Kind::Html | Kind::Comments(_) => None,
            Kind::Markdown | Kind::Mdx => detect(input.source),
        };
        let front_root = match &front {
            Some(block) => crate::front::read(input.source, block)?,
            None => None,
        };
        // The config reader reads front matter from every kind but HTML, so a parser failure
        // there makes the run incomplete whether or not the engine reads the block itself.
        if input.kind != Kind::Html {
            crate::front::check_recognised(input.source, front.as_ref())?;
        }
        let body_start = front.as_ref().map_or(0, |b| b.body_start);
        let body = Span::new(body_start, input.source.len())?;
        let mut extra = Vec::new();
        let mut masked = None;
        let mut failed = false;
        let parsed = match input.kind {
            Kind::Markdown => parse_markdown(input.source, body)?,
            Kind::Mdx => parse_mdx(input.source, body)?,
            Kind::Rst => {
                let (parsed, unread) = parse_rst(rst, input, &mut extra);
                failed = unread;
                parsed
            }
            Kind::Html => html_file(input.source, body)?,
            Kind::Diagram(_) => Parsed::default(),
            Kind::Comments(language) => {
                let text = comments::read(input.source, language)?;
                masked = Some((text.masked, text.lexical));
                text.parsed
            }
        };
        let index = SourceIndex::new(input.source, input.bom);
        let parsed = with_html_prose(input.source, &index, parsed)?;
        Ok(Self {
            kind: input.kind,
            len: input.source.len(),
            digest: digest(input.source),
            front,
            front_root,
            parsed,
            masked,
            extra,
            failed,
        })
    }

    /// Whether the read of an RST file failed: the converter was missing or broke, and the
    /// document is empty with a warning. A caller that keeps reads for reuse keeps only the
    /// ones that did not fail, so the lint reads the file again and finds the converter a
    /// later engine finds.
    #[must_use]
    pub const fn failed(&self) -> bool {
        self.failed
    }

    /// Refuse a read made from other text or another kind of file: its spans would not fit
    /// the input.
    fn check(&self, input: &Input<'_>) -> Result<(), EngineError> {
        if self.kind == input.kind
            && self.len == input.source.len()
            && self.digest == digest(input.source)
        {
            Ok(())
        } else {
            Err(EngineError::Internal(
                crate::messages::EnginePhrase::PreparsedMismatch.text(),
            ))
        }
    }

    /// The front matter of `source`, the text this was read from, without a new parse.
    fn front_matter<'a>(&self, source: &'a str) -> Option<FrontMatter<'a>> {
        let (block, root) = self.front.as_ref().zip(self.front_root.as_ref())?;
        Some(crate::front::tree(source, block, root))
    }

    fn front_span(&self) -> Option<Span> {
        let block = self.front.as_ref()?;
        #[expect(
            clippy::expect_used,
            reason = "a span that starts at 0 cannot end before it starts"
        )]
        let span = Span::new(0, block.body_start).expect("0 <= body start");
        (!span.is_empty()).then_some(span)
    }
}

/// The Unicode em and en dashes in `source`, limited to the lines in `ranges` (one-based,
/// inclusive) when a changed-line scope is active.
pub(crate) fn count_unicode_dashes(source: &str, ranges: Option<&[RangeInclusive<u32>]>) -> usize {
    let is_dash = |c: char| matches!(c, '\u{2014}' | '\u{2013}');
    let Some(ranges) = ranges else {
        return source.chars().filter(|c| is_dash(*c)).count();
    };
    source
        .split('\n')
        .zip(1u32..)
        .filter(|(_, n)| ranges.iter().any(|r| r.contains(n)))
        .map(|(line, _)| line.chars().filter(|c| is_dash(*c)).count())
        .sum()
}

/// The lines of the counted matches as `{lines}` shows them: comma-separated in ascending
/// order, and past [`metrics::SHOWN_LINES`] lines, `+N more` for the rest.
fn shown_lines(lines: &metrics::MatchLines) -> String {
    let mut shown: Vec<String> = lines.shown.iter().map(usize::to_string).collect();
    if lines.more > 0 {
        shown.push(format!("+{} more", lines.more));
    }
    shown.join(", ")
}
