//! The `full` format: the `pretty` layout with the source line of each finding quoted under a
//! caret.
//!
//! The document header, the checks that did not run, the gate reasons, the notices and the
//! totals line are the ones `pretty` prints. Each finding that has a place in the source text
//! becomes one `annotate-snippets` group: the severity word, the message and the rule ID,
//! the finding's location, and its line with a caret under the matched span. Every other
//! finding keeps its `pretty` row, with no snippet: one with no extent, one in a document that
//! has no source text, one in a binary host (its position counts in a segment, not in
//! the source text) and one whose span does not fit the text.
//!
//! Sanitizing runs before the library gets any text. A sanitized line is longer than its
//! source (`\u{1b}` for an escape byte), so the caret range comes from the sanitized
//! pieces, never from the source offsets.

use std::ops::Range;

use annotate_snippets::{AnnotationKind, Group, Level, Origin, Renderer, Snippet};
use slopvac_model::{Document, Finding, Report, Severity, SourceIndex};
use slopvac_sanitize::{line, rewrapped};
use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};

use crate::pretty::{ALARM, CAUTION, DIM, HINT, Look, STRONG, finding_rows, render_by};
use crate::text::severity_word;
use crate::{HumanStyle, Sources};

/// The width given to the renderer when the output is not laid out: wide enough to trim
/// nothing that a person could read, and small enough that its arithmetic cannot overflow.
const UNTRIMMED: usize = 1 << 20;

/// The bytes that one escape of [`rewrapped`] adds: `\u{3a}` for `:` and `\u{23}` for `#` are
/// five bytes longer than the character.
const ESCAPE_GROWTH: usize = 5;

pub(crate) fn render(report: &Report, style: HumanStyle, sources: &dyn Sources) -> String {
    let renderer = renderer(Look::new(style));
    let out = render_by(report, style, &mut |out, doc, look| {
        let text = sources.text(doc.path.as_str());
        let index = text.map(SourceIndex::disk);
        // Findings with no snippet are laid out together, as one `pretty` table, until a
        // quoted finding or the end of the document.
        let mut bare: Vec<&Finding> = Vec::new();
        for finding in &doc.findings {
            let quoted = text
                .zip(index.as_ref())
                .and_then(|(text, index)| quote(text, index, finding, look));
            match quoted {
                Some(quote) => {
                    finding_rows(out, doc, bare.drain(..), look);
                    snippet(out, &renderer, doc, finding, &quote);
                }
                None => bare.push(finding),
            }
        }
        finding_rows(out, doc, bare.drain(..), look);
    });
    // The library can start a line with text from the middle of a value, so the whole output
    // is guarded once more. It changes nothing else.
    rewrapped(&out)
}

/// The renderer for a run: styled with the roles of `pretty` when colour is on, and plain
/// otherwise, and trimmed to the width only when the output is laid out.
fn renderer(look: Look) -> Renderer {
    let base = if look.color {
        Renderer::styled()
            .error(ALARM)
            .warning(CAUTION)
            .info(HINT)
            .line_num(DIM)
            .context(DIM)
            .emphasis(STRONG)
    } else {
        Renderer::plain()
    };
    base.term_width(if look.table {
        usize::from(look.width)
    } else {
        UNTRIMMED
    })
}

/// One finding's line of source, sanitized, and the caret range in it.
#[derive(Debug, PartialEq, Eq)]
struct Quote {
    /// The sanitized line.
    line: String,
    /// The bytes of `line` under the caret.
    caret: Range<usize>,
}

/// The line of `text` that holds the start of `finding`'s span, as a [`Quote`]. `None` when
/// the finding has none to give.
fn quote(text: &str, index: &SourceIndex<'_>, finding: &Finding, look: Look) -> Option<Quote> {
    if finding.origin.is_some() {
        return None;
    }
    let span = finding.extent.as_ref()?.span;
    index.check_span(span).ok()?;
    let breaks = |c: char| c == '\n' || c == '\r';
    let start = span.start();
    // A byte order mark is not part of line 1.
    let begin = text[..start].rfind(breaks).map_or(0, |at| at + 1);
    let begin = if begin == 0 && text.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8().min(start)
    } else {
        begin
    };
    let end = text[start..]
        .find(breaks)
        .map_or(text.len(), |at| start + at);
    // A span that runs on to later lines is underlined to the end of the first.
    let span_end = span.end().min(end);
    let quote = sanitized(
        &text[begin..start],
        &text[start..span_end],
        &text[span_end..end],
    );
    Some(if look.table {
        clipped(&quote, look.width, finding.start.line())
    } else {
        quote
    })
}

/// Columns that the library spends on a line besides its text, past the line number: the
/// gutter bar and its spaces, and an ellipsis on each side of a trimmed line.
const FRAME: usize = 3 + 2 * 3;

