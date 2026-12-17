//! Standalone marker lines in Markdown, outside code.

use std::borrow::Cow;
use std::ops::Range;

use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use slopvac_model::Span;

use crate::counters::count_marker;
use crate::fence::split_fences;

/// A line that holds only a marker, found outside every code block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarkerLine<'m> {
    /// The marker the line holds, as passed to [`marker_lines`].
    pub marker: &'m str,
    /// Byte offset of the line start, after a leading byte-order mark.
    pub start: usize,
    /// Byte offset just past the line terminator.
    pub end: usize,
}

/// How [`marker_lines`] treats the first line of an indented code block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndentedCode {
    /// Every line of an indented block is code. Migrate uses this.
    Skip,
    /// The first line of an indented block still counts, as `slopvac setup` has always
    /// counted it, so an indented example marker before a real pair makes setup refuse
    /// rather than write. The block's range starts after its indent, so the line start
    /// lies before it.
    CountFirstLine,
}

/// Lines of `text` that consist of one of `markers` and nothing else (surrounding
/// whitespace and a leading byte-order mark aside), in source order.
///
/// Lines inside fenced or indented code blocks are skipped: they show a marker as an
/// example. So are lines inside a Markdown fence that sits in a raw HTML block, which
/// the `CommonMark` parser reads as HTML; [`split_fences`] finds those, as the engine does.
/// A line-based tracker adds the fences that `CommonMark` ends early: a fence opened inside
/// an HTML block stays open across a blank line (which ends that block) until its
/// matching close. A line is code when any of the three says so; a line inside parsed code never opens or closes the tracker. A terminator is `\n`, `\r\n` or a lone `\r`. Code blocks come from the `CommonMark`
/// parser, so every caller agrees on what counts as code. `indented` says how an
/// indented block's first line counts.
#[must_use]
pub fn marker_lines<'m>(
    text: &str,
    markers: &[&'m str],
    indented: IndentedCode,
) -> Vec<MarkerLine<'m>> {
    let mut found = Vec::new();
    for (span, code) in classified_lines(text, indented) {
        if code {
            continue;
        }
        let Some(line) = text.get(span.clone()) else {
            continue;
        };
        let value = line.trim().trim_start_matches('\u{feff}');
        if let Some(marker) = markers.iter().find(|m| **m == value) {
            let bom = if line.starts_with('\u{feff}') {
                '\u{feff}'.len_utf8()
            } else {
                0
            };
            found.push(MarkerLine {
                marker,
                start: span.start + bom,
                end: span.end,
            });
        }
    }
    found
}

/// Byte ranges of the code in `text`, ascending, by the rules of [`marker_lines`] with
/// every line of an indented block counted: parsed code blocks (container-aware, so a
/// fence indented inside a list item is code), fences inside raw HTML blocks and the
/// lines that the line-based fence tracker covers. A terminator is `\n`, `\r\n` or a
/// lone `\r`. Ranges may overlap.
#[must_use]
pub fn code_ranges(text: &str) -> Vec<Range<usize>> {
    let (mut code, _) = code_ranges_split(text);
    code.extend(
        classified_lines(text, IndentedCode::Skip)
            .into_iter()
            .filter_map(|(span, is_code)| is_code.then_some(span)),
    );
    code.sort_by_key(|c| (c.start, c.end));
    code
}

