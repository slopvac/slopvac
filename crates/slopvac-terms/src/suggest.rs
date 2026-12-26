//! Candidate terms inferred from text, for the user to confirm.
//!
//! Capitalised words and phrases come from the proper-noun inference of
//! [`crate::propernoun`], run over all inputs together. Acronyms and
//! mixed-case tokens (`SLO`, `GitHub`, `tRPC`) need no inference, so their
//! shape alone makes them candidates. Code spans and fences are skipped.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use slopvac_parse::HtmlView;

use crate::propernoun::{
    Counts, Dictionary, front_matter_end, infer, is_word_char, other_shaped_words,
};

/// A candidate with the evidence for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// The spelling found.
    pub term: String,
    /// Occurrences across all inputs.
    pub count: usize,
    /// Number of inputs that contain it.
    pub files: usize,
    /// `name:line:col` of the first occurrence.
    pub first: String,
}

/// One text to read for [`suggest`], with the ranges to leave out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestInput<'a> {
    name: &'a str,
    text: &'a str,
    /// Code ranges: hidden from candidates and from the evidence for them.
    code: Vec<Range<usize>>,
    /// HTML ranges: never suggested.
    html: Vec<Range<usize>>,
    /// The visible text of the elements in `html`, one string per run of text, with soft wraps
    /// kept so a sentence carries over a line break. Only these parts of `html` give evidence.
    visible: Vec<String>,
}

impl<'a> SuggestInput<'a> {
    /// An input named `name` for `text`, with its code and HTML ranges.
    ///
    /// The words of visible element text inside an HTML range still count as evidence, as the
    /// same words in plain prose do. Tags, comments, attributes and bodies that are not
    /// displayed (`script`, `style`, `pre`, `code` and the like) never do. The HTML parser of
    /// `slopvac-parse` decides what is visible.
    #[must_use]
    pub fn new(
        name: &'a str,
        text: &'a str,
        code: Vec<Range<usize>>,
        html: Vec<Range<usize>>,
    ) -> Self {
        // Front matter is metadata: HTML inside it gives no evidence, as its prose does not.
        let body = front_matter_end(text);
        let visible = joined(text, &html)
            .iter()
            .filter(|r| r.end > body)
            .flat_map(|r| visible_text(text, &(r.start.max(body)..r.end)))
            .collect();
        Self {
            name,
            text,
            code,
            html,
            visible,
        }
    }

    /// The text with code and HTML hidden, for the candidates and the evidence in Markdown prose.
    fn candidates(&self) -> String {
        let all: Vec<_> = self.code.iter().chain(&self.html).cloned().collect();
        blank_ranges(self.text, &all)
    }
}

/// `ranges` with those joined that only white space and quote markers (`>`) separate, since the
/// parser reports an HTML block line by line and an element or comment can span several lines.
fn joined(text: &str, ranges: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut sorted = ranges.to_vec();
    sorted.sort_by_key(|r| (r.start, r.end));
    let mut out: Vec<Range<usize>> = Vec::new();
    for r in sorted {
        match out.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            Some(last)
                if text.get(last.end..r.start).is_some_and(|gap| {
                    gap.trim_matches(|c: char| c.is_whitespace() || c == '>')
                        .is_empty()
                }) =>
            {
                last.end = r.end;
            }
            _ => out.push(r),
        }
    }
    out
}