/// `quote`, when its span is wider than the room that a line of `width` columns has, with the
/// span cut to that room and nothing after it. The start of the span stays in view, and the
/// library, which keeps a span whole however wide it is, has nothing to overflow with.
fn clipped(quote: &Quote, width: u16, line_number: usize) -> Quote {
    let digits = line_number.to_string().len();
    let room = usize::from(width).saturating_sub(digits + FRAME).max(1);
    if quote.line[quote.caret.clone()].width() <= room {
        return Quote {
            line: quote.line.clone(),
            caret: quote.caret.clone(),
        };
    }
    let mut kept = 0;
    let mut end = quote.caret.start;
    for c in quote.line[quote.caret.start..quote.caret.end].chars() {
        kept += c.width().unwrap_or(0);
        if kept > room {
            break;
        }
        end += c.len_utf8();
    }
    // A span of only wide characters can leave nothing; the caret keeps one character.
    if end == quote.caret.start
        && let Some(c) = quote.line[quote.caret.start..].chars().next()
    {
        end += c.len_utf8();
    }
    Quote {
        line: quote.line[..end].to_owned(),
        caret: quote.caret.start..end,
    }
}

/// `text` where each character's own width, added up, is the width of the whole string.
///
/// The library places a caret by adding up the widths of single characters, and a terminal
/// draws a cluster as one glyph: an emoji and its skin-tone modifier add up to four columns
/// and show as two. A character that would make the sum run past the width of the string is
/// left out, so the sum and the display agree. Only a window of the last kept characters is
/// measured, which keeps the work linear.
fn agreed(text: &str) -> String {
    const WINDOW: usize = 16;
    if text.is_ascii() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut tail: Vec<char> = Vec::with_capacity(WINDOW + 1);
    for c in text.chars() {
        let sum: usize = tail.iter().map(|t| t.width().unwrap_or(0)).sum();
        tail.push(c);
        let after: String = tail.iter().collect();
        if after.width() == sum + c.width().unwrap_or(0) {
            out.push(c);
        } else {
            tail.pop();
            continue;
        }
        if tail.len() > WINDOW {
            tail.remove(0);
        }
    }
    out
}

/// The three parts of a line, `before` the span, the span and `after` it, sanitized one by
/// one and joined, with the caret range counted in the sanitized text.
///
/// [`line()`] changes the length of what it sees, and it guards a `::` at the start of its
/// input and every `##[`. A guard can meet text that the split put into two parts, so the
/// joined line gets [`rewrapped`], which adds the escapes that the parts could not see, and
/// each boundary moves by the escapes that sit before it.
fn sanitized(before: &str, span: &str, after: &str) -> Quote {
    let before = agreed(&line(before));
    let span = agreed(&line(span));
    let joined = format!("{before}{span}{}", agreed(&line(after)));
    let start = before.len();
    let end = start + span.len();
    let moved = |at: usize| at + ESCAPE_GROWTH * guards_before(&joined, at);
    let caret = moved(start)..moved(end);
    Quote {
        line: rewrapped(&joined),
        caret,
    }
}

/// How many escapes [`rewrapped`] puts before byte `at` of `joined`, which holds no newline: one
/// for a `::` at its start (after whitespace), and one for each `##[` that starts before `at`.
fn guards_before(joined: &str, at: usize) -> usize {
    let lead = joined.len() - joined.trim_start_matches(char::is_whitespace).len();
    let command = usize::from(joined[lead..].starts_with("::") && at > lead);
    command + joined.match_indices("##[").filter(|(i, _)| *i < at).count()
}

/// One finding as a group, written to `out` with a blank line after it.
fn snippet(out: &mut String, renderer: &Renderer, doc: &Document, f: &Finding, quote: &Quote) {
    let level = match f.severity {
        Severity::Error => Level::ERROR,
        Severity::Warning => Level::WARNING,
        Severity::Suggestion => Level::INFO,
    }
    .with_name(severity_word(f.severity));
    let message = line(f.message.as_str());
    let rule = line(f.rule_id.as_str());
    let path = line(doc.path.as_str());
    let head = level.clone().primary_title(message).id(rule).element(
        Origin::path(path)
            .line(f.start.line())
            .char_column(f.start.column()),
    );
    let body = Group::with_level(level).element(
        Snippet::source(quote.line.as_str())
            .line_start(f.start.line())
            .fold(false)
            .annotation(AnnotationKind::Primary.span(quote.caret.clone())),
    );
    out.push_str(&single_gutter(renderer.render(&[head, body]).trim_end()));
    out.push_str("\n\n");
}

/// Whether `row` is a gutter line and nothing else, ignoring colour sequences.
fn bare_gutter(row: &str) -> bool {
    let mut plain = String::new();
    let mut chars = row.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for e in chars.by_ref() {
                if e == 'm' {
                    break;
                }
            }
        } else {
            plain.push(c);
        }
    }
    plain.trim() == "|"
}

/// `rendered` with a bare gutter line (`  |`) that follows another one dropped.
///
/// A location group followed by a source group makes the library close the first with a gutter
/// line and open the second with another. The location is a group of its own because the
/// library counts the column of a snippet's own path in the sanitized line, not in the source.
fn single_gutter(rendered: &str) -> String {
    let mut out = String::with_capacity(rendered.len());
    let mut after_gutter = false;
    for row in rendered.lines() {
        let gutter = bare_gutter(row);
        if gutter && after_gutter {
            continue;
        }
        after_gutter = gutter;
        out.push_str(row);
        out.push('\n');
    }
    out.truncate(out.trim_end().len());
    out
}