/// Every line of `text` with whether it is code.
fn classified_lines(text: &str, indented: IndentedCode) -> Vec<(Range<usize>, bool)> {
    let (code, parsed) = code_ranges_split(text);
    let mut cursor = 0;
    let mut parsed_cursor = 0;
    let mut lines = Vec::new();
    let mut fence = None;
    for span in line_spans(text) {
        count_marker(1);
        // Code block ranges and line starts both ascend, so one pass suffices.
        while code.get(cursor).is_some_and(|c| {
            count_marker(1);
            c.end <= span.start
        }) {
            cursor += 1;
        }
        // An indented block's range starts after its indent, so `<` tests overlap.
        let inside = code.get(cursor).is_some_and(|c| match indented {
            IndentedCode::Skip => c.start < span.end,
            IndentedCode::CountFirstLine => c.start <= span.start,
        });
        // Parsed code never opens or closes the tracker: it only covers fences that
        // `CommonMark` reads as HTML-block text. `split_fences` ranges do not gate it.
        while parsed
            .get(parsed_cursor)
            .is_some_and(|c| c.end <= span.start)
        {
            parsed_cursor += 1;
        }
        let in_parsed = parsed.get(parsed_cursor).is_some_and(|c| match indented {
            IndentedCode::Skip => c.start < span.end,
            IndentedCode::CountFirstLine => c.start <= span.start,
        });
        let tracked = !in_parsed
            && text
                .get(span.clone())
                .is_some_and(|line| fence_step(&mut fence, line));
        lines.push((span, inside || tracked));
    }
    lines
}

/// The most parser passes over one document. Each fence that an HTML block splits
/// costs one pass over the text after it.
const MAX_SPLIT_FENCE_PASSES: usize = 64;

/// Byte ranges of code in `text`, ascending: the parser's code blocks and the Markdown
/// fences inside raw HTML blocks, then the parser's code blocks alone.
fn code_ranges_split(text: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    // The parser's fence scanner looks for LF only. A lone CR becomes LF, same length,
    // so every offset stays valid for `text`.
    let parsed = lone_cr_as_lf(text);
    let mut code: Vec<Range<usize>> = Vec::new();
    let mut blocks = Vec::new();
    // Each pass parses `parsed[base..]`. A pass stops where it recovers a split fence.
    // A pass parses all the text after `base`, so the passes are bounded: after
    // `MAX_SPLIT_FENCE_PASSES` the rest of the document counts as code. Text read as code
    // is left alone, so a bound reached loses findings and rewrites but changes nothing.
    let mut base = Some(0);
    let mut passes = 0;
    while let Some(from) = base.take() {
        if passes == MAX_SPLIT_FENCE_PASSES {
            code.push(from..parsed.len());
            break;
        }
        passes += 1;
        base = parse_pass(&parsed, from, &mut code, &mut blocks);
    }
    code.sort_by_key(|c| (c.start, c.end));
    (code, blocks)
}

/// Add the code of `parsed[from..]` to `code` and its parsed code blocks to `blocks`,
/// with offsets into `parsed`. Returns where the next pass starts when the pass closed a
/// fence that an HTML block split: the parser read that fence's closing marker as a new
/// opener, so its reading of the text after the marker is wrong and that text is parsed
/// again.
fn parse_pass(
    parsed: &str,
    from: usize,
    code: &mut Vec<Range<usize>>,
    blocks: &mut Vec<Range<usize>>,
) -> Option<usize> {
    let mut html: Option<(usize, Vec<Span>)> = None;
    // The fence that an HTML block leaves open: its marker and its index in `code`.
    let mut open_fence: Option<((char, usize), usize)> = None;
    for (event, range) in Parser::new(&parsed[from..]).into_offset_iter() {
        let range = range.start + from..range.end + from;
        match event {
            Event::Start(Tag::CodeBlock(_)) => {
                // The parser ends an HTML block at a blank line, so a fence inside it
                // stays open there and the fence marker that closes it starts a new
                // code block. The line-based tracker closes the fence at that marker,
                // so the fence runs to it, and the text after it is parsed again.
                let first_line = parsed[range.start..].lines().next().unwrap_or_default();
                if let Some((marker, at)) = open_fence
                    && fence_closes(marker, first_line)
                {
                    code[at].end = range.start + first_line.len();
                    return Some(
                        parsed[range.start..]
                            .find('\n')
                            .map_or(parsed.len(), |n| range.start + n + 1),
                    );
                }
                blocks.push(range.clone());
                code.push(range);
            }
            Event::Start(Tag::HtmlBlock) => html = Some((range.start, Vec::new())),
            Event::Html(_) => {
                if let (Some((_, segments)), Ok(span)) =
                    (html.as_mut(), Span::new(range.start, range.end))
                {
                    segments.push(span);
                }
            }
            Event::End(TagEnd::HtmlBlock) => {
                let (block_start, segments) = html.take().unwrap_or_default();
                // A fence still open from an earlier HTML block holds this block up to
                // the line that closes it, so only fences after that line count.
                let mut after = block_start;
                if let Some((marker, at)) = open_fence {
                    let close = parsed[block_start..range.end]
                        .split_inclusive('\n')
                        .scan(block_start, |at, line| {
                            *at += line.len();
                            Some((*at, line))
                        })
                        .find(|(_, line)| fence_closes(marker, line.trim_end()));
                    let Some((end, line)) = close else {
                        continue;
                    };
                    code[at].end = end - (line.len() - line.trim_end().len());
                    open_fence = None;
                    after = end;
                }
                let (_, fences) = split_fences(parsed, &segments);
                for f in fences.iter().filter(|f| f.start() >= after) {
                    let text = &parsed[f.start()..f.end()];
                    let opener = text.lines().next().unwrap_or_default();
                    let closed = text.contains('\n')
                        && fence_marker(opener).is_some_and(|m| {
                            text.lines().next_back().is_some_and(|l| fence_closes(m, l))
                        });
                    if !closed && let Some(marker) = fence_marker(opener) {
                        open_fence = Some((marker, code.len()));
                    }
                    code.push(f.start()..f.end());
                }
            }
            _ => {}
        }
    }
    None
}