/// The visible text of the HTML in `range` of `text`, one string per run of text.
///
/// The lines of an HTML range inside a quote start with the quote markers. They are cut out,
/// so a tag that spans lines stays whole for the parser. Unparseable HTML shows no text.
fn visible_text(text: &str, range: &Range<usize>) -> Vec<String> {
    // `parts` holds, per source line, where it starts in the cleaned source and in `text`.
    let mut source = String::new();
    let mut parts: Vec<(usize, usize, usize)> = Vec::new();
    let mut at = range.start;
    for line in text
        .get(range.clone())
        .unwrap_or_default()
        .split_inclusive('\n')
    {
        let line_start = at;
        at += line.len();
        let mut line_src = line;
        let mut skipped = 0;
        if line_start != range.start {
            let rest = line.trim_start_matches([' ', '\t', '>']);
            skipped = line.len() - rest.len();
            line_src = rest;
        }
        parts.push((
            source.len(),
            source.len() + line_src.len(),
            line_start + skipped,
        ));
        source.push_str(line_src);
    }
    let Ok(view) = HtmlView::new(&source) else {
        return Vec::new();
    };
    let areas = textarea_bodies(&source);
    let mut editable = view.editable().to_vec();
    editable.sort_by_key(|r| (r.start, r.end));
    // One sweep: the editable ranges, the textarea holes and the source lines all advance
    // forward only, so the work is linear in their sum.
    let (mut hole, mut line) = (0, 0);
    let mut out = Vec::new();
    for r in &editable {
        while areas.get(hole).is_some_and(|h| h.end <= r.start) {
            hole += 1;
        }
        let mut start = r.start;
        let mut h = hole;
        let mut run = String::new();
        loop {
            let hit = areas.get(h).filter(|a| a.start < r.end);
            let stop = hit.map_or(r.end, |a| a.start.max(start));
            if start < stop {
                while parts.get(line).is_some_and(|p| p.1 <= start) {
                    line += 1;
                }
                let mut l = line;
                while let Some(&(from, to, doc)) = parts.get(l).filter(|p| p.0 < stop) {
                    count_sweep();
                    let (s, e) = (start.max(from), stop.min(to));
                    if s < e {
                        run.push_str(&text[doc + (s - from)..doc + (e - from)]);
                    }
                    l += 1;
                }
            }
            let Some(a) = hit else { break };
            start = start.max(a.end);
            h += 1;
            if !run.is_empty() {
                out.push(std::mem::take(&mut run));
            }
            if start >= r.end {
                break;
            }
        }
        if !run.is_empty() {
            out.push(run);
        }
    }
    out
}

/// The bodies of `<textarea>` elements in `source`, which the parser reads as text but a page
/// shows as a form field's value. One forward pass; a lookalike in a comment only hides more.
/// A tag name ends at white space, `/` or `>`, so `<textarea-note>` is another element.
fn textarea_bodies(source: &str) -> Vec<Range<usize>> {
    let b = source.as_bytes();
    let find = |from: usize, needle: &[u8]| {
        let mut i = from;
        while i + needle.len() <= b.len() {
            if b[i..i + needle.len()].eq_ignore_ascii_case(needle)
                && b.get(i + needle.len())
                    .is_none_or(|c| c.is_ascii_whitespace() || matches!(c, b'/' | b'>'))
            {
                return Some(i);
            }
            i += 1;
        }
        None
    };
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(open) = find(at, b"<textarea") {
        let after = open + b"<textarea".len();
        let end = find(after, b"</textarea").unwrap_or(b.len());
        out.push(after..end);
        at = end.max(after);
    }
    out
}

/// Longest all-caps token that counts as an acronym.
const MAX_ACRONYM: usize = 6;

/// Whether a word of non-plain shape is an acronym or mixed case.
fn is_shape_candidate(word: &str) -> bool {
    let chars: Vec<char> = word.chars().collect();
    let letters = chars.iter().filter(|c| c.is_alphabetic()).count();
    if letters < 2 {
        return false;
    }
    let upper = chars.iter().filter(|c| c.is_uppercase()).count();
    if upper == letters {
        // Short all-caps tokens are acronyms; longer ones are shouting.
        return letters <= MAX_ACRONYM;
    }
    let first_upper = chars[0].is_uppercase();
    // A lone leading capital is a capitalised word, which inference judges.
    (upper >= 2 || (!first_upper && upper >= 1)) && chars.len() >= 3
}

fn location(text: &str, at: usize) -> (usize, usize) {
    let before = &text[..at];
    let line = before.matches('\n').count() + 1;
    let col = before.rfind('\n').map_or(before, |i| &before[i + 1..]);
    (line, col.chars().count() + 1)
}

