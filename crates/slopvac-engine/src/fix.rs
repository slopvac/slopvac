//! Safe fixes: apply the single-replacement substitutions a lint run found.
//!
//! [`fix_document`] turns the [`Fix`] edits on a document's findings
//! into one atomic edit set ([`slopvac_model::apply_edits`]) and returns the fixed text. It
//! never writes. [`unified_diff`] renders a dry run. The file-level entry point,
//! [`fix_file`](crate::fix_file), lives in `file.rs`.
//!
//! A fix applies only when all of these hold:
//!
//! - The finding exists in the document, so a suppressed finding is never fixed.
//! - The edit covers exactly the text the finding matched in the current source.
//! - The edit touches no front matter, inline code or code block.
//! - No fix accepted earlier in the document overlaps it. Findings run in report order, so
//!   the first one wins and the others stay for the next run.
//! - With a changed-line filter, every line the edit touches is in a changed range.
//! - The text of every edit is safe to write: it holds no character that `slopvac-sanitize`
//!   treats as unsafe, other than a newline or a tab. The lint run already drops the fix of a
//!   finding whose replacement is not, so this refuses only a fix that a caller built itself.
//!
//! The text of an edit is the reported replacement, already in the case of the text it
//! replaces (the engine does that when it generates the edit), so a client that applies the
//! reported edits gets the same text as [`fix_document`].
//!
//! The text of an edit is written verbatim, so CRLF line endings and every byte outside the
//! edits stay as they were.
//!
//! # Standalone HTML
//!
//! A standalone HTML file gets no fix. The lint run drops the fix of every
//! finding in one (see `withhold_fixes` in `lint.rs`), and [`fix_document`] refuses as
//! [`SkipReason::Protected`] any fix a caller built itself, so the file is returned as it is.
//! A fix run that dropped a fix reports one `fix-html-unavailable` notice for the file, through
//! [`FileResult::notices`](crate::FileResult::notices).
//!
//! # Source code
//!
//! A fix in a source file edits comment text only, and only in a language whose reader
//! knows every literal form ([`slopvac_comments::Language::fix_safe`]). Rust and Go qualify;
//! a fix in any other language is refused as [`SkipReason::Protected`], because a string the
//! reader misses can read as a comment. In Rust and Go, an edit that adds or removes a `/*`
//! or `*/` is refused, and so is an edit in a Go comment that the toolchain reads: a
//! directive such as `//go:` and the cgo preamble. The edit must lie inside one run of comment text in the current source (an
//! insertion strictly inside), so it never touches code, a string, a comment delimiter, the
//! decoration of a block comment or a `<!-- ... -->` directive, and a finding from an older
//! version of the file cannot rewrite code that was a comment. The fixed file is read again:
//! a fix is kept only when every comment keeps its kinds and decoration at its moved place,
//! so a replacement cannot end the comment it sits in or open another. Every byte outside
//! the edits stays, so the decoration, the line endings and a BOM are kept.
//!
//! Links and addresses in a comment are protected as in Markdown, and so are inline code and
//! code blocks, such as a Rust doc test. Each comment is read as
//! Markdown on its own, without its decoration, so a code fence in one never reaches the
//! next, and the protected spans map back to the source. The reference definitions of all the
//! comments are shared: a reference in one comment resolves against a definition in another,
//! with labels matched as `CommonMark` matches them.
//!
//! # RST
//!
//! 2.x never fixed RST (its `--fix` rewrote Markdown, MDX and text only), so this is a 3.0
//! addition. Only prose that the RST adapter placed word by word is fixed. Everything else
//! is protected, including the code and literal blocks, directive markup and options,
//! comments, link targets and `_target:` definitions, substitution definitions, roles,
//! footnote and substitution references, field names, and any block the adapter could place
//! only by line. Link text stays fixable except where it names the link's target (see
//! [`crate::rst`]). The spans come from a second run of the docutils driver on the current
//! source, so a missing interpreter is a [`FixError::Rst`], never a silent skip. Inside a
//! table a fix must keep the width of the text (ASCII of equal length), because the cells
//! are not re-padded; any other edit there is refused as protected.

use std::ops::RangeInclusive;

