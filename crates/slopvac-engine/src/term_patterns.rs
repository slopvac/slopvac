//! The `patterns` of the terms files: PCRE2 patterns whose matches exempt their span from the
//! lexical rules, as an occurrence of a term does (`docs/contract/plugins.md`, section 6).
//!
//! A pattern is checked at load: a length cap, a compile under the `slopvac-pcre2` limits, and
//! the refusal of a pattern that can match an empty string. A match that consumes no text,
//! which `\K` or a lookaround can still give, exempts nothing. Every search of the patterns on
//! one document spends one work meter, so no pattern shape can make a document's searches
//! cost more than its work budget ([`work_budget`]). A nested repeat or a backreference only
//! earns a warning at load.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::{ControlFlow, Range};
use std::sync::Arc;

use slopvac_rules::MAX_AUTHORED_PATTERN_BYTES;
use slopvac_terms::{EntryProblem, TermPattern};
use slopvac_text::{MeteredError, MeteredPattern, SlowShape, TextError, WorkMeter};

use crate::prepare::BlockText;

// The problem text of `slopvac-terms` names the cap.
const _: () = assert!(MAX_AUTHORED_PATTERN_BYTES == 8192);

/// Compile one pattern of a terms file, or say why it is refused.
///
/// # Errors
/// The [`EntryProblem`] of the refusal: too long, invalid, able to match an empty string,
/// calling a group by recursion or as a subroutine, holding a script run, or matching an
/// extended grapheme cluster with `\X`.
pub fn check_term_pattern(source: &str) -> Result<MeteredPattern, EntryProblem> {
    if source.len() > MAX_AUTHORED_PATTERN_BYTES {
        return Err(EntryProblem::PatternTooLong);
    }
    count_term_pattern_compile();
    let pattern = MeteredPattern::new(source, false).map_err(|_| EntryProblem::PatternInvalid)?;
    // The work meter does not bound PCRE2's walk of the open recursion frames at a call
    // inside a call (`MeteredRegex::calls_group`), its rescan of a script run at each exit of
    // the group (`MeteredRegex::holds_script_run`), nor the grapheme cluster of any length
    // that `\X` reads (`MeteredRegex::holds_grapheme_cluster`), so an authored pattern may
    // hold none of them. PCRE2 cannot always tell whether a call matches an empty string, so
    // these refusals come first and name the construct.
    if pattern.calls_group() {
        return Err(EntryProblem::PatternCallsGroup);
    }
    if pattern.holds_script_run() {
        return Err(EntryProblem::PatternScriptRun);
    }
    if pattern.holds_grapheme_cluster() {
        return Err(EntryProblem::PatternGraphemeCluster);
    }
    if pattern.may_match_empty() {
        return Err(EntryProblem::PatternEmptyMatch);
    }
    Ok(pattern)
}

#[cfg(feature = "test-counters")]
thread_local! {
    /// Terms patterns compiled on this thread.
    static TERM_PATTERN_COMPILES: Cell<usize> = const { Cell::new(0) };
}

#[cfg(feature = "test-counters")]
fn count_term_pattern_compile() {
    TERM_PATTERN_COMPILES.set(TERM_PATTERN_COMPILES.get() + 1);
}

#[cfg(not(feature = "test-counters"))]
const fn count_term_pattern_compile() {}

/// The terms patterns compiled so far on this thread. A test reads the difference across a
/// call to see how many patterns it compiled.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn term_pattern_compiles() -> usize {
    TERM_PATTERN_COMPILES.get()
}

/// How many terms-pattern matches one document may hold, by default. A match is kept as a
/// byte range of 16 bytes, so the budget bounds the index at 16 MiB however many patterns
/// match how often (`docs/contract/policies.md`, section 1.9).
pub const MAX_TERM_PATTERN_SPANS: usize = 1 << 20;

