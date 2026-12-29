//! Source code as a document: the prose of its comments.
//!
//! `slopvac-comments` cuts the comments of a source file into fragments, each with a
//! projection onto the source bytes. This module turns the fragments into a
//! [`slopvac_parse::Document`] of paragraphs, so the rule dispatch reads them like any
//! other prose, and builds the two views of the source that the 2.x comment mode used
//! (`_comment_projection` and `comment_blocks` in the Python reference):
//!
//! - the *masked text*, the source with every byte that is not comment text replaced by a
//!   space and the line terminators kept. It is as long as the source, so an offset in it is
//!   a source offset, and a `raw` rule matches only comment text;
//! - the *comment blocks*, the runs of consecutive lines that carry comment text, which are
//!   the unit an inline directive covers.

use std::collections::HashSet;
use std::ops::Range;

use slopvac_comments::{CommentKind, Fragment, Language, TokenKind as CommentToken};
use slopvac_model::Span;
use slopvac_parse::{
    Block, BlockKind, Document, ParseError, Projection, TokenKind, parse_markdown,
};

use crate::directives::{Directives, Lines, Target, scan_lines};
use crate::lint::EngineError;

/// What a source file reads as.
pub(crate) struct CommentText {
    /// One paragraph block for each fragment.
    pub(crate) parsed: Document,
    /// The source with everything but comment text blanked. Directive text is kept: this is
    /// what the directive scan reads.
    pub(crate) masked: String,
    /// [`CommentText::masked`] with the `<!-- ... -->` runs blanked too: what the rules that
    /// read the source text match, so a rule never matches the id in a directive.
    pub(crate) lexical: String,
    /// The source ranges of comment text, in order, with contiguous runs merged and the
    /// `<!-- ... -->` runs left out. A fix may only edit inside one of them.
    pub(crate) text: Vec<Range<usize>>,
    /// Where the text of each comment starts, in order: the first byte of its first fragment
    /// of text, past the decoration. A fix may not edit from there.
    pub(crate) firsts: Vec<usize>,
}

/// Extract the comments of `source` within the default work limits.
///
/// # Errors
/// Returns [`EngineError::Comments`] when a limit is hit: the file is then incomplete, not
/// clean.
pub(crate) fn read(source: &str, language: Language) -> Result<CommentText, EngineError> {
    let fragments = slopvac_comments::extract(language, source).map_err(EngineError::Comments)?;
    let mut parsed = Document::default();
    let mut masked = source.as_bytes().to_vec();
    let mut text: Vec<Range<usize>> = Vec::new();
    let mut kept = 0;
    let code = rust_code_lines(source, language)?;
    for fragment in &fragments {
        for token in fragment.projection().tokens() {
            if token.kind == CommentToken::Identity {
                blank(&mut masked, kept, token.src.start());
                kept = token.src.end();
                let start = token.src.start();
                blank_code(&mut masked, start, start + token.text.len(), &code);
                let mut last = 0;
                for run in gap_runs(start, &token.text, &code)
                    .into_iter()
                    .chain(std::iter::once(token.text.len()..token.text.len()))
                {
                    if last < run.start {
                        extend(&mut text, start + last..start + run.start);
                    }
                    last = run.end;
                }
            }
        }
        parsed.blocks.push(block(fragment, &code)?);
    }
    blank(&mut masked, kept, source.len());
    let masked = String::from_utf8(masked).map_err(|e| {
        EngineError::Internal(
            crate::messages::EngineText::MaskedComment {
                reason: e.to_string(),
            }
            .to_string(),
        )
    })?;
    let lexical = blank_html_comments(&masked);
    let firsts = text_starts(&fragments);
    Ok(CommentText {
        parsed,
        masked,
        lexical,
        text,
        firsts,
    })
}

/// Where the text of each of `fragments` starts: the first byte of its first fragment of
/// text, past the decoration, in order.
fn text_starts(fragments: &[Fragment]) -> Vec<usize> {
    fragments
        .iter()
        .filter_map(|fragment| {
            let tokens = fragment.projection().tokens();
            tokens
                .iter()
                .find(|t| t.kind == CommentToken::Identity && !t.text.is_empty())
                .map(|t| t.src.start())
        })
        .collect()
}

/// Add `range` to the sorted runs in `text`, merged with the last run when the two touch.
fn extend(text: &mut Vec<Range<usize>>, range: Range<usize>) {
    match text.last_mut() {
        Some(last) if last.end == range.start => last.end = range.end,
        _ => text.push(range),
    }
}

/// One comment of a file as a fix must keep it: where it is, what its fragments were
/// written as, and its decoration, the bytes of the comment between and around its text.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Shape {
    pub(crate) span: Range<usize>,
    kinds: Vec<CommentKind>,
    decoration: Vec<String>,
}

impl Shape {
    /// Whether `other` has the same fragment kinds and decoration, wherever it sits.
    pub(crate) fn same_but_span(&self, other: &Self) -> bool {
        self.kinds == other.kinds && self.decoration == other.decoration
    }
}

