//! The term casing check.
//!
//! A term matches text case-insensitively on ASCII, at word boundaries. Text
//! that differs from the canonical spelling and from every declared variant is
//! a finding. Plurals (`GitHubs`) and possessives (`GitHub's`) need no
//! declaration; `es` is the plural only after a term ending in s, x, z, ch or sh, so `guides`
//! is not `guid` plus `es`. Matches inside paths, domains, handles and identifiers are
//! left alone, as are matches that overlap a caller-supplied skip range such
//! as a code span.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::{TermEntry, TermsFile};

/// A match that differs from the canonical spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasingFinding {
    /// Byte range of the matched term in the text, without any plural or possessive suffix.
    pub span: Range<usize>,
    /// The text found.
    pub found: String,
    /// The canonical spelling.
    pub expected: String,
}

/// A spelling of a term, with its place in the order the old linear scan tried them: terms in
/// set order, each canonical spelling before its variants.
#[derive(Debug, Clone, Copy)]
struct Candidate {
    order: usize,
    term: usize,
}

/// The spellings that share one ASCII-lowercased form.
#[derive(Debug, Clone, Default)]
struct Slot {
    /// The first spelling of a term that ignores ASCII case in the comparison. The casing
    /// check uses it; precedence there is the first declared.
    loose: Option<Candidate>,
    /// Whether any ignore-case spelling here may exempt its span, so a later eligible one is
    /// not hidden by an earlier one that is not. Precomputed, so the lookup is one flag.
    loose_exempts: bool,
    /// The exact texts that may exempt their span and that the casing winner for the text
    /// accepts: the declared spellings of plain terms, and of case-sensitive ones. Filled once
    /// the whole set is known, because the winner can be declared after the spelling.
    exempt_exact: HashSet<Box<[u8]>>,
    /// The first spelling of a case-sensitive term, by its exact bytes.
    exact: HashMap<Box<[u8]>, Candidate>,
}

impl Slot {
    /// The spellings of this slot that match the exact text `text`, in precedence order: the
    /// first loose spelling and the case-sensitive one for the exact bytes, the earlier
    /// declared first. The first is the casing winner. [`TermSet::check_casing`] and the
    /// exemption lookup both read this one order.
    fn candidates(&self, text: &[u8]) -> [Option<Candidate>; 2] {
        let mut pair = [self.loose, self.exact.get(text).copied()];
        pair.sort_by_key(|c| c.map_or(usize::MAX, |c| c.order));
        pair
    }
}

/// A compiled set of terms.
#[derive(Debug, Clone, Default)]
pub struct TermSet {
    terms: Vec<TermEntry>,
    /// The distinct spelling lengths by lower-cased first byte, longest first.
    lengths: HashMap<u8, Vec<usize>>,
    /// The spellings by their ASCII-lowercased bytes.
    by_key: HashMap<Box<[u8]>, Slot>,
}

impl TermSet {
    /// The terms that ship with slopvac. They are versioned with the binary.
    ///
    /// # Panics
    /// Never in a release: a unit test parses the bundled file.
    #[must_use]
    pub fn builtin() -> Self {
        Self::from_file(&TermsFile::builtin())
    }

    /// Compile terms. Later duplicates of a canonical spelling are ignored.
    #[must_use]
    pub fn new(entries: impl IntoIterator<Item = TermEntry>) -> Self {
        let terms = first_of_each(entries.into_iter().filter(|e| !e.term.is_empty()), |e| {
            e.term.clone()
        });
        let mut lengths: HashMap<u8, HashSet<usize>> = HashMap::new();
        let mut by_key: HashMap<Box<[u8]>, Slot> = HashMap::new();
        let mut order = 0;
        for (i, t) in terms.iter().enumerate() {
            for s in std::iter::once(&t.term).chain(t.variants.iter()) {
                let Some(b) = s.bytes().next() else {
                    continue;
                };
                let candidate = Candidate { order, term: i };
                order += 1;
                lengths
                    .entry(b.to_ascii_lowercase())
                    .or_default()
                    .insert(s.len());
                let slot = by_key
                    .entry(s.to_ascii_lowercase().into_bytes().into_boxed_slice())
                    .or_default();
                if t.case_sensitive {
                    slot.exact.entry(s.as_bytes().into()).or_insert(candidate);
                } else {
                    slot.loose.get_or_insert(candidate);
                    if t.ignore_case && exempts_spans(s) {
                        slot.loose_exempts = true;
                    }
                }
            }
        }
        settle_exemptions(&terms, &mut by_key);
        let lengths = lengths
            .into_iter()
            .map(|(b, set)| {
                let mut list: Vec<usize> = set.into_iter().collect();
                list.sort_unstable_by_key(|&len| std::cmp::Reverse(len));
                (b, list)
            })
            .collect();
        Self {
            terms,
            lengths,
            by_key,
        }
    }

    /// Compile a parsed terms file.
    #[must_use]
    pub fn from_file(file: &TermsFile) -> Self {
        Self::new(file.terms.iter().cloned())
    }

    /// Number of terms.
    #[must_use]
    pub fn len(&self) -> usize {
        self.terms.len()
    }

    /// Whether the set has no terms.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// Every accepted spelling: each canonical term followed by its variants, in file order.
    pub fn spellings(&self) -> impl Iterator<Item = &str> {
        self.terms.iter().flat_map(|t| {
            std::iter::once(t.term.as_str()).chain(t.variants.iter().map(String::as_str))
        })
    }

    /// The spellings of the terms that match in any case: [`spellings`](Self::spellings)
    /// without those of a `case_sensitive` term.
    pub fn case_blind_spellings(&self) -> impl Iterator<Item = &str> {
        self.terms
            .iter()
            .filter(|t| !t.case_sensitive)
            .flat_map(|t| {
                std::iter::once(t.term.as_str()).chain(t.variants.iter().map(String::as_str))
            })
    }