/// How many patterns the terms files of one engine, the project's and the plugins', may hold
/// together: four full terms files of [`slopvac_terms::MAX_TERM_PATTERNS`]
/// (`docs/contract/policies.md`, section 1.9).
pub const MAX_GROUP_TERM_PATTERNS: usize = 256;

/// Work units the terms patterns of one document may spend for each byte of its source,
/// whatever the number of patterns. With [`TERM_PATTERN_WORK_PER_PATTERN_BYTE`] and
/// [`TERM_PATTERN_WORK_FLOOR`] it makes the [`work_budget`] of the document
/// (`docs/contract/policies.md`, section 1.9, `term-pattern-work`).
pub const TERM_PATTERN_WORK_PER_BYTE: u64 = 256;

/// Further work units per byte of the source for each pattern of the engine.
pub const TERM_PATTERN_WORK_PER_PATTERN_BYTE: u64 = 128;

/// Work units any document may spend, whatever its size: 1 Mi.
pub const TERM_PATTERN_WORK_FLOOR: u64 = 1 << 20;

/// The most work units one document may spend, whatever its size and the number of patterns:
/// 2^34.
pub const MAX_TERM_PATTERN_WORK: u64 = 1 << 34;

/// The work units the searches of `patterns` terms patterns may spend on a document of
/// `source_len` bytes: (256 + 128 × `patterns`) per byte, plus 1 Mi, at most 2^34. A unit is a
/// PCRE2 callout, a byte that the subject position moves between two callouts, or a byte that
/// a backreference, `\X` or counted repeat may read ahead (`slopvac_pcre2::WorkMeter`).
#[must_use]
pub fn work_budget(source_len: usize, patterns: usize) -> u64 {
    let per_byte = TERM_PATTERN_WORK_PER_PATTERN_BYTE
        .saturating_mul(patterns as u64)
        .saturating_add(TERM_PATTERN_WORK_PER_BYTE);
    per_byte
        .saturating_mul(source_len as u64)
        .saturating_add(TERM_PATTERN_WORK_FLOOR)
        .min(MAX_TERM_PATTERN_WORK)
}

/// How many bytes the compiled patterns of every terms file of an engine may take together, by
/// default, as PCRE2 reports each (`PCRE2_INFO_SIZE`): 16 MiB. A lint run charges the engines of
/// all its settings groups against this one budget ([`CompiledTermPatterns::after_spent`]). A
/// terms file holds at most 64 patterns of at most 8,192 bytes, so the budget bounds the compile
/// work and memory of any number of terms files (`docs/contract/policies.md`, section 1.9).
pub const MAX_TERM_PATTERN_BYTES: usize = 16 * 1024 * 1024;

/// Where a terms pattern comes from: its terms file, as the run shows it, and its place among
/// the `patterns` of that file, one-based.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TermPatternPlace {
    /// The terms file, as the run shows it: a path relative to the project root, or
    /// `plugin:<id>/<path>` for a plugin's file.
    pub file: String,
    /// The place of the pattern among the `patterns` of its file, one-based.
    pub entry: usize,
}

/// A terms pattern with a shape whose search work can grow fast with a document, for the
/// load-time warning (`term-pattern-slow`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlowTermPattern {
    /// Where the pattern comes from.
    pub place: TermPatternPlace,
    /// The shape.
    pub shape: SlowShape,
}

impl SlowTermPattern {
    /// The `warning` `term-pattern-slow` notice that names the pattern and its terms file, in
    /// its message and its `path`.
    #[must_use]
    pub fn notice(&self) -> slopvac_model::Notice {
        let shape = match self.shape {
            SlowShape::Backreference => crate::messages::EngineText::ShapeBackreference,
            _ => crate::messages::EngineText::ShapeNestedRepeat,
        };
        let mut notice = crate::lint::notice(
            slopvac_model::NoticeLevel::Warning,
            &crate::messages::EngineNotice::TermPatternSlow {
                entry: self.place.entry,
                file: self.place.file.clone(),
                shape: shape.to_string(),
            },
        );
        notice.path = Some(self.place.file.clone());
        notice
    }
}