/// The comments of `source`, in order.
///
/// # Errors
/// Returns [`EngineError::Comments`] when a limit is hit.
pub(crate) fn shapes(source: &str, language: Language) -> Result<Vec<Shape>, EngineError> {
    let fragments = slopvac_comments::extract(language, source).map_err(EngineError::Comments)?;
    let mut shapes: Vec<(Shape, Vec<Range<usize>>)> = Vec::new();
    for fragment in &fragments {
        let comment = fragment.comment_span();
        let span = comment.start()..comment.end();
        let text = fragment
            .projection()
            .tokens()
            .iter()
            .filter(|t| t.kind == CommentToken::Identity)
            .map(|t| t.src.start()..t.src.end());
        match shapes.last_mut() {
            Some((shape, runs)) if shape.span == span => {
                shape.kinds.push(fragment.kind());
                runs.extend(text);
            }
            _ => shapes.push((
                Shape {
                    span,
                    kinds: vec![fragment.kind()],
                    decoration: Vec::new(),
                },
                text.collect(),
            )),
        }
    }
    Ok(shapes
        .into_iter()
        .map(|(mut shape, runs)| {
            let mut at = shape.span.start;
            for run in runs
                .iter()
                .chain(std::iter::once(&(shape.span.end..shape.span.end)))
            {
                shape
                    .decoration
                    .push(source.get(at..run.start).unwrap_or_default().to_owned());
                at = run.end;
            }
            shape
        })
        .collect())
}

/// The comment text of `source` that a fix must leave alone because a tool reads it, as
/// source ranges, from `shapes`, the comments of `source` ([`shapes`]):
///
/// - in Go, a comment with a line that is a toolchain directive ([`go_directive`]) or a
///   generated-file marker ([`generated_marker`]);
/// - in Go, every comment of a comment group with an example output line ([`output_line`]):
///   `go test` compares the output of an `Example` function with the text of its last
///   comment group when that group starts with `Output:` or `Unordered output:`, so each line
///   of the group is an exact expectation. A group that holds such a line anywhere is held, so
///   no edit above the line can make it the first;
/// - in Go, the cgo preamble: every comment that starts before the last `"C"` in the code of
///   the file. The C compiler reads the comment right before an `import "C"`, in whatever
///   layout, and holding every comment before it holds that one. A `"C"` in a string only
///   holds back more comments;
/// - a line of a code block in a doc comment, which `go doc` shows as code or `rustdoc` runs
///   as a doc test: only that line ([`code_line`]).
///
/// # Errors
/// Returns [`EngineError::Comments`] when a span is out of range.
pub(crate) fn held(
    source: &str,
    language: Language,
    shapes: &[Shape],
) -> Result<Vec<Span>, EngineError> {
    let go = language == Language::Go;
    let preamble_end = if go {
        last_code_c(source, shapes)
    } else {
        None
    };
    let output = if go {
        output_groups(source, shapes)
    } else {
        Vec::new()
    };
    let mut held = rust_held(source, language)?;
    for (at, shape) in shapes.iter().enumerate() {
        let text = source.get(shape.span.clone()).unwrap_or_default();
        let preamble = preamble_end.is_some_and(|end| shape.span.start < end);
        if preamble
            || output.get(at).copied().unwrap_or(false)
            || (go && text.lines().any(|l| go_directive(l) || generated_marker(l)))
        {
            held.push(model_span(shape.span.start, shape.span.end)?);
            continue;
        }
        let mut at = shape.span.start;
        for line in text.split_inclusive('\n') {
            if code_line(line, language) {
                held.push(model_span(at, at + line.len())?);
            }
            at += line.len();
        }
    }
    Ok(held)
}

/// The comment text of a Rust `source` that `rustc` or `rustdoc` reads, as
/// [`slopvac_comments::rust_docs`] finds it: the shebang line, the doc comments it holds whole,
/// and each line of a doc text that `rustdoc` reads as part of a code block. A doc text is
/// read as `rustdoc` reads it: its lines joined by line breaks, less the indent they share,
/// as one Markdown text, so a fence on one `///` line opens a doc test that runs over blank
/// lines and plain comments until the fence that closes it. Empty for another `language`.
///
/// # Errors
/// Returns [`EngineError::Comments`] when a limit is hit, and [`EngineError::Parse`] when
/// the Markdown parser fails.
fn rust_held(source: &str, language: Language) -> Result<Vec<Span>, EngineError> {
    if language != Language::Rust {
        return Ok(Vec::new());
    }
    let docs = slopvac_comments::rust_docs(source).map_err(EngineError::Comments)?;
    let mut held = Vec::new();
    for range in &docs.held {
        held.push(model_span(range.start, range.end)?);
    }
    for group in &docs.groups {
        for line in doc_code_lines(source, group)? {
            held.push(model_span(line.start, line.end)?);
        }
    }
    Ok(held)
}

