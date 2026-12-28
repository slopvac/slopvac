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
//! knows every literal form ([`slopvac_comments::Language::fix_safe`]): Go in a build with
//! its grammar, and Rust, whose reader takes the decision `rustc_lexer` takes at each byte of
//! code and calls a file it cannot read that way unclean. A fix in any other language is refused as
//! [`SkipReason::Protected`], because a string the reader misses can read as a comment. So is
//! the fix of a core rule that `CORE_COMMENT_FIXES` does not list. The edit must lie inside
//! one run of comment text in the current source (an insertion strictly inside), so it never
//! touches code, a string, a comment delimiter, the decoration of a block comment or a
//! `<!-- ... -->` directive, and a finding from an older version of the file cannot rewrite
//! code that was a comment. It writes some text but no line break, `/*` or `*/`, and makes
//! or removes no `/*` or `*/` with its neighbours; it does not start at a comment's first
//! character or sit beside a quote. It touches no comment text a tool reads: a Go directive,
//! an example output group, a generated-file marker, a comment before the last `"C"` of Go
//! code, a code line of a doc comment, a Rust shebang line, a line of a code block of a Rust
//! doc text as `rustdoc` joins the doc comments of one item, and every doc comment of a Rust
//! item that a `doc` attribute also documents.
//!
//! The fixed file is read again by a `Verifier`: a fix is kept only when the file reads
//! cleanly, every comment keeps its kinds and decoration at its moved place, the code bytes
//! are the same and no Go directive is new or changed. A file that does not read cleanly
//! ([`slopvac_comments::reads_cleanly`]) keeps every byte, and so does one whose fixes pass
//! `MAX_FILE_CHECKS`, even a fix checked before the budget ran out; [`FixReport::unverified`]
//! counts their fixes, and a fix run reports `fix-comment-unverified`. Each check of an edit
//! against other spans is an ordered lookup, so a file with one fix per line costs about
//! linear work. Every byte outside the edits stays, so the decoration, the line
//! endings and a BOM are kept.
//!
//! Links and addresses in a comment are protected as in Markdown, and so are inline code and
//! code blocks, such as a Go doc code block. Each comment is read as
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
    /// How many of [`FixReport::skipped`] were left alone because slopvac could not show
    /// that their comment fixes keep the code of a source file as it was: the file does not
    /// read cleanly, or the checks ran past their budget. A fix run reports
    /// `fix-comment-unverified` when this is not zero.
    pub unverified: usize,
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
    tables: SpanSet,
    /// The language of a source file.
    language: Option<slopvac_comments::Language>,
    /// No fix is taken: a standalone HTML file, or a source file whose literals are unknown.
    refuse: bool,
    /// In a source file, where in the comments an edit may go.
    bounds: CommentBounds,
    /// In a Go file, where each comment line starts as a tool reads it.
    heads: Option<comments::Heads>,
    /// Front matter, code and link targets.
    protected: SpanSet,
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
        let mut bounds = CommentBounds::default();
        let mut heads = None;
        let protected = if refuse {
            SpanSet::default()
        } else if let Some(language) = language {
            let guards = CommentGuards::of(input.source, language)?;
            bounds = guards.bounds;
            heads = Some(guards.heads);
            guards.protected
        } else if input.kind != Kind::Rst {
            SpanSet::of(protected_spans(input)?)
        } else if doc.findings.iter().any(|f| f.fix().is_some()) || proposed {
            let parsed = engine.rst_adapter().parse(input.source)?;
            tables = parsed
                .document
                .blocks
                .iter()
                .filter(|b| b.kind == BlockKind::Table)
                .map(|b| b.span)
                .collect();
            SpanSet::of(parsed.protected)
        } else {
            SpanSet::default()
        };
        Ok(Self {
            tables: SpanSet::of(tables),
            language,
            refuse,
            bounds,
            heads,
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
        bounds,
        heads,
        protected,
    } = Guards::of(engine, input, doc, !plugin.is_empty())?;
    let index = SourceIndex::new(input.source, input.bom);
    let mut taken = SpanSet::default();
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
            &taken,
            changed_lines,
            by_plugin,
        );
        if reason.is_none()
            && by_plugin
            && (ties_itself(fix.edits()) || ties_an_insertion(fix.edits(), &taken))
        {
            reason = Some(SkipReason::Overlap);
        }
        // A table cell keeps the width of its text, or the borders no longer line up.
        if reason.is_none()
            && fix.edits().iter().any(|e| {
                tables.overlaps(e.span)
                    && !same_width(&input.source[e.span.start()..e.span.end()], &e.text)
            })
        {
            reason = Some(SkipReason::Protected);
        }
        if reason.is_none()
            && language.is_some()
            && !comment_fix_allowed(input.source, finding, fix, &bounds, heads.as_ref())
        {
            reason = Some(SkipReason::Protected);
        }
        if let Some(reason) = reason {
            skipped.push((at, skip(finding, reason)));
            continue;
        }
        fix.edits().iter().for_each(|e| taken.insert(e.span));
        accepted.push((at, finding, fix));
    }
    // A fix in a comment must leave every comment where it was, with its delimiters, and
    // every code byte: a replacement must not end the comment it sits in, or open another.
    // A fix that cannot be shown to do so is not applied either.
    let mut unverified = 0;
    if let Some(language) = language {
        let fitted = fit_comments(input.source, language, accepted)?;
        unverified = fitted.unverified.len();
        let refused = fitted.refused.into_iter().chain(fitted.unverified);
        skipped.extend(refused.map(|(at, finding, _)| (at, skip(finding, SkipReason::Protected))));
        accepted = fitted.kept;
    }
    let edits: Vec<Edit> = accepted
        .iter()
        .flat_map(|(_, _, fix)| fix.edits().iter().cloned())
        .collect();
    skipped.sort_by_key(|(at, _)| *at);
    let text = apply_edits(input.source, &edits)?;
    Ok(FixReport {
        text,
        applied: accepted.len(),
        skipped: skipped.into_iter().map(|(_, s)| s).collect(),
        unverified,
    })
}

/// A fix taken in a source file: the index of its finding, the finding and its fix.
type Taken<'a> = (usize, &'a Finding, &'a Fix);

