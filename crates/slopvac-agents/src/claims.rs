//! Changed-claim candidates for review: what a revision added, changed or dropped.
//!
//! Lexical only (decision: lexical TF-IDF beat model2vec in the A/B). The steps are
//! deterministic: segment both texts into blocks (Markdown here) and sentences (`slopvac-text`), align original to revised by
//! TF-IDF cosine similarity, then diff the literals of each aligned pair (numbers,
//! code spans, flags, identifiers, names) and their negation. Local files only.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use aho_corasick::AhoCorasick;
use clap::{Arg, ArgMatches, Command};
use schemars::JsonSchema;
use serde::Serialize;
use slopvac_messages::Catalog as _;
use slopvac_model::SchemaVersion;

use crate::error::AgentsError;
use crate::messages::{AgentsPhrase, AgentsText};

mod align;

#[cfg(feature = "test-counters")]
#[doc(hidden)]
pub use align::{Counts, counts};
use align::{Matching, Work};

/// Pairs below this similarity are not aligned.
const MIN_ALIGN: f64 = 0.35;
/// Token coverage below this makes an unaligned original sentence a dropped-fact candidate.
const COVERED: f64 = 0.6;

/// What a [`Segment`] holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Prose,
    Code,
}

#[derive(Debug, Clone)]
struct Segment {
    text: String,
    line: usize,
    kind: Kind,
}

/// A literal that a reviewer must see survive.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, JsonSchema)]
pub struct Literal {
    /// `number`, `code`, `flag`, `identifier` or `name`.
    #[schemars(extend("type" = "string", "enum" = ["number", "code", "flag", "identifier", "name"]))]
    pub kind: &'static str,
    /// The literal text.
    pub text: String,
}

/// A changed or added sentence of the revision.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(transform = crate::schema::claim)]
pub struct Claim {
    /// 1-based line of the sentence in the revision.
    #[schemars(range(min = 1))]
    pub line: usize,
    /// The revised sentence.
    pub text: String,
    /// `changed` or `added`.
    #[schemars(extend("type" = "string", "enum" = ["changed", "added"]))]
    pub change: &'static str,
    /// The aligned original sentence, for `changed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = slopvac_model::absent_not_null)]
    pub original: Option<String>,
    /// Line of the original sentence.
    #[schemars(range(min = 1))]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = slopvac_model::absent_not_null)]
    pub original_line: Option<usize>,
    /// TF-IDF cosine similarity of the pair, 0 for `added`.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub similarity: f64,
    /// Literals only the revision has.
    pub literals_added: Vec<Literal>,
    /// Literals only the original has.
    pub literals_removed: Vec<Literal>,
    /// Negation words in the original sentence, 0 for `added`.
    pub negations_original: usize,
    /// Negation words in the revised sentence.
    pub negations_revised: usize,
    /// The two counts differ.
    pub negation_changed: bool,
}

/// An original sentence with no aligned revised sentence.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(transform = crate::schema::dropped)]
pub struct Dropped {
    /// 1-based line in the original.
    #[schemars(range(min = 1))]
    pub line: usize,
    /// The original sentence.
    pub text: String,
    /// Literals that appear nowhere in the revision.
    pub lost_literals: Vec<Literal>,
    /// Share of the sentence's content words found anywhere in the revision.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub token_coverage: f64,
    /// True when the sentence looks lost rather than merged.
    pub fact_candidate: bool,
}

/// Counts for a comparison.
#[derive(Debug, Clone, Serialize, JsonSchema, Default, PartialEq, Eq)]
pub struct Summary {
    /// Sentences in the original.
    pub original_sentences: usize,
    /// Sentences in the revision.
    pub revised_sentences: usize,
    /// Aligned pairs with equal text.
    pub unchanged: usize,
    /// Aligned pairs with different text.
    pub changed: usize,
    /// Revised sentences with no original.
    pub added: usize,
    /// Original sentences with no revision.
    pub dropped: usize,
}

/// The claims JSON for a reviewer.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Report {
    /// Always 3.
    pub schema_version: SchemaVersion,
    /// Counts.
    pub summary: Summary,
    /// Changed and added sentences, in revision order.
    pub claims: Vec<Claim>,
    /// Unaligned original sentences, in original order.
    pub dropped: Vec<Dropped>,
}

fn fence(line: &str) -> Option<&str> {
    let t = line.trim_start();
    ["```", "~~~"].into_iter().find(|f| t.starts_with(f))
}

fn starts_block(line: &str) -> bool {
    let t = line.trim_start();
    let ordered = t
        .split_once(". ")
        .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    t.starts_with('#')
        || t.starts_with("- ")
        || t.starts_with("* ")
        || t.starts_with("+ ")
        || t.starts_with('|')
        || t.starts_with('>')
        || ordered
}