/// The lines of one Rust doc text, `lines` (the text of each line after its marker), that
/// lie in a code block once `rustdoc` joins them: the lines less the count of leading blanks
/// they share (`unindent_doc_fragments`), joined by line breaks, read as Markdown.
fn doc_code_lines(source: &str, lines: &[Range<usize>]) -> Result<Vec<Range<usize>>, EngineError> {
    let texts: Vec<&str> = lines
        .iter()
        .map(|line| source.get(line.clone()).unwrap_or_default())
        .collect();
    let indent = texts
        .iter()
        .filter(|t| t.chars().any(|c| !c.is_whitespace()))
        .map(|t| t.bytes().take_while(|b| matches!(b, b' ' | b'\t')).count())
        .min()
        .unwrap_or(0);
    let mut joined = String::new();
    let mut starts = Vec::with_capacity(texts.len());
    for text in &texts {
        if !joined.is_empty() {
            joined.push('\n');
        }
        starts.push(joined.len());
        let blank = text.chars().all(char::is_whitespace);
        joined.push_str(if blank {
            text
        } else {
            text.get(indent..).unwrap_or_default()
        });
    }
    let Ok(body) = Span::new(0, joined.len()) else {
        return Ok(Vec::new());
    };
    let parsed = parse_markdown(&joined, body)?;
    let line_of = |at: usize| starts.partition_point(|s| *s <= at).saturating_sub(1);
    let mut code = Vec::new();
    for block in &parsed.blocks {
        if matches!(block.kind, BlockKind::CodeBlock { .. }) {
            let last = block.span.end().saturating_sub(1).max(block.span.start());
            for at in line_of(block.span.start())..=line_of(last) {
                code.extend(lines.get(at).cloned());
            }
        }
    }
    Ok(code)
}

/// For each comment of `shapes`, whether its comment group holds an example output line
/// ([`output_line`]). A group is a run of comments with only blanks and at most one line end
/// between each two, as `go/parser` groups them, joined wider: a comment after code on its
/// line joins the group below it too. A comment with no text, such as `/**/` or `//`, has no
/// shape, but it is a comment of the group all the same ([`joins_group`]).
fn output_groups(source: &str, shapes: &[Shape]) -> Vec<bool> {
    let mut marks = vec![false; shapes.len()];
    let mut first = 0;
    let mut found = false;
    for (at, shape) in shapes.iter().enumerate() {
        let joined = at > 0
            && shapes.get(at - 1).is_some_and(|prev| {
                source
                    .get(prev.span.end..shape.span.start)
                    .is_some_and(joins_group)
            });
        if !joined {
            marks
                .get_mut(first..at)
                .into_iter()
                .flatten()
                .for_each(|m| *m = found);
            (first, found) = (at, false);
        }
        let text = source.get(shape.span.clone()).unwrap_or_default();
        found = found || text.lines().any(output_line);
    }
    marks
        .get_mut(first..)
        .into_iter()
        .flatten()
        .for_each(|m| *m = found);
    marks
}

/// Whether `gap`, the bytes between the ends of two comments of a Go file, keeps the two in
/// one comment group: only blanks and comments, with at most one line end in each run of
/// blanks, as `go/parser` takes each comment within one line of the last. The comments in the
/// gap are the ones with no text, which have no shape. The gap starts at the end of a comment
/// and is read from there, so each `//` or `/*` met past blanks opens a comment.
fn joins_group(gap: &str) -> bool {
    let blank = |c: char| matches!(c, ' ' | '\t' | '\r' | '\n');
    let mut rest = gap;
    loop {
        let tail = rest.trim_start_matches(blank);
        let run = rest.get(..rest.len() - tail.len()).unwrap_or_default();
        if run.bytes().filter(|b| *b == b'\n').count() > 1 {
            return false;
        }
        if tail.is_empty() {
            return true;
        }
        rest = if let Some(after) = tail.strip_prefix("//") {
            after
                .find('\n')
                .and_then(|at| after.get(at..))
                .unwrap_or_default()
        } else if let Some(after) = tail.strip_prefix("/*") {
            match after.find("*/").and_then(|at| after.get(at + 2..)) {
                Some(after) => after,
                None => return false,
            }
        } else {
            return false;
        };
    }
}

/// Whether a line of a Go comment reads as the start of an example output, as `go/doc` matches
/// `(?i)^[[:space:]]*(unordered )?output:` against the text of a comment group, and wider: the
/// comment marker and a `*` may come first, and any blank may stand between `unordered` and
/// `output:`.
pub(crate) fn output_line(line: &str) -> bool {
    fn prefix<'a>(text: &'a str, word: &str) -> Option<&'a str> {
        text.get(..word.len())
            .filter(|head| head.eq_ignore_ascii_case(word))
            .and_then(|_| text.get(word.len()..))
    }
    let blank = |c: char| c.is_whitespace() || c == '\u{b}';
    let line = line.trim_start_matches(blank);
    let line = line
        .strip_prefix("//")
        .or_else(|| line.strip_prefix("/*"))
        .unwrap_or(line)
        .trim_start_matches(blank);
    let line = line
        .strip_prefix('*')
        .unwrap_or(line)
        .trim_start_matches(blank);
    let line = prefix(line, "unordered").map_or(line, |rest| rest.trim_start_matches(blank));
    prefix(line, "output:").is_some()
}