/// Why a pattern of a terms file did not join a [`CompiledTermPatterns`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermPatternRefusal {
    /// The pattern at `entry`, one-based among the patterns of its file, is refused for
    /// `problem`.
    Pattern {
        /// The place of the pattern in its file, one-based.
        entry: usize,
        /// Why the pattern is refused.
        problem: EntryProblem,
    },
    /// The pattern at `pattern`, one-based among the patterns of every file added, would take
    /// the set past `limit` patterns.
    Count {
        /// The patterns the set may hold.
        limit: usize,
        /// The place of the pattern among the patterns of every file added, one-based.
        pattern: usize,
    },
    /// The pattern at `pattern`, one-based among the patterns of every file added, would take
    /// the compiled patterns past `limit` bytes.
    Bytes {
        /// The byte budget of the set.
        limit: usize,
        /// The place of the pattern among the patterns of every file added, one-based.
        pattern: usize,
    },
}

/// The patterns of a set of terms files, in rank order, at most [`MAX_GROUP_TERM_PATTERNS`],
/// each checked and compiled once against one budget of compiled bytes. Each pattern is charged
/// its compiled size before it is kept, so the first pattern past the budget stops the set and
/// no later pattern compiles. A pattern past the count, or that comes when no byte is left,
/// which no compiled pattern fits, is refused before it compiles. The debug form lists the
/// pattern sources.
pub struct CompiledTermPatterns {
    patterns: Vec<MeteredPattern>,
    places: Vec<TermPatternPlace>,
    sources: Vec<String>,
    slow: Vec<SlowTermPattern>,
    used: usize,
    limit: usize,
}

impl Default for CompiledTermPatterns {
    fn default() -> Self {
        Self::with_byte_budget(MAX_TERM_PATTERN_BYTES)
    }
}

impl CompiledTermPatterns {
    /// An empty set whose compiled patterns may take at most `limit` bytes together.
    #[must_use]
    pub const fn with_byte_budget(limit: usize) -> Self {
        Self {
            patterns: Vec::new(),
            places: Vec::new(),
            sources: Vec::new(),
            slow: Vec::new(),
            used: 0,
            limit,
        }
    }

    /// The same set, with `spent` bytes of its budget already taken: the budget is that of a run,
    /// and the sets compiled before this one in the run took them. A pattern past the budget is
    /// refused with the run's `limit`, as in one set.
    #[must_use]
    pub const fn after_spent(mut self, spent: usize) -> Self {
        self.used = spent;
        self
    }

    /// The compiled bytes charged against the budget: the patterns of the set, and what
    /// [`after_spent`](Self::after_spent) says the run spent before it.
    #[must_use]
    pub const fn spent(&self) -> usize {
        self.used
    }

    /// Check and compile the patterns of one terms file, shown as `file`, after those already
    /// in the set.
    ///
    /// # Errors
    /// The first refused pattern, by its place in `patterns`, or the first pattern past the
    /// count or the byte budget, by its place in the set. The set is then incomplete, and the
    /// caller drops it.
    pub fn add_file(
        &mut self,
        file: &str,
        patterns: &[TermPattern],
    ) -> Result<(), TermPatternRefusal> {
        for (index, p) in patterns.iter().enumerate() {
            if self.patterns.len() >= MAX_GROUP_TERM_PATTERNS {
                return Err(TermPatternRefusal::Count {
                    limit: MAX_GROUP_TERM_PATTERNS,
                    pattern: self.patterns.len() + 1,
                });
            }
            let past = || TermPatternRefusal::Bytes {
                limit: self.limit,
                pattern: self.patterns.len() + 1,
            };
            if self.used >= self.limit {
                return Err(past());
            }
            let pattern =
                check_term_pattern(&p.pattern).map_err(|problem| TermPatternRefusal::Pattern {
                    entry: index + 1,
                    problem,
                })?;
            let used = self.used.saturating_add(pattern.compiled_size());
            if used > self.limit {
                return Err(past());
            }
            let place = TermPatternPlace {
                file: file.to_owned(),
                entry: index + 1,
            };
            if let Some(shape) = pattern.slow_shape() {
                self.slow.push(SlowTermPattern {
                    place: place.clone(),
                    shape,
                });
            }
            self.used = used;
            self.patterns.push(pattern);
            self.places.push(place);
            self.sources.push(p.pattern.clone());
        }
        Ok(())
    }

