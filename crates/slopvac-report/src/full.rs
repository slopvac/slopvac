//! The `full` format: the `pretty` layout with the source line of each finding quoted under a
//! caret.
//!
//! The document header, the checks that did not run, the gate reasons, the notices and the
//! totals line are the ones `pretty` prints. Each finding that has a place in the source text
//! becomes one `annotate-snippets` group: the severity word, the message and the rule ID,
//! the finding's location, and its line with a caret under the matched span. Every other
//! finding keeps its `pretty` row, with no snippet: one with no extent, one in a document that
//! has no source text, one in a binary host (its position counts in a segment, not in
//! the source text), one whose span does not fit the text, one whose line holds a character
//! that the library measures differently from a terminal, and, when the output is laid out,
//! one whose origin, source or caret line would be wider than the terminal. The title line is
//! wrapped to the width like a `pretty` message and never forces a fallback. Nothing in a group is cut.
//!
//! Sanitizing runs before the library gets any text. A sanitized line is longer than its
//! source (`\u{1b}` for an escape byte), so the caret range comes from the sanitized
//! pieces, never from the source offsets.

use std::ops::Range;

use annotate_snippets::{AnnotationKind, Group, Level, Origin, Renderer, Snippet};
use slopvac_model::{Document, Finding, Report, Severity, SourceIndex};
use slopvac_sanitize::{line, rewrapped};
use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};

use crate::pretty::{
    ALARM, CAUTION, DIM, HINT, Look, STRONG, finding_rows, render_by, severity_style,
};
use crate::text::severity_word;
use crate::{HumanStyle, Sources};

/// The width given to the renderer: wide enough to trim nothing that a person could read,
/// and small enough that its arithmetic cannot overflow. A group that is wider than a laid-out
/// terminal falls back instead of being trimmed.
const UNTRIMMED: usize = 1 << 20;

/// The bytes that one escape of [`rewrapped`] adds: `\u{3a}` for `:` and `\u{23}` for `#` are
/// five bytes longer than the character.
const ESCAPE_GROWTH: usize = 5;

pub(crate) fn render(report: &Report, style: HumanStyle, sources: &dyn Sources) -> String {
    let renderer = renderer(style.color());
    let out = render_by(report, style, &mut |out, doc, look| {
        let text = sources.text(doc.path.as_str());
        let index = text.map(SourceIndex::disk);
        // Findings with no snippet are laid out together, as one `pretty` table, until a
        // quoted finding or the end of the document.
        let mut bare: Vec<&Finding> = Vec::new();
        for finding in &doc.findings {
            let group = text
                .zip(index.as_ref())
                .and_then(|(text, index)| quote(text, index, finding))
                .map(|quote| snippet(&renderer, doc, finding, &quote))
                .filter(|group| !look.table || fits(group, look.width))
                .map(|group| format!("{}{group}", title(doc, finding, look)));
            match group {
                Some(group) => {
                    finding_rows(out, doc, bare.drain(..), look);
                    out.push_str(&group);
                    out.push_str("\n\n");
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
/// otherwise.
fn renderer(color: bool) -> Renderer {
    let base = if color {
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
    base.term_width(UNTRIMMED)
}

/// The title of a finding, `severity[rule]: message`, wrapped to the width like the message
/// of a `pretty` row. The library never sees it, so a long message cannot make a snippet fall
/// back. The severity word and rule ID are painted when colour is on.
fn title(_doc: &Document, f: &Finding, look: Look) -> String {
    let word = format!(
        "{}[{}]",
        severity_word(f.severity()),
        line(f.rule_id().as_str())
    );
    let text = format!("{word}: {}", line(f.message().as_str()));
    let mut laid = String::new();
    look.block(&mut laid, &look.fit(&text, 0), 0, None);
    match laid.strip_prefix(word.as_str()) {
        Some(rest) if look.color => {
            let style = severity_style(f.severity());
            format!("{style}{word}{style:#}{rest}")
        }
        _ => laid,
    }
}

/// Whether every line of `group` is at most `width` columns wide, colour sequences aside.
fn fits(group: &str, width: u16) -> bool {
    group
        .lines()
        .all(|row| plain(row).width() <= usize::from(width))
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
fn quote(text: &str, index: &SourceIndex<'_>, finding: &Finding) -> Option<Quote> {
    if finding.origin().is_some() {
        return None;
    }
    let span = finding.extent()?.span;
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
    measured_alike(&quote.line).then_some(quote)
}

/// Whether the library, which adds up the widths of single characters, and a terminal, which
/// draws a cluster as one glyph, give each part of `line` the same width. An emoji and its
/// skin-tone modifier add up to four columns and show as two.
///
/// A part is an ASCII character and the non-ASCII characters after it. No cluster runs across
/// an ASCII character in a line, so each part holds whole clusters.
fn measured_alike(line: &str) -> bool {
    let mut rest = line;
    while !rest.is_empty() {
        let next = rest
            .char_indices()
            .skip(1)
            .find(|(_, c)| c.is_ascii())
            .map_or(rest.len(), |(at, _)| at);
        let (part, tail) = rest.split_at(next);
        let sum: usize = part.chars().map(|c| c.width().unwrap_or(0)).sum();
        if sum != part.width() {
            return false;
        }
        rest = tail;
    }
    true
}

/// The three parts of a line, `before` the span, the span and `after` it, sanitized one by
/// one and joined, with the caret range counted in the sanitized text.
///
/// [`line()`] changes the length of what it sees, and it guards a `::` at the start of its
/// input and every `##[`. A guard can meet text that the split put into two parts, so the
/// joined line gets [`rewrapped`], which adds the escapes that the parts could not see, and
/// each boundary moves by the escapes that sit before it.
fn sanitized(before: &str, span: &str, after: &str) -> Quote {
    let before = line(before);
    let span = line(span);
    let joined = format!("{before}{span}{}", line(after));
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

/// One finding as a group.
fn snippet(renderer: &Renderer, doc: &Document, f: &Finding, quote: &Quote) -> String {
    let level = match f.severity() {
        Severity::Error => Level::ERROR,
        Severity::Warning => Level::WARNING,
        Severity::Suggestion => Level::INFO,
    }
    .with_name(severity_word(f.severity()));
    let path = line(doc.path.as_str());
    let head = Group::with_level(level.clone()).element(
        Origin::path(path)
            .line(f.start().line())
            .char_column(f.start().column()),
    );
    let body = Group::with_level(level).element(
        Snippet::source(quote.line.as_str())
            .line_start(f.start().line())
            .fold(false)
            .annotation(AnnotationKind::Primary.span(quote.caret.clone())),
    );
    single_gutter(renderer.render(&[head, body]).trim_end())
}

/// `row` without its colour sequences.
fn plain(row: &str) -> String {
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
    plain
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
        let gutter = plain(row).trim() == "|";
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
