//! Spans a fix must not touch because they decide where a link goes.
//!
//! A substitution in a link destination, a reference definition, the label of a resolved
//! reference or an HTML attribute changes what the link points to, so [`destinations`]
//! collects those spans from the parser's own events. Bare URLs, `www.` hosts and email
//! addresses are not links to `CommonMark`, so a text scan adds them. The result applies to
//! rules of every scope, including `raw`, which read the source text.
//!
//! Link text stays fixable: the `delta` in `[delta](https://example.com)` is prose.

use std::ops::Range;

use pulldown_cmark::{BrokenLink, CowStr, Event, LinkType, Options, Parser, Tag, TagEnd};
use slopvac_model::Span;

const OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_HEADING_ATTRIBUTES);

/// Run `f` with a lookup that tells whether a reference label is defined in any of `texts`.
/// The lookup matches labels as `CommonMark` does, with Unicode case folding (so `ß` finds
/// `SS`), because the labels are read back by the parser itself.
pub(crate) fn with_definitions<R>(texts: &[&str], f: impl FnOnce(&dyn Fn(&str) -> bool) -> R) -> R {
    // Each label, once normalized, as a definition of its own.
    let mut joined = String::new();
    for text in texts {
        let mut parser = Parser::new_ext(text, OPTIONS);
        parser.by_ref().for_each(drop);
        for (label, _) in parser.reference_definitions().iter() {
            joined.push('[');
            joined.push_str(label);
            joined.push_str("]: x\n\n");
        }
    }
    let mut parser = Parser::new_ext(&joined, OPTIONS);
    parser.by_ref().for_each(drop);
    let defs = parser.reference_definitions();
    f(&|label| defs.get(label).is_some())
}

/// The protected spans in `source`, reading from `body_start` (the front matter, if any,
/// ends there).
pub(crate) fn destinations(source: &str, body_start: usize) -> Vec<Span> {
    destinations_with(source, body_start, &|_| false)
}

/// [`destinations`], where a reference to a label that `elsewhere` knows counts as resolved
/// although its definition is not in `source`: the definition sits in another text, such as
/// another comment of the same file.
pub(crate) fn destinations_with(
    source: &str,
    body_start: usize,
    elsewhere: &dyn Fn(&str) -> bool,
) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut push = |range: Range<usize>| {
        if let Ok(span) = Span::new(range.start, range.end) {
            spans.push(span);
        }
    };
    let body = &source[body_start..];
    let resolve = |link: BrokenLink<'_>| {
        elsewhere(&link.reference).then(|| (CowStr::from(""), CowStr::from("")))
    };
    let mut events =
        Parser::new_with_broken_link_callback(body, OPTIONS, Some(resolve)).into_offset_iter();
    // Open links: where the last child ends, so the rest of the node is the target part.
    let mut open: Vec<(LinkType, usize)> = Vec::new();
    // The lines of the HTML block being read, in body bytes.
    let mut block: Option<Vec<Range<usize>>> = None;
    for (event, range) in events.by_ref() {
        let shift = |r: &Range<usize>| r.start + body_start..r.end + body_start;
        match &event {
            Event::Start(Tag::Link { link_type, .. } | Tag::Image { link_type, .. }) => {
                open.push((*link_type, range.start));
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                if let Some((link_type, text_end)) = open.pop() {
                    let whole = range.clone();
                    let target = text_end..whole.end;
                    match link_type {
                        // An address is all target.
                        // `[text]` and `[text][]` are named by the label, which is the text,
                        // also when the definition sits in another text.
                        LinkType::Autolink
                        | LinkType::Email
                        | LinkType::Collapsed
                        | LinkType::CollapsedUnknown
                        | LinkType::Shortcut
                        | LinkType::ShortcutUnknown => push(shift(&whole)),
                        _ => push(shift(&target)),
                    }
                }
            }
            Event::Start(Tag::HtmlBlock)
            | Event::End(TagEnd::HtmlBlock)
            | Event::Html(_)
            | Event::InlineHtml(_) => {
                html_event(&event, &range, (body, body_start), &mut block, &mut push);
            }
            _ => {}
        }
        if let Some(top) = open.last_mut()
            && !matches!(event, Event::Start(Tag::Link { .. } | Tag::Image { .. }))
        {
            top.1 = top.1.max(range.end);
        }
    }
    for (_, def) in events.reference_definitions().iter() {
        push(def.span.start + body_start..def.span.end + body_start);
    }
    for run in runs(source) {
        for (from, to) in addresses(&source[run.clone()]) {
            push(run.start + from..run.start + to);
        }
    }
    spans
}

/// Push the protected spans of one HTML event at `range` of `body`, which starts at `base` in
/// the source. `block` holds the lines of the HTML block being read.
fn html_event(
    event: &Event<'_>,
    range: &Range<usize>,
    (body, base): (&str, usize),
    block: &mut Option<Vec<Range<usize>>>,
    push: &mut impl FnMut(Range<usize>),
) {
    match event {
        Event::Start(Tag::HtmlBlock) => *block = Some(Vec::new()),
        Event::End(TagEnd::HtmlBlock) => {
            for comment in block_comments(body, &block.take().unwrap_or_default()) {
                push(comment.start + base..comment.end + base);
            }
        }
        Event::Html(_) => {
            html_tags(push, body, range, base);
            add_line(block.get_or_insert_with(Vec::new), body, range.clone());
        }
        // The parser reads an inline comment whole, `<!-->` included.
        Event::InlineHtml(html) if html.starts_with("<!--") => {
            push(range.start + base..range.end + base);
        }
        Event::InlineHtml(_) => html_tags(push, body, range, base),
        _ => {}
    }
}