/// The most whole-file checks that the comment fixes of one source file get, past the one
/// final check of a fix run. Each check reads the whole file again, so a file with many fixes
/// costs a bounded number of reads; a fix that the budget leaves unchecked is not applied.
pub(crate) const MAX_FILE_CHECKS: usize = 64;

#[cfg(test)]
thread_local! {
    /// The whole-file checks made on this thread, for the test that bounds them.
    pub(crate) static FILE_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The spans visited on this thread while a comment fix is checked against other spans,
    /// for the test that bounds them.
    pub(crate) static SPAN_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The bytes of comment lines read or copied on this thread while a fix is checked for a
    /// line a tool reads, for the test that bounds them.
    pub(crate) static HEAD_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count `n` bytes read or copied by the head check for the test that bounds them.
#[cfg(test)]
pub(crate) fn head_bytes(n: usize) {
    HEAD_BYTES.with(|c| c.set(c.get() + n));
}

/// Count `n` span visits for the test that bounds them.
#[cfg(test)]
pub(crate) fn visit(n: usize) {
    SPAN_VISITS.with(|c| c.set(c.get() + n));
}

/// What the edits of a comment fix must keep in a source file, read once: the comments, the
/// code bytes outside them and the toolchain directives.
pub(crate) struct Verifier<'s> {
    source: &'s str,
    language: slopvac_comments::Language,
    shapes: Vec<comments::Shape>,
    code: Vec<u8>,
    directives: Vec<String>,
    checks: usize,
}

/// The fixes of a set split by a [`Verifier`]: those that apply, those that change the file
/// beyond their comment text, and those it could not check within [`MAX_FILE_CHECKS`].
pub(crate) struct Fitted<T> {
    pub(crate) kept: Vec<T>,
    pub(crate) refused: Vec<T>,
    pub(crate) unverified: Vec<T>,
}

impl<T> Default for Fitted<T> {
    fn default() -> Self {
        Self {
            kept: Vec::new(),
            refused: Vec::new(),
            unverified: Vec::new(),
        }
    }
}

impl<'s> Verifier<'s> {
    /// The verifier of `source`, or `None` when the reader cannot read every byte of it with
    /// certainty ([`slopvac_comments::reads_cleanly`]): then no comment fix applies.
    ///
    /// # Errors
    /// Returns [`EngineError::Comments`] when a limit is hit.
    pub(crate) fn of(
        source: &'s str,
        language: slopvac_comments::Language,
    ) -> Result<Option<Self>, EngineError> {
        if !slopvac_comments::reads_cleanly(language, source).map_err(EngineError::Comments)? {
            return Ok(None);
        }
        Ok(Some(Self {
            source,
            language,
            shapes: comments::shapes(source, language)?,
            code: comments::code_bytes(source, language)?,
            directives: comments::directive_lines(source, language)?,
            checks: 0,
        }))
    }

    /// Whether `source` with `edits` applied reads cleanly and keeps every comment where it
    /// was with its kinds and decoration, every code byte and every directive, and no new
    /// directive appears. This check is not budgeted.
    pub(crate) fn holds(&self, edits: &[Edit]) -> bool {
        #[cfg(test)]
        FILE_CHECKS.with(|c| c.set(c.get() + 1));
        let Ok(text) = apply_edits(self.source, edits) else {
            return false;
        };
        let language = self.language;
        slopvac_comments::reads_cleanly(language, &text).unwrap_or(false)
            && keeps_shapes(&text, language, &self.shapes, edits)
            && comments::code_bytes(&text, language).is_ok_and(|c| c == self.code)
            && comments::directive_lines(&text, language).is_ok_and(|d| d == self.directives)
    }

    /// [`Verifier::holds`] within the budget: `None` once [`MAX_FILE_CHECKS`] are spent.
    fn try_holds(&mut self, edits: &[Edit]) -> Option<bool> {
        if self.checks >= MAX_FILE_CHECKS {
            return None;
        }
        self.checks += 1;
        Some(self.holds(edits))
    }

    /// Split `items`, fixes whose edits do not overlap, into those that hold together, those
    /// that do not and those the budget leaves unchecked. All of them are checked at once,
    /// and a set that fails is halved until each failing fix stands alone, so `k` failing
    /// fixes among `n` cost about `2 k log n` checks. The kept fixes of two halves are checked
    /// together once more; when that fails they count as unchecked.
    pub(crate) fn fit<T>(
        &mut self,
        items: Vec<T>,
        edits: impl Fn(&T) -> &[Edit] + Copy,
    ) -> Fitted<T> {
        let mut fitted = Fitted::default();
        if items.is_empty() {
            return fitted;
        }
        let all: Vec<Edit> = items
            .iter()
            .flat_map(|i| edits(i).iter().cloned())
            .collect();
        match self.try_holds(&all) {
            Some(true) => fitted.kept = items,
            None => fitted.unverified = items,
            Some(false) if items.len() == 1 => fitted.refused = items,
            Some(false) => {
                let mut items = items;
                let right = items.split_off(items.len() / 2);
                let mut left = self.fit(items, edits);
                let right = self.fit(right, edits);
                left.kept.extend(right.kept);
                left.refused.extend(right.refused);
                left.unverified.extend(right.unverified);
                let kept: Vec<Edit> = left
                    .kept
                    .iter()
                    .flat_map(|i| edits(i).iter().cloned())
                    .collect();
                if !left.kept.is_empty() && self.try_holds(&kept) != Some(true) {
                    let kept = std::mem::take(&mut left.kept);
                    left.unverified.extend(kept);
                }
                fitted = left;
            }
        }
        fitted
    }
}