    /// Find case mismatches in `text`, in text order. Matches that overlap a
    /// range in `skip` are ignored.
    ///
    /// At each position, the longest spelling that matches wins, and among spellings of one
    /// length the earliest term's. A spelling with a space matches without a plural ending
    /// only. The scan then resumes after that occurrence. The work at a
    /// position grows with the number of distinct spelling lengths, not with the number of
    /// spellings.
    #[must_use]
    pub fn check_casing(&self, text: &str, skip: &[Range<usize>]) -> Vec<CasingFinding> {
        if self.terms.is_empty() {
            return Vec::new();
        }
        let folded = text.to_ascii_lowercase();
        let folded = folded.as_bytes();
        let facts = TokenFacts::new();
        let mut out = Vec::new();
        let mut i = 0;
        while i < text.len() {
            if !text.is_char_boundary(i) {
                i += 1;
                continue;
            }
            // A term of more than one word takes no plural ending here: `Cloud runs` reads as
            // a noun and a verb far more often than as the plural of `Cloud Run`.
            let Some((end, term)) = self
                .matches_at(text, &facts, folded, i)
                .find(|&(end, _)| !plural_of_words(&text[i..end], text, end))
            else {
                i += 1;
                continue;
            };
            let term = &self.terms[term];
            let found = &text[i..end];
            if !accepted(term, found) && !skip.iter().any(|r| r.start < end && i < r.end) {
                out.push(CasingFinding {
                    span: i..end,
                    found: found.to_owned(),
                    expected: term.term.clone(),
                });
            }
            i = end;
        }
        out
    }

    /// The byte ranges of the term occurrences in `text` that exempt their span from lexical
    /// rules, in text order. Acceptance is decided per slot, the spellings that fold to the same
    /// ASCII-lowercased text: the casing winner of the slot that matches at that position must
    /// accept the occurrence's text, the decision [`TermSet::check_casing`] makes for that slot.
    /// With plain `Seamless` declared before plain `SEAMLESS`, `SEAMLESS` exempts nothing and
    /// `Seamless` does. This is not a promise about byte ranges: the casing check takes
    /// the longest match at a position, while this method falls back to a shorter one when the
    /// longer does not exempt. With `GitHub` and `GitHubS` declared, the casing check reads
    /// `GitHubs` as the longer `GitHubS`, which it does not accept, and flags it, while `GitHub`
    /// plus the plural `s` exempts the same bytes. [`exempts_spans`] must hold both for the text
    /// and for the declared spelling it matches. So an `ignore_case` term declared `seamless` does
    /// not exempt `Seamless`, and one declared `Seamless` does not exempt `seamless`. A range
    /// takes in a plural ending such as `s`; a possessive ending such as `'s` stays outside it.
    ///
    /// The matching is the one of [`TermSet::check_casing`], except that every position is
    /// tried and every spelling that matches there, longest first, until one exempts. So an
    /// occurrence does not hide one that starts inside it: with `North HPE` and `HPE Synergy`
    /// declared, both occurrences in `North HPE Synergy` exempt their span. And a longer
    /// match that does not exempt does not hide a shorter one at its start: with `Deep-Dive`
    /// and `Deep-Dive labs` declared, `Deep-Dive` in `Deep-Dive Labs` exempts its span, while
    /// the casing check flags the longer match. Ranges may overlap.
    #[must_use]
    pub fn exempt_spans(&self, text: &str) -> Vec<Range<usize>> {
        if self.terms.is_empty() {
            return Vec::new();
        }
        let folded = text.to_ascii_lowercase();
        let folded = folded.as_bytes();
        let facts = TokenFacts::new();
        (0..text.len())
            .filter(|&i| text.is_char_boundary(i))
            .filter_map(|i| {
                self.lengths
                    .get(&folded[i])
                    .into_iter()
                    .flatten()
                    .find_map(|&len| {
                        count_comparison();
                        let end = i + len;
                        let slot = self.slot_at(text, &facts, folded, i, end)?;
                        let found = &text[i..end];
                        (exempts_spans(found)
                            && (slot.loose_exempts || slot.exempt_exact.contains(found.as_bytes())))
                        .then(|| i..plural_end(text, end))
                    })
            })
            .collect()
    }

    /// The slot of the spellings that fold to `text[at..end]`, if that range is a whole token.
    fn slot_at(
        &self,
        text: &str,
        facts: &TokenFacts,
        folded: &[u8],
        at: usize,
        end: usize,
    ) -> Option<&Slot> {
        (end <= text.len() && text.is_char_boundary(end))
            .then(|| self.by_key.get(&folded[at..end]))
            .flatten()
            .filter(|_| left_ok(text, at) && right_ok(text, end) && facts.ok(text, at, end))
    }

    /// Each spelling that matches `text` at `at`, longest first, as its end and its term.
    /// Among the spellings of one length, the earliest term's comes first. `folded` is `text`
    /// with ASCII letters lowercased, so it has the same length and char boundaries. The
    /// iterator is lazy, so a caller that takes the first match does no work on shorter ones.
    fn matches_at<'s>(
        &'s self,
        text: &'s str,
        facts: &'s TokenFacts,
        folded: &'s [u8],
        at: usize,
    ) -> impl Iterator<Item = (usize, usize)> + 's {
        let lengths = self.lengths.get(&folded[at]).map_or(&[][..], Vec::as_slice);
        lengths.iter().flat_map(move |&len| {
            count_comparison();
            let end = at + len;
            let mut pair = [None, None];
            if let Some(slot) = self.slot_at(text, facts, folded, at, end) {
                pair = slot.candidates(&text.as_bytes()[at..end]);
                count_candidates(pair.iter().flatten().count());
            }
            pair.into_iter().flatten().map(move |c| (end, c.term))
        })
    }
}