use frontmatter_spans::detect;
use similar::TextDiff;
use slopvac_model::{
    Document, Edit, EditError, Finding, Fix, LineCol, RuleId, SourceIndex, Span, apply_edits,
};
use slopvac_parse::{
    BlockKind, Document as Parsed, ParseError, Projection, mdx_syntax_spans, parse_markdown,
    parse_mdx,
};

use crate::comments;
use crate::lint::{Engine, EngineError, Input, Kind};
use crate::prepare::with_html_prose;
use crate::protect::{destinations, destinations_with, with_definitions};
use crate::rst::RstError;

/// Why a finding that carries a fix was left alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SkipReason {
    /// The text at the edit is not the text the finding matched: the document changed
    /// since the lint run.
    Stale,
    /// The edit touches front matter, inline code, a code block or, in RST, anything but
    /// plain prose words, it changes the width of text in an RST table, or, in a source file,
    /// it leaves the comment text it started in.
    Protected,
    /// A fix accepted earlier overlaps the edit.
    Overlap,
    /// The edit touches a line outside the changed lines.
    OutsideChangedLines,
    /// The text of an edit holds a character that `slopvac-sanitize` treats as unsafe,
    /// other than a newline or a tab. A lint run drops such a fix, so this refuses only a
    /// fix that a caller built itself.
    UnsafeReplacement,
    /// The finding is in a segment of a binary host (it has an `origin`). A binary host takes
    /// no edit (positions.md section Binary hosts).
    ///
    /// No longer emitted: `Finding::with_fix` and `Finding::with_origin` in `slopvac-model`
    /// refuse a finding with both an `origin` and a fix, so no fix reaches a binary host. The
    /// variant stays so that code matching on it still builds.
    BinaryHost,
}

/// A finding with a fix that was not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// The finding's rule.
    pub rule_id: RuleId,
    /// Where the finding starts.
    pub start: LineCol,
    /// Why its fix was refused.
    pub reason: SkipReason,
}

/// The result of fixing one document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixReport {
    /// The fixed text. It equals the input when nothing applied.
    pub text: String,
    /// How many findings were fixed.
    pub applied: usize,
    /// The findings with a fix that were left alone, in report order.
    pub skipped: Vec<Skipped>,
}