/// Push the tags of the HTML at `range` of `body`.
fn html_tags(push: &mut impl FnMut(Range<usize>), body: &str, range: &Range<usize>, base: usize) {
    for tag in tags(&body[range.clone()]) {
        push(range.start + tag.start + base..range.start + tag.end + base);
    }
}

/// Add the line of an HTML block at `range` of `body` to `lines`, joined to the line before
/// when it follows it. The parser reports the `\n` of a CRLF as its own event, without the
/// `\r` before it, so a line that starts at that `\n` starts at the `\r`.
fn add_line(lines: &mut Vec<Range<usize>>, body: &str, mut range: Range<usize>) {
    if range.start > 0 && body[range.start - 1..].starts_with("\r\n") {
        range.start -= 1;
    }
    match lines.last_mut() {
        Some(last) if last.end >= range.start => last.end = last.end.max(range.end),
        _ => lines.push(range),
    }
}

/// The comments in the HTML block whose lines are `lines` of `body`, in body bytes. The
/// HTML tokenizer reads the lines as one stream, so a comment may run over many of them; a
/// comment across a container prefix covers that prefix too. When the tokenizer gives up,
/// the whole block counts as comment, so the caller protects more, never less.
fn block_comments(body: &str, lines: &[Range<usize>]) -> Vec<Range<usize>> {
    let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
        return Vec::new();
    };
    let joined: String = lines.iter().map(|line| &body[line.clone()]).collect();
    let Ok(comments) = slopvac_parse::html_comments(&joined) else {
        return std::iter::once(first.start..last.end).collect();
    };
    // Each line's start in the joined stream, to map a stream offset back to `body`.
    let mut starts = Vec::with_capacity(lines.len());
    let mut at = 0;
    for line in lines {
        starts.push(at);
        at += line.len();
    }
    let to_body = |offset: usize, end: bool| {
        let i = if end {
            starts.partition_point(|&s| s < offset)
        } else {
            starts.partition_point(|&s| s <= offset)
        }
        .saturating_sub(1);
        lines[i].start + (offset - starts[i])
    };
    comments
        .into_iter()
        .filter(|c| c.start < c.end)
        .map(|c| to_body(c.start, false)..to_body(c.end, true))
        .collect()
}

/// Maximal runs of non-space text.
fn runs(source: &str) -> Vec<Range<usize>> {
    let mut runs = Vec::new();
    let mut start = None;
    for (at, c) in source
        .char_indices()
        .chain(std::iter::once((source.len(), ' ')))
    {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(at),
            (true, Some(from)) => {
                runs.push(from..at);
                start = None;
            }
            _ => {}
        }
    }
    runs
}

/// Byte ranges of the tags in `html`, from `<` to the closing `>` with quoted values
/// skipped over, so an attribute value is inside the range. Comments are the caller's: a
/// `>` in one ends the range here.
fn tags(html: &str) -> Vec<Range<usize>> {
    let bytes = html.as_bytes();
    let mut found = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let opens = bytes[i] == b'<'
            && bytes
                .get(i + 1)
                .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'/' || *b == b'!');
        if !opens {
            i += 1;
            continue;
        }
        let mut quote = None;
        let mut j = i + 1;
        while j < bytes.len() {
            match (quote, bytes[j]) {
                (None, b'>') => break,
                (None, q @ (b'"' | b'\'')) => quote = Some(q),
                (Some(q), b) if b == q => quote = None,
                _ => {}
            }
            j += 1;
        }
        let end = (j + 1).min(bytes.len());
        found.push(i..end);
        i = end;
    }
    found
}

/// Byte ranges in one run of non-space text that are an address: a URL from its scheme to
/// the end of the run, a `www.` host from its start to the end of the run, an email
/// address, or an angle-bracket autolink such as `<tel:123>`.
fn addresses(run: &str) -> Vec<(usize, usize)> {
    const STOP: &[char] = &['[', ']', '(', ')', '<', '>', '"', '\'', ',', ';'];
    let mut found = Vec::new();
    for (at, _) in run.match_indices("://") {
        let scheme = run[..at]
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || "+.-".contains(c)))
            .map_or(0, |i| i + 1);
        found.push((scheme, run.len()));
    }
    for (at, _) in run.match_indices("www.") {
        if run[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric())
        {
            found.push((at, run.len()));
        }
    }
    for (at, _) in run.match_indices('@') {
        let start = run[..at].rfind(STOP).map_or(0, |i| i + 1);
        let end = run[at..].find(STOP).map_or(run.len(), |i| at + i);
        found.push((start, end));
    }
    for (at, _) in run.match_indices('<') {
        let rest = &run[at + 1..];
        let scheme = rest.find(':').filter(|&i| {
            i > 1
                && rest[..i].starts_with(|c: char| c.is_ascii_alphabetic())
                && rest[..i]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
        });
        if let (Some(_), Some(close)) = (scheme, rest.find('>')) {
            found.push((at, at + 1 + close + 1));
        }
    }
    found
}