fn segments(text: &str) -> Result<Vec<Segment>, AgentsError> {
    let mut out = Vec::new();
    let mut lines = text.lines().enumerate().peekable();
    if lines.peek().is_some_and(|(_, l)| l.trim() == "---") {
        lines.next();
        for (_, l) in lines.by_ref() {
            if l.trim() == "---" {
                break;
            }
        }
    }
    let mut para: Vec<String> = Vec::new();
    let mut para_line = 0;
    // One budget for the whole text: each paragraph draws on what the earlier ones left.
    let mut budget = SentenceBudget::new(text.len());
    let mut flush =
        |para: &mut Vec<String>, line: usize, out: &mut Vec<Segment>| -> Result<(), AgentsError> {
            if !para.is_empty() {
                for s in sentences(&para.join(" "), &mut budget)? {
                    out.push(Segment {
                        text: s,
                        line,
                        kind: Kind::Prose,
                    });
                }
                para.clear();
            }
            Ok(())
        };
    while let Some((n, line)) = lines.next() {
        if let Some(marker) = fence(line) {
            flush(&mut para, para_line, &mut out)?;
            let mut body = vec![line.to_owned()];
            for (_, l) in lines.by_ref() {
                body.push(l.to_owned());
                if l.trim_start().starts_with(marker) {
                    break;
                }
            }
            out.push(Segment {
                text: body.join("\n"),
                line: n + 1,
                kind: Kind::Code,
            });
        } else if line.trim().is_empty() {
            flush(&mut para, para_line, &mut out)?;
        } else {
            if starts_block(line) {
                flush(&mut para, para_line, &mut out)?;
            }
            if para.is_empty() {
                para_line = n + 1;
            }
            para.push(line.trim().to_owned());
        }
    }
    flush(&mut para, para_line, &mut out)?;
    Ok(out)
}

const STOPWORDS: [&str; 34] = [
    "a", "an", "the", "and", "or", "of", "to", "in", "on", "for", "is", "are", "was", "were", "be",
    "it", "its", "this", "that", "with", "as", "by", "at", "from", "can", "will", "you", "your",
    "if", "then", "so", "do", "does", "has",
];

fn normalize(t: &str) -> String {
    let t = t.to_lowercase();
    if t.len() > 3 && t.ends_with('s') && !t.ends_with("ss") {
        t[..t.len() - 1].to_owned()
    } else {
        t
    }
}

/// The sentences a whole text may hold, as `slopvac-context` allows a text of its length.
struct SentenceBudget {
    limit: usize,
    left: usize,
}

impl SentenceBudget {
    fn new(text_len: usize) -> Self {
        let limit = slopvac_context::sentence_budget(text_len);
        Self { limit, left: limit }
    }
}

/// Sentences of one Markdown paragraph, charged to the budget of the text it is in.
fn sentences(paragraph: &str, budget: &mut SentenceBudget) -> Result<Vec<String>, AgentsError> {
    let limit = budget.limit;
    let found = slopvac_text::split_sentences_within(paragraph, budget.left)?
        .ok_or(slopvac_context::Error::SentenceLimit { limit })?;
    // The splitter stops at `left`, so this cannot fail; the error keeps it from panicking.
    budget.left = budget
        .left
        .checked_sub(found.len())
        .ok_or(slopvac_context::Error::SentenceLimit { limit })?;
    Ok(found.into_iter().map(|s| s.text).collect())
}

/// Content tokens for alignment: the engine's word tokens, lowercased, without
/// stopwords, with a plural `s` removed.
///
/// The tokenizer collapses names, numbers, identifiers and code spans into placeholders
/// that depend on the sentence around them ("Alice Cooper" collapses mid-sentence but not
/// at the start). A placeholder keeps its lexical identity here: every plain word of
/// the text, beyond the occurrences the ordinary tokens already carry, is added back, so one fact reads the
/// same in both sentences.
fn tokens(text: &str) -> Result<Vec<String>, AgentsError> {
    let raw = slopvac_text::tokens(text)?;
    let collapsed = raw.iter().any(|t| !t.chars().any(char::is_alphanumeric));
    let mut out: Vec<String> = raw
        .iter()
        .filter(|t| t.chars().any(char::is_alphanumeric))
        .map(|t| t.to_lowercase())
        .filter(|t| !STOPWORDS.contains(&t.as_str()))
        .map(|t| normalize(&t))
        .collect();
    if collapsed {
        // Occurrence counts of the words the ordinary tokens already carry.
        let mut carried: HashMap<String, usize> = HashMap::new();
        for part in raw.iter().flat_map(|t| slopvac_text::joined_words(t)) {
            *carried.entry(normalize(&part)).or_insert(0) += 1;
        }
        for word in slopvac_text::joined_words(text) {
            let word = word.to_lowercase();
            if STOPWORDS.contains(&word.as_str()) {
                continue;
            }
            let word = normalize(&word);
            match carried.get_mut(&word) {
                Some(n) if *n > 0 => *n -= 1,
                _ => out.push(word),
            }
        }
    }
    Ok(out)
}

/// The weighted tokens of a segment text, sorted by token id, one entry for each token.
type Vector = Vec<(u32, f64)>;

/// A vector and its length, which is computed once for each distinct text.
struct Weights {
    terms: Vector,
    norm: f64,
}

/// The empty vector, for a text that neither side holds.
static NO_WEIGHTS: Weights = Weights {
    terms: Vec::new(),
    norm: 0.0,
};