/// Split `accepted`, the fixes taken in a source file, into those that keep the file as
/// [`Verifier::holds`] asks, those that do not, and those it could not check. The fixes that
/// apply are checked together once more at the end, outside the budget: when that fails, or
/// the file does not read cleanly, no fix applies and all of them count as unchecked.
fn fit_comments<'a>(
    source: &str,
    language: slopvac_comments::Language,
    accepted: Vec<Taken<'a>>,
) -> Result<Fitted<Taken<'a>>, FixError> {
    if accepted.is_empty() {
        return Ok(Fitted::default());
    }
    let Some(mut verifier) = Verifier::of(source, language)? else {
        return Ok(Fitted {
            unverified: accepted,
            ..Fitted::default()
        });
    };
    let mut fitted = verifier.fit(accepted, |t| t.2.edits());
    // A file whose checks ran out keeps every byte: no fix applies, not even one checked
    // before the budget ran out.
    if !fitted.unverified.is_empty() {
        let kept = std::mem::take(&mut fitted.kept);
        fitted.unverified.extend(kept);
        return Ok(fitted);
    }
    let edits: Vec<Edit> = fitted
        .kept
        .iter()
        .flat_map(|t| t.2.edits().iter().cloned())
        .collect();
    if !fitted.kept.is_empty() && !verifier.holds(&edits) {
        let kept = std::mem::take(&mut fitted.kept);
        fitted.unverified.extend(kept);
    }
    Ok(fitted)
}

/// The core rules whose fixes apply in a code comment, by qualified id, as the lint report
/// contract lists them (`docs/contract/lint-report.md`). Each fix of these keeps the meaning:
/// it spells a version comparison or a term as the rule asks. Another core replacement reads
/// well in prose but can change what a comment says about code, such as "command below" for
/// "the following one" or "unpacks" for "explain", so in code-comment mode such a finding is
/// reported with no fix. A fix of a rule from a plugin pack applies.
pub(crate) const CORE_COMMENT_FIXES: &[&str] = &["core:prose-craft.versions", "core:terms.casing"];

/// Whether a fix of `rule` may apply in a code comment: the rule is not from the core pack,
/// or `allowed` names it.
pub(crate) fn fixes_in_comments(rule: &RuleId, allowed: &[&str]) -> bool {
    rule.pack() != "core" || allowed.contains(&rule.as_str())
}

/// What an edit in the comments of a source file must keep out of.
struct CommentGuards {
    /// Where in the comments an edit may go.
    bounds: CommentBounds,
    /// Where each comment line starts as a tool reads it, for the check that one fix makes no
    /// line a tool reads.
    heads: comments::Heads,
    /// The links, addresses and code in the comments.
    protected: SpanSet,
}

impl CommentGuards {
    fn of(source: &str, language: slopvac_comments::Language) -> Result<Self, EngineError> {
        let text = comments::read(source, language)?;
        let mut protected = comment_destinations(&text.parsed);
        protected.extend(comment_code(&text.parsed)?);
        let shapes = comments::shapes(source, language)?;
        Ok(Self {
            bounds: CommentBounds {
                runs: text.text,
                firsts: text.firsts,
                held: SpanSet::of(comments::held(source, language, &shapes)?),
            },
            heads: comments::Heads::of(source, language, &shapes),
            protected: SpanSet::of(protected),
        })
    }
}

/// Drop the fix of each comment finding of `source` that a fix run would refuse on its own,
/// so a report carries only a fix that `--fix` applies: an edit that touches a link, an
/// address, code or a comment a tool reads, leaves the comment text, breaks a line, changes a
/// block comment delimiter, makes on its own a line a tool reads ([`comments::Heads`]), or
/// changes the file beyond its comment text as [`Verifier::holds`] reads it. A batch check
/// would miss the line a fix makes when another fix on that line hides it, so that check runs
/// on each fix alone. `language` is [`slopvac_comments::Language::fix_safe`].
///
/// The fixes that pass the local checks are checked in rounds of fixes that do not overlap,
/// within [`MAX_FILE_CHECKS`] whole-file checks. Returns how many fixes were dropped because
/// they could not be checked: the file does not read cleanly, or the budget ran out. Then
/// every comment fix of the file is dropped, so the file keeps every byte.
///
/// # Errors
/// Returns [`EngineError::Comments`] when a limit is hit while the comments are read.
pub(crate) fn withhold_unsafe_comment_fixes(
    source: &str,
    language: slopvac_comments::Language,
    findings: &mut [Finding],
) -> Result<usize, EngineError> {
    withhold_comment_fixes_with(source, language, findings, CORE_COMMENT_FIXES)
}

/// [`withhold_unsafe_comment_fixes`] with `allowed` as the core rules whose fixes apply.
fn withhold_comment_fixes_with(
    source: &str,
    language: slopvac_comments::Language,
    findings: &mut [Finding],
    allowed: &[&str],
) -> Result<usize, EngineError> {
    findings
        .iter_mut()
        .filter(|f| !fixes_in_comments(f.rule_id(), allowed))
        .for_each(Finding::clear_fix);
    if !findings.iter().any(|f| f.fix().is_some()) {
        return Ok(0);
    }
    let Some(mut verifier) = Verifier::of(source, language)? else {
        let cleared = findings.iter().filter(|f| f.fix().is_some()).count();
        findings.iter_mut().for_each(Finding::clear_fix);
        return Ok(cleared);
    };
    let guards = CommentGuards::of(source, language)?;
    let mut pending: Vec<usize> = Vec::new();
    for (at, finding) in findings.iter_mut().enumerate() {
        let passes = finding.fix().map(|fix| {
            fix.edits().iter().all(|e| {
                !guards.protected.overlaps(e.span)
                    && comment_edit_allowed(source, e, &guards.bounds)
            }) && !guards.heads.makes_tool_line(source, fix.edits())
        });
        match passes {
            Some(true) => pending.push(at),
            Some(false) => finding.clear_fix(),
            None => {}
        }
    }
    // Each round costs at least one whole-file check, so the rounds stop within the budget: at
    // the first round that the budget leaves unchecked, the fixes of the later rounds are
    // cleared below in one pass and not split into more rounds.
    let mut unverified = 0;
    while !pending.is_empty() && unverified == 0 {
        let round;
        (round, pending) = one_round(findings, pending);
        let fitted = verifier.fit(round, |(_, fix)| fix.edits());
        unverified += fitted.unverified.len();
        for (at, _) in fitted.refused.into_iter().chain(fitted.unverified) {
            findings[at].clear_fix();
        }
    }
    if unverified > 0 {
        unverified += findings.iter().filter(|f| f.fix().is_some()).count();
        findings.iter_mut().for_each(Finding::clear_fix);
    }
    Ok(unverified)
}