/// Why a fix run failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FixError {
    /// Linting failed.
    #[error(transparent)]
    Engine(#[from] EngineError),
    /// The source did not parse.
    #[error(transparent)]
    Parse(#[from] ParseError),
    /// An RST file could not be read, so its code and link targets are unknown.
    #[error("{}", crate::messages::fix_rst(.0))]
    Rst(#[from] RstError),
    /// The accepted edits did not apply. This is a bug: they were checked first.
    #[error(transparent)]
    Edit(#[from] EditError),
    /// A file could not be read or written.
    #[error("{}", crate::messages::path_error(.path, .source))]
    Io {
        /// The file.
        path: String,
        /// What failed.
        source: std::io::Error,
    },
    /// The file is not UTF-8.
    #[error("{}", crate::messages::not_utf8(.0))]
    NotUtf8(String),
}

/// Fix the findings of `doc`, which was linted from `input` by `engine`.
///
/// `engine` reads RST: its adapter finds the protected spans of the current source.
///
/// `changed_lines` limits fixes to edits whose every line is in one of the one-based
/// inclusive ranges, the shape a diff scope produces. `None` fixes everywhere.
pub fn fix_document(
    engine: &Engine,
    input: &Input<'_>,
    doc: &Document,
    changed_lines: Option<&[RangeInclusive<usize>]>,
) -> Result<FixReport, FixError> {
    fix_document_with(engine, input, doc, changed_lines, &[])
}

/// What a fix must keep out of: the spans of a document that no edit may touch, and how the
/// document is read.
struct Guards {
    /// The RST tables, where an edit keeps the width of the text.
    tables: Vec<Span>,
    /// The language of a source file.
    language: Option<slopvac_comments::Language>,
    /// No fix is taken: a standalone HTML file, or a source file whose literals are unknown.
    refuse: bool,
    /// In a source file, the runs of comment text that an edit must stay inside.
    runs: Vec<std::ops::Range<usize>>,
    /// In a source file, the comments the toolchain reads, which no edit may touch.
    held: Vec<Span>,
    /// Front matter, code and link targets.
    protected: Vec<Span>,
}

impl Guards {
    /// The guards of `input`. `proposed` says that a caller has fixes of its own, so an RST
    /// file is read even when no finding carries a built-in fix.
    fn of(
        engine: &Engine,
        input: &Input<'_>,
        doc: &Document,
        proposed: bool,
    ) -> Result<Self, FixError> {
        let mut tables = Vec::new();
        // A standalone HTML file is not edited. Its findings carry no fix (the lint run drops
        // them), so this refuses only a fix that a caller built itself. The comments of a source
        // file are edited only where the reader knows every literal form of the language.
        let language = match input.kind {
            Kind::Comments(language) => Some(language),
            _ => None,
        };
        let refuse = input.kind == Kind::Html || language.is_some_and(|l| !l.fix_safe());
        // In a source file, the runs of comment text that an edit must stay inside.
        let mut runs = Vec::new();
        let mut held = Vec::new();
        let protected = if refuse {
            Vec::new()
        } else if let Some(language) = language {
            let guards = CommentGuards::of(input.source, language)?;
            runs = guards.runs;
            held = guards.held;
            guards.protected
        } else if input.kind != Kind::Rst {
            protected_spans(input)?
        } else if doc.findings.iter().any(|f| f.fix().is_some()) || proposed {
            let parsed = engine.rst_adapter().parse(input.source)?;
            tables = parsed
                .document
                .blocks
                .iter()
                .filter(|b| b.kind == BlockKind::Table)
                .map(|b| b.span)
                .collect();
            parsed.protected
        } else {
            Vec::new()
        };
        Ok(Self {
            tables,
            language,
            refuse,
            runs,
            held,
            protected,
        })
    }
}

/// One fix that a plugin proposed for the finding at index `finding` of the document's
/// findings: the edits that name it, taken or skipped as one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginFix {
    /// The index of the finding in [`Document::findings`].
    pub finding: usize,
    /// The edits, in the offsets of the linted text.
    pub edits: Vec<Edit>,
}

/// [`fix_document`] with the fixes of plugin fixers, in the order they are tried.
///
/// The fixes of `plugin` follow every built-in fix. Each goes through the same checks as a
/// built-in fix, and is skipped whole with the same [`SkipReason`] when one fails. A fix for
/// a finding index past the findings, or for a finding that has a built-in fix, is ignored.
/// For a plugin fix, two insertions at one offset overlap: the later one is skipped as
/// [`SkipReason::Overlap`], though [`fix_document`] treats two empty spans as disjoint.
///
/// # Errors
/// As [`fix_document`].
pub fn fix_document_with(
    engine: &Engine,
    input: &Input<'_>,
    doc: &Document,
    changed_lines: Option<&[RangeInclusive<usize>]>,
    plugin: &[PluginFix],
) -> Result<FixReport, FixError> {
    let Guards {
        tables,
        language,
        refuse,
        runs,
        held,
        protected,
    } = Guards::of(engine, input, doc, !plugin.is_empty())?;
    let index = SourceIndex::new(input.source, input.bom);
    let mut edits: Vec<Edit> = Vec::new();
    let mut accepted: Vec<Taken<'_>> = Vec::new();
    let mut skipped: Vec<(usize, Skipped)> = Vec::new();
    let skip = |finding: &Finding, reason| Skipped {
        rule_id: finding.rule_id().clone(),
        start: finding.start(),
        reason,
    };
    // The built-in fixes come first, in report order, then the plugin fixes in the order given.
    // A plugin fix whose edits cannot form a fix overlaps itself.
    let mut own: Vec<(usize, &Finding, Fix)> = Vec::new();
    for p in plugin {
        let Some(finding) = doc.findings.get(p.finding).filter(|f| f.fix().is_none()) else {
            continue;
        };
        match Fix::new(p.edits.clone()) {
            Ok(fix) => own.push((p.finding, finding, fix)),
            Err(_) => skipped.push((p.finding, skip(finding, SkipReason::Overlap))),
        }
    }
    let built_in = doc
        .findings
        .iter()
        .enumerate()
        .filter_map(|(at, f)| Some((at, f, f.fix()?, false)));
    let proposed = own.iter().map(|(at, f, fix)| (*at, *f, fix, true));
    for (at, finding, fix, by_plugin) in built_in.chain(proposed) {
        if refuse {
            skipped.push((at, skip(finding, SkipReason::Protected)));
            continue;
        }
        if !writes_safe_text(fix) {
            skipped.push((at, skip(finding, SkipReason::UnsafeReplacement)));
            continue;
        }
        let mut reason = refusal(
            finding,
            fix.edits(),
            input.source,
            &index,
            &protected,
            &edits,
            changed_lines,
            by_plugin,
        );
        if reason.is_none()
            && by_plugin
            && (ties_itself(fix.edits()) || ties_an_insertion(fix.edits(), &edits))
        {
            reason = Some(SkipReason::Overlap);
        }
        // A table cell keeps the width of its text, or the borders no longer line up.
        if reason.is_none()
            && fix.edits().iter().any(|e| {
                overlaps_any(e.span, &tables)
                    && !same_width(&input.source[e.span.start()..e.span.end()], &e.text)
            })
        {
            reason = Some(SkipReason::Protected);
        }
        if reason.is_none()
            && language.is_some()
            && !fix
                .edits()
                .iter()
                .all(|e| comment_edit_allowed(input.source, e, &runs, &held))
        {
            reason = Some(SkipReason::Protected);
        }
        if let Some(reason) = reason {
            skipped.push((at, skip(finding, reason)));
            continue;
        }
        edits.extend(fix.edits().iter().cloned());
        accepted.push((at, finding, fix));
    }
    // A fix in a comment must leave every comment where it was, with its delimiters: a
    // replacement must not end the comment or docstring it sits in, or open another.
    if let Some(language) = language {
        let refused;
        (accepted, refused, edits) = fit_comments(input.source, language, accepted, edits)?;
        skipped.extend(
            refused
                .into_iter()
                .map(|(at, finding, _)| (at, skip(finding, SkipReason::Protected))),
        );
    }
    skipped.sort_by_key(|(at, _)| *at);
    let text = apply_edits(input.source, &edits)?;
    Ok(FixReport {
        text,
        applied: accepted.len(),
        skipped: skipped.into_iter().map(|(_, s)| s).collect(),
    })
}

/// A fix taken in a source file: the index of its finding, the finding and its fix.
type Taken<'a> = (usize, &'a Finding, &'a Fix);

/// The fixes that fit, those that do not, and the edits of the first.
type Fitted<'a> = (Vec<Taken<'a>>, Vec<Taken<'a>>, Vec<Edit>);

/// The fixes of `accepted` that keep every comment of `source` as it was, those that do not,
/// and the edits of the first. `edits` are the edits of all of `accepted`.
fn fit_comments<'a>(
    source: &str,
    language: slopvac_comments::Language,
    accepted: Vec<Taken<'a>>,
    edits: Vec<Edit>,
) -> Result<Fitted<'a>, FixError> {
    if accepted.is_empty() {
        return Ok((accepted, Vec::new(), edits));
    }
    let before = comments::shapes(source, language)?;
    if keeps_shapes(source, language, &before, &edits) {
        return Ok((accepted, Vec::new(), edits));
    }
    let (kept, refused) = largest_fit(source, language, &before, accepted);
    let edits = kept
        .iter()
        .flat_map(|(_, _, fix)| fix.edits().iter().cloned())
        .collect();
    Ok((kept, refused, edits))
}

