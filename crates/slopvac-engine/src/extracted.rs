//! Files read through an `extractor` hook of a code plugin (hook wiring design, section 2).
//!
//! The host sends the whole UTF-8 file to the hook and gets prose segments back. [`Engine::lint_extracted`]
//! lints each segment as its own text run, so every segment is one document for the taggers,
//! and merges the results into one document for the file. A finding in a segment without
//! converted text maps exactly, at the segment's start plus its offset in the segment. A
//! finding in a segment with converted text maps to the whole segment span, because the
//! converted text has no byte-for-byte relation to the source. The segment's context becomes
//! a tag over the whole segment. A finding from an extracted file carries no fix.

use std::collections::BTreeSet;
use std::ops::{Range, RangeInclusive};

use slopvac_model::{
    BomMode, ContextTag, Contexts, Extent, Finding, Notice, NoticeLevel, SourceIndex, Span,
};

use crate::binary::HookFailure;
use crate::hooks::{SEGMENT_JOIN, SegmentScoring};
use crate::lint::{Counts, Engine, EngineError, Input, Kind, LintOutcome, notice};
use crate::messages::{EngineNotice, EngineText};

/// The code of a reply that breaks the contract's rules for the hook.
const OUTPUT_INVALID: &str = "plugin-output-invalid";

/// One segment of a file, as the extractor returned it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedSegment {
    /// The byte range of the segment in the file.
    pub span: Range<usize>,
    /// The context kind of the segment, a kebab-case name.
    pub context: String,
    /// The converted text, when it differs from the source.
    pub text: Option<String>,
}

/// One file to lint through an extractor hook.
///
/// The struct is `#[non_exhaustive]`: build one with [`ExtractedInput::new`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ExtractedInput<'a> {
    /// The path, as shown in the report.
    pub path: &'a str,
    /// The whole file, as it was sent to the hook.
    pub source: &'a str,
    /// The hook as `<plugin>:<hook>`, for the entry of a failed request.
    pub hook: &'a str,
    /// The path relative to the project root, for matching `[[genres]]` file patterns.
    pub relative_path: Option<&'a str>,
    /// The genre the file declares, already validated against the project's policy.
    pub declared_genre: Option<&'a str>,
    /// The changed lines of the file, one-based and inclusive. When set, the report keeps a
    /// finding whose mapped span touches one of them.
    pub changed_lines: Option<&'a [RangeInclusive<u32>]>,
}

impl<'a> ExtractedInput<'a> {
    /// A file read from disk, sent to the hook `hook`.
    #[must_use]
    pub const fn new(path: &'a str, source: &'a str, hook: &'a str) -> Self {
        Self {
            path,
            source,
            hook,
            relative_path: None,
            declared_genre: None,
            changed_lines: None,
        }
    }

    /// The same input with its path relative to the project root.
    #[must_use]
    pub const fn with_relative_path(mut self, relative_path: Option<&'a str>) -> Self {
        self.relative_path = relative_path;
        self
    }

    /// The same input with the genre it declares.
    #[must_use]
    pub const fn with_declared_genre(mut self, genre: Option<&'a str>) -> Self {
        self.declared_genre = genre;
        self
    }

    /// The same input with the lines `--diff` keeps.
    #[must_use]
    pub const fn with_changed_lines(mut self, lines: Option<&'a [RangeInclusive<u32>]>) -> Self {
        self.changed_lines = lines;
        self
    }
}

/// The notice that `--fix` leaves a file read through an extractor as it is, for `path`.
#[must_use]
pub fn fix_extracted_unavailable(path: &str) -> Notice {
    let mut notice = notice(
        NoticeLevel::Info,
        &EngineNotice::FixExtractedUnavailable {
            path: path.to_owned(),
        },
    );
    notice.path = Some(path.to_owned());
    notice
}

/// The notice that fixer plugins left `path` alone, because it is a protected path.
#[must_use]
pub fn fix_plugin_protected(path: &str) -> Notice {
    let mut notice = notice(
        NoticeLevel::Info,
        &EngineNotice::FixPluginProtected {
            path: path.to_owned(),
        },
    );
    notice.path = Some(path.to_owned());
    notice
}

/// The limit that the result of a fixer plugin would pass for one document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixPluginLimit {
    /// The most edits that the fixers of one document may return in all.
    Edits {
        /// The limit, in edits.
        max: usize,
    },
    /// The most text that the fixers of one document may insert in all.
    InsertedMib {
        /// The limit, in MiB.
        max: usize,
    },
}

