//! The linting engine that applies rules to documents.
//!
//! [`Engine::lint`] takes one [`Input`] and returns the report [`slopvac_model::Document`]:
//!
//! 1. `frontmatter-spans` finds the front matter, so the parser reads only the body.
//! 2. `slopvac-parse` splits the body into blocks with a projection from prose to source.
//! 3. Each active rule matches in the units its `scope` selects. A projected match maps
//!    back to a source [`slopvac_model::Span`].
//! 4. Filters drop a match: the allowlist, all-caps text, the rule's skipped blocks and
//!    inline code, context gates, exception detectors ([`Detectors`]) and inline
//!    directives.
//! 5. [`score_document`] turns the findings into category scores, a document score and a
//!    gate.
//!
//! [`Engine::lint_all`] runs many inputs with rayon and keeps their order. Output is
//! deterministic: findings sort by position and rule id.
//!
//! Metric rules measure a sentence, a paragraph or the document and report a finding with a
//! line and no source range, as 2.x did.
//!
//! The settings come from the resolved configuration as plain data ([`Settings`]). Rule
//! kinds the engine does not run yet (the metrics it does not measure) are skipped, and each
//! document says so in an `info` notice. A capitalization rule in a
//! style other than sentence is skipped with a `warning` notice, which makes the check
//! incomplete.
//!
//! Structure rules run by check name. `heading-hierarchy` flags a skipped heading level. A
//! structure check the engine does not know is reported in the `info` notice of rules that
//! did not run.
//!
//! Vocabulary rules enforce a word blocklist ([`Engine::with_blocklist`]) on the
//! part-of-speech tagger of `slopvac-pos`. One rule owns the sweep. Without a blocklist
//! they do not run, and a notice says so.
//!
//! [`fix_document`] and [`fix_file`] apply the single-replacement substitutions that a run
//! found, atomically and never over code, links or front matter. [`unified_diff`] renders a
//! dry run.
//!
//! Term-casing rules ([`terms_rule_set`]) flag a term spelled in the wrong case, such as
//! `Github`, on the terms of [`Engine::with_terms`]. Inline code and the rule's excluded
//! blocks are never checked.
//!
//! [`skip_ranges`] is the reusable part for other crates: the source ranges a rule skips.
//! [`discover`] finds the files to lint. [`diff_scope`] finds the lines a branch or the
//! work tree changed, to scope findings and fixes to them.
#![allow(
    clippy::allow_attributes_without_reason,
    clippy::expect_used,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]

mod binary;
mod capitalization;
pub mod cases;
mod comments;
mod commit;
mod context_text;
mod diagrams;
pub mod diff_scope;
mod directives;
pub mod discover;
mod exceptions;
mod extracted;
mod file;
mod fix;
mod front;
mod hooks;
mod lint;
mod matcher_work;
mod matching;
mod messages;
mod metrics;
mod pos;
mod prepare;
mod protect;
pub mod rst;
mod score;
mod settings;
mod skip;
mod structure;
mod tagging;
mod term_patterns;
mod terms;

pub use binary::{BinaryExtractor, BinaryInput, BinaryRead, HookFailure, builtin_binary_extractor};
#[cfg(feature = "test-counters")]
#[doc(hidden)]
pub use binary::{binary_extractions, binary_notice_comparisons, binary_offset_steps};
pub use commit::{AclCheckFailed, MAX_FILE_BYTES, Refusal, Root, RootChanged, Step};
pub use diagrams::{
    DiagramChecker, DiagramHit, DiagramInput, DiagramRule, SignalChecker, diagram_rule_set,
};
pub use directives::{
    allow_directive, checked_allow_directive, disable_directive, disable_next_line_directive,
    enable_directive,
};
#[cfg(feature = "test-counters")]
#[doc(hidden)]
pub use exceptions::proper_noun_scans;
#[cfg(feature = "test-counters")]
#[doc(hidden)]
pub use exceptions::quotation_scans;
pub use exceptions::{Detector, Detectors, DuplicateDetector, MatchSite, TextOrigin};
pub use extracted::{
    ExtractedInput, ExtractedSegment, FixPluginLimit, fix_extracted_unavailable, fix_plugin_budget,
    fix_plugin_protected,
};
pub use file::{
    FileContext, FileFix, FileResult, PluginFixes, fix_file, fix_file_in, fix_file_with,
};
pub use fix::{
    FixError, FixReport, PluginFix, SkipReason, Skipped, fix_document, fix_document_with,
    unified_diff,
};
pub use hooks::{CodeScorer, CodeTagger, hook_failed_text};
pub use lint::{Engine, EngineError, Input, Kind, LintOutcome, Preparsed, extract_code};
#[cfg(feature = "test-counters")]
#[doc(hidden)]
pub use lint::{
    heading_type_visits, nearby_block_visits, preparse_reads, prose_finding_bytes, sentence_probes,
    term_probes,
};
#[cfg(feature = "test-counters")]
#[doc(hidden)]
pub use matcher_work::matcher_entries;
#[cfg(feature = "test-counters")]
#[doc(hidden)]
pub use matching::{allowlist_lowerings, allowlist_occurrence_lists};
pub use messages::{detail_entries, notice_entries, phrase_entries, refusal_entries, text_entries};
pub use metrics::{BuiltInMetrics, MetricFacts};
#[cfg(feature = "test-counters")]
#[doc(hidden)]
pub use pos::{
    pos_neighbour_tables, pos_neighbour_tables_alive, pos_neighbour_visits, pos_tag_passes,
};
pub use score::{CategoryInfo, Scoring, score_document, score_document_counting};
pub use settings::{CategoryDials, Level, Mode, Settings, Thresholds};
#[cfg(feature = "test-counters")]
#[doc(hidden)]
pub use skip::inline_code_probes;
pub use skip::{SkipRanges, skip_ranges};
/// The meter and the search error of a [`check_term_pattern`] pattern, so a caller can search
/// it as the engine does.
pub use slopvac_text::{MeteredError, WorkMeter};
#[cfg(feature = "test-counters")]
#[doc(hidden)]
pub use tagging::take_split_visits;
pub use term_patterns::{
    CompiledTermPatterns, MAX_GROUP_TERM_PATTERNS, MAX_TERM_PATTERN_BYTES, MAX_TERM_PATTERN_SPANS,
    MAX_TERM_PATTERN_WORK, SlowTermPattern, TERM_PATTERN_WORK_FLOOR, TERM_PATTERN_WORK_PER_BYTE,
    TERM_PATTERN_WORK_PER_PATTERN_BYTE, TermPatternPlace, TermPatternRefusal, check_term_pattern,
    work_budget as term_pattern_work_budget,
};
#[cfg(feature = "test-counters")]
#[doc(hidden)]
pub use term_patterns::{last_term_pattern_work, term_pattern_compiles};
pub use terms::terms_rule_set;

/// The plugin id of the built-in core rules, the prefix of every built-in rule id: the term-casing
/// and diagram rule sets take it, so their rules read `core:terms.casing` and `core:diagram.*`.
pub const CORE_PLUGIN: &str = "core";