/// The weights of each distinct segment text, and how many segments hold it. A text of many
/// repeated sentences is tokenized once for each distinct sentence.
///
/// Each token is interned once as a `u32` id, so that no later step hashes or compares a
/// token string again: a pair of segments is scored by ids. The work is charged to the meter
/// before it runs: a token costs its byte length plus one, and a sort costs
/// the sort charge of one step for each element (the log factor is not charged). Each vector is allocated once, for the number of tokens of its text.
struct TokenCache<'a> {
    texts: HashMap<&'a str, (Weights, usize)>,
    /// The number of distinct tokens: the ids are `0..vocabulary`.
    vocabulary: usize,
}

impl<'a> TokenCache<'a> {
    /// Tokenize every distinct text of the two sides and weight its tokens by idf.
    ///
    /// # Errors
    ///
    /// [`AgentsError::WorkBudget`] when interning the tokens passes the limit of `work`.
    fn new(old: &'a [Segment], new: &'a [Segment], work: &mut Work) -> Result<Self, AgentsError> {
        let mut ids: HashMap<String, u32> = HashMap::new();
        let mut texts: HashMap<&'a str, (Weights, usize)> = HashMap::new();
        for s in old.iter().chain(new) {
            if let Some(entry) = texts.get_mut(s.text.as_str()) {
                entry.1 += 1;
                continue;
            }
            let found = tokens(&s.text)?;
            let mut list: Vec<u32> = Vec::with_capacity(found.len());
            for token in found {
                work.charge(token.len() + 1)?;
                let next = u32::try_from(ids.len()).map_err(|_| work.refusal())?;
                let id = *ids.entry(token).or_insert(next);
                list.push(id);
            }
            work.charge(list.len())?;
            list.sort_unstable();
            let mut terms: Vector = Vec::with_capacity(list.len());
            for id in list {
                match terms.last_mut() {
                    Some((prev, repeats)) if *prev == id => *repeats += 1.0,
                    _ => terms.push((id, 1.0)),
                }
            }
            texts.insert(s.text.as_str(), (Weights { terms, norm: 0.0 }, 1));
        }
        let vocabulary = ids.len();
        let mut cache = Self { texts, vocabulary };
        cache.weigh(old.len() + new.len(), work)?;
        Ok(cache)
    }

    /// Multiply each count by the idf of its token, and fix the norms.
    fn weigh(&mut self, segments: usize, work: &mut Work) -> Result<(), AgentsError> {
        let mut df = vec![0_usize; self.vocabulary];
        for (weights, count) in self.texts.values() {
            work.charge(weights.terms.len())?;
            for (id, _) in &weights.terms {
                df[*id as usize] += count;
            }
        }
        let idf: Vec<f64> = df
            .iter()
            .map(|c| (ratio(segments + 1, c + 1)).ln() + 1.0)
            .collect();
        for (weights, _) in self.texts.values_mut() {
            work.charge(weights.terms.len())?;
            for (id, w) in &mut weights.terms {
                *w *= idf[*id as usize];
            }
            // Summed in token id order, which is the same whichever way the tokens came, so
            // that two texts of the same words have the same norm to the last digit.
            weights.norm = weights.terms.iter().map(|(_, w)| w * w).sum::<f64>().sqrt();
        }
        Ok(())
    }

    /// The weights of a segment text of the two sides.
    fn of(&self, text: &str) -> &Weights {
        self.texts.get(text).map_or(&NO_WEIGHTS, |(w, _)| w)
    }
}

fn trim_token(t: &str) -> &str {
    t.trim_matches(|c: char| ",;:!?()[]\"'“”‘’".contains(c))
        .trim_end_matches('.')
}

fn literals(text: &str) -> BTreeSet<Literal> {
    let mut found = BTreeSet::new();
    let mut add = |kind, text: &str| {
        if !text.is_empty() {
            found.insert(Literal {
                kind,
                text: text.to_owned(),
            });
        }
    };
    for (i, part) in text.split('`').enumerate() {
        if i % 2 == 1 {
            add("code", part);
        }
    }
    let prose: String = text
        .split('`')
        .enumerate()
        .map(|(i, p)| if i % 2 == 0 { p } else { " " })
        .collect::<Vec<_>>()
        .join(" ");
    for (i, raw) in prose.split_whitespace().enumerate() {
        let t = trim_token(raw);
        let Some(first) = t.chars().next() else {
            continue;
        };
        if t.starts_with("--") && t.len() > 2 {
            add("flag", t);
        } else if first.is_ascii_digit() || signed_number(t) {
            let t = t.replacen('−', "-", 1);
            add(
                "number",
                t.trim_end_matches(['%', '-']).trim_end_matches(','),
            );
            if t.ends_with('%') {
                add("number", &t);
            }
        } else if t.contains('_')
            || t.contains("::")
            || t.contains('/')
            || t.ends_with("()")
            || t.chars()
                .zip(t.chars().skip(1))
                .any(|(a, b)| a.is_lowercase() && b.is_uppercase())
            || (t.contains('.')
                && t.split('.')
                    .all(|p| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '-')))
        {
            add("identifier", t);
        } else if i > 0 && first.is_uppercase() && t.chars().any(char::is_alphabetic) && t.len() > 1
        {
            add("name", t);
        }
    }
    found
}

