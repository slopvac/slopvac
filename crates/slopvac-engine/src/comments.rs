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
    for fragment in &fragments {
        for token in fragment.projection().tokens() {
            if token.kind == CommentToken::Identity {
                blank(&mut masked, kept, token.src.start());
                kept = token.src.end();
                let start = token.src.start();
                let mut last = 0;
                for run in html_runs(&token.text)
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
        parsed.blocks.push(block(fragment)?);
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
    Ok(CommentText {
        parsed,
        masked,
        lexical,
        text,
    })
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

/// The comments of `source` that a fix must leave alone because the toolchain of `language`
/// reads them, as source ranges that include the delimiters. Only Go has such comments:
///
/// - a comment with a line that starts with a toolchain directive: `//go:`, `//line`,
///   `/*line`, `//export`, `//extern` or `// +build`;
/// - the cgo preamble: the comments right before an `import "C"`, or before the import
///   group that holds `"C"`, which the C compiler reads. Comments elsewhere in the file stay
///   fixable;
/// - a line of a code block in a doc comment, which `go doc` shows as code: only that line.
///
/// # Errors
/// Returns [`EngineError::Comments`] when a limit is hit.
pub(crate) fn held(source: &str, language: Language) -> Result<Vec<Span>, EngineError> {
    if language != Language::Go {
        return Ok(Vec::new());
    }
    let shapes = shapes(source, language)?;
    let preamble = cgo_preamble(source, &shapes);
    let mut held = Vec::new();
    for (shape, preamble) in shapes.iter().zip(preamble) {
        let text = source.get(shape.span.clone()).unwrap_or_default();
        if preamble || text.lines().any(go_directive) {
            held.push(model_span(shape.span.start, shape.span.end)?);
            continue;
        }
        let mut at = shape.span.start;
        for line in text.split_inclusive('\n') {
            if go_code_line(line) {
                held.push(model_span(at, at + line.len())?);
            }
            at += line.len();
        }
    }
    Ok(held)
}

/// Whether a line of a Go comment is a line of a code block in a doc comment, as `go doc`
/// reads it: a `//` line whose text is indented by a tab or by more than one space, or a line
/// inside a block comment that starts with a tab or two spaces.
fn go_code_line(line: &str) -> bool {
    let indented = |rest: &str| rest.starts_with('\t') || rest.starts_with("  ");
    match line.trim_start().strip_prefix("//") {
        Some(rest) => indented(rest),
        None => !line.starts_with("/*") && indented(line),
    }
}

/// Which of the comments `shapes` of a Go file are its cgo preamble: the comment group whose
/// last comment ends on the line right above a line of [`cgo_anchors`]. A group is a run of
/// comments with only whitespace and at most one line break between each two.
fn cgo_preamble(source: &str, shapes: &[Shape]) -> Vec<bool> {
    let anchors = cgo_anchors(source);
    let mut preamble = vec![false; shapes.len()];
    if anchors.is_empty() {
        return preamble;
    }
    let breaks: Vec<usize> = source.match_indices('\n').map(|(at, _)| at).collect();
    let line_of = |at: usize| breaks.partition_point(|b| *b < at);
    let joined = |previous: &Shape, next: &Shape| {
        source
            .get(previous.span.end..next.span.start)
            .is_some_and(|b| b.trim().is_empty() && b.matches('\n').count() <= 1)
    };
    for (at, shape) in shapes.iter().enumerate() {
        let last = line_of(shape.span.end.saturating_sub(1).max(shape.span.start));
        if !anchors.contains(&(last + 1)) && !anchors.contains(&last) {
            continue;
        }
        let mut first = at;
        while first > 0 && joined(&shapes[first - 1], &shapes[first]) {
            first -= 1;
        }
        preamble[first..=at].iter_mut().for_each(|p| *p = true);
    }
    preamble
}

/// The zero-based lines of a Go file that a cgo preamble sits above or on: each `import` line
/// that holds `"C"`, each line whose first token is a `"C"` spec, and the `import` line
/// before such a spec. Block comments before the first token are skipped. A string or
/// comment that reads the same counts too, which only holds back more comments.
fn cgo_anchors(source: &str) -> Vec<usize> {
    let lines: Vec<&str> = source.lines().collect();
    let mut anchors = Vec::new();
    for (at, line) in lines.iter().enumerate() {
        if !line.contains("\"C\"") {
            continue;
        }
        let head = past_block_comments(line);
        if head.starts_with("import") {
            anchors.push(at);
            continue;
        }
        if !head.starts_with("\"C\"") {
            continue;
        }
        anchors.push(at);
        if let Some(open) = lines[..at]
            .iter()
            .rposition(|l| l.trim_start().starts_with("import"))
        {
            anchors.push(open);
        }
    }
    anchors
}

/// `text` without the block comments, `(` and whitespace at its start.
fn past_block_comments(mut text: &str) -> &str {
    loop {
        text = text.trim_start().trim_start_matches('(').trim_start();
        match text
            .strip_prefix("/*")
            .and_then(|rest| rest.split_once("*/"))
        {
            Some((_, rest)) => text = rest,
            None => return text,
        }
    }
}

/// Whether a line of a Go comment starts with a directive that the toolchain reads.
fn go_directive(line: &str) -> bool {
    let line = line.trim_start();
    [
        "//go:",
        "//line ",
        "/*line ",
        "//export ",
        "//extern ",
        "// +build",
    ]
    .iter()
    .any(|prefix| line.starts_with(prefix))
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

/// A fragment as a paragraph. Its tokens keep their source ranges, so a match maps back to
/// the exact bytes; the delimiters of the comment are gaps between the tokens.
fn block(fragment: &Fragment) -> Result<Block, EngineError> {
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
                for run in html_runs(&token.text) {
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

    #[test]
    fn another_parse_error_leaves_the_set_empty() {
        let (source, masked) = lines();
        let got = quoted_lines_with(&source, &masked, |_, _| Err(ParseError::Budget));
        assert_eq!(got.ok(), Some(HashSet::new()));
    }
}