/// Decide, per slot, which occurrences may exempt their span. The casing check flags an
/// occurrence unless the winning term accepts it, the winner being the first of
/// [`Slot::candidates`]. An occurrence the casing check flags must not exempt. The accepted
/// spellings of each term are indexed once, so the work is linear in the number of spellings.
fn settle_exemptions(terms: &[TermEntry], by_key: &mut HashMap<Box<[u8]>, Slot>) {
    let accepts: Vec<HashSet<&str>> = terms
        .iter()
        .map(|t| {
            let set: HashSet<&str> = std::iter::once(t.term.as_str())
                .chain(t.variants.iter().map(String::as_str))
                .collect();
            count_construction(set.len());
            set
        })
        .collect();
    let wins = |slot: &Slot, text: &str| {
        count_construction(1);
        slot.candidates(text.as_bytes())
            .into_iter()
            .flatten()
            .next()
            .is_some_and(|c| terms[c.term].ignore_case || accepts[c.term].contains(text))
    };
    for slot in by_key.values_mut() {
        // `ignore_case` spellings exempt any casing, so only when the loose winner takes any.
        slot.loose_exempts &= slot.loose.is_some_and(|c| terms[c.term].ignore_case);
        let exempt: Vec<Box<[u8]>> = slot
            .exact
            .keys()
            .filter(|key| wins(slot, std::str::from_utf8(key).unwrap_or_default()))
            .cloned()
            .collect();
        slot.exempt_exact.extend(exempt);
    }
    for t in terms.iter().filter(|t| !t.ignore_case && !t.case_sensitive) {
        for s in std::iter::once(&t.term).chain(t.variants.iter()) {
            if s.is_empty() || !exempts_spans(s) {
                continue;
            }
            let Some(slot) = by_key.get_mut(s.to_ascii_lowercase().as_bytes()) else {
                continue;
            };
            if wins(slot, s) {
                slot.exempt_exact.insert(s.as_bytes().into());
            }
        }
    }
}

/// Whether `found`, the text of an occurrence of `term`, is an accepted spelling of it, so the
/// casing check does not flag it.
fn accepted(term: &TermEntry, found: &str) -> bool {
    term.ignore_case
        || found == term.term
        || term.variants.iter().any(|v| {
            count_construction(1);
            v == found
        })
}