impl FixPluginLimit {
    /// The limit as the notice names it, from the message registry.
    fn text(self) -> String {
        match self {
            Self::Edits { max } => EngineText::FixPluginLimitEdits { max }.to_string(),
            Self::InsertedMib { max } => EngineText::FixPluginLimitInserted { max }.to_string(),
        }
    }
}

/// The notice that the fixes of the fixer `hook` were dropped whole for `path`, because they
/// would push the document over `limit`.
#[must_use]
pub fn fix_plugin_budget(path: &str, hook: &str, limit: FixPluginLimit) -> Notice {
    let mut notice = notice(
        NoticeLevel::Info,
        &EngineNotice::FixPluginBudget {
            path: path.to_owned(),
            hook: hook.to_owned(),
            limit: limit.text(),
        },
    );
    notice.path = Some(path.to_owned());
    notice
}

/// Whether `segments` are in source order, non-overlapping, inside `source` and on character
/// boundaries, with a kebab-case context.
fn well_formed(source: &str, segments: &[ExtractedSegment]) -> bool {
    let mut end = 0;
    segments.iter().all(|s| {
        let ok = s.span.start >= end
            && s.span.start <= s.span.end
            && source.get(s.span.clone()).is_some()
            && ContextTag::new(s.context.as_str()).is_ok();
        end = s.span.end;
        ok
    })
}

/// The text a segment is linted as.
fn text_of<'s>(source: &'s str, segment: &'s ExtractedSegment) -> &'s str {
    segment
        .text
        .as_deref()
        .unwrap_or_else(|| source.get(segment.span.clone()).unwrap_or_default())
}

/// Keep the first of equal notices, in order.
fn push_unique(into: &mut Vec<Notice>, from: Vec<Notice>) {
    for n in from {
        if !into.contains(&n) {
            into.push(n);
        }
    }
}

impl Engine {
    /// Lint `input` from what its extractor hook returned: `read` holds the segments, or the
    /// failure of the request. Each segment is its own text run. A failed request, or segments
    /// that break the span rules, leave the file unchecked under the failure's code. No
    /// segments pass with the `extract-empty` notice. The scorers score the file once, on the
    /// segment texts in order joined by a blank line, and an empty extraction on empty text.
    ///
    /// # Errors
    /// The errors of [`Engine::lint`] for a segment, and of genre selection.
    pub fn lint_extracted(
        &self,
        input: &ExtractedInput<'_>,
        read: Result<Vec<ExtractedSegment>, HookFailure>,
    ) -> LintOutcome {
        let segments = match read {
            Ok(segments) if well_formed(input.source, &segments) => segments,
            Ok(_) => return self.extracted_unchecked(input, HookFailure::new(OUTPUT_INVALID)),
            Err(failure) => return self.extracted_unchecked(input, failure),
        };
        let joined = segments
            .iter()
            .map(|s| text_of(input.source, s))
            .collect::<Vec<_>>()
            .join(SEGMENT_JOIN);
        let mut detect = Input::new(input.path, &joined).with_bom(BomMode::Buffer);
        detect.relative_path = input.relative_path;
        detect.declared_genre = input.declared_genre;
        let chosen = self.choose_genre(&detect)?;
        let mut notices: Vec<Notice> = Vec::new();
        if segments.is_empty() {
            let mut empty = notice(
                NoticeLevel::Info,
                &EngineNotice::ExtractEmpty {
                    path: input.path.to_owned(),
                },
            );
            empty.path = Some(input.path.to_owned());
            notices.push(empty);
        }
        let index = SourceIndex::new(input.source, BomMode::Disk);
        let internal = |e: &dyn std::fmt::Display| EngineError::Internal(e.to_string());
        // Each finding at its place in the file, and at its place in the text the scorers read.
        let mut findings: Vec<(Finding, Finding)> = Vec::new();
        let mut scoring = SegmentScoring::default();
        // The ceiling counts the dashes in the file as the text path does, not the findings the
        // hook's segments produce, so it holds when the rule is off or a segment hides a dash.
        let mut counts = Counts {
            unicode_dashes: Some(crate::lint::count_unicode_dashes(
                input.source,
                input.changed_lines,
            )),
            ..Counts::default()
        };
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut unchecked: Vec<Notice> = Vec::new();
        for segment in &segments {
            let context = ContextTag::new(segment.context.as_str()).map_err(|e| internal(&e))?;
            let segment_text = text_of(input.source, segment);
            scoring.push(segment_text);
            let mut text = Input::new(input.path, segment_text)
                .with_kind(Kind::Markdown)
                .with_bom(BomMode::Buffer);
            text.relative_path = input.relative_path;
            text.declared_genre = input.declared_genre;
            text.genre = Some(&chosen);
            text.segment_context = Some(&context);
            text.skip_scorers = true;
            let linted = self.lint_outcome(&text)?;
            let document = linted.document;
            counts.words += document.words;
            counts.sentences += document.sentences;
            counts.paragraphs += document.paragraphs;
            seen.extend(
                document
                    .contexts_seen
                    .as_slice()
                    .iter()
                    .map(|t| t.as_str().to_owned()),
            );
            push_unique(&mut unchecked, document.unchecked);
            push_unique(&mut notices, linted.notices);
            for finding in document.findings {
                let placed = scoring.place(&finding).map_err(|e| internal(&e))?;
                findings.push((map_finding(&index, segment, &finding)?, placed));
            }
        }
        findings.sort_by(|(a, _), (b, _)| {
            (a.start(), a.rule_id().as_str()).cmp(&(b.start(), b.rule_id().as_str()))
        });
        if let Some(ranges) = input.changed_lines {
            findings.retain(|(f, _)| crate::diff_scope::finding_in_scope(f, ranges));
        }
        let (findings, placed): (Vec<Finding>, Vec<Finding>) = findings.into_iter().unzip();
        // Once per file, on the extracted text: an empty extraction is scored too, so a
        // minimum can fail it.
        let scored = self.score_segments(input.path, scoring.text(), &placed);
        if let Some(scored) = &scored {
            push_unique(&mut unchecked, scored.notices.clone());
        }
        for n in &mut unchecked {
            n.path = Some(input.path.to_owned());
        }
        let contexts_seen = Contexts::new(
            seen.iter()
                .filter_map(|k| ContextTag::new(k.as_str()).ok())
                .collect(),
        )
        .unwrap_or_default();
        let mut document = self.scored(
            input.path,
            chosen.0,
            contexts_seen,
            counts,
            findings,
            unchecked,
        );
        crate::hooks::apply_scores(&mut document, scored);
        Ok((document, notices))
    }