/// A number with a sign: `-5`, `+3` or `−2` (U+2212).
fn signed_number(t: &str) -> bool {
    let mut chars = t.chars();
    matches!(chars.next(), Some('-' | '+' | '−'))
        && chars.next().is_some_and(|c| c.is_ascii_digit())
}

fn negation_count(text: &str) -> usize {
    const WORDS: [&str; 8] = [
        "not", "no", "never", "cannot", "without", "none", "neither", "nor",
    ];
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’')
        .filter(|w| WORDS.contains(w) || w.ends_with("n't") || w.ends_with("n’t"))
        .count()
}

fn round(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Compare `original` and `revised` and list the claims a reviewer must check.
///
/// # Errors
///
/// Returns `claims-text-failed` when `slopvac-text` fails to segment or tokenize, for example
/// when a pattern exhausts PCRE2's match limit.
pub fn compare(original: &str, revised: &str) -> Result<Report, AgentsError> {
    compare_sides(original, revised).map_err(|(_, error)| error)
}

/// The two inputs of a comparison.
#[derive(Clone, Copy)]
enum Side {
    Original,
    Revised,
}

/// [`compare`], and with a failure the input whose text was being segmented.
fn compare_sides(original: &str, revised: &str) -> Result<Report, (Option<Side>, AgentsError)> {
    let old = segments(original).map_err(|e| (Some(Side::Original), e))?;
    let new = segments(revised).map_err(|e| (Some(Side::Revised), e))?;
    align(&old, &new, revised).map_err(|e| (None, e))
}

/// Align the segments of the original with those of the revision and list the claims.
fn align(old: &[Segment], new: &[Segment], revised: &str) -> Result<Report, AgentsError> {
    // One meter for the whole comparison: the tokens, the alignment and the literal search.
    let mut work = Work::new(old.len() + new.len());
    // The same text twice pairs segment for segment, with no word to intern or score.
    let same = old.len() == new.len()
        && old
            .iter()
            .zip(new)
            .all(|(o, r)| o.kind == r.kind && o.text == r.text);
    let Matching {
        old_to_new,
        new_to_old,
    } = if same {
        Matching::identity(old.len())
    } else {
        let cache = TokenCache::new(old, new, &mut work)?;
        let weights = |segments: &[Segment]| -> Vec<&Weights> {
            segments.iter().map(|s| cache.of(&s.text)).collect()
        };
        let (old_v, new_v) = (weights(old), weights(new));
        align::align_segments(old, new, &old_v, &new_v, cache.vocabulary, &mut work)?
    };

    let mut summary = Summary {
        original_sentences: old.len(),
        revised_sentences: new.len(),
        ..Summary::default()
    };
    let mut claims = Vec::new();
    for (j, seg) in new.iter().enumerate() {
        let Some(&i) = new_to_old.get(&j) else {
            summary.added += 1;
            claims.push(Claim {
                line: seg.line,
                text: seg.text.clone(),
                change: "added",
                original: None,
                original_line: None,
                similarity: 0.0,
                literals_added: literals(&seg.text).into_iter().collect(),
                literals_removed: Vec::new(),
                negations_original: 0,
                negations_revised: negation_count(&seg.text),
                negation_changed: false,
            });
            continue;
        };
        if old[i].text == seg.text {
            summary.unchanged += 1;
            continue;
        }
        summary.changed += 1;
        let (before, after) = (literals(&old[i].text), literals(&seg.text));
        claims.push(Claim {
            line: seg.line,
            text: seg.text.clone(),
            change: "changed",
            original: Some(old[i].text.clone()),
            original_line: Some(old[i].line),
            similarity: round(old_to_new[&i].1),
            literals_added: after.difference(&before).cloned().collect(),
            literals_removed: before.difference(&after).cloned().collect(),
            negations_original: negation_count(&old[i].text),
            negations_revised: negation_count(&seg.text),
            negation_changed: negation_count(&old[i].text) != negation_count(&seg.text),
        });
    }

    let dropped = dropped_facts(old, &old_to_new, revised, &mut work)?;
    summary.dropped = dropped.len();
    Ok(Report {
        schema_version: SchemaVersion,
        summary,
        claims,
        dropped,
    })
}

#[allow(clippy::cast_precision_loss, reason = "sentence counts are tiny")]
fn ratio(part: usize, whole: usize) -> f64 {
    part as f64 / whole as f64
}

fn dropped_facts(
    old: &[Segment],
    aligned: &HashMap<usize, (usize, f64)>,
    revised: &str,
    work: &mut Work,
) -> Result<Vec<Dropped>, AgentsError> {
    // Every literal of the unaligned segments, lowercased, then one search for all of them.
    let unaligned: Vec<(&Segment, Vec<(Literal, String)>)> = old
        .iter()
        .enumerate()
        .filter(|(i, _)| !aligned.contains_key(i))
        .map(|(_, seg)| {
            let lowered = literals(&seg.text)
                .into_iter()
                .map(|l| {
                    let lower = l.text.to_lowercase();
                    (l, lower)
                })
                .collect();
            (seg, lowered)
        })
        .collect();
    // With no unaligned sentence the revision is neither lowercased nor tokenized: that cost
    // grows with the whole text, blank lines included.
    if unaligned.is_empty() {
        return Ok(Vec::new());
    }
    let wanted: HashSet<&str> = unaligned
        .iter()
        .flat_map(|(_, found_here)| found_here.iter().map(|(_, lower)| lower.as_str()))
        .collect();
    let revised_lower = revised.to_lowercase();
    align::count_revision_tokenization();
    let revised_tokens: HashSet<String> = tokens(revised)?.into_iter().collect();
    let present = occurring(&revised_lower, &wanted, work)?;
    let mut dropped = Vec::new();
    for (seg, found_here) in &unaligned {
        let lost: Vec<Literal> = found_here
            .iter()
            .filter(|(_, lower)| !present.contains(lower.as_str()))
            .map(|(l, _)| l.clone())
            .collect();
        let own = tokens(&seg.text)?;
        let coverage = if own.is_empty() {
            1.0
        } else {
            ratio(
                own.iter().filter(|t| revised_tokens.contains(*t)).count(),
                own.len(),
            )
        };
        dropped.push(Dropped {
            line: seg.line,
            text: seg.text.clone(),
            fact_candidate: !lost.is_empty() || coverage < COVERED,
            lost_literals: lost,
            token_coverage: round(coverage),
        });
    }
    Ok(dropped)
}

/// The needles that occur in `haystack`, as `haystack.contains(needle)` says.
///
/// One Aho-Corasick pass over the haystack finds every needle, in the time of the haystack
/// and the matches, whatever the number or the lengths of the needles. The search stops once
/// all needles are found. Matches overlap, so a needle inside another one counts. Each match
/// is charged to `work`, because a haystack of one repeated byte against needles of every
/// length matches many needles at each byte.
///
/// # Errors
///
/// [`AgentsError::WorkBudget`] when the matches pass the limit of `work`, or the needles are
/// too large to search for at once.
fn occurring<'a>(
    haystack: &str,
    needles: &HashSet<&'a str>,
    work: &mut Work,
) -> Result<HashSet<&'a str>, AgentsError> {
    let mut found = HashSet::new();
    let mut patterns: Vec<&'a str> = Vec::new();
    for &needle in needles {
        // Every text holds the empty needle, and an empty pattern would match everywhere.
        if needle.is_empty() {
            found.insert(needle);
        } else if needle.len() <= haystack.len() {
            // A needle longer than the haystack cannot occur: it is not found, with no search.
            patterns.push(needle);
        }
    }
    if patterns.is_empty() {
        return Ok(found);
    }
    // The set holds each needle once, so the patterns are distinct, and a needle that cannot
    // occur was dropped above, so it adds nothing here. Building the automaton is charged
    // first. In aho-corasick 1.1.5 the noncontiguous NFA copies the matches of a state's
    // failure state into the state (`nfa/noncontiguous.rs`: `copy_matches`, lines 490-520,
    // called from `fill_failure_transitions` at line 1357), and the contiguous NFA is built
    // from it and writes every state's match list (`nfa/contiguous.rs` lines 726-736). A
    // state at depth `d` holds the patterns that are suffixes of it. The patterns are
    // distinct, so a state holds at most one for each length: at most `min(d, P, L)`, where
    // `P` is the pattern count and `L` the number of distinct pattern lengths. A pattern of
    // `n` bytes has at most `n` states, so its copies cost at most the sum of `min(d, P, L)`
    // over `d = 1..=n`, plus one step for each trie byte. That is at most the trie bytes
    // times `min(P, L)`, and it is `n * (n + 1) / 2` only for needles of many lengths
    // (`a`, `aa`, `aaa`, ...), which reach it with no match in the text. One long needle
    // costs its bytes. The contiguous NFA is chosen so that no dense table of 256 columns is
    // built for a state.
    let lengths: HashSet<usize> = patterns.iter().map(|p| p.len()).collect();
    let width = patterns.len().min(lengths.len());
    let construction = patterns.iter().fold(0_usize, |sum, p| {
        let n = p.len();
        let copies = if n <= width {
            n.saturating_mul(n + 1) / 2
        } else {
            (width.saturating_mul(width + 1) / 2).saturating_add((n - width).saturating_mul(width))
        };
        sum.saturating_add(copies).saturating_add(n)
    });
    work.charge(construction)?;
    let automaton = AhoCorasick::builder()
        .kind(Some(aho_corasick::AhoCorasickKind::ContiguousNFA))
        .build(&patterns)
        .map_err(|_| work.refusal())?;
    align::count_literal_pass();
    let mut seen = vec![false; patterns.len()];
    let mut remaining = patterns.len();
    for hit in automaton.find_overlapping_iter(haystack) {
        work.charge(1)?;
        let at = hit.pattern().as_usize();
        if !seen[at] {
            seen[at] = true;
            found.insert(patterns[at]);
            remaining -= 1;
            if remaining == 0 {
                break;
            }
        }
    }
    Ok(found)
}

