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
/// may read them differently from the comment reader, as source ranges that include the
/// delimiters:
///
/// - Java: every comment of a file with a `\u` escape. The compiler decodes the escapes
///   before it lexes, so `\u000a` ends a line comment and `\u0022` opens a string, and what
///   the reader takes for comment text may be code.
/// - C and C++: a comment that touches a backslash-newline splice, which joins lines before
///   the compiler finds the comment ends: the comment, and the line of its last byte.
/// - Go: a `//go:`, `//line`, `//export`, `//extern` or `// +build` directive, which the
///   toolchain reads, and every comment of a file that imports `"C"`, because the comment
///   before that import is the cgo preamble, which the C compiler reads.
///
/// # Errors
/// Returns [`EngineError::Comments`] when a limit is hit.
pub(crate) fn held(source: &str, language: Language) -> Result<Vec<Span>, EngineError> {
    let guard = match language {
        Language::Java => has_unicode_escape(source),
        Language::Go => imports_c(source),
        _ => false,
    };
    let whole = guard && matches!(language, Language::Java | Language::Go);
    if !whole && !matches!(language, Language::C | Language::Cpp | Language::Go) {
        return Ok(Vec::new());
    }
    let mut held = Vec::new();
    for shape in shapes(source, language)? {
        let Some(text) = source.get(shape.span.clone()) else {
            continue;
        };
        let touched = match language {
            Language::C | Language::Cpp => {
                let rest = source.get(shape.span.end..).unwrap_or_default();
                let to = rest.find(['\n', '\r']).unwrap_or(rest.len());
                has_splice(text) || rest.get(..to).is_some_and(|line| line.ends_with('\\'))
            }
            Language::Go => go_directive(text),
            _ => false,
        };
        if whole || touched {
            held.push(model_span(shape.span.start, shape.span.end)?);
        }
    }
    Ok(held)
}

/// Whether `text` has a backslash right before a line end.
fn has_splice(text: &str) -> bool {
    text.contains("\\\n") || text.contains("\\\r")
}

/// Whether `source` has a Java unicode escape: a `\u` that follows an odd number of
/// backslashes, as `\\u` is a backslash and a `u`.
fn has_unicode_escape(source: &str) -> bool {
    let mut slashes = 0_usize;
    for byte in source.bytes() {
        match byte {
            b'\\' => slashes += 1,
            b'u' if slashes % 2 == 1 => return true,
            _ => slashes = 0,
        }
    }
    false
}

/// Whether a Go file has an `import "C"` declaration, alone or as a member of an import group.
fn imports_c(source: &str) -> bool {
    source.lines().any(|line| {
        let line = line.trim();
        line.starts_with("\"C\"") || line.starts_with("import \"C\"")
    })
}

/// Whether a Go comment is a directive that the toolchain reads: `//go:`, `//line`,
/// `//export`, `//extern`, `/*line` or a `// +build` constraint.
fn go_directive(text: &str) -> bool {
    [
        "//go:",
        "//line ",
        "//export ",
        "//extern ",
        "/*line ",
        "// +build",
    ]
    .iter()
    .any(|prefix| text.starts_with(prefix))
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

    #[rstest::rstest]
    #[case::java_escape(Language::Java, "class A {\n  // note \\u000a int x;\n}\n", true)]
    #[case::java_escaped_backslash(
        Language::Java,
        "class A {\n  String s = \"\\\\u\"; // a\n}\n",
        false
    )]
    #[case::c_splice(Language::C, "// a \\\nint x;\n", true)]
    #[case::c_splice_in_a_block_end(Language::C, "/* a *\\\n/ int x; /* y */\n", true)]
    #[case::c_splice_in_code(Language::C, "#define X \\\n  1\n// a\n", false)]
    #[case::go_directive(Language::Go, "package p\n\n//go:embed a.txt\nvar f string\n", true)]
    #[case::go_cgo_preamble(Language::Go, "package p\n\n// int f(void);\nimport \"C\"\n", true)]
    #[case::go_comment(Language::Go, "package p\n\n// a\nvar f string\n", false)]
    #[case::rust(Language::Rust, "// a\nfn f() {}\n", false)]
    fn held_names_the_comments_the_toolchain_reads_differently(
        #[case] language: Language,
        #[case] source: &str,
        #[case] held_back: bool,
    ) {
        let held = held(source, language).unwrap();
        assert_eq!(!held.is_empty(), held_back, "{held:?}");
    }
}