/// Whether a line of a Go comment is one a tool reads: a directive ([`go_directive`]) or an
/// example output line ([`output_line`]).
fn tool_line(line: &str) -> bool {
    go_directive(line) || output_line(line)
}

/// The start of a Go generated-file marker, as `go/ast` reads it.
const GENERATED: &str = "// Code generated ";

/// Whether a line of a Go comment is a generated-file marker, as `ast.IsGenerated` reads one:
/// the line, with its carriage returns removed as the Go scanner removes them, matches
/// `^// Code generated .* DO NOT EDIT\.$`. The blanks before the marker are passed over, so a
/// `//` comment that is not the first on its line is read too. `go fix` and `gopls` leave a
/// file with the marker alone, so a fix must neither change one nor make one.
pub(crate) fn generated_marker(line: &str) -> bool {
    let line: String = line
        .trim_start_matches([' ', '\t'])
        .chars()
        .filter(|c| *c != '\r')
        .collect();
    line.strip_prefix(GENERATED)
        .is_some_and(|rest| rest.ends_with(" DO NOT EDIT."))
}

/// Whether the head of a Go comment line, past its blanks, starts as a generated-file marker
/// ([`generated_marker`]) does. A fix anywhere on such a line could write the end of a marker,
/// so no fix edits it.
fn generated_head(head: &str) -> bool {
    head.trim_start_matches([' ', '\t']).starts_with(GENERATED)
}

/// How many bytes of a comment line [`tool_line`] may read: past the blanks, the comment
/// marker, a `*`, a `+` and two words, and 24 bytes more. A byte past it cannot change what
/// [`tool_line`] says of the line.
fn head_reach(line: &str) -> usize {
    let blank = |c: char| c.is_whitespace() || c == '\u{b}';
    let rest = line.trim_start_matches(blank);
    let rest = rest
        .trim_start_matches(['/', '*', '#', '+'])
        .trim_start_matches(blank);
    let rest = rest
        .trim_start_matches(['*', '+'])
        .trim_start_matches(blank);
    let rest = rest.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
    let rest = rest.trim_start_matches(blank);
    let rest = rest.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
    line.len() - rest.len() + 24
}

/// Where each line of the comments of a Go file starts as a tool reads it: the first line of
/// a comment at the comment, another line at its line start. Built once for a file, so the
/// check of one fix ([`Heads::makes_tool_line`]) costs a lookup and a read of the head of the
/// lines it edits.
pub(crate) struct Heads {
    go: bool,
    /// The offset of each line start, in order.
    lines: Vec<usize>,
    /// The start of each comment, in order.
    comments: Vec<usize>,
}

impl Heads {
    /// The heads of `source`, whose comments are `shapes`. A file in another language than Go
    /// has none.
    pub(crate) fn of(source: &str, language: Language, shapes: &[Shape]) -> Self {
        let go = language == Language::Go;
        if !go {
            return Self {
                go,
                lines: Vec::new(),
                comments: Vec::new(),
            };
        }
        let lines = std::iter::once(0)
            .chain(source.match_indices('\n').map(|(at, _)| at + 1))
            .collect();
        let comments = shapes.iter().map(|s| s.span.start).collect();
        Self {
            go,
            lines,
            comments,
        }
    }

    /// The head of the line holding `at` and that line's end: the comment start when the
    /// line holds it, the line start otherwise.
    fn head(&self, source: &str, at: usize) -> (usize, usize) {
        let line = self.lines.partition_point(|l| *l <= at).saturating_sub(1);
        let start = self.lines.get(line).copied().unwrap_or(0);
        let end = self
            .lines
            .get(line + 1)
            .map_or(source.len(), |next| next - 1);
        let comment = self.comments.partition_point(|c| *c <= at);
        let head = comment
            .checked_sub(1)
            .and_then(|c| self.comments.get(c))
            .copied()
            .filter(|c| *c >= start)
            .unwrap_or(start);
        (head, end)
    }

