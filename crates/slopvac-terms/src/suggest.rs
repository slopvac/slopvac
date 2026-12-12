//! Candidate terms inferred from text, for the user to confirm.
//!
//! Capitalised words and phrases come from the proper-noun inference of
//! [`crate::propernoun`], run over all inputs together. Acronyms and
//! mixed-case tokens (`SLO`, `GitHub`, `tRPC`) need no inference, so their
//! shape alone makes them candidates. Code spans and fences are skipped.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use crate::propernoun::{Counts, Dictionary, infer, other_shaped_words};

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

/// Whether `c` belongs to a word, so a range edge between two such chars splits a token.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `range` widened to whole tokens: an edge that falls between two word chars moves out to the
/// end of that word. Edges are also moved to char boundaries, outward.
fn whole_tokens(text: &str, range: Range<usize>) -> Range<usize> {
    let mut start = range.start;
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = range.end;
    while !text.is_char_boundary(end) {
        end += 1;
    }
    while let (Some(before), Some(at)) = (
        text[..start].chars().next_back(),
        text[start..].chars().next(),
    ) && is_word(before)
        && is_word(at)
    {
        start -= before.len_utf8();
    }
    while let (Some(before), Some(at)) =
        (text[..end].chars().next_back(), text[end..].chars().next())
        && is_word(before)
        && is_word(at)
    {
        end += at.len_utf8();
    }
    start..end
}

/// `text` with the chars in `skip` hidden, so offsets, lines and columns stay
/// valid. A line that a range covers from its first byte through its newline
/// becomes spaces, so a block still ends the paragraph. Other covered chars
/// become `\u{1}` bytes of the same length: the filler is neither a word char
/// nor whitespace nor sentence punctuation, so it never joins tokens or opens a
/// blank line or sentence. Newlines always stay.
fn blank_ranges(text: &str, skip: &[Range<usize>]) -> String {
    let mut hidden = vec![false; text.len()];
    for r in skip {
        let end = r.end.min(text.len());
        if r.start < end {
            let r = whole_tokens(text, r.start..end);
            hidden[r].fill(true);
        }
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

/// Infer candidate terms from `(name, text, skip ranges)` inputs.
///
/// A skip range that would split a token, as `0..1` does in `XeWidget`, is widened to the whole
/// token, so the rest of the word never shows up as a candidate such as `eWidget`.
///
/// `known` holds the lower-cased spellings that are already terms. Candidates
/// seen fewer than `min` times are dropped. The result is ordered by count
/// (highest first), then spelling.
#[must_use]
pub fn suggest(
    inputs: &[(&str, &str, Vec<Range<usize>>)],
    known: &BTreeSet<String>,
    min: usize,
) -> Vec<Suggestion> {
    let blanked: Vec<String> = inputs
        .iter()
        .map(|(_, text, skip)| blank_ranges(text, skip))
        .collect();
    let mut counts = Counts::default();
    for text in &blanked {
        counts.observe(text);
    }
    let inferred = infer(&counts, &Dictionary::from_counts(&counts));
    let mut found: BTreeMap<String, (usize, BTreeSet<usize>, String)> = BTreeMap::new();
    for (n, ((name, original, _), text)) in inputs.iter().zip(&blanked).enumerate() {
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

    fn terms(text: &str, skip: std::ops::Range<usize>) -> Vec<String> {
        suggest(&[("a.md", text, vec![skip])], &BTreeSet::new(), 1)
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
    fn a_skip_range_on_token_edges_leaves_its_neighbours() {
        assert_eq!(terms("Use `x` tRPC now.", 4..7), ["tRPC"]);
    }
}
