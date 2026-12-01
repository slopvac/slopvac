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
//! In a standalone HTML file only the content of text nodes is fixed (see `html_fix.rs`).
//! The lint run keeps only the fixes that are safe one at a time, and [`fix_document`] checks
//! the same policy again, so a fix a caller built itself is refused too. Then it parses the
//! text that all accepted fixes make together. A fix that breaks the markup only in
//! combination with fixes before it is refused as [`SkipReason::Protected`] and stays for the
//! next run.
//!
//! # Source code
//!
//! The comments of a source file are linted but not fixed. Every finding in one is refused as
//! [`SkipReason::Protected`], and the file is returned as it is.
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
    BlockKind, Document as Parsed, ParseError, mdx_syntax_spans, parse_markdown, parse_mdx,
};

use crate::html_fix::HtmlFixes;
use crate::lint::{Engine, EngineError, Input, Kind};
use crate::prepare::with_html_prose;
use crate::protect::destinations;
use crate::rst::RstError;

/// Why a finding that carries a fix was left alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SkipReason {
    /// The text at the edit is not the text the finding matched: the document changed
    /// since the lint run.
    Stale,
    /// The edit touches front matter, inline code, a code block or, in RST, anything but
    /// plain prose words, or in HTML anything but the text of a text node; it changes the
    /// width of text in an RST table or the markup of an HTML file; or it sits in the
    /// comments of a source file, which are never edited.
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
    // Comment text is not edited: every fix in a source file is refused.
    let comments = matches!(input.kind, Kind::Comments(_));
    let fixes = doc.findings.iter().any(|f| f.fix.is_some());
    // An HTML file needs no other protected spans: the policy allows only text.
    let html = if input.kind == Kind::Html && fixes {
        Some(HtmlFixes::new(input.source)?)
    } else {
        None
    };
    let protected = if comments || input.kind == Kind::Html {
        Vec::new()
    } else if input.kind != Kind::Rst {
        protected_spans(input)?
    } else if fixes {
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
    // The accepted fixes, by finding, so the HTML check can take some back.
    let mut accepted: Vec<(usize, &Fix)> = Vec::new();
    // The skipped findings, by finding, so they stay in report order.
    let mut skipped: Vec<(usize, Skipped)> = Vec::new();
    for (at, finding) in doc.findings.iter().enumerate() {
        let Some(fix) = &finding.fix else { continue };
        let skip = |reason| {
            (
                at,
                Skipped {
                    rule_id: finding.rule_id.clone(),
                    start: finding.start,
                    reason,
                },
            )
        };
        if comments {
            skipped.push(skip(SkipReason::Protected));
            continue;
        }
        if !writes_safe_text(fix) {
            skipped.push(skip(SkipReason::UnsafeReplacement));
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
        if reason.is_none() && html.as_ref().is_some_and(|policy| !policy.allows(fix)) {
            reason = Some(SkipReason::Protected);
        }
        if let Some(reason) = reason {
            skipped.push(skip(reason));
            continue;
        }
        edits.extend(fix.edits().iter().cloned());
        accepted.push((at, fix));
    }
    if let Some(policy) = &html {
        edits = recheck_html(policy, doc, &mut accepted, &mut skipped).unwrap_or(edits);
    }
    skipped.sort_by_key(|(at, _)| *at);
    let text = apply_edits(input.source, &edits)?;
    Ok(FixReport {
        text,
        applied: accepted.len(),
        skipped: skipped.into_iter().map(|(_, s)| s).collect(),
    })
}

/// Check the `accepted` fixes of an HTML file together, and move each that breaks the
/// markup in combination with the fixes before it to `skipped`, as protected. Returns the
/// edits of the fixes left, or `None` when all of them stand.
fn recheck_html(
    policy: &HtmlFixes<'_>,
    doc: &Document,
    accepted: &mut Vec<(usize, &Fix)>,
    skipped: &mut Vec<(usize, Skipped)>,
) -> Option<Vec<Edit>> {
    let fixes: Vec<&Fix> = accepted.iter().map(|(_, fix)| *fix).collect();
    let kept = policy.together(&fixes);
    if !kept.contains(&false) {
        return None;
    }
    let mut taken = Vec::new();
    for ((at, fix), keep) in std::mem::take(accepted).into_iter().zip(kept) {
        if keep {
            taken.push((at, fix));
        } else {
            let finding = &doc.findings[at];
            skipped.push((
                at,
                Skipped {
                    rule_id: finding.rule_id.clone(),
                    start: finding.start,
                    reason: SkipReason::Protected,
                },
            ));
        }
    }
    *accepted = taken;
    Some(
        accepted
            .iter()
            .flat_map(|(_, fix)| fix.edits().iter().cloned())
            .collect(),
    )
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
        // Source and HTML files never get here: `fix_document` reads them another way.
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