/// Whether an occurrence spelled `spelling` may exempt its span from lexical rules: with
/// leading and trailing white space trimmed, it holds an uppercase letter or a space. A
/// lowercase single word such as `seamless` never does, padded or not, so a term cannot
/// whitelist an ordinary word. A hyphen does not make a spelling multi-word.
#[must_use]
pub fn exempts_spans(spelling: &str) -> bool {
    spelling
        .trim()
        .chars()
        .any(|c| c.is_uppercase() || c.is_whitespace())
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[cfg(test)]
thread_local! {
    /// Candidate comparisons that [`TermSet::check_casing`] made on this thread.
    static COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// Candidates that the matcher took out of a slot on this thread.
    static CANDIDATES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count `n` candidates taken out of a slot. A release build does nothing.
fn count_candidates(n: usize) {
    #[cfg(test)]
    CANDIDATES.with(|c| c.set(c.get() + n));
    #[cfg(not(test))]
    let _ = n;
}

#[cfg(test)]
thread_local! {
    /// Characters that the token checks read on this thread.
    static TOKEN_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count `n` characters read by the token checks. A release build does nothing.
fn count_token_work(n: usize) {
    #[cfg(test)]
    TOKEN_WORK.with(|c| c.set(c.get() + n));
    #[cfg(not(test))]
    let _ = n;
}

#[cfg(test)]
thread_local! {
    /// Spelling comparisons and index insertions made on this thread by the exemption lookup
    /// and by [`accepted`].
    static CONSTRUCTION: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count `n` units of acceptance work. A release build does nothing.
fn count_construction(n: usize) {
    #[cfg(test)]
    CONSTRUCTION.with(|c| c.set(c.get() + n));
    #[cfg(not(test))]
    let _ = n;
}

/// Count one candidate comparison of the casing check. A test reads the count; a release
/// build does nothing.
fn count_comparison() {
    #[cfg(test)]
    COMPARISONS.with(|c| c.set(c.get() + 1));
}

/// The first item of each key in `items`, in input order. A set of the keys seen so far decides,
/// so the work grows with the number of items and not with its square.
fn first_of_each<T, K: Eq + std::hash::Hash>(
    items: impl IntoIterator<Item = T>,
    key: impl Fn(&T) -> K,
) -> Vec<T> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(key(item)))
        .collect()
}

/// Whether the text before `at` leaves the match a whole word. A hyphen between word
/// characters is part of the word, so a match after `upload-` is inside a compound; a hyphen
/// next to a match that starts with punctuation, as in `asp-.net`, joins nothing.
fn left_ok(text: &str, at: usize) -> bool {
    let mut before = text[..at].chars().rev();
    match before.next() {
        None => true,
        Some('-') => {
            !(before.next().is_some_and(is_word) && text[at..].chars().next().is_some_and(is_word))
        }
        Some(c) => !is_word(c) && !"/@.\\#$~".contains(c),
    }
}

/// Whether the text after `at` leaves the match a whole word, as [`left_ok`] does for the
/// text before it: a hyphen after a match that ends with punctuation, as in `c++-based`,
/// joins nothing.
fn right_ok(text: &str, at: usize) -> bool {
    let rest = strip_suffix_forms(text, at);
    let mut chars = rest.chars();
    match chars.next() {
        Some(c) if is_word(c) || "/@\\".contains(c) => false,
        Some('.') => !chars.next().is_some_and(is_word),
        Some('-') => {
            let joined_before = text[..text.len() - rest.len()]
                .chars()
                .next_back()
                .is_some_and(is_word);
            !(joined_before && chars.next().is_some_and(is_word))
        }
        _ => true,
    }
}

/// Whether `spelling`, a spelling of more than one word that ends at `end` in `text`, is
/// followed there by a plural ending, which the casing check does not take for such a term.
fn plural_of_words(spelling: &str, text: &str, end: usize) -> bool {
    spelling.contains(' ') && plural_end(text, end) > end
}

/// Where an occurrence that ends at `end` in `text` ends with its plural ending, if any. A
/// possessive ending stays outside: of `'s` nothing is taken in, and of `s'` only the `s`.
fn plural_end(text: &str, end: usize) -> usize {
    let ending = &text[end..text.len() - strip_suffix_forms(text, end).len()];
    end + ending.find(['\'', '\u{2019}']).unwrap_or(ending.len())
}

/// Skip a plural or possessive ending, ignoring ASCII case, so it does not
/// count as part of the next word. The ending stays outside the reported span. `es` counts
/// only after a term that ends in s, x, z, ch or sh, where it forms the English plural.
/// The term is the text before `at`; only its last two bytes are read, so the work does not
/// grow with the text.
fn strip_suffix_forms(text: &str, at: usize) -> &str {
    let rest = &text[at..];
    let before = &text.as_bytes()[..at];
    let tail = &before[before.len().saturating_sub(2)..];
    let takes_es = tail
        .last()
        .is_some_and(|b| matches!(b.to_ascii_lowercase(), b's' | b'x' | b'z'))
        || ["ch", "sh"]
            .iter()
            .any(|e| tail.eq_ignore_ascii_case(e.as_bytes()));
    for suffix in ["'s", "\u{2019}s", "s'", "s\u{2019}", "es", "s"] {
        if suffix == "es" && !takes_es {
            continue;
        }
        if rest.len() >= suffix.len()
            && rest.is_char_boundary(suffix.len())
            && rest[..suffix.len()].eq_ignore_ascii_case(suffix)
        {
            let after = &rest[suffix.len()..];
            if after.chars().next().is_none_or(|c| !is_word(c)) {
                return after;
            }
        }
    }
    rest
}

const TRAIL: &str = ")]}\"'>,;:!?.`\u{2019}\u{201d}\u{00bb}\u{203a}\u{2026}\u{ff09}\u{300d}\u{300f}\u{3011}\u{3002}\u{ff0c}\u{ff01}\u{ff1f}";

/// What the token check needs of one whitespace-delimited token: where it lies, the first
/// rejecting character, and the last one before its trailing closing punctuation. A
/// rejecting character is `/`, `@`, `\\`, or a `.` with an alphanumeric neighbour.
///
/// Leading opening punctuation never rejects, so it needs no lookup. Trailing closing
/// punctuation is not part of the token, so a rejecting `.` in it does not count.
#[derive(Clone, Copy)]
struct Token {
    /// The byte offset where the token starts.
    lo: usize,
    /// The byte offset where the token ends, at white space or the end of the text.
    hi: usize,
    first_bad: Option<usize>,
    /// The last rejecting character before `trail_from`.
    last_bad_before_trail: Option<usize>,
    /// Where the run of closing punctuation that ends the token starts.
    trail_from: usize,
}

impl Token {
    /// Read the token `text[lo..hi]`, which a white space or an end bounds on both sides, in
    /// one pass.
    fn read(text: &str, lo: usize, hi: usize) -> Self {
        count_token_work(hi - lo);
        let mut token = Self {
            lo,
            hi,
            first_bad: None,
            last_bad_before_trail: None,
            trail_from: lo,
        };
        let mut last_bad = None;
        let mut prev_alnum = false;
        let mut chars = text[lo..hi].char_indices().peekable();
        while let Some((k, c)) = chars.next() {
            let i = lo + k;
            let next_alnum = chars.peek().is_some_and(|x| x.1.is_alphanumeric());
            let bad = "/@\\".contains(c) || (c == '.' && (prev_alnum || next_alnum));
            if bad {
                last_bad = Some(i);
                token.first_bad = token.first_bad.or(last_bad);
            }
            if !TRAIL.contains(c) {
                token.trail_from = i + c.len_utf8();
                token.last_bad_before_trail = last_bad;
            }
            prev_alnum = c.is_alphanumeric();
        }
        token
    }
}

/// The token facts of a text, read one token at a time. A match is rejected inside a path,
/// URL, domain, e-mail or handle. The whole whitespace-delimited token decides, so
/// `docs/my-github-repo` and `@my-github` are skipped, and so is `github-hosted`, where the
/// hyphen joins the term to the word next to it.
/// Leading opening punctuation and trailing closing punctuation are not part of the token.
///
/// Nothing is read until a candidate asks. The starts come in order but the ends of one start's
/// candidates do not, so the tokens from the one that holds the start up to the one that holds
/// the furthest end asked so far stay in a window. The window is contiguous and ordered, a
/// frontier marks how far the text is read, and a token goes once the advancing start has
/// passed its end. Each byte is read once, each token enters and leaves the window once, and a
/// lookup is a binary search over the tokens that the longest spelling spans.
struct TokenFacts {
    window: std::cell::RefCell<Window>,
}

/// The tokens read so far that a start can still reach.
struct Window {
    /// Ascending by `lo`, with no gap between them but white space; the first holds or follows
    /// the last start asked.
    tokens: std::collections::VecDeque<Token>,
    /// The offset up to which the text is read: the end of the last token, or the start of the
    /// token after the white space that was skipped.
    frontier: usize,
    /// The last start asked, which can only grow.
    start: usize,
}

impl Window {
    /// The token that holds the offset `at`, or the empty token there when `at` lies between
    /// white space on both sides.
    fn token(&self, at: usize) -> Token {
        let after = self.tokens.partition_point(|t| {
            count_token_work(1);
            t.lo <= at
        });
        after
            .checked_sub(1)
            .map(|i| self.tokens[i])
            .filter(|t| t.hi >= at)
            .unwrap_or(Token {
                lo: at,
                hi: at,
                first_bad: None,
                last_bad_before_trail: None,
                trail_from: at,
            })
    }

    /// Drop the tokens that end before `start`.
    fn evict(&mut self, start: usize) {
        while self.tokens.front().is_some_and(|t| t.hi < start) {
            count_token_work(1);
            self.tokens.pop_front();
        }
    }

    /// Read the tokens up to the one that holds `end`, dropping those that end before `start`.
    fn extend(&mut self, text: &str, start: usize, end: usize) {
        while self.frontier < text.len() && self.frontier <= end {
            let rest = &text[self.frontier..];
            let lo = text.len() - rest.trim_start().len();
            count_token_work(lo - self.frontier);
            if lo > end {
                self.frontier = lo;
                return;
            }
            let hi = text[lo..]
                .find(char::is_whitespace)
                .map_or(text.len(), |p| lo + p);
            count_token_work(1);
            self.tokens.push_back(Token::read(text, lo, hi));
            self.frontier = hi;
            self.evict(start);
        }
    }
}

impl TokenFacts {
    const fn new() -> Self {
        Self {
            window: std::cell::RefCell::new(Window {
                tokens: std::collections::VecDeque::new(),
                frontier: 0,
                start: 0,
            }),
        }
    }

    /// Whether the match at `start..end`, on char boundaries, lies outside a path, URL or handle.
    /// The starts must not decrease from one call to the next.
    fn ok(&self, text: &str, start: usize, end: usize) -> bool {
        count_token_work(1);
        let mut window = self.window.borrow_mut();
        debug_assert!(window.start <= start, "the starts of a text only grow");
        window.start = start;
        window.evict(start);
        window.extend(text, start, end);
        let left = window.token(start);
        if left.first_bad.is_some_and(|b| b < start) {
            return false;
        }
        let right = window.token(end);
        right.last_bad_before_trail.is_none_or(|b| b < end)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::hash::{Hash, Hasher};
    use std::ops::Range;

    use proptest::prelude::*;

    use super::{CasingFinding, TermSet, TokenFacts, first_of_each, left_ok, right_ok};
    use crate::TermEntry;

    /// The token check that the per-text facts replaced, kept as the oracle.
    fn token_ok_scan(text: &str, start: usize, end: usize) -> bool {
        let ts = text[..start].rfind(char::is_whitespace).map_or(0, |p| {
            p + text[p..].chars().next().map_or(1, char::len_utf8)
        });
        let te = text[end..]
            .find(char::is_whitespace)
            .map_or(text.len(), |p| end + p);
        let lead: &str = "([{\"'<`\u{2018}\u{201c}\u{00ab}\u{2039}\u{ff08}\u{300c}\u{300e}\u{3010}";
        let trail: &str = ")]}\"'>,;:!?.`\u{2019}\u{201d}\u{00bb}\u{203a}\u{2026}\u{ff09}\u{300d}\u{300f}\u{3011}\u{3002}\u{ff0c}\u{ff01}\u{ff1f}";
        let mut ts = ts;
        while ts < start && text[ts..].starts_with(|c| lead.contains(c)) {
            ts += text[ts..].chars().next().map_or(1, char::len_utf8);
        }
        let mut te = te;
        while te > end && text[..te].ends_with(|c| trail.contains(c)) {
            te -= text[..te].chars().next_back().map_or(1, char::len_utf8);
        }
        let token = &text[ts..te];
        let (s, e) = (start - ts, end - ts);
        let outside = |i: usize| i < s || i >= e;
        let chars: Vec<(usize, char)> = token.char_indices().collect();
        for (k, &(i, c)) in chars.iter().enumerate() {
            if !outside(i) {
                continue;
            }
            if "/@\\".contains(c) {
                return false;
            }
            if c == '.' {
                let prev_alnum = k
                    .checked_sub(1)
                    .is_some_and(|p| chars[p].1.is_alphanumeric());
                let next_alnum = chars.get(k + 1).is_some_and(|x| x.1.is_alphanumeric());
                // `.github`, `github.com` and `docs.github` are paths or domains.
                if prev_alnum || next_alnum {
                    return false;
                }
            }
        }
        true
    }

    /// The linear scan that the index replaced, kept as the oracle: at each position it tries
    /// every spelling that shares the first byte, longest first and in set order within one
    /// length.
    fn check_casing_linear(set: &TermSet, text: &str, skip: &[Range<usize>]) -> Vec<CasingFinding> {
        struct Surface {
            text: String,
            term: usize,
        }
        let mut by_first: HashMap<u8, Vec<Surface>> = HashMap::new();
        for (i, t) in set.terms.iter().enumerate() {
            for s in std::iter::once(&t.term).chain(t.variants.iter()) {
                if let Some(b) = s.bytes().next() {
                    by_first
                        .entry(b.to_ascii_lowercase())
                        .or_default()
                        .push(Surface {
                            text: s.clone(),
                            term: i,
                        });
                }
            }
        }
        for list in by_first.values_mut() {
            list.sort_by_key(|s| std::cmp::Reverse(s.text.len()));
        }
        let bytes = text.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if !text.is_char_boundary(i) {
                i += 1;
                continue;
            }
            let Some(candidates) = by_first.get(&bytes[i].to_ascii_lowercase()) else {
                i += 1;
                continue;
            };
            let hit = candidates.iter().find(|s| {
                let end = i + s.text.len();
                end <= bytes.len()
                    && text.is_char_boundary(end)
                    && if set.terms[s.term].case_sensitive {
                        &bytes[i..end] == s.text.as_bytes()
                    } else {
                        bytes[i..end].eq_ignore_ascii_case(s.text.as_bytes())
                    }
                    && left_ok(text, i)
                    && right_ok(text, end)
                    && !super::plural_of_words(&s.text, text, end)
                    && token_ok_scan(text, i, end)
            });
            let Some(s) = hit else {
                i += 1;
                continue;
            };
            let end = i + s.text.len();
            let term = &set.terms[s.term];
            let found = &text[i..end];
            let accepted =
                term.ignore_case || found == term.term || term.variants.iter().any(|v| v == found);
            if !accepted && !skip.iter().any(|r| r.start < end && i < r.end) {
                out.push(CasingFinding {
                    span: i..end,
                    found: found.to_owned(),
                    expected: term.term.clone(),
                });
            }
            i = end;
        }
        out
    }

    /// Both orders of an ignore-case lowercase spelling and its capitalised form: the
    /// capitalised one exempts its span, wherever it is declared.
    #[test]
    fn a_later_eligible_spelling_exempts_after_an_ineligible_one() {
        let text = "Seamless upgrades help every team.";
        for order in [["seamless", "Seamless"], ["Seamless", "seamless"]] {
            let set = TermSet::new([entry(order[0], order[0] == "seamless"), {
                entry(order[1], order[1] == "seamless")
            }]);
            assert_eq!(set.exempt_spans(text), vec![0..8], "{order:?}");
            assert!(set.check_casing(text, &[]).is_empty(), "{order:?}");
        }
    }

    /// A plain term (neither ignore-case nor case-sensitive) accepts only its declared
    /// spelling: the check flags the odd casing and no exemption covers it; the declared one is exempt.
    #[test]
    fn a_plain_term_exempts_only_its_declared_spelling() {
        let set = TermSet::new([entry("Seamless", false)]);
        let odd = "seamLess upgrades help every team.";
        assert_eq!(set.exempt_spans(odd), Vec::<Range<usize>>::new());
        assert_eq!(set.check_casing(odd, &[]).len(), 1);
        assert_eq!(set.exempt_spans("Seamless upgrades"), vec![0..8]);
    }

    /// Two eligible plain spellings of one word that differ by case: the first declared wins
    /// the casing check, so the other is flagged and exempts nothing, in either declaration
    /// order, and the winner still exempts.
    #[rstest::rstest]
    #[case::title_case_declared_first("Seamless", "SEAMLESS")]
    #[case::upper_case_declared_first("SEAMLESS", "Seamless")]
    fn a_spelling_the_casing_winner_rejects_does_not_exempt(
        #[case] winner: &str,
        #[case] loser: &str,
    ) {
        let set = TermSet::new([entry(winner, false), entry(loser, false)]);
        let text = format!("{winner} upgrades");
        assert_eq!(set.check_casing(&text, &[]), vec![]);
        assert_eq!(set.exempt_spans(&text), vec![0..8]);
        let text = format!("{loser} upgrades");
        assert_eq!(set.check_casing(&text, &[]).len(), 1);
        assert_eq!(set.exempt_spans(&text), Vec::<Range<usize>>::new());
    }

    /// One term with N variants costs work that grows with N, not with N squared: doubling
    /// the variants at most doubles the construction work, plus a constant. A case-sensitive
    /// term takes the exact-key path, so both kinds are measured, and a counter that stays at
    /// zero cannot pass.
    #[rstest::rstest]
    #[case::plain(false)]
    #[case::case_sensitive(true)]
    fn construction_work_is_linear_in_the_variants(#[case] case_sensitive: bool) {
        let work = |n: usize| {
            let term = TermEntry {
                variants: (0..n).map(|i| format!("Var{i}")).collect(),
                case_sensitive,
                ..entry("Base", false)
            };
            super::CONSTRUCTION.with(|c| c.set(0));
            let set = TermSet::new([term]);
            assert_eq!(set.exempt_spans("Var1 Var0").len(), 2);
            super::CONSTRUCTION.with(Cell::get)
        };
        let (small, large) = (work(500), work(1_000));
        assert!(
            small >= 500,
            "the counter saw {small} units for 500 variants"
        );
        assert!(large <= 2 * small + 16, "{small} for 500, {large} for 1000");
    }

    /// Pins the documented slot-wise rule: the casing check flags `GitHubs` as the longer
    /// spelling, and the shorter `GitHub` plus a plural ending exempts the same bytes.
    #[test]
    fn a_shorter_spelling_may_exempt_bytes_the_longer_one_flags() {
        let set = TermSet::new([entry("GitHub", false), entry("GitHubS", false)]);
        assert_eq!(set.check_casing("GitHubs", &[]).len(), 1);
        assert_eq!(set.exempt_spans("GitHubs"), vec![0..7]);
    }

    #[test]
    fn an_ignore_case_term_exempts_any_casing() {
        let set = TermSet::new([entry("Seamless", true)]);
        assert_eq!(set.exempt_spans("SEAMLESS upgrades"), vec![0..8]);
    }

    #[test]
    fn no_eligible_spelling_exempts_nothing() {
        let set = TermSet::new([entry("seamless", true), entry("upgrades", false)]);
        let spans = set.exempt_spans("Seamless upgrades help every team.");
        assert_eq!(spans, Vec::<Range<usize>>::new());
    }

    /// N terms that declare one ignore-case variant, and M occurrences of it: the exemption
    /// lookup takes a constant number of candidates per occurrence, not N.
    #[test]
    fn exemption_lookup_does_constant_candidate_work_per_occurrence() {
        const TERMS: usize = 200;
        const USES: usize = 50;
        let set = TermSet::new((0..TERMS).map(|i| TermEntry {
            variants: vec!["Seamless".to_owned()],
            ..entry(&format!("term{i}"), true)
        }));
        let text = "Seamless ".repeat(USES);

        super::CANDIDATES.with(|c| c.set(0));
        let spans = set.exempt_spans(&text);

        assert_eq!(spans.len(), USES);
        let taken = super::CANDIDATES.with(Cell::get);
        assert!(taken <= 2 * USES, "{taken} candidates for {USES} uses");
    }

    /// A key that counts each comparison it takes part in.
    struct Counted<'a> {
        value: u32,
        comparisons: &'a Cell<usize>,
    }

    impl PartialEq for Counted<'_> {
        fn eq(&self, other: &Self) -> bool {
            self.comparisons.set(self.comparisons.get() + 1);
            self.value == other.value
        }
    }

    impl Eq for Counted<'_> {}

    impl Hash for Counted<'_> {
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.value.hash(state);
        }
    }

    fn entry(term: &str, ignore_case: bool) -> TermEntry {
        TermEntry {
            term: term.to_owned(),
            variants: Vec::new(),
            kind: None,
            ignore_case,
            case_sensitive: false,
        }
    }

    /// Distinct keys cost a number of comparisons that grows with the input, not with its
    /// square: 4,000 distinct keys take at most 4,000 comparisons, where a scan of the kept
    /// items for each key takes about eight million.
    #[test]
    fn distinct_keys_take_a_linear_number_of_comparisons() {
        let comparisons = Cell::new(0);

        let kept = first_of_each(0..4_000_u32, |&value| Counted {
            value,
            comparisons: &comparisons,
        });

        assert_eq!(kept.len(), 4_000);
        assert!(
            comparisons.get() <= 4_000,
            "{} comparisons",
            comparisons.get()
        );
    }

    /// The first item of each key is kept, in input order, and a later item with that key is
    /// left out.
    #[test]
    fn the_first_item_of_each_key_is_kept_in_input_order() {
        let kept = first_of_each([(1, 'a'), (2, 'b'), (1, 'c'), (3, 'd'), (2, 'e')], |p| p.0);

        assert_eq!(kept, [(1, 'a'), (2, 'b'), (3, 'd')]);
    }

    /// An earlier entry wins over a later one with the same canonical spelling, whatever its
    /// casing mode, so the project's terms win over a plugin's and both over the built-in list.
    #[test]
    fn an_earlier_entry_wins_over_a_later_one_with_the_same_term() {
        let strict_first = TermSet::new([entry("GitHub", false), entry("GitHub", true)]);
        let loose_first = TermSet::new([entry("GitHub", true), entry("GitHub", false)]);

        assert_eq!(strict_first.len(), 1);
        assert_eq!(strict_first.check_casing("on github", &[]).len(), 1);
        assert_eq!(loose_first.check_casing("on github", &[]), Vec::new());
    }

    /// A large set of distinct terms keeps each one, and an empty term is left out.
    #[test]
    fn a_large_set_of_distinct_terms_keeps_each_and_leaves_out_an_empty_one() {
        let entries = (0..50_000).map(|i| entry(&format!("Term{i}"), false));

        let set = TermSet::new(entries.chain([entry("", false)]));

        assert_eq!(set.len(), 50_000);
    }

    /// `count` distinct terms of `len` bytes: `q` and then letters, all of whose second byte is
    /// between `a` and `e`.
    fn q_terms(count: usize, len: u32) -> impl Iterator<Item = TermEntry> {
        (0..count).map(move |n| {
            let mut rest = n;
            let mut term = String::from("q");
            for _ in 1..len {
                term.insert(1, char::from(b'a' + u8::try_from(rest % 26).unwrap_or(0)));
                rest /= 26;
            }
            entry(&term, false)
        })
    }

    /// The work at each position of the text grows with the number of distinct term lengths,
    /// not with the number of terms. Six thousand terms of two lengths share the first byte `q`,
    /// and none matches the text, so each `q` in the text costs at most two comparisons, where a
    /// scan of every term that starts with `q` costs six thousand.
    #[test]
    fn the_work_per_position_grows_with_the_term_lengths_and_not_the_terms() {
        let set = TermSet::new(q_terms(3_000, 4).chain(q_terms(3_000, 5)));
        let text = "The quick queen asked a quiet quiz. ".repeat(100);
        let q_positions = text.matches('q').count();
        super::COMPARISONS.with(|c| c.set(0));

        let found = set.check_casing(&text, &[]);

        let comparisons = super::COMPARISONS.with(std::cell::Cell::get);
        assert_eq!(set.len(), 6_000);
        assert_eq!(found, Vec::new());
        assert!(
            comparisons <= q_positions * 2,
            "{comparisons} comparisons for {q_positions} positions"
        );
    }

    /// A match at each of 200,000 positions of one unit costs work that does not grow with the
    /// text before it. Reading the whole prefix at each match took about 100 GiB of work on
    /// 1 MiB, so the run would end only at the harness timeout.
    #[test]
    fn a_large_unit_of_repeated_matches_is_checked_in_linear_work() {
        let set = TermSet::new([entry("GUID", false)]);
        let text = "GUID ".repeat(1 << 18);

        let found = set.check_casing(&text, &[]);

        assert_eq!(found, Vec::new());
    }

    /// One long whitespace-free line of repeated identifiers, as in minified code: the work of
    /// the token checks grows linearly with the number of identifiers, not with its square.
    #[test]
    fn a_long_token_of_repeated_matches_is_checked_in_linear_work() {
        let set = TermSet::new([entry("GUID", false)]);
        let work = |n: usize| {
            let text = vec!["GUID"; n].join(",");
            super::TOKEN_WORK.with(|c| c.set(0));
            assert_eq!(set.exempt_spans(&text).len(), n);
            let exempt = super::TOKEN_WORK.with(Cell::get);
            super::TOKEN_WORK.with(|c| c.set(0));
            assert_eq!(set.check_casing(&text, &[]), Vec::new());
            (exempt, super::TOKEN_WORK.with(Cell::get))
        };
        let (small, large) = (work(500), work(1000));
        assert!(
            large.0 <= small.0 * 5 / 2,
            "exempt_spans: {small:?} -> {large:?}"
        );
        assert!(
            large.1 <= small.1 * 5 / 2,
            "check_casing: {small:?} -> {large:?}"
        );
    }

    /// The work of the token checks on a text of `n` single-letter words, for a term of `k`
    /// words that matches at every start from the first to the `n - k + 1`th.
    fn window_work(n: usize, k: usize) -> usize {
        let set = TermSet::new([entry(&vec!["A"; k].join(" "), false)]);
        let text = vec!["A"; n].join(" ");
        super::TOKEN_WORK.with(|c| c.set(0));
        assert_eq!(set.exempt_spans(&text).len(), n - k + 1);
        super::TOKEN_WORK.with(Cell::get)
    }

    /// The work does not grow with the reach of the spellings: a term of 256 words, whose
    /// window holds 256 tokens, costs about what a term of 16 words does. Keeping the window
    /// up or looking in it by scan costs the window length at every candidate.
    #[test]
    fn window_work_does_not_grow_with_the_reach_of_the_spellings() {
        let (short, long) = (window_work(4096, 16), window_work(4096, 256));
        assert!(long <= short * 2, "k=16: {short}, k=256: {long}");
    }

    /// The work grows linearly with the text at a fixed reach.
    #[test]
    fn window_work_is_linear_in_the_text() {
        let (small, large) = (window_work(4096, 256), window_work(8192, 256));
        assert!(large <= small * 9 / 4, "4096: {small}, 8192: {large}");
    }

    /// One long token holds many starts, and each start has spellings that end in five different
    /// later tokens, longest first. Each of those tokens holds a `/` after the end of the
    /// spelling, so the match is rejected, and the next end is tried. A token cache of fixed
    /// size drops the start's own token meanwhile and reads the long token again at the next
    /// start, so the work grows with the square of its length. Every term is the rest of the
    /// long token from one start, then the first 1 to 5 of the words that follow it.
    #[test]
    fn starts_with_competing_ends_read_a_long_token_once() {
        let work = |n: usize| {
            let token = vec!["A"; n].join("-");
            let text = format!("{token} B-/ C-/ D-/ E-/ F-/");
            let mut entries = Vec::new();
            for k in 0..n {
                let tail = &token[2 * k..];
                for words in [
                    "B",
                    "B-/ C",
                    "B-/ C-/ D",
                    "B-/ C-/ D-/ E",
                    "B-/ C-/ D-/ E-/ F",
                ] {
                    entries.push(entry(&format!("{tail} {words}"), false));
                }
            }
            let set = TermSet::new(entries);
            super::TOKEN_WORK.with(|c| c.set(0));
            assert_eq!(set.exempt_spans(&text), Vec::<Range<usize>>::new());
            super::TOKEN_WORK.with(Cell::get)
        };
        let (small, large) = (work(100), work(200));
        assert!(large <= small * 5 / 2, "{small} -> {large}");
    }

    /// A piece of text for the token check: letters, every kind of white space, the opening
    /// and closing punctuation of the old check in ASCII and multibyte forms, and the
    /// characters that reject a match, next to alphanumerics.
    fn token_piece() -> impl Strategy<Value = String> {
        let set = |chars: &'static [&'static str]| proptest::sample::select(chars);
        prop_oneof![
            3 => "[a-zA-Z0-9]{1,3}".prop_map(String::from),
            2 => set(&[" ", "\n", "\u{a0}", "\u{2003}", "\u{3000}"]).prop_map(String::from),
            3 => set(&["/", "@", "\\", ".", "-", "_", "é"]).prop_map(String::from),
            2 => set(&[
                "(", "[", "{", "\"", "'", "<", "`", "\u{2018}", "\u{201c}", "\u{ab}", "\u{2039}",
                "\u{ff08}", "\u{300c}", "\u{300e}", "\u{3010}",
            ]).prop_map(String::from),
            3 => set(&[
                ")", "]", "}", ">", ",", ";", ":", "!", "?", "\u{2019}", "\u{201d}", "\u{bb}",
                "\u{203a}", "\u{2026}", "\u{ff09}", "\u{300d}", "\u{300f}", "\u{3011}",
                "\u{3002}", "\u{ff0c}", "\u{ff01}", "\u{ff1f}",
            ]).prop_map(String::from),
        ]
    }

    proptest! {
        /// The per-text facts decide each match as the scan of its token does.
        #[test]
        fn the_token_facts_agree_with_the_token_scan(
            text in proptest::collection::vec(token_piece(), 0..14).prop_map(|v| v.concat()),
        ) {
            let facts = TokenFacts::new();
            let bounds: Vec<usize> = (0..=text.len())
                .filter(|&i| text.is_char_boundary(i))
                .collect();
            for &a in &bounds {
                for &b in bounds.iter().filter(|&&b| b > a) {
                    prop_assert_eq!(facts.ok(&text, a, b), token_ok_scan(&text, a, b), "{:?} {}..{}", text, a, b);
                }
            }
        }
    }

    fn strict(term: &str) -> TermEntry {
        TermEntry {
            case_sensitive: true,
            ..entry(term, false)
        }
    }

    /// Two spellings with the same lowercase form: a case-sensitive one matches only its exact
    /// bytes, and an earlier one wins when both match.
    #[rstest::rstest]
    #[case::the_strict_spelling_does_not_match_another_casing("use Ab here", Some(("Ab", "AB")))]
    #[case::the_earlier_strict_spelling_wins_over_the_loose_one("use ab here", None)]
    #[case::the_loose_spelling_matches_any_casing("use aB here", Some(("aB", "AB")))]
    fn a_case_sensitive_spelling_keeps_its_place_among_spellings_of_one_form(
        #[case] text: &str,
        #[case] finding: Option<(&str, &str)>,
    ) {
        let set = TermSet::new([strict("ab"), entry("AB", false)]);

        let found: Vec<(String, String)> = set
            .check_casing(text, &[])
            .into_iter()
            .map(|f| (f.found, f.expected))
            .collect();

        let expected: Vec<(String, String)> = finding
            .into_iter()
            .map(|(f, e)| (f.to_owned(), e.to_owned()))
            .collect();
        assert_eq!(found, expected);
    }

    /// Words that are prefixes of each other or overlap, with word characters (`_`, digits),
    /// joining punctuation and non-ASCII letters, among them the Kelvin sign, which Unicode
    /// lowercases to an ASCII `k`.
    const WORDS: [&str; 12] = [
        "a",
        "ab",
        "abc",
        "ab c",
        "bc",
        "b_1",
        "é",
        "éb",
        "ßa",
        "\u{212a}a",
        "a.b",
        "a-b",
    ];

    /// `word` with the ASCII letters whose bit in `mask` is set in upper case.
    fn cased(word: &str, mask: u16) -> String {
        word.chars()
            .enumerate()
            .map(|(k, c)| {
                if mask >> (k % 16) & 1 == 1 {
                    c.to_ascii_uppercase()
                } else {
                    c
                }
            })
            .collect()
    }

    /// A spelling: mostly one of [`WORDS`] in some casing, so spellings and the text often share
    /// a lowercase form, and sometimes a short string of arbitrary characters.
    fn spelling() -> impl Strategy<Value = String> {
        let chars = prop::sample::select(vec![
            'a', 'A', 'b', 'B', 'c', '_', '1', '-', ' ', '.', '\'', 'é', 'É', 'ß', 'k', '\u{212a}',
        ]);
        prop_oneof![
            4 => (prop::sample::select(WORDS.as_slice()), any::<u16>())
                .prop_map(|(word, mask)| cased(word, mask)),
            1 => prop::collection::vec(chars, 1..=4).prop_map(|cs| cs.into_iter().collect()),
        ]
    }

    fn entries() -> impl Strategy<Value = Vec<TermEntry>> {
        let one = (
            spelling(),
            prop::collection::vec(spelling(), 0..3),
            any::<bool>(),
            any::<bool>(),
        )
            .prop_map(|(term, variants, ignore_case, case_sensitive)| TermEntry {
                term,
                variants,
                kind: None,
                ignore_case,
                case_sensitive,
            });
        prop::collection::vec(one, 0..10)
    }

    /// A text of spellings joined by separators that end a token or keep it going, such as a
    /// space, a line break, a path or domain character, a possessive or nothing.
    fn document() -> impl Strategy<Value = String> {
        let separator = prop::sample::select(vec![
            " ", " ", "\n", ".", ". ", "/", "@", "'s ", "s ", "-", "_", "1", "", "日", "(",
        ]);
        prop::collection::vec((spelling(), separator), 0..8).prop_map(|parts| {
            parts
                .into_iter()
                .flat_map(|(word, separator)| [word, separator.to_owned()])
                .collect()
        })
    }

    fn skips() -> impl Strategy<Value = Vec<Range<usize>>> {
        prop::collection::vec((0..80_usize, 0..8_usize).prop_map(|(s, n)| s..s + n), 0..3)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2_000))]

        /// The index gives the same findings, in the same order, as the linear scan it replaced.
        #[test]
        fn the_index_finds_what_the_linear_scan_finds(
            entries in entries(),
            text in document(),
            skip in skips(),
        ) {
            let set = TermSet::new(entries);

            prop_assert_eq!(
                set.check_casing(&text, &skip),
                check_casing_linear(&set, &text, &skip)
            );
        }
    }
}