/// Split `accepted` into the fixes that keep the comments `before` and those that do not,
/// taking them in order: each one is kept when it fits together with those kept before it.
fn largest_fit<'a>(
    source: &str,
    language: slopvac_comments::Language,
    before: &[comments::Shape],
    accepted: Vec<Taken<'a>>,
) -> (Vec<Taken<'a>>, Vec<Taken<'a>>) {
    let mut edits: Vec<Edit> = Vec::new();
    let (mut kept, mut refused) = (Vec::new(), Vec::new());
    for taken in accepted {
        let mut trial = edits.clone();
        trial.extend(taken.2.edits().iter().cloned());
        if keeps_shapes(source, language, before, &trial) {
            edits = trial;
            kept.push(taken);
        } else {
            refused.push(taken);
        }
    }
    (kept, refused)
}

/// What an edit in the comments of a source file must keep out of.
struct CommentGuards {
    /// The runs of comment text that an edit must stay inside.
    runs: Vec<std::ops::Range<usize>>,
    /// The comments the toolchain reads, which no edit may touch.
    held: Vec<Span>,
    /// The links, addresses and code in the comments.
    protected: Vec<Span>,
}

impl CommentGuards {
    fn of(source: &str, language: slopvac_comments::Language) -> Result<Self, EngineError> {
        let text = comments::read(source, language)?;
        let mut protected = comment_destinations(&text.parsed);
        protected.extend(comment_code(&text.parsed)?);
        Ok(Self {
            runs: text.text,
            held: comments::held(source, language)?,
            protected,
        })
    }
}