/// `text` with each lone CR replaced by LF. A CRLF pair stays: it is one terminator.
fn lone_cr_as_lf(text: &str) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let lone = |i: usize| bytes[i] == b'\r' && bytes.get(i + 1) != Some(&b'\n');
    if !(0..bytes.len()).any(lone) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(
        text.char_indices()
            .map(|(i, c)| if c == '\r' && lone(i) { '\n' } else { c })
            .collect(),
    )
}

/// Advance a line-based fenced-code tracker over `line`. Returns true when the line is a
/// fence marker or sits inside a fence. An open backtick or tilde fence stays open across
/// blank lines and HTML block boundaries until its matching close, or the end of the
/// text.
fn fence_step(fence: &mut Option<(char, usize)>, line: &str) -> bool {
    match (*fence, fence_marker(line)) {
        (None, Some(marker)) => {
            *fence = Some(marker);
            true
        }
        (Some((c, n)), Some(marker)) if c == marker.0 && marker.1 >= n && is_closing(line) => {
            *fence = None;
            true
        }
        (Some(_), _) => true,
        (None, None) => false,
    }
}

fn fence_marker(line: &str) -> Option<(char, usize)> {
    let t = line.trim_start_matches(' ');
    if line.len() - t.len() > 3 {
        return None;
    }
    let c = t.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let n = t.chars().take_while(|x| *x == c).count();
    (n >= 3).then_some((c, n))
}

/// Whether `line` closes a fence opened with `marker`.
fn fence_closes(marker: (char, usize), line: &str) -> bool {
    fence_marker(line).is_some_and(|m| m.0 == marker.0 && m.1 >= marker.1 && is_closing(line))
}

fn is_closing(line: &str) -> bool {
    let t = line.trim();
    t.chars().all(|c| c == '`') || t.chars().all(|c| c == '~')
}