    /// How many patterns the set holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.patterns.len()
    }

    /// Whether the set holds no pattern.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    /// The compiled size of each pattern of the set, in rank order: what it is charged against
    /// the byte budget.
    pub fn compiled_sizes(&self) -> impl Iterator<Item = usize> + '_ {
        self.patterns.iter().map(MeteredPattern::compiled_size)
    }

    /// The patterns of the set with a slow shape, in rank order.
    #[must_use]
    pub fn slow(&self) -> &[SlowTermPattern] {
        &self.slow
    }
}

impl std::fmt::Debug for CompiledTermPatterns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(&self.sources).finish()
    }
}

/// Why the terms-pattern scan of a document did not complete. A pattern is named by its index
/// among the engine's patterns.
#[derive(Debug, Clone)]
pub(crate) enum ScanError {
    /// A pattern failed to match, as at a match limit.
    Match { pattern: usize, source: TextError },
    /// The patterns matched more often than the span budget, the payload, allows.
    Spans(usize),
    /// A pattern's search spent the document's work budget, `limit` units.
    Work { pattern: usize, limit: u64 },
}

/// The compiled patterns of an engine's terms files, with the span budget of one document, the
/// work budget of a document in place of [`work_budget`] when a caller sets one, and the byte
/// budget of the compiled patterns.
#[derive(Clone)]
pub(crate) struct TermPatterns {
    patterns: Arc<[MeteredPattern]>,
    places: Arc<[TermPatternPlace]>,
    slow: Arc<[SlowTermPattern]>,
    span_budget: usize,
    work_limit: Option<u64>,
    byte_budget: usize,
}

impl Default for TermPatterns {
    fn default() -> Self {
        Self {
            patterns: Arc::default(),
            places: Arc::default(),
            slow: Arc::default(),
            span_budget: MAX_TERM_PATTERN_SPANS,
            work_limit: None,
            byte_budget: MAX_TERM_PATTERN_BYTES,
        }
    }
}

impl TermPatterns {
    /// `compiled` in place of these patterns, under the same budgets.
    pub(crate) fn with_compiled(self, compiled: CompiledTermPatterns) -> Self {
        Self {
            patterns: compiled.patterns.into(),
            places: compiled.places.into(),
            slow: compiled.slow.into(),
            ..self
        }
    }

    /// The same patterns with `limit` compiled bytes allowed for the patterns that
    /// [`Engine::with_term_patterns`](crate::Engine::with_term_patterns) and
    /// [`Engine::with_term_files`](crate::Engine::with_term_files) compile next.
    pub(crate) fn with_byte_budget(self, limit: usize) -> Self {
        Self {
            byte_budget: limit,
            ..self
        }
    }

    /// The compiled bytes the patterns of the engine may take together.
    pub(crate) const fn byte_budget(&self) -> usize {
        self.byte_budget
    }

    /// The same patterns with `limit` work units allowed on any document.
    pub(crate) fn with_work_limit(self, limit: u64) -> Self {
        Self {
            work_limit: Some(limit),
            ..self
        }
    }

    /// The same patterns with `limit` matches allowed in one document.
    pub(crate) fn with_span_budget(self, limit: usize) -> Self {
        Self {
            span_budget: limit,
            ..self
        }
    }

    /// The patterns with a slow shape, in rank order.
    pub(crate) fn slow(&self) -> &[SlowTermPattern] {
        &self.slow
    }