#[cfg(test)]
thread_local! {
    /// Source lines that the visible-text sweep matched against a range on this thread.
    static SWEPT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Chars that token widening walked over on this thread.
    static WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn count_sweep() {
    #[cfg(test)]
    SWEPT.with(|c| c.set(c.get() + 1));
}

fn count_walk() {
    #[cfg(test)]
    WALKED.with(|c| c.set(c.get() + 1));
}

/// `skip` as sorted, disjoint ranges of whole tokens: ranges that overlap are joined, and an
/// edge that falls between two word chars of the tokenizer moves out to the end of that word.
/// Edges also move outward to char boundaries. Each token is walked once, however many ranges
/// fall inside it.
fn whole_tokens(text: &str, skip: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = skip
        .iter()
        .map(|r| r.start..r.end.min(text.len()))
        .filter(|r| r.start < r.end)
        .collect();
    ranges.sort_by_key(|r| r.start);
    let mut out: Vec<Range<usize>> = Vec::new();
    for r in ranges {
        if let Some(last) = out.last_mut()
            && r.start < last.end
        {
            if r.end > last.end {
                last.end = widen_end(text, r.end);
            }
            continue;
        }
        let range = widen_start(text, r.start)..widen_end(text, r.end);
        match out.last_mut() {
            Some(last) if range.start <= last.end => last.end = range.end.max(last.end),
            _ => out.push(range),
        }
    }
    out
}

/// `start` moved down to a char boundary, then out to the start of the word it falls inside.
fn widen_start(text: &str, mut start: usize) -> usize {
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    while let (Some(before), Some(at)) = (
        text[..start].chars().next_back(),
        text[start..].chars().next(),
    ) && is_word_char(before)
        && is_word_char(at)
    {
        count_walk();
        start -= before.len_utf8();
    }
    start
}

/// `end` moved up to a char boundary, then out to the end of the word it falls inside.
fn widen_end(text: &str, mut end: usize) -> usize {
    while !text.is_char_boundary(end) {
        end += 1;
    }
    while let (Some(before), Some(at)) =
        (text[..end].chars().next_back(), text[end..].chars().next())
        && is_word_char(before)
        && is_word_char(at)
    {
        count_walk();
        end += at.len_utf8();
    }
    end
}

/// `text` with the chars in `skip` hidden, so offsets, lines and columns stay
/// valid. A line that a range covers from its first byte through its newline
/// becomes spaces, so a block still ends the paragraph. Other covered chars
/// become `\u{1}` bytes of the same length: the filler is neither a word char
/// nor whitespace nor sentence punctuation, so it never joins tokens or opens a
/// blank line or sentence. Newlines always stay.
fn blank_ranges(text: &str, skip: &[Range<usize>]) -> String {
    let mut hidden = vec![false; text.len()];
    for r in whole_tokens(text, skip) {
        hidden[r].fill(true);
    }
    let mut out = String::with_capacity(text.len());
    let mut start = 0;
    while start < text.len() {
        let end = text[start..]
            .find('\n')
            .map_or(text.len(), |i| start + i + 1);
        let line = &text[start..end];
        let whole = hidden[start..end].iter().all(|h| *h);
        for (i, c) in line.char_indices() {
            if c == '\n' {
                out.push(c);
            } else if whole {
                out.push_str(&" ".repeat(c.len_utf8()));
            } else if hidden[start + i] {
                out.push_str(&"\u{1}".repeat(c.len_utf8()));
            } else {
                out.push(c);
            }
        }
        start = end;
    }
    out
}

/// Infer candidate terms from `inputs`.
///
/// A code range that would split a token, as `0..1` does in `XeWidget`, is widened to the whole
/// token, so the rest of the word never shows up as a candidate such as `eWidget`. A token is a
/// run of the word chars the proper-noun tokenizer uses, so `_` ends one.
///
/// `known` holds the lower-cased spellings that are already terms. Candidates
/// seen fewer than `min` times are dropped. The result is ordered by count
/// (highest first), then spelling.
#[must_use]
pub fn suggest(
    inputs: &[SuggestInput<'_>],
    known: &BTreeSet<String>,
    min: usize,
) -> Vec<Suggestion> {
    suggest_each(inputs, &vec![known; inputs.len()], min)
}

/// [`suggest`] with the known spellings of each input: `known[n]` for `inputs[n]`, so a word
/// counts only in the inputs whose dictionary does not know it. An input without a set knows
/// no word.
#[must_use]
pub(crate) fn suggest_each(
    inputs: &[SuggestInput<'_>],
    known: &[&BTreeSet<String>],
    min: usize,
) -> Vec<Suggestion> {
    let blanked: Vec<String> = inputs.iter().map(SuggestInput::candidates).collect();
    let mut counts = Counts::default();
    for (input, text) in inputs.iter().zip(&blanked) {
        counts.observe(text);
        for run in &input.visible {
            counts.observe_text(run);
        }
    }
    let inferred = infer(&counts, &Dictionary::from_counts(&counts));
    let mut found: BTreeMap<String, (usize, BTreeSet<usize>, String)> = BTreeMap::new();
    for (n, (input, text)) in inputs.iter().zip(&blanked).enumerate() {
        let (name, original) = (input.name, input.text);
        let mut spans = inferred.names(text);
        spans.extend(
            other_shaped_words(text)
                .into_iter()
                .filter(|r| is_shape_candidate(&text[r.clone()])),
        );
        spans.sort_by_key(|r| r.start);
        for r in spans {
            let word = &text[r.clone()];
            if known
                .get(n)
                .is_some_and(|k| k.contains(&word.to_lowercase()))
            {
                continue;
            }
            let (line, col) = location(original, r.start);
            let entry = found
                .entry(word.to_owned())
                .or_insert_with(|| (0, BTreeSet::new(), format!("{name}:{line}:{col}")));
            entry.0 += 1;
            entry.1.insert(n);
        }
    }
    let mut out: Vec<Suggestion> = found
        .into_iter()
        .filter(|(_, (count, _, _))| *count >= min)
        .map(|(term, (count, files, first))| Suggestion {
            term,
            count,
            files: files.len(),
            first,
        })
        .collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.term.cmp(&b.term)));
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{SuggestInput, suggest};

    fn terms(text: &str, skip: std::ops::Range<usize>) -> Vec<String> {
        suggest(
            &[SuggestInput::new("a.md", text, vec![skip], Vec::new())],
            &BTreeSet::new(),
            1,
        )
        .into_iter()
        .map(|s| s.term)
        .collect()
    }

    #[test]
    fn a_skip_range_that_splits_a_token_hides_the_whole_token() {
        // Hiding only the `X` would leave `eWidget`; hiding only the `C` would leave `tRP`.
        assert_eq!(terms("Use XeWidget now.", 4..5), Vec::<String>::new());
        assert_eq!(terms("Use tRPC now.", 7..8), Vec::<String>::new());
        assert_eq!(terms("Use ünXeWidget now.", 5..6), Vec::<String>::new());
    }

    #[test]
    fn a_skip_range_follows_the_tokenizer_word_chars() {
        // `_` does not join words in the tokenizer, so `tRPC` stays a separate candidate.
        assert_eq!(terms("Use x_tRPC now.", 4..5), ["tRPC"]);
        // A combining mark does join, so skipping `A` hides the whole token.
        assert_eq!(
            terms("Use A\u{301}eWidget now.", 4..5),
            Vec::<String>::new()
        );
    }

    #[test]
    fn disjoint_skips_inside_one_token_widen_it_once() {
        const LEN: usize = 2_000;
        let word = "a".repeat(LEN);
        let text = format!("Use X{word} now.");
        let skip: Vec<_> = (0..LEN).map(|i| 5 + i..6 + i).collect();

        super::WALKED.with(|c| c.set(0));
        let _ = suggest(
            &[SuggestInput::new("a.md", &text, skip, Vec::new())],
            &BTreeSet::new(),
            1,
        );

        let walked = super::WALKED.with(std::cell::Cell::get);
        assert!(walked <= 2 * LEN, "{walked} chars walked for {LEN} skips");
    }

    #[test]
    fn visible_text_work_is_linear_in_ranges_and_lines() {
        let lines = 10_000;
        let text = "<p>Zorblax</p>\n".repeat(lines);
        let html: Vec<_> = (0..lines).map(|i| i * 15..i * 15 + 14).collect();
        super::SWEPT.with(|c| c.set(0));
        let input = SuggestInput::new("a.md", &text, Vec::new(), html);
        let swept = super::SWEPT.with(std::cell::Cell::get);
        assert_eq!(input.visible.concat().matches("Zorblax").count(), lines);
        assert!(swept <= 3 * lines, "{swept} line matches for {lines} lines");
    }

    #[test]
    fn a_skip_range_on_token_edges_leaves_its_neighbours() {
        assert_eq!(terms("Use `x` tRPC now.", 4..7), ["tRPC"]);
    }
}