/// Drop the fix of each comment finding of `source` that a fix run would refuse on its own,
/// so a report carries only a fix that `--fix` applies: an edit that touches a link, an
/// address, code or a comment the toolchain reads, leaves the comment text, changes a block
/// comment delimiter or moves a comment boundary. `language` is
/// [`slopvac_comments::Language::fix_safe`].
///
/// # Errors
/// Returns [`EngineError::Comments`] when a limit is hit while the comments are read.
pub(crate) fn withhold_unsafe_comment_fixes(
    source: &str,
    language: slopvac_comments::Language,
    findings: &mut [Finding],
) -> Result<(), EngineError> {
    if !findings.iter().any(|f| f.fix().is_some()) {
        return Ok(());
    }
    let guards = CommentGuards::of(source, language)?;
    let shapes = comments::shapes(source, language)?;
    for finding in findings.iter_mut() {
        let allowed = finding.fix().is_none_or(|fix| {
            fix.edits().iter().all(|e| {
                !overlaps_any(e.span, &guards.protected)
                    && comment_edit_allowed(source, e, &guards.runs, &guards.held)
            }) && keeps_shapes(source, language, &shapes, fix.edits())
        });
        if !allowed {
            finding.clear_fix();
        }
    }
    Ok(())
}

/// Whether `edit` may apply in a source file: it lies inside one of the comment text `runs`,
/// touches no comment in `held`, and keeps the block comment delimiters as they were.
fn comment_edit_allowed(
    source: &str,
    edit: &Edit,
    runs: &[std::ops::Range<usize>],
    held: &[Span],
) -> bool {
    inside_a_run(edit.span, runs)
        && !overlaps_any(edit.span, held)
        && keeps_delimiters(source, edit)
}

/// Whether `edit` leaves the block comment delimiters `/*` and `*/` as they were, counting the
/// character before and the character after it, which the new text may join to. A Rust block
/// comment nests, so an added pair changes what the comment holds even when its shape does
/// not.
fn keeps_delimiters(source: &str, edit: &Edit) -> bool {
    let (start, end) = (edit.span.start(), edit.span.end());
    let before = source.get(..start).and_then(|s| s.chars().next_back());
    let after = source.get(end..).and_then(|s| s.chars().next());
    let count = |middle: &str| {
        let mut text = String::new();
        text.extend(before);
        text.push_str(middle);
        text.extend(after);
        (text.matches("/*").count(), text.matches("*/").count())
    };
    count(&edit.text) == count(source.get(start..end).unwrap_or_default())
}

/// Whether `span` lies inside one of the sorted, disjoint `runs`. An empty span must lie
/// strictly inside: an insertion at the edge of a run may land on a delimiter.
fn inside_a_run(span: Span, runs: &[std::ops::Range<usize>]) -> bool {
    let (start, end) = (span.start(), span.end());
    let next = runs.partition_point(|r| r.end < end);
    runs.get(next).is_some_and(|r| {
        if start == end {
            r.start < start && end < r.end
        } else {
            r.start <= start && end <= r.end
        }
    })
}