    /// Where the pattern at `index` comes from.
    pub(crate) fn place(&self, index: usize) -> TermPatternPlace {
        self.places.get(index).cloned().unwrap_or(TermPatternPlace {
            file: String::new(),
            entry: index + 1,
        })
    }

    /// Append to `out` the byte ranges of the matches in `text` that consume text, in no
    /// particular order. Each search spends `meter`, and each match is taken from `left`, the
    /// matches the document may still hold, as it is found.
    ///
    /// # Errors
    /// A match error, such as a match limit, [`ScanError::Work`] when a search spends the
    /// meter, or [`ScanError::Spans`] at the first match past the span budget. The caller must
    /// not read the scan as complete.
    fn spans_into(
        &self,
        text: &str,
        meter: &mut WorkMeter,
        left: &Cell<usize>,
        out: &mut Vec<Range<usize>>,
    ) -> Result<(), ScanError> {
        for (index, pattern) in self.patterns.iter().enumerate() {
            let flow = pattern
                .try_for_each_match(text, meter, |r| {
                    if r.start == r.end {
                        return ControlFlow::Continue(());
                    }
                    let Some(rest) = left.get().checked_sub(1) else {
                        return ControlFlow::Break(());
                    };
                    left.set(rest);
                    out.push(r);
                    ControlFlow::Continue(())
                })
                .map_err(|e| match e {
                    MeteredError::WorkBudget { limit } => ScanError::Work {
                        pattern: index,
                        limit,
                    },
                    MeteredError::Match(source) => ScanError::Match {
                        pattern: index,
                        source,
                    },
                })?;
            if flow.is_break() {
                return Err(ScanError::Spans(self.span_budget));
            }
        }
        Ok(())
    }
}

/// The terms-pattern matches of one document, found once for each text a frame reads: the
/// projection of a block, which the `prose` and `document` scopes share, and the source, which
/// `raw` rules read. The projections and the source each have the span budget, so a rule of a
/// second scope never charges a match again. Every search of the document spends one work
/// meter, and a block whose matches are already found is not searched again.
pub(crate) struct DocumentScan<'p> {
    patterns: &'p TermPatterns,
    /// The work the searches of the document may still spend.
    meter: RefCell<WorkMeter>,
    /// The matches the projections of the document may still hold.
    projection_left: Cell<usize>,
    /// The matches the source of the document may still hold.
    source_left: Cell<usize>,
    /// The matches found in the projection of each block, by block index, in its offsets.
    by_block: RefCell<HashMap<usize, Vec<Range<usize>>>>,
}

impl<'p> DocumentScan<'p> {
    /// A scan of one document of `source_len` bytes with the full budgets of `patterns`.
    pub(crate) fn new(patterns: &'p TermPatterns, source_len: usize) -> Self {
        let limit = patterns
            .work_limit
            .unwrap_or_else(|| work_budget(source_len, patterns.patterns.len()));
        Self {
            patterns,
            meter: RefCell::new(WorkMeter::new(limit)),
            projection_left: Cell::new(patterns.span_budget),
            source_left: Cell::new(patterns.span_budget),
            by_block: RefCell::default(),
        }
    }

    /// Append to `out` the matches in `text`, which `which` names, as
    /// [`TermPatterns::spans_into`] finds them. The matches of a block's projection are found
    /// once; a later call for that block copies them and searches nothing.
    ///
    /// # Errors
    /// As [`TermPatterns::spans_into`].
    pub(crate) fn spans_into(
        &self,
        which: BlockText,
        text: &str,
        out: &mut Vec<Range<usize>>,
    ) -> Result<(), ScanError> {
        let mut meter = self.meter.borrow_mut();
        let BlockText::Projection(index) = which else {
            return self
                .patterns
                .spans_into(text, &mut meter, &self.source_left, out);
        };
        if let Some(found) = self.by_block.borrow().get(&index) {
            out.extend_from_slice(found);
            return Ok(());
        }
        let mut found = Vec::new();
        self.patterns
            .spans_into(text, &mut meter, &self.projection_left, &mut found)?;
        out.extend_from_slice(&found);
        self.by_block.borrow_mut().insert(index, found);
        Ok(())
    }
}