/// The `claims` subcommand, for the CLI epic to mount.
#[must_use]
pub fn command() -> Command {
    Command::new("claims")
        .about(AgentsPhrase::ClaimsAbout.as_static())
        .arg(
            Arg::new("revised")
                .value_name("REVISED")
                .required(true)
                .value_parser(clap::value_parser!(PathBuf))
                .help(AgentsPhrase::Revised.as_static()),
        )
        .arg(
            Arg::new("original")
                .long("original")
                .value_name("FILE")
                .required(true)
                .value_parser(clap::value_parser!(PathBuf))
                .help(AgentsPhrase::Original.as_static()),
        )
        .arg(
            Arg::new("format")
                .long("format")
                .value_parser(["json", "text"])
                .default_value("json")
                .help(AgentsPhrase::ClaimsFormat.as_static()),
        )
}

/// One line per claim and dropped fact, for people.
#[must_use]
pub fn render_text(report: &Report) -> String {
    let mut out = String::new();
    for c in &report.claims {
        let line = AgentsText::ClaimLine {
            change: c.change.to_owned(),
            line: c.line,
            text: slopvac_sanitize::line(&c.text),
        };
        let _ = writeln!(out, "{line}");
        for l in &c.literals_removed {
            let removed = AgentsText::ClaimRemoved {
                kind: l.kind.to_owned(),
                text: slopvac_sanitize::line(&l.text),
            };
            let _ = writeln!(out, "  {removed}");
        }
        for l in &c.literals_added {
            let added = AgentsText::ClaimAdded {
                kind: l.kind.to_owned(),
                text: slopvac_sanitize::line(&l.text),
            };
            let _ = writeln!(out, "  {added}");
        }
        if c.negation_changed {
            let _ = writeln!(out, "  {}", AgentsPhrase::NegationChanged.as_static());
        }
    }
    for d in &report.dropped {
        let line = if d.fact_candidate {
            AgentsText::ClaimDroppedFact {
                line: d.line,
                text: slopvac_sanitize::line(&d.text),
            }
        } else {
            AgentsText::ClaimDroppedCovered {
                line: d.line,
                text: slopvac_sanitize::line(&d.text),
            }
        };
        let _ = writeln!(out, "{line}");
    }
    out
}