/// Whether `source` with `edits` applied has the comments `before`, each moved by the edits
/// in front of it: the same number, kinds and decoration.
fn keeps_shapes(
    source: &str,
    language: slopvac_comments::Language,
    before: &[comments::Shape],
    edits: &[Edit],
) -> bool {
    let Ok(text) = apply_edits(source, edits) else {
        return false;
    };
    let Ok(after) = comments::shapes(&text, language) else {
        return false;
    };
    // Where `at` moves to: every edit that ends at or before it shifts it by its change.
    let moved = |at: usize| {
        edits
            .iter()
            .filter(|e| e.span.end() <= at)
            .fold(at, |at, e| (at + e.text.len()).saturating_sub(e.span.len()))
    };
    before.len() == after.len()
        && before.iter().zip(&after).all(|(old, new)| {
            new.span == (moved(old.span.start)..moved(old.span.end)) && old.same_but_span(new)
        })
}

/// Whether `fix` writes only text that is safe in a user's file: no edit holds a character
/// that [`slopvac_sanitize::is_unsafe`] flags, other than a newline or a tab. A replacement
/// may span lines, so those two stay, and a carriage return does not.
pub(crate) fn writes_safe_text(fix: &Fix) -> bool {
    fix.edits().iter().all(|edit| {
        !edit
            .text
            .chars()
            .any(|c| slopvac_sanitize::is_unsafe(c) && c != '\n' && c != '\t')
    })
}

/// Whether `new` takes the same columns as `old`. Only ASCII text is known to: another
/// character may be wide or combining, and width tables are not worth a dependency here.
fn same_width(old: &str, new: &str) -> bool {
    old == new || (old.is_ascii() && new.is_ascii() && old.len() == new.len())
}

#[expect(
    clippy::too_many_arguments,
    reason = "each argument is one fact about the text and the fixes taken so far"
)]
fn refusal(
    finding: &Finding,
    fix: &[Edit],
    source: &str,
    index: &SourceIndex<'_>,
    protected: &[Span],
    accepted: &[Edit],
    changed_lines: Option<&[RangeInclusive<usize>]>,
    same_snapshot: bool,
) -> Option<SkipReason> {
    // A span from another version of the text may end inside a character or past the end.
    if fix.iter().any(|e| {
        e.span.end() > source.len()
            || !source.is_char_boundary(e.span.start())
            || !source.is_char_boundary(e.span.end())
    }) {
        return Some(SkipReason::Stale);
    }
    // A fix proposed against this very text cannot be stale, and the matched text of a finding
    // that spans lines is not the source text byte for byte.
    if !same_snapshot
        && let [edit] = fix
        && finding.extent().map(|e| e.span) == Some(edit.span)
        && source[edit.span.start()..edit.span.end()] != *finding.matched_text()
    {
        return Some(SkipReason::Stale);
    }
    if fix.iter().any(|e| overlaps_any(e.span, protected)) {
        return Some(SkipReason::Protected);
    }
    let taken: Vec<Span> = accepted.iter().map(|e| e.span).collect();
    if fix.iter().any(|e| overlaps_any(e.span, &taken)) {
        return Some(SkipReason::Overlap);
    }
    if let Some(ranges) = changed_lines
        && !fix.iter().all(|e| lines_changed(index, e.span, ranges))
    {
        return Some(SkipReason::OutsideChangedLines);
    }
    None
}

/// Whether an insertion of `fix` sits at the offset of an insertion already in `accepted`.
fn ties_an_insertion(fix: &[Edit], accepted: &[Edit]) -> bool {
    fix.iter().any(|e| {
        e.span.start() == e.span.end()
            && accepted
                .iter()
                .any(|a| a.span.start() == a.span.end() && a.span.start() == e.span.start())
    })
}

/// Whether two insertions of `fix` sit at one offset: they overlap, as two fixes' would.
fn ties_itself(fix: &[Edit]) -> bool {
    fix.iter().enumerate().any(|(i, e)| {
        e.span.start() == e.span.end()
            && fix[..i]
                .iter()
                .any(|a| a.span.start() == a.span.end() && a.span.start() == e.span.start())
    })
}

fn overlaps_any(span: Span, others: &[Span]) -> bool {
    others
        .iter()
        .any(|o| span.start() < o.end() && o.start() < span.end())
}