    /// Whether `edits`, the edits of one fix applied on their own, make a line of a Go comment
    /// that a tool reads ([`tool_line`]) where there was none, or edit a line that starts as a
    /// generated-file marker does ([`generated_head`]) before or after them. Edits are grouped
    /// by line and by comment, so each edited comment's own head is read, also where a line
    /// holds two comments. An edit past the
    /// head of its line
    /// ([`head_reach`]) cannot, so only a line with an edit near its head is read, and only its
    /// first [`HEAD_WINDOW`] bytes before and after the edits: the check of one fix costs a
    /// bounded read, however long the line. A line whose head runs past the window, a first
    /// word of hundreds of bytes, is read as made into one, so a fix on it is refused.
    pub(crate) fn makes_tool_line(&self, source: &str, edits: &[slopvac_model::Edit]) -> bool {
        if !self.go {
            return false;
        }
        let mut edits: Vec<&slopvac_model::Edit> = edits.iter().collect();
        edits.sort_by_key(|e| e.span.start());
        let mut at = 0;
        while let Some(first) = edits.get(at) {
            let (head, end) = self.head(source, first.span.start());
            let on_line = edits
                .get(at..)
                .unwrap_or_default()
                .iter()
                .take_while(|e| {
                    e.span.start() <= end && self.head(source, e.span.start()).0 == head
                })
                .count();
            let line_edits = edits.get(at..at + on_line).unwrap_or_default();
            at += on_line.max(1);
            let full = source.get(head..end).unwrap_or_default();
            let (old, cut) = window(full);
            let Some(reach) = known_reach(old, cut) else {
                return true;
            };
            if generated_head(old) {
                return true;
            }
            if line_edits.iter().all(|e| e.span.start() >= head + reach) {
                continue;
            }
            let (new, cut) = edited_head(source, head..end, line_edits);
            if known_reach(&new, cut).is_none()
                || generated_head(&new)
                || (tool_line(&new) && !tool_line(old))
            {
                return true;
            }
        }
        false
    }
}

/// The first [`HEAD_WINDOW`] bytes of the comment line `line` of `source` with `edits`, the
/// edits on it in order, applied, and whether any bytes were cut.
fn edited_head(source: &str, line: Range<usize>, edits: &[&slopvac_model::Edit]) -> (String, bool) {
    let mut new = String::with_capacity(HEAD_WINDOW);
    let mut from = line.start;
    let mut cut = false;
    for e in edits {
        let before = source.get(from..e.span.start()).unwrap_or_default();
        if push_within(&mut new, before) || push_within(&mut new, &e.text) {
            cut = true;
            break;
        }
        from = e.span.end();
    }
    if !cut {
        cut = push_within(
            &mut new,
            source.get(from..line.end.max(from)).unwrap_or_default(),
        );
    }
    #[cfg(test)]
    crate::fix::head_bytes(new.len());
    (new, cut)
}

/// The most bytes of the head of a comment line that the check of one fix reads
/// ([`Heads::makes_tool_line`]).
const HEAD_WINDOW: usize = 256;

/// The first [`HEAD_WINDOW`] bytes of `text`, cut at a character boundary, and whether
/// any were cut.
fn window(text: &str) -> (&str, bool) {
    let at = floor_boundary(text, HEAD_WINDOW);
    (text.get(..at).unwrap_or_default(), at < text.len())
}

/// Append to `new` what fits of `piece` within [`HEAD_WINDOW`] bytes; whether any was left.
fn push_within(new: &mut String, piece: &str) -> bool {
    let room = floor_boundary(piece, HEAD_WINDOW.saturating_sub(new.len()));
    new.push_str(piece.get(..room).unwrap_or_default());
    room < piece.len()
}

/// The largest character boundary of `text` at or below `at`.
fn floor_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The head reach ([`head_reach`]) of `text`, the first bytes of a line, when those bytes
/// settle it: always when the line was not `cut`, and otherwise when the reach ends within
/// them. `None` when the head runs past them.
fn known_reach(text: &str, cut: bool) -> Option<usize> {
    let reach = head_reach(text);
    #[cfg(test)]
    crate::fix::head_bytes(reach.min(text.len()));
    (!cut || reach <= text.len()).then_some(reach)
}

/// The end of the last `"C"` in the code of a Go file: outside every comment of `shapes`,
/// which are in order and apart, so each `"C"` costs one binary search.
fn last_code_c(source: &str, shapes: &[Shape]) -> Option<usize> {
    source
        .match_indices("\"C\"")
        .map(|(at, c)| at + c.len())
        .filter(|end| {
            #[cfg(test)]
            crate::fix::visit(1);
            let quote = end - 1;
            let next = shapes.partition_point(|s| s.span.start <= quote);
            !next
                .checked_sub(1)
                .and_then(|at| shapes.get(at))
                .is_some_and(|s| s.span.contains(&quote))
        })
        .last()
}

/// Whether a line of a comment is a line of a code block in a doc comment, read leniently so
/// that it holds more lines, not fewer. In Go, as `go doc` reads it: the text of a `//` line
/// less one space, or a line inside a block comment, that starts with a space or a tab. In
/// Rust, as Markdown reads an indented code block under any
/// common indent that `rustdoc` strips: text indented by a tab or four spaces after the
/// marker, or after the `*` of a block comment line.
fn code_line(line: &str, language: Language) -> bool {
    let indented = |rest: &str, width: usize| {
        rest.starts_with('\t') || rest.bytes().take_while(|b| *b == b' ').count() >= width
    };
    let go_indented = |rest: &str| {
        rest.strip_prefix(' ')
            .unwrap_or(rest)
            .starts_with([' ', '\t'])
    };
    let width = match language {
        Language::Go => 2,
        Language::Rust => 4,
        _ => return false,
    };
    match line.trim_start().strip_prefix("//") {
        Some(rest) if language == Language::Rust => {
            indented(rest.trim_start_matches(['/', '!']), width)
        }
        Some(rest) => go_indented(rest),
        None if line.trim_start().starts_with("/*") => false,
        None if language == Language::Rust => {
            let rest = line.trim_start_matches(' ');
            indented(rest.strip_prefix('*').unwrap_or(rest), width)
        }
        None => go_indented(line),
    }
}

