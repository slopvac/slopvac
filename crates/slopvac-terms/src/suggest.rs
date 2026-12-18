//! Candidate terms inferred from text, for the user to confirm.
//!
//! Capitalised words and phrases come from the proper-noun inference of
//! [`crate::propernoun`], run over all inputs together. Acronyms and
//! mixed-case tokens (`SLO`, `GitHub`, `tRPC`) need no inference, so their
//! shape alone makes them candidates. Code spans and fences are skipped.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use crate::propernoun::{Counts, Dictionary, infer, is_word_char, other_shaped_words};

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
    /// The parts of `html` that are not visible element text: tags, comments, attributes and
    /// opaque bodies. They give no evidence either.
    hidden: Vec<Range<usize>>,
}

impl<'a> SuggestInput<'a> {
    /// An input named `name` for `text`, with its code and HTML ranges.
    ///
    /// The words of visible element text inside an HTML range still count as evidence, as the
    /// same words in plain prose do. Markup, comments, attributes and bodies that are not
    /// displayed (`script`, `style` and the like) never do.
    #[must_use]
    pub fn new(
        name: &'a str,
        text: &'a str,
        code: Vec<Range<usize>>,
        html: Vec<Range<usize>>,
    ) -> Self {
        let hidden = joined(text, &html)
            .into_iter()
            .filter_map(|r| Some((r.start, text.get(r)?)))
            .flat_map(|(at, src)| hidden_markup(src, at))
            .collect();
        Self {
            name,
            text,
            code,
            html,
            hidden,
        }
    }

    /// The text with code hidden, for the evidence.
    fn evidence(&self) -> String {
        let all: Vec<_> = self.code.iter().chain(&self.hidden).cloned().collect();
        blank_ranges(self.text, &all)
    }

    /// The text with code and HTML hidden, for the candidates.
    fn candidates(&self) -> String {
        let all: Vec<_> = self.code.iter().chain(&self.html).cloned().collect();
        blank_ranges(self.text, &all)
    }
}

/// `ranges` with those that only whitespace separates joined, since the parser reports an HTML
/// block line by line and an element or comment can span several lines.
fn joined(text: &str, ranges: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut sorted = ranges.to_vec();
    sorted.sort_by_key(|r| r.start);
    let mut out: Vec<Range<usize>> = Vec::new();
    for r in sorted {
        match out.last_mut() {
            Some(last)
                if text
                    .get(last.end.min(r.start)..r.start)
                    .is_some_and(|gap| gap.trim().is_empty()) =>
            {
                last.end = last.end.max(r.end);
            }
            _ => out.push(r),
        }
    }
    out
}

/// Elements whose body is never displayed as prose.
const OPAQUE: [&str; 9] = [
    "script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes", "template",
];

/// Byte ranges of `src` (starting at `base` in the document) that are not visible element text.
fn hidden_markup(src: &str, base: usize) -> Vec<Range<usize>> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &src[i..];
        let end = if let Some(body) = rest.strip_prefix("<!--") {
            body.find("-->").map_or(rest.len(), |n| n + 7)
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            rest.find('>').map_or(rest.len(), |n| n + 1)
        } else if rest[1..]
            .strip_prefix('/')
            .unwrap_or(&rest[1..])
            .starts_with(|c: char| c.is_ascii_alphabetic())
        {
            let tag_end = tag_end(rest);
            let closing = rest[1..].starts_with('/');
            let name = rest[1 + usize::from(closing)..]
                .split(|c: char| !c.is_ascii_alphanumeric())
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            let opens = !closing && !rest[..tag_end].ends_with("/>");
            if opens && OPAQUE.contains(&name.as_str()) {
                tag_end + opaque_body_len(&rest[tag_end..], &name)
            } else {
                tag_end
            }
        } else {
            i += 1;
            continue;
        };
        out.push(base + i..base + i + end);
        i += end;
    }
    out
}

/// Length of the tag that starts `rest`, up to its `>` outside quoted attribute values.
fn tag_end(rest: &str) -> usize {
    let mut quote = None;
    for (n, c) in rest.char_indices() {
        match (quote, c) {
            (None, '>') => return n + 1,
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            _ => {}
        }
    }
    rest.len()
}

/// Length of the body after an opening tag of `name`, through its closing tag.
fn opaque_body_len(after: &str, name: &str) -> usize {
    let lower = after.to_ascii_lowercase();
    let close = format!("</{name}");
    lower
        .find(&close)
        .map_or(after.len(), |n| n + tag_end(&after[n..]))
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
    /// Chars that token widening walked over on this thread.
    static WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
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
    let evidence: Vec<String> = inputs.iter().map(SuggestInput::evidence).collect();
    let blanked: Vec<String> = inputs.iter().map(SuggestInput::candidates).collect();
    let mut counts = Counts::default();
    for text in &evidence {
        counts.observe(text);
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
            if known.contains(&word.to_lowercase()) {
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
    fn a_skip_range_on_token_edges_leaves_its_neighbours() {
        assert_eq!(terms("Use `x` tRPC now.", 4..7), ["tRPC"]);
    }
}
