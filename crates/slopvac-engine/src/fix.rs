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
//! A fix in a source file edits comment text only. The edit must lie inside one run of
//! comment text in the current source, so it never touches code, a string, a comment
//! delimiter, the decoration of a block comment or a `<!-- ... -->` directive, and a finding
//! from an older version of the file cannot rewrite code that was a comment. Every byte
//! outside the edits stays, so the decoration, the line endings and a BOM are kept.
//!
//! Links and addresses in a comment are protected as in Markdown. Each comment is read as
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
    let mut tables = Vec::new();
    // A standalone HTML file is not edited. Its findings carry no fix (the lint run drops
    // them), so this refuses only a fix that a caller built itself.
    let html = input.kind == Kind::Html;
    let protected = if html {
        Vec::new()
    } else if input.kind != Kind::Rst {
        protected_spans(input)?
    } else if doc.findings.iter().any(|f| f.fix.is_some()) {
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
    let index = SourceIndex::new(input.source, input.bom);
    let mut edits: Vec<Edit> = Vec::new();
    let mut applied = 0;
    let mut skipped = Vec::new();
    for finding in &doc.findings {
        let Some(fix) = &finding.fix else { continue };
        if html {
            skipped.push(Skipped {
                rule_id: finding.rule_id.clone(),
                start: finding.start,
                reason: SkipReason::Protected,
            });
            continue;
        }
        if !writes_safe_text(fix) {
            skipped.push(Skipped {
                rule_id: finding.rule_id.clone(),
                start: finding.start,
                reason: SkipReason::UnsafeReplacement,
            });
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
        );
        // A table cell keeps the width of its text, or the borders no longer line up.
        if reason.is_none()
            && fix.edits().iter().any(|e| {
                overlaps_any(e.span, &tables)
                    && !same_width(&input.source[e.span.start()..e.span.end()], &e.text)
            })
        {
            reason = Some(SkipReason::Protected);
        }
        if let Some(reason) = reason {
            skipped.push(Skipped {
                rule_id: finding.rule_id.clone(),
                start: finding.start,
                reason,
            });
            continue;
        }
        edits.extend(fix.edits().iter().cloned());
        applied += 1;
    }
    let text = apply_edits(input.source, &edits)?;
    Ok(FixReport {
        text,
        applied,
        skipped,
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

fn refusal(
    finding: &Finding,
    fix: &[Edit],
    source: &str,
    index: &SourceIndex<'_>,
    protected: &[Span],
    accepted: &[Edit],
    changed_lines: Option<&[RangeInclusive<usize>]>,
) -> Option<SkipReason> {
    // A span from another version of the text may end inside a character or past the end.
    if fix.iter().any(|e| {
        e.span.end() > source.len()
            || !source.is_char_boundary(e.span.start())
            || !source.is_char_boundary(e.span.end())
    }) {
        return Some(SkipReason::Stale);
    }
    if let [edit] = fix
        && finding.extent.map(|e| e.span) == Some(edit.span)
        && source[edit.span.start()..edit.span.end()] != finding.matched_text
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

/// Front matter, inline code and code blocks: text that is never prose. In a source file,
/// everything but comment text, and the links and addresses in it.
fn protected_spans(input: &Input<'_>) -> Result<Vec<Span>, FixError> {
    if let Kind::Comments(language) = input.kind {
        let text = comments::read(input.source, language)?;
        let mut spans = outside(&text.text, input.source.len());
        spans.extend(comment_destinations(&text.parsed));
        return Ok(spans);
    }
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
        // Source and HTML files never get here: source files return above, and
        // `fix_document` refuses the findings of an HTML file first.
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

/// The protected spans of the comments of a file, in source bytes.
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

/// The spans of a source of `len` bytes that lie outside `inside`, which are sorted and do not
/// overlap.
fn outside(inside: &[std::ops::Range<usize>], len: usize) -> Vec<Span> {
    let mut gaps = Vec::new();
    let mut at = 0;
    for range in inside.iter().cloned().chain(std::iter::once(len..len)) {
        if at < range.start
            && let Ok(span) = Span::new(at, range.start)
        {
            gaps.push(span);
        }
        at = range.end;
    }
    gaps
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