/// Read the file the user named within the document cap, `slopvac_fs::MAX_DOCUMENT_BYTES`.
/// A file over the cap is refused as `document-too-large`, the code every other document
/// read uses, with the path shown under the working directory.
///
/// The capped reader refuses a final-component symlink, but a linked input has always worked
/// here. As the sibling readers do (`slopvac-terms` `read.rs`), resolve the link first, then
/// read the target under the cap. A link to a FIFO or a device then fails as not regular
/// without blocking. A path that resolves to nothing, a missing file or a dangling link, is a
/// not-found error, so the refusal never describes a link whose target is the thing missing. Any
/// other resolution failure reads the path as given. Errors name the path the user gave, never
/// the resolved one.
fn read_input(path: &Path) -> Result<String, AgentsError> {
    let resolved = match std::fs::canonicalize(path) {
        Ok(resolved) => resolved,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Err(AgentsError::io_named(
                path,
                std::io::Error::other(AgentsText::ClaimsInputNotFound.to_string()),
            ));
        }
        Err(_) => path.to_path_buf(),
    };
    slopvac_fs::read_capped_regular_to_string(
        &resolved,
        slopvac_fs::MAX_DOCUMENT_BYTES,
        slopvac_fs::ReadOptions::new(),
    )
    .map_err(|e| match e.input_kind() {
        Some(slopvac_fs::InputKind::TooLarge) => document_too_large(path),
        Some(slopvac_fs::InputKind::NotUtf8) => {
            AgentsError::io_named(path, std::io::Error::from(std::io::ErrorKind::InvalidData))
        }
        _ => AgentsError::io_named(path, crate::fsx::read_failure(&e)),
    })
}

/// The `document-too-large` refusal for `path`.
fn document_too_large(path: &std::path::Path) -> AgentsError {
    document_too_large_with(&AgentsError::named_label(path))
}

/// The refusal for a document shown as `label`. The label escapes control characters here,
/// where the message is built, because its directory part comes from the file system.
/// Library callers receive the escaped text.
fn document_too_large_with(label: &str) -> AgentsError {
    let shown = slopvac_sanitize::line(label);
    let message = slopvac_config::document_size_message(shown, slopvac_fs::MAX_DOCUMENT_BYTES);
    AgentsError::new_coded(message.code(), message.to_string())
}

/// [`compare`] for two files: a refusal names the input it is about. An input that passes the
/// sentence budget is refused as [`AgentsError::InputBudget`] with the path of that input, and
/// a comparison that passes the work budget as [`AgentsError::WorkBudget`] with the path of the
/// revised file. `slopvac claims` and `slopvac review` both compare through here.
///
/// # Errors
///
/// The errors of [`compare`], with the path added to a budget refusal.
pub(crate) fn compare_files(
    original: &str,
    revised: &str,
    original_path: &std::path::Path,
    revised_path: &std::path::Path,
) -> Result<Report, AgentsError> {
    compare_sides(original, revised).map_err(|(side, error)| match (side, error) {
        (Some(side), AgentsError::Context(source)) if source.budget().is_some() => {
            let path = match side {
                Side::Original => original_path,
                Side::Revised => revised_path,
            };
            // `display_physical` takes absolute paths, so a relative input joins the
            // working directory first.
            let cwd = std::env::current_dir().unwrap_or_default();
            AgentsError::InputBudget {
                shown: slopvac_fs::display_physical(&cwd.join(path), &cwd),
                source: Box::new(source),
            }
        }
        (None, AgentsError::WorkBudget { limit, .. }) => {
            let cwd = std::env::current_dir().unwrap_or_default();
            AgentsError::WorkBudget {
                limit,
                shown: Some(slopvac_fs::display_physical(&cwd.join(revised_path), &cwd)),
            }
        }
        (_, error) => error,
    })
}