#[cfg(feature = "test-counters")]
thread_local! {
    /// The work units that the terms-pattern searches of the last document linted on this
    /// thread spent.
    static LAST_DOCUMENT_WORK: Cell<u64> = const { Cell::new(0) };
}

#[cfg(feature = "test-counters")]
impl Drop for DocumentScan<'_> {
    fn drop(&mut self) {
        LAST_DOCUMENT_WORK.set(self.meter.borrow().used());
    }
}

/// The work units that the terms-pattern searches of the last document linted on this thread
/// spent. A test reads it after a lint to see how far the document stayed inside its budget.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn last_term_pattern_work() -> u64 {
    LAST_DOCUMENT_WORK.get()
}

impl std::fmt::Debug for TermPatterns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("TermPatterns")
            .field(&self.patterns.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

    use super::{
        MAX_TERM_PATTERN_WORK, TERM_PATTERN_WORK_FLOOR, TERM_PATTERN_WORK_PER_BYTE,
        TERM_PATTERN_WORK_PER_PATTERN_BYTE, work_budget,
    };
    use crate::Engine;
    use crate::settings::Settings;
    use slopvac_model::{GenreRef, GenreResult, GenreSource, NonEmptyString};
    use slopvac_terms::TermPattern;

    fn settings() -> Settings {
        Settings::new(
            NonEmptyString::new("normal").unwrap(),
            GenreResult {
                id: GenreRef::new("reference").unwrap(),
                source: GenreSource::Default,
                reasons: Vec::new(),
            },
        )
    }

    /// The work budget is (256 + 128 × patterns) units per byte, plus 1 Mi, capped at 2^34, as
    /// the policy table lists it.
    #[test]
    fn the_work_budget_is_the_documented_formula() {
        assert_eq!(TERM_PATTERN_WORK_PER_BYTE, 256);
        assert_eq!(TERM_PATTERN_WORK_PER_PATTERN_BYTE, 128);
        assert_eq!(TERM_PATTERN_WORK_FLOOR, 1_048_576);
        assert_eq!(MAX_TERM_PATTERN_WORK, 17_179_869_184);
        assert_eq!(work_budget(0, 25), 1_048_576);
        assert_eq!(work_budget(1_000, 25), 3_456_000 + 1_048_576);
        assert_eq!(work_budget(1_000, 256), 33_024_000 + 1_048_576);
        assert_eq!(work_budget(1 << 20, 256), MAX_TERM_PATTERN_WORK);
        assert_eq!(work_budget(usize::MAX, usize::MAX), MAX_TERM_PATTERN_WORK);
    }

    /// An engine starts from the budgets that the policy table lists, 1,048,576 matches and
    /// 16 MiB of compiled patterns, and setting its patterns keeps them.
    #[test]
    fn an_engine_starts_from_the_documented_budgets_and_keeps_them_with_patterns() {
        let engine = Engine::new(Vec::new(), settings()).unwrap();
        assert_eq!(engine.term_patterns.span_budget, 1_048_576);
        assert_eq!(engine.term_patterns.byte_budget, 16 * 1024 * 1024);
        assert_eq!(engine.term_patterns.work_limit, None);
        let engine = engine
            .with_term_patterns(
                "terms.toml",
                &[TermPattern {
                    pattern: r"\bACME-\d+\b".to_owned(),
                    description: None,
                }],
            )
            .unwrap();
        assert_eq!(engine.term_patterns.span_budget, 1_048_576);
        assert_eq!(engine.term_patterns.byte_budget, 16 * 1024 * 1024);
        assert_eq!(engine.term_patterns.work_limit, None);
    }
}