/// Whether every line `span` touches is in `ranges`.
fn lines_changed(index: &SourceIndex<'_>, span: Span, ranges: &[RangeInclusive<usize>]) -> bool {
    let first = index.line_col(span.start());
    let last = index.locate_last_included(span, slopvac_model::ColumnUnit::CodePoint);
    let (Ok(first), Ok(last)) = (first, last) else {
        return false;
    };
    (first.line()..=last.line()).all(|line| ranges.iter().any(|r| r.contains(&line)))
}

/// Front matter, inline code and code blocks: text that is never prose.
fn protected_spans(input: &Input<'_>) -> Result<Vec<Span>, FixError> {
    let mut spans = Vec::new();
    let mut body_start = 0;
    if !matches!(input.kind, Kind::Diagram(_))
        && let Some(front) = detect(input.source)
    {
        body_start = front.body_start;
        if let Ok(span) = Span::new(0, body_start) {
            spans.push(span);
        }
    }
    let body = Span::new(body_start, input.source.len()).expect("body starts inside the file");
    let parsed: Parsed = match input.kind {
        Kind::Markdown => parse_markdown(input.source, body)?,
        Kind::Mdx => parse_mdx(input.source, body)?,
        // Source and HTML files never get here: `fix_document` reads their spans itself.
        Kind::Diagram(_) | Kind::Rst | Kind::Html | Kind::Comments(_) => Parsed::default(),
    };
    let parsed = with_html_prose(
        input.source,
        &SourceIndex::new(input.source, input.bom),
        parsed,
    )?;
    spans.extend(parsed.code_spans.iter().copied());
    spans.extend(destinations(input.source, body_start));
    if input.kind == Kind::Mdx {
        spans.extend(mdx_syntax_spans(input.source, body)?);
    }
    spans.extend(
        parsed
            .blocks
            .iter()
            .filter(|b| matches!(b.kind, BlockKind::CodeBlock { .. }))
            .map(|b| b.span),
    );
    Ok(spans)
}

/// The protected spans of the comments of a file, in source bytes: the links and addresses
/// in them.
///
/// Each comment is read as Markdown on its own, in its text without the decoration, so a code
/// fence in one never reaches the next and indentation from the decoration is not read as an
/// indented code block. The reference definitions of all the comments are shared: a reference
/// in one comment is protected when a definition in any comment resolves it.
fn comment_destinations(comments: &Parsed) -> Vec<Span> {
    let projections: Vec<&Projection> = comments
        .blocks
        .iter()
        .filter_map(|b| b.projection.as_ref())
        .collect();
    let texts: Vec<&str> = projections.iter().map(|p| p.text()).collect();
    with_definitions(&texts, |shared| {
        projections
            .iter()
            .flat_map(|p| {
                destinations_with(p.text(), 0, shared)
                    .into_iter()
                    .map(|found| p.span_for_bytes(found.start(), found.end()))
            })
            .collect()
    })
}

/// The code in the comments of a file, in source bytes: the inline code and the code blocks
/// of each comment, read as Markdown on its own as [`comment_destinations`] reads it. A Rust
/// doc test and the indented code of a Go doc comment are code that tools run or show.
///
/// # Errors
/// Returns the [`ParseError`] of a comment that does not parse.
fn comment_code(comments: &Parsed) -> Result<Vec<Span>, ParseError> {
    let mut spans = Vec::new();
    for projection in comments.blocks.iter().filter_map(|b| b.projection.as_ref()) {
        let text = projection.text();
        let Ok(body) = Span::new(0, text.len()) else {
            continue;
        };
        let parsed = parse_markdown(text, body)?;
        let blocks = parsed
            .blocks
            .iter()
            .filter(|b| matches!(b.kind, BlockKind::CodeBlock { .. }))
            .map(|b| b.span);
        spans.extend(
            parsed
                .code_spans
                .iter()
                .copied()
                .chain(blocks)
                .map(|s| projection.span_for_bytes(s.start(), s.end())),
        );
    }
    Ok(spans)
}

/// A unified diff of `before` to `after`, headed `a/<path>` and `b/<path>`, with three
/// lines of context. Empty when the texts are equal.
#[must_use]
pub fn unified_diff(path: &str, before: &str, after: &str) -> String {
    if before == after {
        return String::new();
    }
    TextDiff::from_lines(before, after)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string()
}