/// Split `pending`, indexes of findings with a fix, into one round of fixes in report order
/// whose edits overlap no earlier one of the round, and the rest.
fn one_round(findings: &[Finding], pending: Vec<usize>) -> (Vec<(usize, Fix)>, Vec<usize>) {
    let (mut round, mut rest) = (Vec::new(), Vec::new());
    let mut taken = SpanSet::default();
    for at in pending {
        let Some(fix) = findings[at].fix() else {
            continue;
        };
        if fix.edits().iter().any(|e| taken.overlaps(e.span)) {
            rest.push(at);
        } else {
            fix.edits().iter().for_each(|e| taken.insert(e.span));
            round.push((at, fix.clone()));
        }
    }
    (round, rest)
}

/// Where in a source file an edit of a comment may go: inside one of the comment text `runs`,
/// not starting at the text of a comment (`firsts`), and not in the comment text a tool reads
/// (`held`).
#[derive(Default)]
struct CommentBounds {
    runs: Vec<std::ops::Range<usize>>,
    firsts: Vec<usize>,
    held: SpanSet,
}

/// Whether the fix `fix` of `finding` may apply in a source file on its own: its rule may fix
/// a comment ([`fixes_in_comments`]), each edit passes [`comment_edit_allowed`], and the fix
/// alone makes no line a tool reads ([`comments::Heads::makes_tool_line`]).
fn comment_fix_allowed(
    source: &str,
    finding: &Finding,
    fix: &Fix,
    bounds: &CommentBounds,
    heads: Option<&comments::Heads>,
) -> bool {
    fixes_in_comments(finding.rule_id(), CORE_COMMENT_FIXES)
        && fix
            .edits()
            .iter()
            .all(|e| comment_edit_allowed(source, e, bounds))
        && !heads.is_some_and(|h| h.makes_tool_line(source, fix.edits()))
}

/// Whether `edit` may apply in a source file: it lies inside the comment text `bounds` give,
/// writes some text, does not start at the text of a comment, writes no line break, writes no
/// `/*` or `*/` and makes or removes none with the character on each side
/// ([`keeps_delimiters`]), has no quote character right beside it
/// ([`beside_a_quote`]), and writes over no `or newer` or `or older`
/// ([`rewrites_a_disjunction`]). A deletion, or an edit from the first character of a
/// comment, can move the bytes the reader takes for decoration, so neither is taken.
fn comment_edit_allowed(source: &str, edit: &Edit, bounds: &CommentBounds) -> bool {
    inside_a_run(edit.span, &bounds.runs)
        && !edit.text.is_empty()
        && bounds.firsts.binary_search(&edit.span.start()).is_err()
        && !bounds.held.overlaps(edit.span)
        && !edit.text.contains(['\n', '\r'])
        && !edit.text.contains("/*")
        && !edit.text.contains("*/")
        && keeps_delimiters(source, edit)
        && !beside_a_quote(source, edit.span)
        && !rewrites_a_disjunction(
            source
                .get(edit.span.start()..edit.span.end())
                .unwrap_or_default(),
        )
}

/// Whether the byte right before `span` in `source`, or the byte right after it, is a quote
/// character: `'`, `"` or a backtick. A comment can quote a message or a name that the code
/// beside it matches, such as `'newer version'` above a search for that text, and a fix there
/// makes the comment name text the code does not hold. The rule is closed: a quote further
/// from the edit, such as `"a newer version"`, does not withhold it.
fn beside_a_quote(source: &str, span: Span) -> bool {
    let quote = |b: Option<&u8>| matches!(b, Some(b'\'' | b'"' | b'`'));
    let b = source.as_bytes();
    quote(span.start().checked_sub(1).and_then(|at| b.get(at))) || quote(b.get(span.end()))
}

/// Whether `replaced`, the text an edit writes over, is an `or newer` or an `or older`, in
/// any case. A version fix turns such an "or" into an "and" range, which in prose follows a
/// version, but in a comment the number before it can name a shard or a count: "shard 2 or
/// older backups" is not "shard 2 and earlier backups". The list is closed: a fix of
/// `newer` or `older` alone, or of a longer span, still applies.
fn rewrites_a_disjunction(replaced: &str) -> bool {
    let mut words = replaced.split_whitespace();
    let (Some(or), Some(order), None) = (words.next(), words.next(), words.next()) else {
        return false;
    };
    or.eq_ignore_ascii_case("or")
        && (order.eq_ignore_ascii_case("newer") || order.eq_ignore_ascii_case("older"))
}

/// Whether `edit` leaves the block comment delimiters `/*` and `*/` as they were, counting the
/// character before and the character after it, which the new text may join to. A Rust block
/// comment nests, so an added pair changes what the comment holds even when its shape does
/// not. The rule is closed: besides the count, the pair across the left boundary (the
/// character before and the first character after it) and the pair across the right
/// boundary must each form the same delimiter, or none, before and after the edit, so an
/// edit cannot move a delimiter from one edge to the other.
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
    let kind = |pair: (Option<char>, Option<char>)| match pair {
        (Some('/'), Some('*')) => 1,
        (Some('*'), Some('/')) => 2,
        _ => 0,
    };
    let edges = |middle: &str| {
        let first = middle.chars().next().or(after);
        let last = middle.chars().next_back().or(before);
        (kind((before, first)), kind((last, after)))
    };
    let old = source.get(start..end).unwrap_or_default();
    count(&edit.text) == count(old) && edges(&edit.text) == edges(old)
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