/// Run the parsed `claims` command. Reads two local files, each up to the document cap,
/// and nothing else.
///
/// # Errors
/// `document-too-large` when an input is over the cap, an I/O error for another
/// unreadable file, and the errors of [`compare`]. A text that passes the sentence budget is
/// refused as [`AgentsError::InputBudget`], which names the input. With the default JSON format
/// the `slopvac` binary reports such a refusal as the notice envelope of `lint --format json`,
/// not as this command's report.
pub fn run(matches: &ArgMatches) -> Result<String, AgentsError> {
    let path_of = |id: &str| matches.get_one::<PathBuf>(id).cloned().unwrap_or_default();
    let original = read_input(&path_of("original"))?;
    let revised = read_input(&path_of("revised"))?;
    let report = compare_files(
        &original,
        &revised,
        &path_of("original"),
        &path_of("revised"),
    )?;
    if matches
        .get_one::<String>("format")
        .is_some_and(|f| f == "text")
    {
        return Ok(render_text(&report));
    }
    let mut json = serde_json::to_string_pretty(&report).map_err(|e| {
        AgentsError::usage(
            AgentsText::ClaimsJsonFailed {
                detail: e.to_string(),
            }
            .to_string(),
        )
    })?;
    json.push('\n');
    Ok(json)
}

#[cfg(test)]
mod tests {
    /// A report whose document-derived fields carry an escape sequence, a newline and a tab.
    fn hostile_report(fact_candidate: bool) -> Report {
        let lit = |kind, text: &str| Literal {
            kind,
            text: text.to_owned(),
        };
        let hostile = "x\u{1b}[31m\nsecond\tline";
        Report {
            schema_version: SchemaVersion,
            summary: Summary::default(),
            claims: vec![Claim {
                line: 3,
                text: hostile.to_owned(),
                change: "changed",
                original: Some("old".to_owned()),
                original_line: Some(2),
                similarity: 0.5,
                literals_added: vec![lit("code", hostile)],
                literals_removed: vec![lit("code", hostile)],
                negations_original: 0,
                negations_revised: 0,
                negation_changed: false,
            }],
            dropped: vec![Dropped {
                line: 1,
                text: hostile.to_owned(),
                lost_literals: Vec::new(),
                token_coverage: 0.0,
                fact_candidate,
            }],
        }
    }

    /// Both dropped-sentence branches of `render_text` escape: fact candidates and covered text.
    #[rstest]
    #[case::fact(true)]
    #[case::covered(false)]
    fn text_output_escapes_document_text_to_single_lines(#[case] fact_candidate: bool) {
        let out = render_text(&hostile_report(fact_candidate));
        assert!(!out.contains('\u{1b}'), "{out:?}");
        assert!(!out.contains('\t'), "{out:?}");
        // claim, removed, added and dropped: one line each
        assert_eq!(out.lines().count(), 4, "{out:?}");
        assert!(out.contains("\\u{1b}[31m"), "{out}");
        assert!(out.contains("\\u{a}second\\u{9}line"), "{out}");
    }

    #[test]
    fn json_output_keeps_document_text_verbatim() {
        let json = serde_json::to_string(&hostile_report(true)).expect("serialize");
        assert!(json.contains("x\\u001b[31m\\nsecond\\tline"), "{json}");
        assert!(!json.contains("\\u{1b}"), "{json}");
    }

    #[test]
    fn a_label_with_control_characters_is_escaped_in_the_too_large_message() {
        let err = document_too_large_with("dir\nline2\u{1b}[31m/big.md");
        let text = err.to_string();
        assert!(!text.contains(['\n', '\u{1b}']), "{text:?}");
        assert!(text.contains("big.md"), "{text}");
    }

    use proptest::prelude::*;
    use rstest::rstest;

    use super::*;