/// Byte ranges of every line, terminator included.
fn line_spans(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                spans.push(start..i + 1);
                start = i + 1;
            }
            b'\r' => {
                let end = if bytes.get(i + 1) == Some(&b'\n') {
                    i + 2
                } else {
                    i + 1
                };
                spans.push(start..end);
                start = end;
                i = end - 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < bytes.len() {
        spans.push(start..bytes.len());
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: &str = "<!-- m -->";

    fn starts(text: &str) -> Vec<usize> {
        marker_lines(text, &[M], IndentedCode::Skip)
            .iter()
            .map(|l| l.start)
            .collect()
    }

    #[test]
    fn finds_a_marker_in_prose() {
        assert_eq!(starts(&format!("a\n\n{M}\n")), vec![3]);
    }

    #[test]
    fn skips_fenced_and_indented_code() {
        assert_eq!(starts(&format!("```\n{M}\n```\n")), Vec::<usize>::new());
        assert_eq!(starts(&format!("para\n\n    {M}\n")), Vec::<usize>::new());
        assert_eq!(starts(&format!("para\n\n\t{M}\n")), Vec::<usize>::new());
    }

    #[test]
    fn handles_every_terminator_and_a_byte_order_mark() {
        // "a\r\n" (3) + "\r\n" (2) puts the BOM line at 5; the marker starts after
        // the 3-byte BOM.
        let text = format!("a\r\n\r\n\u{feff}{M}\r\nb\r\r{M}");
        let lines = marker_lines(&text, &[M], IndentedCode::Skip);
        let first = 5 + '\u{feff}'.len_utf8();
        assert_eq!(
            lines,
            vec![
                MarkerLine {
                    marker: M,
                    start: first,
                    end: first + M.len() + 2
                },
                MarkerLine {
                    marker: M,
                    start: text.len() - M.len(),
                    end: text.len()
                },
            ]
        );
    }

    #[test]
    fn skips_a_fence_inside_an_html_block() {
        // No blank line after the `<div>`, so CommonMark reads the fence as HTML.
        let text = format!(
            "<div>
```
{M}
```
</div>\n\n{M}\n"
        );
        let found = starts(&text);
        assert_eq!(found, vec![text.len() - M.len() - 1]);
    }

    #[test]
    fn a_fence_after_an_html_block_blank_line_stays_code() {
        let text = format!("<div>\n```\n\n{M}\nold\n{M}\n```\n</div>\n");
        assert_eq!(starts(&text), Vec::<usize>::new());
    }

    #[test]
    fn skips_a_fence_closed_by_a_lone_cr_before_a_real_marker() {
        let text = format!("```\r{M}\r```\r{M}\r");
        assert_eq!(starts(&text), vec![text.len() - M.len() - 1]);
    }

    #[test]
    fn code_ranges_cover_a_fence_indented_in_a_list_item_for_every_terminator() {
        for nl in ["\n", "\r\n", "\r"] {
            let text = format!("10. step{nl}    ```{nl}    {M}{nl}{nl}    ```{nl}{nl}{M}{nl}");
            let at = text.find(M).unwrap_or(0);
            let ranges = code_ranges(&text);
            assert!(ranges.iter().any(|r| r.start <= at && at < r.end), "{nl:?}");
            let last = text.rfind(M).unwrap_or(0);
            assert!(
                !ranges.iter().any(|r| r.start <= last && last < r.end),
                "{nl:?}"
            );
        }
    }

    #[test]
    fn an_indented_first_line_counts_only_for_setup() {
        let text = format!("para\n\n    {M}\n\n{M}\n");
        let count = |indented| marker_lines(&text, &[M], indented).len();
        assert_eq!(count(IndentedCode::Skip), 1);
        assert_eq!(count(IndentedCode::CountFirstLine), 2);
    }

    #[test]
    fn the_text_after_the_last_allowed_split_fence_pass_counts_as_code() {
        let split = "<div>\n~~~\n\nexample\n~~~\n</div>\n\n";
        let text = format!("{}after\n", split.repeat(MAX_SPLIT_FENCE_PASSES + 10));
        let ranges = code_ranges(&text);
        let after = text.find("after").unwrap_or_default();
        assert!(ranges.iter().any(|r| r.contains(&after)), "{ranges:?}");
        let under = format!("{}after\n", split.repeat(MAX_SPLIT_FENCE_PASSES - 2));
        let after = under.find("after").unwrap_or_default();
        assert!(code_ranges(&under).iter().all(|r| !r.contains(&after)));
    }

    #[test]
    fn a_fence_split_by_an_html_block_closes_at_its_marker() {
        let text = "<div>\n~~~\n\nexample\n~~~\n</div>\n\nafter\n";
        let ranges = code_ranges(text);
        let after = text.find("after").unwrap_or_default();
        assert!(ranges.iter().all(|r| r.end <= after), "{ranges:?}");
        assert!(
            ranges
                .iter()
                .any(|r| r.contains(&text.find("example").unwrap_or(0)))
        );
    }
}