/// Whether a line of a Go comment is a directive that a tool reads, read as `go/ast` reads
/// one and wider: `//line `, `//extern `, `//export `, `//` and a lowercase name with a colon
/// right after it (`//go:noinline`, `//lint:ignore`), a build constraint (`//go:build`,
/// `// +build`, `//+build`), `//nolint`, a `/*line` comment and a cgo `#cgo` line.
pub(crate) fn go_directive(line: &str) -> bool {
    let line = line.trim_start();
    if line.starts_with("#cgo") || line.starts_with("/*line ") {
        return true;
    }
    let Some(rest) = line.strip_prefix("//") else {
        return false;
    };
    if ["line ", "extern ", "export ", "nolint"]
        .iter()
        .any(|p| rest.starts_with(p))
        || rest.trim_start().starts_with("+build")
    {
        return true;
    }
    let name = rest
        .bytes()
        .take_while(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        .count();
    name > 0
        && rest.as_bytes().get(name) == Some(&b':')
        && rest
            .as_bytes()
            .get(name + 1)
            .is_some_and(|b| !b.is_ascii_whitespace())
}

/// The lines of the comments of a Go `source` that a tool reads, in order: the directives
/// ([`go_directive`]) and the example output lines ([`output_line`]), for a check that a fix
/// neither made nor changed one. Empty for another language.
///
/// # Errors
/// Returns [`EngineError::Comments`] when a limit is hit.
pub(crate) fn directive_lines(
    source: &str,
    language: Language,
) -> Result<Vec<String>, EngineError> {
    if language != Language::Go {
        return Ok(Vec::new());
    }
    Ok(shapes(source, language)?
        .iter()
        .filter_map(|s| source.get(s.span.clone()))
        .flat_map(str::lines)
        .filter(|l| tool_line(l) || generated_marker(l))
        .map(str::to_owned)
        .collect())
}

/// The bytes of `source` outside its comments, with each comment cut to one NUL so that two
/// tokens that a comment separated stay apart: the code a fix must keep.
///
/// # Errors
/// Returns [`EngineError::Comments`] when a limit is hit.
pub(crate) fn code_bytes(source: &str, language: Language) -> Result<Vec<u8>, EngineError> {
    let mut code = Vec::with_capacity(source.len());
    let mut at = 0;
    for shape in shapes(source, language)? {
        code.extend_from_slice(
            source
                .as_bytes()
                .get(at..shape.span.start)
                .unwrap_or_default(),
        );
        code.push(0);
        at = shape.span.end.max(at);
    }
    code.extend_from_slice(source.as_bytes().get(at..).unwrap_or_default());
    Ok(code)
}

/// The `<!-- ... -->` runs of one line, as byte ranges. A run that does not close on its line
/// is not one.
fn html_runs(line: &str) -> Vec<Range<usize>> {
    let mut runs = Vec::new();
    let mut at = 0;
    while let Some(open) = line[at..].find("<!--") {
        let open = at + open;
        let Some(close) = line[open + 4..].find("-->") else {
            break;
        };
        let end = open + 4 + close + 3;
        runs.push(open..end);
        at = end;
    }
    runs
}

/// `masked` with every `<!-- ... -->` run replaced by spaces. It is as long as `masked`.
fn blank_html_comments(masked: &str) -> String {
    let mut out = String::with_capacity(masked.len());
    let mut line_start = 0;
    let bytes = masked.as_bytes();
    let mut at = 0;
    while at <= bytes.len() {
        if at == bytes.len() || matches!(bytes[at], b'\n' | b'\r') {
            let line = &masked[line_start..at];
            let mut last = 0;
            for run in html_runs(line) {
                out.push_str(&line[last..run.start]);
                out.push_str(&" ".repeat(run.len()));
                last = run.end;
            }
            out.push_str(&line[last..]);
            if at < bytes.len() {
                out.push(char::from(bytes[at]));
            }
            line_start = at + 1;
        }
        at += 1;
    }
    out
}

/// Blank the bytes of `from..to` that are not a line terminator.
fn blank(bytes: &mut [u8], from: usize, to: usize) {
    for byte in &mut bytes[from.min(to)..to] {
        if !matches!(*byte, b'\n' | b'\r') {
            *byte = b' ';
        }
    }
}

fn model_span(start: usize, end: usize) -> Result<Span, EngineError> {
    Span::new(start, end).map_err(|e| EngineError::Internal(e.to_string()))
}

/// The source ranges of the lines of a Rust `source` that `rustdoc` reads as a code block of a
/// doc comment, which is code and not prose: a doc test, or an indented block. Empty for
/// another `language`.
///
/// # Errors
/// Returns [`EngineError::Comments`] when a limit is hit, and [`EngineError::Parse`] when
/// the Markdown parser fails.
fn rust_code_lines(source: &str, language: Language) -> Result<Vec<Range<usize>>, EngineError> {
    if language != Language::Rust {
        return Ok(Vec::new());
    }
    let docs = slopvac_comments::rust_docs(source).map_err(EngineError::Comments)?;
    let mut code = Vec::new();
    for group in &docs.groups {
        code.extend(doc_code_lines(source, group)?);
    }
    Ok(code)
}

/// The runs of a token that are not prose, as byte ranges of its `text` that starts at source
/// byte `start`, in order and apart: its `<!-- ... -->` runs and the parts of `code` it holds.
fn gap_runs(start: usize, text: &str, code: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut runs = html_runs(text);
    let end = start + text.len();
    runs.extend(
        code.iter()
            .filter(|c| c.start < end && start < c.end)
            .map(|c| c.start.max(start) - start..c.end.min(end) - start),
    );
    runs.sort_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(runs.len());
    for run in runs {
        match merged.last_mut() {
            Some(prev) if run.start <= prev.end => prev.end = prev.end.max(run.end),
            _ => merged.push(run),
        }
    }
    merged
}

/// Blank `from..to` of `masked` where it lies in a range of `code`, so the lexical scan
/// does not see code.
fn blank_code(masked: &mut [u8], from: usize, to: usize, code: &[Range<usize>]) {
    for c in code {
        let (a, b) = (from.max(c.start), to.min(c.end));
        if a < b {
            blank(masked, a, b);
        }
    }
}

/// A fragment as a paragraph. Its tokens keep their source ranges, so a match maps back to
/// the exact bytes; the delimiters of the comment are gaps between the tokens.
fn block(fragment: &Fragment, code: &[Range<usize>]) -> Result<Block, EngineError> {
    let mut projection = Projection::new();
    for token in fragment.projection().tokens() {
        match token.kind {
            CommentToken::Wrap => projection.push(
                TokenKind::Wrap,
                &token.text,
                model_span(token.src.start(), token.src.end())?,
            ),
            // A directive is not prose: its runs are gaps, kept for the directive scan.
            CommentToken::Identity => {
                let mut last = 0;
                let mut keep = |from: usize, to: usize| -> Result<(), EngineError> {
                    if from < to {
                        projection.push(
                            TokenKind::Identity,
                            &token.text[from..to],
                            model_span(token.src.start() + from, token.src.start() + to)?,
                        );
                    }
                    Ok(())
                };
                for run in gap_runs(token.src.start(), &token.text, code) {
                    keep(last, run.start)?;
                    last = run.end;
                }
                keep(last, token.text.len())?;
            }
        }
    }
    let text = fragment.text_span();
    Ok(Block {
        kind: BlockKind::Paragraph,
        span: model_span(text.start(), text.end())?,
        projection: Some(projection),
        containers: Vec::new(),
    })
}

/// `line` without its `<!-- ... -->` runs.
fn without_html_comments(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find("<!--") {
        let Some(close) = rest[open + 4..].find("-->") else {
            break;
        };
        out.push_str(&rest[..open]);
        rest = &rest[open + 4 + close + 3..];
    }
    out.push_str(rest);
    out
}

/// The first and last line of each comment block of the masked text: a run of lines with
/// text once the HTML comments are removed. A blank line, a code line, an empty comment
/// line and a line that holds only directives end a run.
fn comment_blocks(lines: &Lines<'_>) -> Vec<(usize, usize)> {
    let mut blocks = Vec::new();
    let mut first = None;
    for (number, text) in lines.iter() {
        if without_html_comments(text).trim().is_empty() {
            blocks.extend(first.take().map(|f| (f, number - 1)));
        } else if first.is_none() {
            first = Some(number);
        }
    }
    blocks.extend(first.map(|f| (f, lines.len())));
    blocks
}

/// The lines of a comment block a directive on `annotation` covers: the block that starts on
/// its line, else the block that holds the next line with comment text.
fn targets(blocks: &[(usize, usize)], annotation: usize) -> Vec<usize> {
    blocks
        .iter()
        .find(|&&(first, last)| first == annotation || last > annotation)
        .map_or_else(Vec::new, |&(first, last)| (first..=last).collect())
}

/// The text of each line as its author wrote it, once the decoration is removed: the
/// delimiter and the one blank after it go, and any further indentation stays, as in 2.x
/// (`_comment_text` in the Python reference). A line without comment text is empty.
///
/// The extractor drops all indentation, so it is read back from the source: the blanks right
/// before the first byte of comment text on the line.
fn authored(source: &Lines<'_>, masked: &Lines<'_>) -> String {
    let mut out: Vec<String> = Vec::with_capacity(masked.len());
    for (number, shown) in masked.iter() {
        let Some(at) = shown.find(|c| c != ' ') else {
            out.push(String::new());
            continue;
        };
        let before = source.text(number).get(..at).unwrap_or("");
        let text = before.trim_end_matches([' ', '\t']);
        let indent = &before[text.len()..];
        // A delimiter stands before the blanks and takes one of them. A line that holds
        // comment text only (inside a block comment) keeps all of its indentation.
        let indent = if text.is_empty() {
            indent
        } else {
            indent.get(1..).unwrap_or("")
        };
        out.push(format!("{indent}{}", shown[at..].trim_end()));
    }
    out.join("\n")
}

/// The lines that hold a Markdown code block in the authored comment text: an example, not
/// a directive.
///
/// # Errors
///
/// Returns [`ParseError::Parser`] when the Markdown parser panicked and the panic was
/// contained: the file is then incomplete, not free of examples. Any other parse error
/// leaves the set empty.
fn quoted_lines(source: &Lines<'_>, masked: &Lines<'_>) -> Result<HashSet<usize>, ParseError> {
    quoted_lines_with(source, masked, parse_markdown)
}

/// [`quoted_lines`] over a parse function, so a test can force the contained panic.
fn quoted_lines_with(
    source: &Lines<'_>,
    masked: &Lines<'_>,
    parse: impl FnOnce(&str, Span) -> Result<Document, ParseError>,
) -> Result<HashSet<usize>, ParseError> {
    let text = authored(source, masked);
    let Ok(body) = Span::new(0, text.len()) else {
        return Ok(HashSet::new());
    };
    let document = match parse(&text, body) {
        Ok(document) => document,
        Err(ParseError::Parser) => return Err(ParseError::Parser),
        Err(_) => return Ok(HashSet::new()),
    };
    let at = Lines::new(&text);
    let mut quoted = HashSet::new();
    for block in &document.blocks {
        if matches!(block.kind, BlockKind::CodeBlock { .. }) {
            let last = block.span.end().saturating_sub(1).max(block.span.start());
            quoted.extend(at.line_of(block.span.start())..=at.line_of(last));
        }
    }
    Ok(quoted)
}

/// The directives written in comments, scoped to comment blocks. `masked` is the comment
/// text of `source`, as [`read`] returns it.
///
/// # Errors
///
/// Returns [`ParseError::Parser`] when the Markdown parser panicked on the comment text.
pub(crate) fn directives<'a>(
    source: &str,
    masked: &str,
    lookup: impl Fn(&str) -> Target<'a>,
) -> Result<Directives, ParseError> {
    let source = Lines::new(source);
    let lines = Lines::new(masked);
    let blocks = comment_blocks(&lines);
    let quoted = quoted_lines(&source, &lines)?;
    Ok(scan_lines(
        &lines,
        &quoted,
        &|number| targets(&blocks, number),
        lookup,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "// ```\n// example\n// ```\n";

    fn lines() -> (Lines<'static>, Lines<'static>) {
        (Lines::new(SOURCE), Lines::new(SOURCE))
    }

    #[test]
    fn a_contained_parser_panic_is_an_error_not_an_empty_set() {
        let (source, masked) = lines();
        let got = quoted_lines_with(&source, &masked, |_, _| Err(ParseError::Parser));
        assert!(matches!(got, Err(ParseError::Parser)), "{got:?}");
    }

    /// The text of each span that [`rust_held`] holds in `source`.
    fn rust_held_texts(source: &str) -> Vec<&str> {
        rust_held(source, Language::Rust)
            .unwrap_or_else(|e| panic!("{e}"))
            .iter()
            .map(|s| source.get(s.start()..s.end()).unwrap_or_default())
            .collect()
    }

    /// `rustdoc` joins the doc comments of one item, so a fence holds the lines after it
    /// over a blank doc line and a plain comment, and only those lines.
    #[test]
    fn a_rust_doc_test_runs_over_blank_lines_and_plain_comments() {
        let source = "/// Does it.\n///\n/// ```\n/// a();\n///\n// note\n/// b();\n/// ```\n/// Done.\nfn f() {}\n";
        assert_eq!(
            rust_held_texts(source),
            [" ```", " a();", "", " b();", " ```"]
        );
    }

    /// The shebang line and the doc comments of an item that a `doc` attribute also documents
    /// are held whole.
    #[test]
    fn a_rust_shebang_and_a_doc_attribute_item_are_held() {
        let source = "#!/bin/run x\n#[doc = \"```\"]\n/// a\nfn f() {}\n/// b\nfn g() {}\n";
        assert_eq!(rust_held_texts(source), ["#!/bin/run x", "/// a"]);
    }

    #[test]
    fn another_parse_error_leaves_the_set_empty() {
        let (source, masked) = lines();
        let got = quoted_lines_with(&source, &masked, |_, _| Err(ParseError::Budget));
        assert_eq!(got.ok(), Some(HashSet::new()));
    }
}