/// Whether `text`, a source with `edits` applied, has the comments `before`, each moved by
/// the edits in front of it: the same number, kinds and decoration.
fn keeps_shapes(
    text: &str,
    language: slopvac_comments::Language,
    before: &[comments::Shape],
    edits: &[Edit],
) -> bool {
    let Ok(after) = comments::shapes(text, language) else {
        return false;
    };
    // Where `at` moves to: every edit that ends at or before it shifts it by its change. The
    // edits sorted by their end, with the bytes added and removed by each one and those before
    // it, give that shift with one binary search.
    let mut ends: Vec<(usize, usize, usize)> = edits
        .iter()
        .map(|e| (e.span.end(), e.text.len(), e.span.len()))
        .collect();
    ends.sort_unstable_by_key(|(end, _, _)| *end);
    let (mut added, mut removed) = (0, 0);
    for (_, add, remove) in &mut ends {
        added += *add;
        removed += *remove;
        (*add, *remove) = (added, removed);
    }
    let moved = |at: usize| {
        #[cfg(test)]
        visit(1);
        match ends.partition_point(|(end, _, _)| *end <= at) {
            0 => at,
            n => (at + ends[n - 1].1).saturating_sub(ends[n - 1].2),
        }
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
    protected: &SpanSet,
    taken: &SpanSet,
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
    if fix.iter().any(|e| protected.overlaps(e.span)) {
        return Some(SkipReason::Protected);
    }
    if fix.iter().any(|e| taken.overlaps(e.span)) {
        return Some(SkipReason::Overlap);
    }
    if let Some(ranges) = changed_lines
        && !fix.iter().all(|e| lines_changed(index, e.span, ranges))
    {
        return Some(SkipReason::OutsideChangedLines);
    }
    None
}

/// Whether an insertion of `fix` sits at the offset of an insertion already in `taken`.
fn ties_an_insertion(fix: &[Edit], taken: &SpanSet) -> bool {
    fix.iter()
        .any(|e| e.span.start() == e.span.end() && taken.has_insertion_at(e.span.start()))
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

/// Spans in order, none overlapping another, so that whether a span overlaps one of them
/// costs one ordered lookup and not a scan of them all. Two spans overlap when each starts
/// before the other ends, so an empty span overlaps only a span it lies strictly inside.
#[derive(Debug, Default)]
struct SpanSet(std::collections::BTreeSet<(usize, usize)>);

impl SpanSet {
    /// The set of `spans`, with spans that overlap joined into one.
    fn of(spans: impl IntoIterator<Item = Span>) -> Self {
        let mut sorted: Vec<(usize, usize)> =
            spans.into_iter().map(|s| (s.start(), s.end())).collect();
        sorted.sort_unstable();
        let mut set = std::collections::BTreeSet::new();
        let mut open: Option<(usize, usize)> = None;
        for (start, end) in sorted {
            open = match open {
                Some((s, e)) if start < e => Some((s, e.max(end))),
                Some(done) => {
                    set.insert(done);
                    Some((start, end))
                }
                None => Some((start, end)),
            };
        }
        set.extend(open);
        Self(set)
    }

    /// Add `span`, which overlaps no span of the set.
    fn insert(&mut self, span: Span) {
        self.0.insert((span.start(), span.end()));
    }

    /// Whether `span` overlaps a span of the set. In order, the ends of spans that do not
    /// overlap never fall, so the last span that starts before `span` ends reaches furthest.
    fn overlaps(&self, span: Span) -> bool {
        #[cfg(test)]
        visit(1);
        self.0
            .range(..(span.end(), 0))
            .next_back()
            .is_some_and(|&(_, end)| span.start() < end)
    }

    /// Whether the set holds an empty span at `at`.
    fn has_insertion_at(&self, at: usize) -> bool {
        self.0.contains(&(at, at))
    }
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

#[cfg(test)]
mod tests {
    use slopvac_comments::Language;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A source and one edit list per fix.
    type Planted = (String, Vec<Vec<Edit>>);

    /// A Go file of `n` comment lines, each with one `leverage`, and one edit per line that
    /// writes `text` over it.
    fn lines(n: usize, text: &str) -> Result<Planted, Box<dyn std::error::Error>> {
        use std::fmt::Write as _;
        let mut source = String::from("package p\n\n");
        let mut edits = Vec::new();
        for at in 0..n {
            let start = source.len() + 3;
            writeln!(source, "// leverage {at}")?;
            edits.push(vec![Edit {
                span: Span::new(start, start + 8)?,
                text: text.to_owned(),
            }]);
        }
        source.push_str("func f() {}\n");
        Ok((source, edits))
    }

    fn checks() -> usize {
        FILE_CHECKS.with(std::cell::Cell::get)
    }

    fn visits() -> usize {
        SPAN_VISITS.with(std::cell::Cell::get)
    }

    /// An engine of the plugin pack `acme` whose one rule writes `use` over `leverage`.
    fn swap_engine() -> Result<crate::Engine, Box<dyn std::error::Error>> {
        use slopvac_model::{GenreRef, GenreResult, GenreSource, NonEmptyString, PackId};
        use slopvac_rules::{CompileOptions, RuleSet};
        let rule = serde_json::json!({
            "id": "swap", "name": "n", "message": "Found {match}.", "severity": "warning",
            "match": {"kind": "substitution", "substitutions": {"leverage": "use"}},
            "citation": {"source": "s"}
        });
        let category = serde_json::json!({
            "schema_version": 3, "id": "cat", "title": "t", "description": "d",
            "rules": [rule]
        });
        let set = RuleSet::from_sources(
            &PackId::new("acme")?,
            vec![(std::path::PathBuf::from("cat.json"), category.to_string())],
            &CompileOptions::default(),
        )?;
        let settings = crate::Settings::new(
            NonEmptyString::new("normal")?,
            GenreResult {
                id: GenreRef::new("reference")?,
                source: GenreSource::Default,
                reasons: Vec::new(),
            },
        );
        Ok(crate::Engine::new(vec![set], settings)?)
    }

    /// Linting and fixing a Go file with one fix per comment line visits a number of spans
    /// linear in the number of fixes, and every fix is offered and applied. Each comment also
    /// holds a `"C"`, which the cgo preamble scan reads. A check of each fix against every
    /// other fix, or of each comment against every edit, would visit four times the spans for
    /// twice the fixes.
    #[test]
    fn comment_fix_checks_visit_linear_spans() -> TestResult {
        use std::fmt::Write as _;
        let engine = swap_engine()?;
        let mut work = Vec::new();
        for n in [100, 200] {
            let mut source = String::from("package p\n\n");
            for i in 0..n {
                writeln!(source, "var v{i} = {i} // we leverage \"C\" {i}")?;
            }
            let input = crate::Input::comments("f.go", &source, Language::Go);
            let before = visits();
            let doc = engine.lint(&input)?;
            let report = fix_document(&engine, &input, &doc, None)?;
            work.push(visits() - before);
            let offered = doc.findings.iter().filter(|f| f.fix().is_some()).count();
            assert_eq!((offered, report.applied), (n, n));
            assert_eq!(report.text, source.replace("leverage", "use"));
        }
        assert!(work[0] > 0, "{work:?}");
        assert!(work[1] * 10 <= work[0] * 25, "{work:?}");
        // Disjoint fixes on one long comment line: the check that each fix makes no line a
        // tool reads reads and copies a bounded head of the line per fix, not the first word
        // or the line, so twice the fixes cost under three times the bytes. In the first
        // word of the line, which runs past the bounded head, every fix is refused; past a
        // short head, every fix is kept.
        let mut bytes = Vec::new();
        for n in [100, 200] {
            let mut work = 0;
            for (head, kept) in [("", 0), ("x y ", n)] {
                let source = format!(
                    "package p\n\n// {head}{}\nfunc F() {{}}\n",
                    if kept == 0 {
                        "aaaa".repeat(n)
                    } else {
                        "aaa ".repeat(n)
                    }
                );
                let line = source.find("// ").ok_or("the source holds the comment")?;
                let start = line + 3 + head.len();
                let end = source
                    .get(line..)
                    .and_then(|t| t.find('\n'))
                    .map_or(source.len(), |at| line + at);
                let mut findings = (0..n)
                    .map(|i| planted(start + 4 * i, start + 4 * i + 1, "c"))
                    .collect::<Result<Vec<_>, _>>()?;
                assert!(findings.iter().all(|f| f.fix().is_some_and(|fix| {
                    fix.edits()
                        .iter()
                        .all(|e| e.span.start() >= start && e.span.end() < end)
                })));
                let before = HEAD_BYTES.with(std::cell::Cell::get);
                withhold_comment_fixes_with(&source, Language::Go, &mut findings, &[])?;
                work += HEAD_BYTES.with(std::cell::Cell::get) - before;
                let offered = findings.iter().filter(|f| f.fix().is_some()).count();
                assert_eq!(offered, kept, "{head:?}");
            }
            bytes.push(work);
        }
        assert!(bytes[0] > 0, "{bytes:?}");
        assert!(bytes[1] < bytes[0] * 3, "{bytes:?}");
        Ok(())
    }

    /// Independent fixes cost one whole-file check, whatever their number, and all apply.
    #[test]
    fn independent_fixes_cost_one_file_check() -> TestResult {
        for n in [100, 200] {
            let (source, edits) = lines(n, "use")?;
            let mut verifier = Verifier::of(&source, Language::Go)?.ok_or("reads cleanly")?;
            let before = checks();
            let fitted = verifier.fit(edits, |e| e.as_slice());
            assert_eq!(
                (
                    checks() - before,
                    fitted.kept.len(),
                    fitted.refused.len(),
                    fitted.unverified.len()
                ),
                (1, n, 0, 0)
            );
        }
        Ok(())
    }

    /// Fixes that each end their line comment cost at most the budget, and none of them applies.
    #[test]
    fn failing_fixes_stop_at_the_budget() -> TestResult {
        for n in [100, 200] {
            let (source, edits) = lines(n, "x\ny")?;
            let mut verifier = Verifier::of(&source, Language::Go)?.ok_or("reads cleanly")?;
            let before = checks();
            let fitted = verifier.fit(edits, |e| e.as_slice());
            assert!(checks() - before <= 64, "{}", checks() - before);
            assert_eq!(fitted.kept.len(), 0);
            assert_eq!(fitted.refused.len() + fitted.unverified.len(), n);
        }
        Ok(())
    }

    /// One failing fix among many is found and refused, the rest apply, within the budget.
    #[test]
    fn one_failing_fix_is_found_by_halving() -> TestResult {
        let (source, mut edits) = lines(200, "use")?;
        edits[137][0].text = "x\ny".to_owned();
        let mut verifier = Verifier::of(&source, Language::Go)?.ok_or("reads cleanly")?;
        let before = checks();
        let fitted = verifier.fit(edits, |e| e.as_slice());
        assert!(checks() - before <= 64, "{}", checks() - before);
        assert_eq!((fitted.kept.len(), fitted.refused.len()), (199, 1));
        assert_eq!(fitted.refused[0][0].text, "x\ny");
        Ok(())
    }

    /// An edit that writes over exactly an "or" and `newer` or `older`, in any case, is a
    /// disjunction rewrite; a single word, another pair or a longer span is not.
    #[test]
    fn a_comment_edit_writes_over_no_or_newer_or_or_older() {
        for replaced in ["or newer", "or older", "Or Newer", "OR OLDER", "or  older"] {
            assert!(rewrites_a_disjunction(replaced), "{replaced}");
        }
        for replaced in [
            "newer",
            "older version",
            "and newer",
            "color newer",
            "or later",
            "2 or older",
            "read from shard 2 or older backups",
            "",
        ] {
            assert!(!rewrites_a_disjunction(replaced), "{replaced}");
        }
    }

    /// The core rules whose fixes apply in a code comment are the ones the lint report
    /// contract lists, in order: the list item lines under the paragraph that names them.
    #[test]
    fn the_comment_fix_allowlist_is_the_contract_list() -> TestResult {
        let contract = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/contract/lint-report.md"
        ))?;
        let (_, after) = contract
            .split_once("<!-- comment-fix-allowlist -->")
            .ok_or("the contract marks the list")?;
        let listed: Vec<&str> = after
            .lines()
            .skip_while(|l| !l.starts_with("  - `"))
            .take_while(|l| l.starts_with("  - `"))
            .filter_map(|l| l.split('`').nth(1))
            .collect();
        assert_eq!(listed, CORE_COMMENT_FIXES);
        Ok(())
    }

    /// One fix of a plugin rule, `acme:cat.swap`, that writes `text` over `start..end`.
    fn planted(
        start: usize,
        end: usize,
        text: &str,
    ) -> Result<Finding, Box<dyn std::error::Error>> {
        use slopvac_model::{AiSignal, CategoryName, LineCol, NonEmptyString, PackId, Severity};
        let finding = Finding::new(
            RuleId::new("acme:cat.swap")?,
            PackId::new("acme")?,
            CategoryName::new("cat")?,
            Severity::Warning,
            NonEmptyString::new("m")?,
            LineCol::new(1, 1)?,
            AiSignal::Weak,
        );
        let fix = Fix::new(vec![Edit {
            span: Span::new(start, end)?,
            text: text.to_owned(),
        }])?;
        Ok(finding.with_fix(Some(fix))?)
    }

    /// The report of `source` linted by [`swap_engine`], with `findings` in place of its own.
    fn report_of(
        engine: &crate::Engine,
        input: &crate::Input<'_>,
        findings: Vec<Finding>,
    ) -> Result<FixReport, Box<dyn std::error::Error>> {
        let mut doc = engine.lint(input)?;
        doc.findings = findings;
        Ok(fix_document(engine, input, &doc, None)?)
    }

    /// Many fixes at one span cost one round each until the budget runs out; then the rest are
    /// dropped in one pass, and none is offered or applied. A loop that kept splitting the
    /// pending fixes into rounds after the budget ran out would scan them all once a round,
    /// about four times the spans for twice the fixes.
    #[test]
    fn same_span_fixes_stop_at_the_first_unchecked_round() -> TestResult {
        let source = "package p\n\n// we leverage it\nfunc F() {}\n";
        let start = source.find("leverage").ok_or("the source holds leverage")?;
        let engine = swap_engine()?;
        let input = crate::Input::comments("f.go", source, Language::Go);
        let mut work = Vec::new();
        for n in [100, 200] {
            let mut findings = (0..n)
                .map(|_| planted(start, start + 8, "use"))
                .collect::<Result<Vec<_>, _>>()?;
            let before = visits();
            let unverified = withhold_comment_fixes_with(source, Language::Go, &mut findings, &[])?;
            work.push(visits() - before);
            let offered = findings.iter().filter(|f| f.fix().is_some()).count();
            let report = report_of(&engine, &input, findings)?;
            assert_eq!(
                (offered, unverified, report.applied, report.text.as_str()),
                (0, n, 0, source)
            );
        }
        assert!(work[0] > 0, "{work:?}");
        assert!(work[1] * 10 < work[0] * 25, "{work:?}");
        Ok(())
    }

    /// A fix that makes a Go line directive on its own is neither offered nor applied, though a
    /// second fix on its line, which joins the file name to `line`, hides the directive when
    /// the two are checked together. The second fix is safe alone and stays.
    #[test]
    fn a_directive_that_another_fix_hides_is_not_offered() -> TestResult {
        let source = "package p\n\n//lin xe f.go:5\nfunc F() {}\n";
        let start = source.find("lin").ok_or("the source holds the comment")?;
        let fixes = || -> Result<Vec<Finding>, Box<dyn std::error::Error>> {
            Ok(vec![
                planted(start + 3, start + 6, "e")?,
                planted(start + 6, start + 8, "F")?,
            ])
        };
        let mut findings = fixes()?;
        withhold_comment_fixes_with(source, Language::Go, &mut findings, &[])?;
        let offered: Vec<bool> = findings.iter().map(|f| f.fix().is_some()).collect();
        assert_eq!(offered, [false, true]);
        let engine = swap_engine()?;
        let input = crate::Input::comments("f.go", source, Language::Go);
        let report = report_of(&engine, &input, fixes()?)?;
        assert_eq!(
            (report.applied, report.text.as_str()),
            (1, "package p\n\n//lin xeF.go:5\nfunc F() {}\n")
        );
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.skipped[0].reason, SkipReason::Protected);
        Ok(())
    }

    /// A deletion is never offered or applied in a comment, even when another fix would hide
    /// what it does to the decoration: deleting `X` in `// X word.` leaves `//  word.`, whose
    /// extra space the reader takes for decoration, and writing `Term` over ` word` hides it.
    /// The other fix is both offered and applied.
    #[test]
    fn a_deletion_in_a_comment_is_not_offered() -> TestResult {
        let source = "package p\n\n// X word.\nfunc F() {}\n";
        let start = source
            .find("X word")
            .ok_or("the source holds the comment")?;
        let delete = || planted(start, start + 1, "");
        let fixes = || -> Result<Vec<Finding>, Box<dyn std::error::Error>> {
            Ok(vec![delete()?, planted(start + 1, start + 6, "Term")?])
        };
        let mut findings = fixes()?;
        withhold_comment_fixes_with(source, Language::Go, &mut findings, &[])?;
        let offered: Vec<Option<&str>> = findings
            .iter()
            .map(|f| f.fix().map(|fix| fix.edits()[0].text.as_str()))
            .collect();
        assert_eq!(offered, [None, Some("Term")]);
        let engine = swap_engine()?;
        let input = crate::Input::comments("f.go", source, Language::Go);
        let report = report_of(&engine, &input, fixes()?)?;
        assert_eq!(
            (report.applied, report.text.as_str()),
            (1, "package p\n\n// XTerm.\nfunc F() {}\n")
        );
        let report = report_of(
            &engine,
            &input,
            vec![planted(start + 1, start + 6, "Term")?],
        )?;
        assert_eq!(
            (report.applied, report.text.as_str()),
            (1, "package p\n\n// XTerm.\nfunc F() {}\n")
        );
        let report = report_of(&engine, &input, vec![delete()?])?;
        assert_eq!((report.applied, report.text.as_str()), (0, source));
        Ok(())
    }

    /// A deletion inside a comment's text, away from its first character, is neither offered
    /// nor applied: deleting `very ` from `// It is very old.` would read well, but the
    /// deletion guard, not the first-character guard, refuses it.
    #[test]
    fn an_interior_deletion_in_a_comment_is_not_offered() -> TestResult {
        let source = "package p\n\n// It is very old.\nfunc F() {}\n";
        let start = source.find("very ").ok_or("the source holds very")?;
        let mut findings = vec![planted(start, start + 5, "")?];
        withhold_comment_fixes_with(source, Language::Go, &mut findings, &[])?;
        assert!(findings[0].fix().is_none());
        let engine = swap_engine()?;
        let input = crate::Input::comments("f.go", source, Language::Go);
        let report = report_of(&engine, &input, vec![planted(start, start + 5, "")?])?;
        assert_eq!((report.applied, report.text.as_str()), (0, source));
        Ok(())
    }

    /// An edit with a quote character right before or right after it is neither offered nor
    /// applied in a comment, whichever quote it is; the same edit with a space on each side is.
    #[test]
    fn an_edit_beside_a_quote_in_a_comment_is_not_offered() -> TestResult {
        let engine = swap_engine()?;
        for (comment, offered) in [
            ("// a 'newer version' b", false),
            ("// a \"newer version\" b", false),
            ("// a `newer version` b", false),
            ("// a newer version' b", false),
            ("// a 'newer version b", false),
            ("// a newer version b", true),
        ] {
            let source = format!("package p\n\n{comment}\nfunc F() {{}}\n");
            let start = source.find("newer").ok_or("the source holds newer")?;
            let end = start + "newer version".len();
            let mut findings = vec![planted(start, end, "later version")?];
            withhold_comment_fixes_with(&source, Language::Go, &mut findings, &[])?;
            assert_eq!(findings[0].fix().is_some(), offered, "{comment}");
            let input = crate::Input::comments("f.go", &source, Language::Go);
            let report = report_of(&engine, &input, vec![planted(start, end, "later version")?])?;
            assert_eq!(report.applied, usize::from(offered), "{comment}");
        }
        Ok(())
    }

    /// An edit that writes `/*` or `*/` is neither offered nor applied in a comment, even when
    /// it writes over the same delimiter and so keeps their count; the same edit with no
    /// delimiter is.
    #[test]
    fn a_comment_edit_writes_no_block_comment_delimiter() -> TestResult {
        let engine = swap_engine()?;
        for (comment, from, to, offered) in [
            ("// a /* old b", "/* old", "/* revised", false),
            ("// a old */ b", "old */", "revised */", false),
            ("// A /* x* note.", "* x", "x/", false),
            ("// a old b", "old", "revised", true),
        ] {
            let source = format!("package p\n\n{comment}\nfunc F() {{}}\n");
            let start = source.find(from).ok_or("the source holds the text")?;
            let end = start + from.len();
            let mut findings = vec![planted(start, end, to)?];
            withhold_comment_fixes_with(&source, Language::Go, &mut findings, &[])?;
            assert_eq!(findings[0].fix().is_some(), offered, "{comment}");
            let input = crate::Input::comments("f.go", &source, Language::Go);
            let report = report_of(&engine, &input, vec![planted(start, end, to)?])?;
            assert_eq!(report.applied, usize::from(offered), "{comment}");
            if !offered {
                assert_eq!(report.text, source, "{comment}");
            }
        }
        Ok(())
    }

    /// An edit from the first character of a comment's text is never offered or applied, in
    /// either comment of a file; the same edit on the next word is.
    #[test]
    fn an_edit_at_the_start_of_a_comment_is_not_offered() -> TestResult {
        let source =
            "package p\n\n// Alpha beta.\nfunc F() {}\n\n/* Gamma delta. */\nfunc G() {}\n";
        let engine = swap_engine()?;
        let input = crate::Input::comments("f.go", source, Language::Go);
        for word in ["Alpha", "Gamma"] {
            let start = source.find(word).ok_or("the source holds the word")?;
            let mut findings = vec![planted(start, start + word.len(), "Term")?];
            withhold_comment_fixes_with(source, Language::Go, &mut findings, &[])?;
            assert!(findings[0].fix().is_none(), "{word}");
            let report = report_of(&engine, &input, vec![planted(start, start + 2, "Te")?])?;
            assert_eq!(
                (report.applied, report.text.as_str()),
                (0, source),
                "{word}"
            );
        }
        let start = source.find("beta").ok_or("the source holds beta")?;
        let mut findings = vec![planted(start, start + 4, "Term")?];
        withhold_comment_fixes_with(source, Language::Go, &mut findings, &[])?;
        assert!(findings[0].fix().is_some());
        let report = report_of(&engine, &input, vec![planted(start, start + 4, "Term")?])?;
        assert_eq!(report.applied, 1);
        Ok(())
    }

    /// One fix with an edit in each of two comments on a line, the second a generated-file
    /// marker's head, is neither offered nor applied: each edited comment's own head is read.
    #[test]
    fn a_fix_across_two_comments_on_a_line_reads_each_head() -> TestResult {
        let source = "/* A note. */ // Code generated by old tool.\n\npackage p\n";
        let engine = swap_engine()?;
        let input = crate::Input::comments("f.go", source, Language::Go);
        let two = || -> Result<Finding, Box<dyn std::error::Error>> {
            let edit = |word: &str, text: &str| -> Result<Edit, Box<dyn std::error::Error>> {
                let at = source.find(word).ok_or("the source holds the word")?;
                Ok(Edit {
                    span: Span::new(at, at + word.len())?,
                    text: text.to_owned(),
                })
            };
            let fix = Fix::new(vec![edit("note", "memo")?, edit("old", "new")?])?;
            Ok(planted(0, 1, "x")?.with_fix(Some(fix))?)
        };
        let mut findings = vec![two()?];
        withhold_comment_fixes_with(source, Language::Go, &mut findings, &[])?;
        assert!(findings[0].fix().is_none());
        let report = report_of(&engine, &input, vec![two()?])?;
        assert_eq!((report.applied, report.text.as_str()), (0, source));
        Ok(())
    }

    /// A core rule's fix applies in a comment only when the list names it; a rule of another
    /// pack always may.
    #[test]
    fn only_listed_core_rules_fix_comments() -> TestResult {
        let versions = RuleId::new("core:prose-craft.versions")?;
        let wordiness = RuleId::new("core:prose-craft.wordiness")?;
        let plugin = RuleId::new("acme:prose-craft.wordiness")?;
        assert!(!fixes_in_comments(&versions, &[]));
        assert!(fixes_in_comments(&versions, &["core:prose-craft.versions"]));
        assert!(!fixes_in_comments(&wordiness, CORE_COMMENT_FIXES));
        assert!(fixes_in_comments(&plugin, &[]));
        Ok(())
    }
}
