//! Candidate terms inferred from text, for the user to confirm.
//!
//! Capitalised words and phrases come from the proper-noun inference of
//! [`crate::propernoun`], run over all inputs together. Acronyms and
//! mixed-case tokens (`SLO`, `GitHub`, `tRPC`) need no inference, so their
//! shape alone makes them candidates. Code spans and fences hide their text from both the
//! inference evidence and the candidates. Raw HTML is never a candidate location, and only its
//! text outside comments and tags counts as evidence; see [`Skip`].

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use crate::propernoun::{Counts, Dictionary, infer, is_word_char, other_shaped_words};

/// A candidate with the evidence for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Suggestion {
    /// The spelling found.
    pub term: String,
    /// Occurrences across all inputs.
    pub count: usize,
    /// Number of inputs that contain it.
    pub files: usize,
    /// `name:line:col` of the first occurrence.
    pub first: String,
}

/// The byte ranges of one input that `suggest` leaves out, in two strengths.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Skip {
    /// Ranges whose text is hidden from the inference evidence and from the candidates, such as
    /// code.
    pub hidden: Vec<Range<usize>>,
    /// Raw HTML ranges. Nothing in them is a candidate, so nothing is reported at these
    /// locations. Their text still counts as inference evidence, except comments and tags
    /// (attributes included, also across lines). The contents of `script`, `style`, `pre`
    /// and `code` elements are not told apart and still count.
    pub html: Vec<Range<usize>>,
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

/// The comments and tags inside the `html` ranges of `text`, as ranges. A `<!--` runs to the
/// next `-->`, or to the end of its range when none follows. A `<` and a letter or `/` runs to
/// the next `>` of the range, on any line, or is left alone when none follows. One forward
/// pass per range: each byte is read once, and a search that fails is not repeated.
fn markup_ranges(text: &str, html: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    for r in html {
        let end = r.end.min(text.len());
        if r.start >= end || !text.is_char_boundary(r.start) || !text.is_char_boundary(end) {
            continue;
        }
        let body = &text[r.start..end];
        let (mut i, mut no_gt) = (0, false);
        while let Some(j) = body[i..].find('<') {
            let at = i + j;
            let rest = &body[at..];
            let close = if let Some(after) = rest.strip_prefix("<!--") {
                // An unclosed comment takes the rest of the range.
                Some(after.find("-->").map_or(rest.len(), |k| 4 + k + 3))
            } else if !no_gt && rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/')
            {
                let gt = rest.find('>').map(|k| k + 1);
                no_gt = gt.is_none();
                gt
            } else {
                None
            };
            match close {
                Some(n) => {
                    out.push(r.start + at..r.start + at + n);
                    i = at + n;
                }
                None => i = at + 1,
            }
        }
    }
    out
}

/// Infer candidate terms from `(name, text, skip)` inputs.
///
/// Text in [`Skip::hidden`] is blanked before inference and extraction. Text in [`Skip::html`]
/// is blanked before extraction, and before inference too except for element text, so the words
/// in that text still count as evidence for the proper-noun inference.
///
/// A range in either set that would split a token, as `0..1` does in `XeWidget`, is widened to the whole
/// token, so the rest of the word never shows up as a candidate such as `eWidget`. A token is a
/// run of the word chars the proper-noun tokenizer uses, so `_` ends one.
///
/// `known` holds the lower-cased spellings that are already terms. Candidates
/// seen fewer than `min` times are dropped. The result is ordered by count
/// (highest first), then spelling.
#[must_use]
pub(crate) fn suggest(
    inputs: &[(&str, &str, Skip)],
    known: &BTreeSet<String>,
    min: usize,
) -> Vec<Suggestion> {
    let mut counts = Counts::default();
    for (_, text, skip) in inputs {
        let mut ranges = skip.hidden.clone();
        ranges.extend(markup_ranges(text, &skip.html));
        counts.observe(&blank_ranges(text, &ranges));
    }
    let inferred = infer(&counts, &Dictionary::from_counts(&counts));
    let mut found: BTreeMap<String, (usize, BTreeSet<usize>, String)> = BTreeMap::new();
    for (n, (name, original, skip)) in inputs.iter().enumerate() {
        let all: Vec<Range<usize>> = skip.hidden.iter().chain(&skip.html).cloned().collect();
        let text = &blank_ranges(original, &all);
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

    use super::suggest;

    use super::Skip;

    fn terms(text: &str, skip: std::ops::Range<usize>) -> Vec<String> {
        let skip = Skip {
            hidden: vec![skip],
            html: Vec::new(),
        };
        suggest(&[("a.md", text, skip)], &BTreeSet::new(), 1)
            .into_iter()
            .map(|s| s.term)
            .collect()
    }

    fn terms_no_candidates(text: &str, skip: std::ops::Range<usize>) -> Vec<String> {
        let skip = Skip {
            hidden: Vec::new(),
            html: vec![skip],
        };
        suggest(&[("a.md", text, skip)], &BTreeSet::new(), 1)
            .into_iter()
            .map(|s| s.term)
            .collect()
    }

    #[test]
    fn a_no_candidates_range_that_splits_a_token_hides_the_whole_token() {
        assert_eq!(
            terms_no_candidates("Use XeWidget now.", 4..5),
            Vec::<String>::new()
        );
        assert_eq!(
            terms_no_candidates("Use tRPC now.", 7..8),
            Vec::<String>::new()
        );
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
        let skip = Skip {
            hidden: skip,
            html: Vec::new(),
        };
        let _ = suggest(&[("a.md", &text, skip)], &BTreeSet::new(), 1);

        let walked = super::WALKED.with(std::cell::Cell::get);
        assert!(walked <= 2 * LEN, "{walked} chars walked for {LEN} skips");
    }

    #[test]
    fn a_skip_range_on_token_edges_leaves_its_neighbours() {
        assert_eq!(terms("Use `x` tRPC now.", 4..7), ["tRPC"]);
    }

    #[test]
    fn markup_ranges_cover_comments_and_tags_across_lines() {
        let text = "a <!-- x\ny --> b <div\n class=\"k\"> c </p> d <i";
        let got: Vec<&str> = super::markup_ranges(text, std::slice::from_ref(&(0..text.len())))
            .into_iter()
            .map(|r| &text[r])
            .collect();
        assert_eq!(got, ["<!-- x\ny -->", "<div\n class=\"k\">", "</p>"]);
        let open = "<!-- never closed\nmore";
        assert_eq!(
            super::markup_ranges(open, std::slice::from_ref(&(0..open.len()))),
            vec![0..open.len()]
        );
    }
}