    /// The needles of `needles` that `contains` finds in `haystack`, after lowercasing both,
    /// as `dropped_facts` decided before the automaton.
    fn by_contains<'a>(haystack: &str, needles: &[&'a str]) -> HashSet<&'a str> {
        let lower = haystack.to_lowercase();
        needles
            .iter()
            .copied()
            .filter(|n| lower.contains(&n.to_lowercase()))
            .collect()
    }

    fn found_by_search<'a>(haystack: &str, needles: &[&'a str]) -> HashSet<&'a str> {
        let lowered: Vec<String> = needles.iter().map(|n| n.to_lowercase()).collect();
        let wanted: HashSet<&str> = lowered.iter().map(String::as_str).collect();
        let mut work = Work::new(0);
        let present = occurring(&haystack.to_lowercase(), &wanted, &mut work).expect("budget");
        needles
            .iter()
            .copied()
            .filter(|n| present.contains(n.to_lowercase().as_str()))
            .collect()
    }

    /// Pieces whose lowercase form is a different length in bytes (`İ` becomes `i̇`, and `ẞ`
    /// `ß`), differs by position (`Σ`), or is itself, with repeats so that needles overlap.
    const PIECES: [&str; 14] = [
        "a", "A", "b", "İ", "i", "ı", "ẞ", "ß", "Σ", "σ", "ς", " ", "`x`", "1.5",
    ];

    fn string() -> impl Strategy<Value = String> {
        prop::collection::vec(prop::sample::select(&PIECES[..]), 0..12)
            .prop_map(|parts| parts.concat())
    }

    proptest! {
        /// One search finds the needles that lowercasing both sides and `contains` finds.
        #[test]
        fn one_search_agrees_with_contains_after_lowercasing(
            haystack in string(),
            needles in prop::collection::vec(string(), 0..8),
        ) {
            let needles: Vec<&str> = needles.iter().map(String::as_str).collect();
            prop_assert_eq!(
                found_by_search(&haystack, &needles),
                by_contains(&haystack, &needles),
                "{:?} in {:?}", needles, haystack
            );
        }
    }

    #[test]
    fn a_needle_inside_another_needle_is_found() {
        let found = found_by_search("abcd", &["abcd", "bc", "cd", "abcde"]);
        assert_eq!(found, HashSet::from(["abcd", "bc", "cd"]));
    }

    #[test]
    fn the_empty_needle_is_in_every_text() {
        assert_eq!(found_by_search("", &[""]), HashSet::from([""]));
        assert!(found_by_search("", &["a"]).is_empty());
    }

    #[test]
    fn a_length_changing_lowercase_is_found_as_contains_finds_it() {
        // "İ" lowercases to two code points, so the lowered text is longer than the original.
        assert_eq!(
            found_by_search("xİy", &["İ", "i̇y"]),
            HashSet::from(["İ", "i̇y"])
        );
        assert_eq!(
            found_by_search("STRAẞE", &["straße", "ẞe"]),
            HashSet::from(["straße", "ẞe"])
        );
    }

    #[test]
    fn matches_are_charged_and_refused_past_the_limit() {
        // Needles of every length against one repeated byte match many times at each byte, and
        // one needle that never occurs keeps the search from stopping early.
        let needles: Vec<String> = (1..=40).map(|n| "a".repeat(n)).collect();
        let mut wanted: HashSet<&str> = needles.iter().map(String::as_str).collect();
        wanted.insert("b");
        let haystack = "a".repeat(10_000);
        // The automaton is charged 12,301 steps first (11,480 for the copies, 821 for the bytes); the matches pass the rest.
        let mut work = Work::with_limit(20_000);
        let error = occurring(&haystack, &wanted, &mut work).expect_err("past the limit");
        assert!(matches!(
            error,
            AgentsError::WorkBudget { limit: 20_000, .. }
        ));
        let mut roomy = Work::with_limit(1_000_000);
        let found = occurring(&haystack, &wanted, &mut roomy).expect("within the limit");
        assert_eq!(found.len(), 40);
    }

    #[test]
    fn suffix_heavy_needles_are_charged_before_the_automaton_is_built() {
        // Needles `a`, `aa`, ... of 400 lengths hold no match in a revision of `b`, but each
        // trie state would copy the matches of its suffixes: 400 * 401 * 402 / 6 of them.
        let needles: Vec<String> = (1..=400).map(|n| "a".repeat(n)).collect();
        // The revision is as long as the longest needle, or the longer needles would be dropped.
        let haystack = "b".repeat(400);
        let wanted: HashSet<&str> = needles.iter().map(String::as_str).collect();
        let mut work = Work::with_limit(1_000_000);
        #[cfg(feature = "test-counters")]
        let before = align::counts();
        let error =
            occurring(&haystack, &wanted, &mut work).expect_err("construction past the limit");
        assert!(matches!(
            error,
            AgentsError::WorkBudget {
                limit: 1_000_000,
                ..
            }
        ));
        #[cfg(feature = "test-counters")]
        assert_eq!(align::counts().since(before).literal_passes, 0);
        // The bound is n * (n + 1) / 2 copies and n bytes for each needle, as one step each:
        // there are 400 patterns of 400 distinct lengths, so no length is capped.
        let bound: usize = (1..=400_usize).map(|n| n * (n + 1) / 2 + n).sum();
        let mut roomy = Work::with_limit(bound);
        assert!(
            occurring(&haystack, &wanted, &mut roomy)
                .expect("within")
                .is_empty()
        );
        assert!(roomy.charge(1).is_err(), "the whole bound was charged");
    }

    #[test]
    fn the_search_stops_once_every_needle_is_found() {
        let wanted = HashSet::from(["ab", "b"]);
        let haystack = format!("ab{}", "a".repeat(100_000));
        let mut work = Work::with_limit(10);
        let found = occurring(&haystack, &wanted, &mut work).expect("stops at the second match");
        assert_eq!(found.len(), 2);
    }
}
