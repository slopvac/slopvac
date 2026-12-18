//! Markdown fences inside raw HTML blocks, which the HTML parser reads as prose.

use slopvac_model::Span;

/// The fence character and marker length when `line` opens or closes a Markdown fence:
/// 2.x's `_FENCE_START`, up to three whitespace characters of indent and three or more of `` ` `` or `~`.
fn fence_marker(line: &str) -> Option<(char, usize)> {
    // `\s{0,3}`: up to three whitespace characters of any kind, tabs included.
    let rest = line.trim_start_matches(char::is_whitespace);
    if line.chars().count() - rest.chars().count() > 3 {
        return None;
    }
    let ch = rest.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let run = rest.chars().take_while(|&c| c == ch).count();
    (run >= 3).then_some((ch, run))
}

/// The lines of `text` with their terminators: LF, CRLF or a lone CR ends a line.
fn split_lines(text: &str) -> impl Iterator<Item = &str> {
    let bytes = text.as_bytes();
    let mut start = 0;
    std::iter::from_fn(move || {
        if start >= bytes.len() {
            return None;
        }
        let mut end = start;
        while end < bytes.len() && !matches!(bytes[end], b'\n' | b'\r') {
            end += 1;
        }
        if end < bytes.len() {
            end += if bytes[end] == b'\r' && bytes.get(end + 1) == Some(&b'\n') {
                2
            } else {
                1
            };
        }
        let line = &text[start..end];
        start = end;
        Some(line)
    })
}

/// The segments of an HTML block without the lines of Markdown fences inside it, and the
/// source span of each fence (an unclosed one runs to the end of the block), as 2.x's
/// `_html_fence_lines` finds them. The HTML parser does not know Markdown fences, so it
/// would read their contents as prose.
///
/// # Panics
/// Never: each line ends after it starts, so its span is valid.
#[must_use]
pub fn split_fences(source: &str, segments: &[Span]) -> (Vec<Span>, Vec<Span>) {
    // Each line: where it starts, where it ends with its terminator, and its text without.
    let mut lines: Vec<(usize, usize, &str)> = Vec::new();
    for segment in segments {
        let mut at = segment.start();
        for line in split_lines(&source[segment.start()..segment.end()]) {
            lines.push((at, at + line.len(), line.trim_end_matches(['\r', '\n'])));
            at += line.len();
        }
    }
    let mut in_fence = vec![false; lines.len()];
    let mut fences = Vec::new();
    let mut open: Option<(char, usize, usize)> = None;
    for (i, (_, _, text)) in lines.iter().enumerate() {
        let marker = fence_marker(text);
        match open {
            None => {
                if let Some((ch, run)) = marker {
                    open = Some((ch, run, i));
                }
            }
            Some((ch, run, from)) => {
                if marker.is_some_and(|(c, n)| c == ch && n >= run) {
                    in_fence[from..=i].fill(true);
                    fences.push((from, i));
                    open = None;
                }
            }
        }
    }
    if let Some((_, _, from)) = open {
        in_fence[from..].fill(true);
        fences.push((from, lines.len() - 1));
    }
    let span =
        |start: usize, end: usize| Span::new(start, end).expect("a line ends after it starts");
    let fence_spans = fences
        .into_iter()
        .map(|(from, to)| span(lines[from].0, lines[to].0 + lines[to].2.len()))
        .collect();
    let mut kept: Vec<Span> = Vec::new();
    for (i, &(start, end, _)) in lines.iter().enumerate() {
        if in_fence[i] {
            continue;
        }
        match kept.last_mut() {
            Some(last) if last.end() == start => *last = span(last.start(), end),
            _ => kept.push(span(start, end)),
        }
    }
    (kept, fence_spans)
}