    /// The document of a file whose extractor request failed: no words, no findings, and the
    /// failure's code as its one `unchecked` entry.
    fn extracted_unchecked(&self, input: &ExtractedInput<'_>, failure: HookFailure) -> LintOutcome {
        let mut detect = Input::new(input.path, "").with_bom(BomMode::Buffer);
        detect.relative_path = input.relative_path;
        detect.declared_genre = input.declared_genre;
        let chosen = self.choose_genre(&detect)?;
        let mut entry = crate::hooks::failure_notice(input.hook, failure);
        entry.path = Some(input.path.to_owned());
        let document = self.scored(
            input.path,
            chosen.0,
            Contexts::default(),
            Counts::default(),
            Vec::new(),
            vec![entry],
        );
        Ok((document, Vec::new()))
    }
}

/// `finding`, found in the text of `segment`, at its place in the file, with no fix.
fn map_finding(
    index: &SourceIndex<'_>,
    segment: &ExtractedSegment,
    finding: &Finding,
) -> Result<Finding, EngineError> {
    let internal = |e: &dyn std::fmt::Display| EngineError::Internal(e.to_string());
    let whole = segment.span.clone();
    let exact = |local: Span| {
        if segment.text.is_some() {
            (whole.start, whole.end)
        } else {
            (whole.start + local.start(), whole.start + local.end())
        }
    };
    let (start_at, extent) = match finding.extent() {
        Some(extent) => {
            let (start, end) = exact(extent.span);
            let span = Span::new(start, end).map_err(|e| internal(&e))?;
            (
                start,
                Some(Extent {
                    span,
                    end: index.line_col(end).map_err(|e| internal(&e))?,
                }),
            )
        }
        None => (whole.start, None),
    };
    let start = index.line_col(start_at).map_err(|e| internal(&e))?;
    let placed = Finding::new(
        finding.rule_id().clone(),
        finding.plugin().clone(),
        finding.category().clone(),
        finding.severity(),
        finding.message().clone(),
        start,
        finding.ai_signal(),
    )
    .with_extent(extent)
    .with_contexts(finding.contexts().clone())
    .with_matched_text(finding.matched_text())
    .with_provenance(finding.provenance().cloned())
    .with_why(finding.why().cloned());
    Ok(if finding.is_measured() {
        placed.measured()
    } else {
        placed
    })
}
