//! Sentence splitting with abbreviation exceptions and vertical-list structure.
//! A port of the Python reference (`analyze.split_sentences`). Offsets are bytes.

use std::sync::LazyLock;

use slopvac_pcre2::Regex;

use crate::classify::{TextType, classify_text_type};
use crate::lexicon::INITIALISM_SENTENCE_OPENERS;
use crate::pattern::{TextError, find_all, matches_start, re};
use crate::pyrules::{is_digit, is_upper, py_isspace, py_lstrip, py_strip, regex_space};
use crate::tokens::{
    CODE_SPAN, IDENTIFIER, PAREN_SPAN, QUOTED_SPAN, SENTINEL, URL_OR_PATH, WORDLIKE, count_words,
    quote_stream,
};

/// One sentence of a block of text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sentence {
    /// Trimmed sentence text.
    pub text: String,
    /// Byte offset of the first byte in the input.
    pub start: usize,
    /// Byte offset after the last byte in the input.
    pub end: usize,
    /// Words per STE 8.4 to 8.7.
    pub word_count: usize,
    /// Procedural, descriptive or safety.
    pub text_type: TextType,
}

static LIST_MARKER: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:[-*+]|\d+[.)]|[A-Za-z][.)])\s+"));
static COLON_END: LazyLock<Regex> = LazyLock::new(|| re(r":\s*\z"));
/// The reference tests `(?<![A-Za-z.])(?:[A-Za-z]\.){2,}\z` on the prefix ending at each
/// full stop, and a pattern scan from the start of the prefix makes the split quadratic.
/// `runs[i]` is the number of `X.` pairs that end at byte `i`; only a maximal run can pass
/// the lookbehind, because a shorter start follows a full stop.
fn dotted_runs(bytes: &[u8]) -> Vec<usize> {
    let mut runs = vec![0; bytes.len()];
    for i in 1..bytes.len() {
        if bytes[i] == b'.' && bytes[i - 1].is_ascii_alphabetic() {
            runs[i] = 1 + if i >= 2 { runs[i - 2] } else { 0 };
        }
    }
    runs
}

/// Whether the prefix `bytes[..=index]` ends in a dotted initialism such as `e.g.`.
fn ends_in_dotted_initialism(bytes: &[u8], runs: &[usize], index: usize, work: &mut Work) -> bool {
    work.tick(1);
    let pairs = runs[index];
    if pairs < 2 {
        return false;
    }
    let start = index + 1 - 2 * pairs;
    work.tick(1);
    start == 0 || !(bytes[start - 1].is_ascii_alphabetic() || bytes[start - 1] == b'.')
}

/// Protected spans sorted by start, with a running maximum of their ends so that the first
/// span containing a byte is a binary search instead of a scan.
struct Protected {
    ranges: Vec<(usize, usize)>,
    max_end: Vec<usize>,
}

impl Protected {
    fn new(ranges: Vec<(usize, usize)>) -> Self {
        let mut top = 0;
        let max_end = ranges
            .iter()
            .map(|&(_, e)| {
                top = top.max(e);
                top
            })
            .collect();
        Self { ranges, max_end }
    }

    /// End of the first span (in start order) with `start <= index < end`.
    fn end_containing(&self, index: usize, work: &mut Work) -> Option<usize> {
        let starts = self.ranges.partition_point(|&(s, _)| {
            work.tick(1);
            s <= index
        });
        let first = self.max_end.partition_point(|&e| {
            work.tick(1);
            e <= index
        });
        (first < starts).then(|| self.ranges[first].1)
    }
}

static INITIALISM_OPENER: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Z][a-z]*\b"));

fn is_closer(c: char) -> bool {
    matches!(c, '"' | '\'' | '”' | '’' | ')' | ']')
}

fn protected_ranges(text: &str) -> Result<Vec<(usize, usize)>, TextError> {
    let mut ranges = Vec::new();
    for pattern in [&*CODE_SPAN, &*PAREN_SPAN, &*URL_OR_PATH, &*IDENTIFIER] {
        ranges.extend(find_all(pattern, text)?);
    }
    // Quotes are read on the stream the count reads them in, so a cut never falls inside a
    // quote the count sees as one, and a quote the count does not see is not protected.
    // A text with no quote delimiter has no quoted span, so the stream is never built.
    if let Some(quotes) = quote_stream(text)? {
        ranges.extend(
            find_all(&QUOTED_SPAN, &quotes.stream)?
                .into_iter()
                .map(|(start, end)| (quotes.source(start), quotes.source(end))),
        );
    }
    ranges.sort_unstable();
    Ok(ranges)
}

/// Python's `re.match(r"([A-Z][a-z]*)\b", text)` against the closed-class opener list.
fn is_initialism_opener(text: &str) -> Result<bool, TextError> {
    Ok(find_all(&INITIALISM_OPENER, text)?
        .first()
        .is_some_and(|&(start, end)| INITIALISM_SENTENCE_OPENERS.contains(&&text[start..end])))
}

/// Per-chunk lookup tables, built in one pass each.
struct Scan {
    protected: Protected,
    runs: Vec<usize>,
    /// Whether a masked code span may open a sentence. Only a test turns it off.
    code_span_opens: bool,
}

/// Whether the text since the last cut holds word-like text. Each byte is read once between
/// two cuts, so the check adds no rescan of the prefix.
struct LeftWords {
    checked: usize,
    found: bool,
}

impl LeftWords {
    fn reset(&mut self, at: usize) {
        *self = Self {
            checked: at,
            found: false,
        };
    }

    fn up_to(&mut self, text: &str, index: usize, work: &mut Work) -> Result<bool, TextError> {
        if !self.found && self.checked < index {
            work.tick(index - self.checked);
            self.found = WORDLIKE.is_match(&text[self.checked..index])?;
            self.checked = index;
        }
        Ok(self.found)
    }
}

fn terminal_cut(
    text: &str,
    index: usize,
    scan: &Scan,
    left: &mut LeftWords,
    work: &mut Work,
) -> Result<Option<usize>, TextError> {
    let mut protected_end = None;
    if let Some(end) = scan.protected.end_containing(index, work) {
        if !text[index + 1..end].trim_matches(is_closer).is_empty() {
            return Ok(None);
        }
        protected_end = Some(end);
    }
    if text.as_bytes()[index] == b'.'
        && ends_in_dotted_initialism(text.as_bytes(), &scan.runs, index, work)
    {
        // Python measures this gap with `re.match(r"\s*", ...)`: regex whitespace.
        let rest = &text[index + 1..];
        let gap_len = rest.find(|c| !regex_space(c)).unwrap_or(rest.len());
        let (gap, remainder) = rest.split_at(gap_len);
        // A code span after a dotted initialism never opens a sentence, at any gap width.
        // The opener below skips `str.isspace` white space, so this check skips the same.
        if py_lstrip(rest).starts_with(SENTINEL) {
            return Ok(None);
        }
        if !remainder.is_empty()
            && gap.chars().count() < 2
            && (gap != " " || !is_initialism_opener(remainder)?)
        {
            return Ok(None);
        }
    }
    let mut end = protected_end.unwrap_or(index + 1);
    while let Some(c) = text[end..].chars().next() {
        if !is_closer(c) {
            break;
        }
        end += c.len_utf8();
    }
    if text[end..].chars().next().is_some_and(|c| !py_isspace(c)) {
        return Ok(None);
    }
    // A masked code span opens a sentence too, a deliberate departure from the reference,
    // but only when word-like text lies on both sides: since the last cut, and after the
    // span before the next terminal mark. So the cut never leaves a piece without words
    // that the split would drop. The span must also follow regex white space: the left
    // piece ends at the mark, and a step number such as `a.` is only one when `\s` follows
    // it, which U+001C to U+001F do not satisfy, so the count would lose a word there.
    let next = py_lstrip(&text[end..]);
    // The two openers below take a full stop that ends plain text, never one that closes a
    // quoted or protected span such as `"done."`.
    let plain_period =
        text.as_bytes()[index] == b'.' && protected_end.is_none() && end == index + 1;
    Ok(match next.chars().next() {
        None => Some(end),
        Some(c) if is_upper(c) || is_digit(c) => Some(end),
        Some(SENTINEL) if code_span_opens_here(text, end, index, scan, left, work)? => Some(end),
        Some(_) if plain_period && opens_after_plain_period(next, &text[..index]) => Some(end),
        Some(_) => None,
    })
}

/// Whether a masked code span after the mark at `index` opens a sentence: it follows regex
/// white space, and word-like text lies on both sides.
fn code_span_opens_here(
    text: &str,
    end: usize,
    index: usize,
    scan: &Scan,
    left: &mut LeftWords,
    work: &mut Work,
) -> Result<bool, TextError> {
    Ok(scan.code_span_opens
        && text[end..].chars().next().is_some_and(regex_space)
        && left.up_to(text, index, work)?
        && words_before_terminal(py_lstrip(&text[end..]), work)?)
}

/// Whether the text after a plain period opens a sentence although it starts with neither a
/// capital nor a digit: a numbered alternative, or a lowercase name that a verb follows.
fn opens_after_plain_period(next: &str, before: &str) -> bool {
    if next.starts_with('(') {
        return numbered_alternative(next);
    }
    is_plain_word_end(before) && opens_a_clause(next)
}

/// Whether `next` opens a numbered alternative, `(2) A ...`: one or two digits in
/// parentheses, so `(1)` to `(99)`, then white space and a capitalised word. The capital
/// keeps `Fig. (2) shows` style references whole.
fn numbered_alternative(next: &str) -> bool {
    let Some(rest) = next.strip_prefix('(') else {
        return false;
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let Some(after) = rest[digits..].strip_prefix(')') else {
        return false;
    };
    (1..=2).contains(&digits)
        && !rest.starts_with('0')
        && after.chars().next().is_some_and(py_isspace)
        && py_lstrip(after).chars().next().is_some_and(is_upper)
}

/// Abbreviations that end in a period and are followed by a lowercase word.
const LOWERCASE_ABBREVIATIONS: &[&str] = &[
    "etc", "vs", "cf", "avg", "excl", "eq", "op", "cit", "ibid", "approx", "resp", "incl", "esp",
    "ca", "viz", "inc", "ltd", "dept", "est", "min", "max", "misc", "ver", "vol", "pp", "ed",
    "eds", "al", "fig", "figs", "sec", "secs", "ch", "no", "nos", "ex", "tel", "ext", "ref",
    "refs",
];

/// Auxiliaries and modals that read as the finite verb of a clause.
const CLAUSE_AUXILIARIES: &[&str] = &[
    "is", "are", "was", "were", "has", "have", "had", "do", "does", "did", "can", "could", "will",
    "would", "shall", "should", "may", "might", "must",
];

/// Whether the text before a period ends in an ordinary lowercase ASCII word of at least
/// three letters that is no listed abbreviation. A shorter word, a capitalised one, a number
/// or a listed abbreviation keeps the sentence whole.
fn is_plain_word_end(before: &str) -> bool {
    let start = before
        .trim_end_matches(|c: char| c.is_ascii_lowercase())
        .len();
    let word = &before[start..];
    word.len() >= 3
        && before[..start].chars().next_back().is_none_or(|c| {
            py_isspace(c) || matches!(c, '(' | '"' | '\'' | '\u{201c}' | '\u{2018}' | '*' | '_')
        })
        && !LOWERCASE_ABBREVIATIONS.contains(&word)
}

/// Whether `next` opens a clause with a lowercase name as its subject: a whole lowercase ASCII
/// token (`slopvac`, `draw.io`, `crossbeam-channel`), white space, then a word that reads as
/// a finite verb. An abbreviation is followed by the rest of its phrase (`ref. below`,
/// `approx. ten`), which this verb test rejects. The test is lexical: an auxiliary or modal,
/// or a word that ends in `-s` as a third-person verb does (not `-ss`, `-us` or `-is`). A
/// plural noun has the same ending, so a compound subject such as `draw.io files have` passes
/// too.
fn opens_a_clause(next: &str) -> bool {
    let token_len = next
        .find(|c: char| {
            !(c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_'))
        })
        .unwrap_or(next.len());
    let (token, rest) = next.split_at(token_len);
    token.starts_with(|c: char| c.is_ascii_lowercase())
        && !token.ends_with(['.', '-'])
        && rest.chars().next().is_some_and(py_isspace)
        && reads_as_finite_verb(py_lstrip(rest))
}

/// Whether `text` starts with a whole lowercase ASCII word that reads as a finite verb.
fn reads_as_finite_verb(text: &str) -> bool {
    let len = text
        .find(|c: char| !c.is_ascii_lowercase())
        .unwrap_or(text.len());
    let (word, rest) = text.split_at(len);
    let mut tail = rest.chars();
    let whole = tail.next().is_none_or(|c| {
        py_isspace(c) || (c.is_ascii_punctuation() && !matches!(c, '-' | '_' | '\''))
    }) && !(rest.starts_with('.')
        && tail.next().is_some_and(|c| !py_isspace(c) && !is_closer(c)));
    whole
        && (CLAUSE_AUXILIARIES.contains(&word)
            || (word.len() >= 3
                && word.ends_with('s')
                && !["ss", "us", "is"].iter().any(|end| word.ends_with(end))))
}

/// Whether `text` holds word-like text before its first `.`, `!` or `?`. The scan stops at
/// that mark, so each mark is read by at most one scan.
fn words_before_terminal(text: &str, work: &mut Work) -> Result<bool, TextError> {
    let stop = text.find(['.', '!', '?']).unwrap_or(text.len());
    work.tick(stop);
    Ok(WORDLIKE.is_match(&text[..stop])?)
}

/// Python's `str.splitlines(keepends=True)` line breaks.
fn split_lines(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut iter = text.char_indices().peekable();
    while let Some((i, c)) = iter.next() {
        let mut end = None;
        match c {
            '\r' => {
                end = Some(if iter.peek().is_some_and(|&(_, n)| n == '\n') {
                    iter.next();
                    i + 2
                } else {
                    i + 1
                });
            }
            '\n' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}'
            | '\u{2029}' => end = Some(i + c.len_utf8()),
            _ => {}
        }
        if let Some(e) = end {
            out.push((start, &text[start..e]));
            start = e;
        }
    }
    if start < text.len() {
        out.push((start, &text[start..]));
    }
    out
}

/// For each line index, whether the non-empty lines after it exist and all start with a
/// list marker.
struct ListItemSuffixes {
    /// `(any non-empty line from here on, all of them are list items)` per line index.
    from: Vec<(bool, bool)>,
}

impl ListItemSuffixes {
    fn all_items_after(&self, index: usize) -> bool {
        let (any, all) = self.from[index + 1];
        any && all
    }
}

fn list_item_suffixes(
    lines: &[(usize, &str)],
    work: &mut Work,
) -> Result<ListItemSuffixes, TextError> {
    let mut from = vec![(false, true); lines.len() + 1];
    for (k, (_, line)) in lines.iter().enumerate().rev() {
        work.tick(1);
        let part = py_strip(line);
        from[k] = if part.is_empty() {
            from[k + 1]
        } else {
            (true, from[k + 1].1 && matches_start(&LIST_MARKER, part)?)
        };
    }
    Ok(ListItemSuffixes { from })
}

/// Split a lead-in and its list items, keeping each item's source offset.
fn split_vertical_list<'a>(
    text: &'a str,
    work: &mut Work,
) -> Result<Vec<(&'a str, usize)>, TextError> {
    let lines = split_lines(text);
    if lines.len() < 2 {
        return Ok(vec![(text, 0)]);
    }
    let mut items = None;
    for (index, (_, line)) in lines.iter().enumerate() {
        let body = line.trim_end_matches(['\r', '\n']);
        if !COLON_END.is_match(body)? {
            continue;
        }
        // One backward pass answers "are all non-empty lines from here on list items".
        let items = match &items {
            Some(items) => items,
            None => items.insert(list_item_suffixes(&lines, work)?),
        };
        if !items.all_items_after(index) {
            continue;
        }
        let mut tail: Vec<(usize, &str)> = Vec::new();
        for (k, (_, l)) in lines[index + 1..].iter().enumerate() {
            work.tick(1);
            let part = py_strip(l);
            if !part.is_empty() {
                tail.push((index + 1 + k, part));
            }
        }
        let head_end = lines[index].0 + lines[index].1.len();
        let head_all = &text[..head_end];
        // Divergence from the Python reference, which reports offset 0 here even when
        // the text starts with whitespace. See tests/fixtures/divergences.md.
        let lead = head_all.len() - py_lstrip(head_all).len();
        let mut result = vec![(py_strip(head_all), lead)];
        for (line_index, part) in tail {
            let (offset, raw) = lines[line_index];
            let leading = raw.len() - py_lstrip(raw).len();
            result.push((part, offset + leading));
        }
        return Ok(result);
    }
    Ok(vec![(text, 0)])
}

/// Sentence records built on this thread, for the tests that bound allocation.
#[cfg(feature = "work-counters")]
mod counted {
    use std::cell::Cell;

    thread_local! {
        static BUILT: Cell<usize> = const { Cell::new(0) };
        static CUTS: Cell<usize> = const { Cell::new(0) };
        static LIVE: Cell<usize> = const { Cell::new(0) };
        static PEAK: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn cut() {
        CUTS.with(|c| c.set(c.get() + 1));
    }

    pub(super) fn take_cuts() -> usize {
        CUTS.with(|c| c.replace(0))
    }

    /// The records the caller of the splitter holds now.
    pub(super) fn live(n: usize) {
        LIVE.with(|c| c.set(n));
    }

    pub(super) fn take_peak() -> usize {
        PEAK.with(|c| c.replace(0))
    }

    /// A record is being built: it and the records held now are alive together.
    pub(super) fn built() {
        BUILT.with(|c| c.set(c.get() + 1));
        let alive = LIVE.with(Cell::get) + 1;
        PEAK.with(|c| c.set(c.get().max(alive)));
    }

    pub(super) fn take() -> usize {
        BUILT.with(|c| c.replace(0))
    }
}

#[cfg(not(feature = "work-counters"))]
mod counted {
    #[inline(always)]
    pub(super) fn built() {}

    #[inline(always)]
    pub(super) fn cut() {}

    #[inline(always)]
    pub(super) fn live(_n: usize) {}
}

/// The sentence records [`split_sentences`] and [`split_sentences_within`] built on this
/// thread since the last call. A test that lints a document of very short sentences and
/// reads the count shows whether the split stops at its limit or builds every sentence first.
#[cfg(feature = "work-counters")]
#[doc(hidden)]
#[must_use]
pub fn take_sentences_built() -> usize {
    counted::take()
}

/// The sentence boundaries the splitter found on this thread since the last call. A split
/// that stops at its limit finds about that many, and one that finds every boundary before it
/// checks the limit finds them all.
#[cfg(feature = "work-counters")]
#[doc(hidden)]
#[must_use]
pub fn take_cuts_found() -> usize {
    counted::take_cuts()
}

/// The most sentence records alive at once on this thread since the last call: the records the
/// caller of a split held, and the one being built. It is sampled when a record is built.
#[cfg(feature = "work-counters")]
#[doc(hidden)]
#[must_use]
pub fn take_peak_sentences_held() -> usize {
    counted::take_peak()
}

/// Split prose into sentences, applying vertical-list structure before punctuation.
pub fn split_sentences(text: &str) -> Result<Vec<Sentence>, TextError> {
    split_sentences_counted(text, &mut Work::default())
}

/// Split prose as [`split_sentences`] does, but stop as soon as more than `max` sentences
/// are found, so the result never holds more than `max`. Returns `None` in that case.
///
/// # Errors
/// Returns a [`TextError`] when a pattern fails.
pub fn split_sentences_within(text: &str, max: usize) -> Result<Option<Vec<Sentence>>, TextError> {
    split_limited(text, &mut Work::default(), max)
}

/// Units of scanning the splitter does outside the single pass each pattern makes over a
/// chunk. One unit is a byte handed to a matcher, a span or table entry visited by a
/// lookup, or a line visited while building a list tail. Tests bound it by the input
/// length, so a hot path that scans per terminator or per line shows up as a large count.
#[derive(Debug, Default)]
struct Work(usize);

impl Work {
    fn tick(&mut self, units: usize) {
        self.0 += units;
    }
}

fn split_sentences_counted(text: &str, work: &mut Work) -> Result<Vec<Sentence>, TextError> {
    Ok(split_limited(text, work, usize::MAX)?.unwrap_or_default())
}

/// A sentence the splitter found and has not built: the caller decides whether to build it.
struct Pending<'a> {
    part: &'a str,
    start: usize,
    end: usize,
}

impl Pending<'_> {
    /// Build the record: copy the text and read its word count and type.
    fn build(&self) -> Result<Sentence, TextError> {
        counted::built();
        Ok(Sentence {
            text: self.part.to_owned(),
            start: self.start,
            end: self.end,
            word_count: count_words(self.part)?,
            text_type: classify_text_type(self.part)?,
        })
    }
}

/// The sentence in `start..end` of `chunk`, which starts at `chunk_offset` in the text, or
/// `None` when it holds no word. Nothing is built or classified.
fn sentence_in(
    chunk: &str,
    chunk_offset: usize,
    start: usize,
    end: usize,
) -> Result<Option<Pending<'_>>, TextError> {
    let raw = chunk.get(start..end).unwrap_or_default();
    let part = py_strip(raw);
    let leading = raw.len() - py_lstrip(raw).len();
    let absolute = chunk_offset + start + leading;
    if part.is_empty() || !WORDLIKE.is_match(part)? {
        return Ok(None);
    }
    Ok(Some(Pending {
        part,
        start: absolute,
        end: absolute + part.len(),
    }))
}

/// Hand each sentence of `text` to `visit` as the splitter finds it, before it is built, and
/// stop when `visit` returns `false`. Nothing is held between sentences, so the caller decides
/// what to build and keep, and a record it refuses is never built.
fn each_sentence(
    text: &str,
    work: &mut Work,
    visit: impl FnMut(Pending<'_>) -> Result<bool, TextError>,
) -> Result<(), TextError> {
    each_sentence_with(text, work, true, visit)
}

/// [`each_sentence`], with the code-span opener on or off. Only the property test turns it
/// off, to compare the word totals of both splits.
fn each_sentence_with(
    text: &str,
    work: &mut Work,
    code_span_opens: bool,
    mut visit: impl FnMut(Pending<'_>) -> Result<bool, TextError>,
) -> Result<(), TextError> {
    counted::live(0);
    if py_strip(text).is_empty() {
        return Ok(());
    }
    for (chunk, chunk_offset) in split_vertical_list(text, work)? {
        work.tick(chunk.len());
        let scan = Scan {
            protected: Protected::new(protected_ranges(chunk)?),
            runs: dotted_runs(chunk.as_bytes()),
            code_span_opens,
        };
        let mut left = LeftWords {
            checked: 0,
            found: false,
        };
        let mut start = 0;
        let mut index = 0;
        while index < chunk.len() {
            let c = chunk[index..]
                .chars()
                .next()
                .expect("index on a char boundary");
            if matches!(c, '.' | '!' | '?')
                && let Some(end) = terminal_cut(chunk, index, &scan, &mut left, work)?
            {
                counted::cut();
                left.reset(end);
                if let Some(found) = sentence_in(chunk, chunk_offset, start, end)?
                    && !visit(found)?
                {
                    return Ok(());
                }
                start = end;
                index = end;
                continue;
            }
            index += c.len_utf8();
        }
        if let Some(found) = sentence_in(chunk, chunk_offset, start, chunk.len())?
            && !visit(found)?
        {
            return Ok(());
        }
    }
    Ok(())
}

/// The sentences of `text`, or `None` when there are more than `max`. The first sentence past
/// `max` is not built.
fn split_limited(
    text: &str,
    work: &mut Work,
    max: usize,
) -> Result<Option<Vec<Sentence>>, TextError> {
    let mut out = Vec::new();
    let mut over = false;
    each_sentence(text, work, |found| {
        if out.len() >= max {
            over = true;
            return Ok(false);
        }
        counted::live(out.len());
        out.push(found.build()?);
        Ok(true)
    })?;
    Ok((!over).then_some(out))
}

/// The last `keep` sentences of `text`, nearest last, as [`split_sentences`] splits it, held
/// at most `keep` at a time whatever the length of the text. The oldest record leaves before
/// the next is built, so a record is never alive beside a full window.
///
/// # Errors
/// Returns a [`TextError`] when a pattern fails.
pub fn split_sentences_tail(text: &str, keep: usize) -> Result<Vec<Sentence>, TextError> {
    let mut tail = std::collections::VecDeque::new();
    if keep == 0 {
        return Ok(Vec::new());
    }
    each_sentence(text, &mut Work::default(), |found| {
        if tail.len() >= keep {
            tail.pop_front();
        }
        counted::live(tail.len());
        tail.push_back(found.build()?);
        Ok(true)
    })?;
    Ok(tail.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "test: compares the limited split with the unlimited one on a short text"
    )]
    fn splitting_within_a_limit_stops_past_it_and_matches_the_plain_split_under_it() {
        let text = "Go on. Stop it. Wait.";
        assert_eq!(split_sentences_within(text, 2).unwrap(), None);
        assert_eq!(
            split_sentences_within(text, 3).unwrap(),
            Some(split_sentences(text).unwrap())
        );
    }

    #[cfg(feature = "work-counters")]
    #[test]
    fn a_limit_of_zero_builds_no_record() {
        let _ = take_sentences_built();
        assert_eq!(split_sentences_within("Go on. Stop it.", 0).unwrap(), None);
        assert_eq!(take_sentences_built(), 0);
    }

    #[cfg(feature = "work-counters")]
    #[test]
    fn a_tail_of_zero_holds_no_record() {
        let _ = take_peak_sentences_held();
        assert_eq!(split_sentences_tail("Go on. Stop it.", 0).unwrap(), []);
        assert_eq!(take_peak_sentences_held(), 0);
    }

    #[cfg(feature = "work-counters")]
    #[test]
    fn a_tail_of_two_never_holds_more_than_two_records_while_it_builds_the_next() {
        // Five sentences, a window of two: each later one is built after the oldest left.
        let _ = take_peak_sentences_held();
        let got = split_sentences_tail("One a. Two b. Three c. Four d. Five e.", 2).unwrap();
        let text: Vec<&str> = got.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(text, ["Four d.", "Five e."]);
        assert_eq!(take_peak_sentences_held(), 2);
    }

    fn texts(text: &str) -> Vec<String> {
        split_sentences_within(text, 8)
            .unwrap()
            .unwrap()
            .into_iter()
            .map(|s| s.text)
            .collect()
    }

    #[rstest::rstest]
    #[case::numbered_alternative(
        "The tool could print the path. (2) A scrubbed error names the file.",
        &["The tool could print the path.", "(2) A scrubbed error names the file."],
    )]
    #[case::numbered_alternative_after_a_tab(
        "Use the file. (2)\tPrint it.",
        &["Use the file.", "(2)\tPrint it."],
    )]
    #[case::numbered_alternative_with_two_digits(
        "Use the file. (10) Print it.",
        &["Use the file.", "(10) Print it."],
    )]
    #[case::numbered_zero("Use the file. (0) Print it.", &["Use the file. (0) Print it."])]
    #[case::numbered_leading_zero("Use the file. (01) Print it.", &["Use the file. (01) Print it."])]
    #[case::numbered_one("Use the file. (1) Print it.", &["Use the file.", "(1) Print it."])]
    #[case::numbered_ninety_nine("Use the file. (99) Print it.", &["Use the file.", "(99) Print it."])]
    #[case::quote_closer_after_the_period(
        "The \"Build complete\nand ready.\" label marks the end.",
        &["The \"Build complete\nand ready.\" label marks the end."],
    )]
    #[case::bracket_closer_after_the_period(
        "The (Build complete\nand ready.) label marks the end.",
        &["The (Build complete\nand ready.) label marks the end."],
    )]
    #[case::avg("The avg. worker runs for five minutes.", &["The avg. worker runs for five minutes."])]
    #[case::excl("See excl. page has the figure.", &["See excl. page has the figure."])]
    #[case::eq("See eq. page has the figure.", &["See eq. page has the figure."])]
    #[case::op("See op. page has the figure.", &["See op. page has the figure."])]
    #[case::cit("See cit. page has the figure.", &["See cit. page has the figure."])]
    #[case::ibid("See ibid. page has the figure.", &["See ibid. page has the figure."])]
    #[case::min("See min. page has the figure.", &["See min. page has the figure."])]
    #[case::max("See max. page has the figure.", &["See max. page has the figure."])]
    #[case::sec("See sec. page has the figure.", &["See sec. page has the figure."])]
    #[case::est("See est. page has the figure.", &["See est. page has the figure."])]
    #[case::dept("See dept. page has the figure.", &["See dept. page has the figure."])]
    #[case::misc("See misc. page has the figure.", &["See misc. page has the figure."])]
    #[case::fig("See fig. page has the figure.", &["See fig. page has the figure."])]
    #[case::vol("See vol. page has the figure.", &["See vol. page has the figure."])]
    #[case::ch("See ch. page has the figure.", &["See ch. page has the figure."])]
    #[case::pp("See pp. page has the figure.", &["See pp. page has the figure."])]
    #[case::ed("See ed. page has the figure.", &["See ed. page has the figure."])]
    #[case::identifier_dot_in_the_verb(
        "The spec. for crates.io covers this behavior.",
        &["The spec. for crates.io covers this behavior."],
    )]
    #[case::installer("Use an installer. uv works.", &["Use an installer.", "uv works."])]
    #[case::numbered_three_digits("Use the file. (100) Print it.", &["Use the file. (100) Print it."])]
    #[case::numbered_after_a_question(
        "Is it the path? (2) A scrubbed error names the file.",
        &["Is it the path? (2) A scrubbed error names the file."],
    )]
    #[case::numbered_after_an_exclamation(
        "Stop the job! (2) A scrubbed error names the file.",
        &["Stop the job! (2) A scrubbed error names the file."],
    )]
    #[case::name_after_a_period(
        "The check needs no registry host. slopvac reports a damaged store.",
        &["The check needs no registry host.", "slopvac reports a damaged store."],
    )]
    #[case::name_and_an_auxiliary(
        "The build needs one installer. uv is that installer.",
        &["The build needs one installer.", "uv is that installer."],
    )]
    #[case::docutils(
        "The parser reads the file. docutils builds the tree.",
        &["The parser reads the file.", "docutils builds the tree."],
    )]
    #[case::dotted_name(
        "The editor saves the file. draw.io opens it again.",
        &["The editor saves the file.", "draw.io opens it again."],
    )]
    #[case::dotted_name_and_a_plural_subject(
        "It adds limits and reasons. draw.io files have no prose.",
        &["It adds limits and reasons.", "draw.io files have no prose."],
    )]
    #[case::hyphenated_name(
        "Dedicated threads handle waiting work. crossbeam-channel connects them.",
        &["Dedicated threads handle waiting work.", "crossbeam-channel connects them."],
    )]
    #[case::possessive_name(
        "That is all the contract accepts. glibc's execvp also runs it.",
        &["That is all the contract accepts. glibc's execvp also runs it."],
    )]
    #[case::mixed_case_name(
        "It runs on one host. macOS lacks it.",
        &["It runs on one host. macOS lacks it."],
    )]
    #[case::name_and_a_comma(
        "It covers the rows. stdin, the flags and the hooks have a bead.",
        &["It covers the rows. stdin, the flags and the hooks have a bead."],
    )]
    #[case::ref_below("See ref. below before you proceed.", &["See ref. below before you proceed."])]
    #[case::ref_before_a_verb("See ref. details are pending.", &["See ref. details are pending."])]
    #[case::unlisted_abbreviation(
        "Read the doc. below before you proceed.",
        &["Read the doc. below before you proceed."],
    )]
    #[case::quoted_period(
        "Use the \"done.\" label when the job finishes.",
        &["Use the \"done.\" label when the job finishes."],
    )]
    #[case::quoted_period_before_a_verb(
        "The \"done.\" label marks the end.",
        &["The \"done.\" label marks the end."],
    )]
    #[case::approx("It takes approx. ten minutes to run.", &["It takes approx. ten minutes to run."])]
    #[case::incl("The price incl. tax is shown.", &["The price incl. tax is shown."])]
    #[case::resp(
        "Set the flags to on and off resp. before the run.",
        &["Set the flags to on and off resp. before the run."],
    )]
    #[case::ca("The site dates from ca. the third century.", &["The site dates from ca. the third century."])]
    // A digit opens a sentence in the reference too ("read No. 5 carefully").
    #[case::no_and_a_number("See item no. 5 in the list.", &["See item no.", "5 in the list."])]
    #[case::non_ascii_opener(
        "Check the file. \u{A7CF} reads the rest.",
        &["Check the file. \u{A7CF} reads the rest."],
    )]
    #[case::e_g("Use a tool, e.g. foo, for it.", &["Use a tool, e.g. foo, for it."])]
    #[case::i_e("Use one tool, i.e. x, for it.", &["Use one tool, i.e. x, for it."])]
    #[case::etc("It has cats, dogs, etc. and birds.", &["It has cats, dogs, etc. and birds."])]
    #[case::etc_before_a_verb("It has cats, dogs, etc. birds are fine.", &["It has cats, dogs, etc. birds are fine."])]
    #[case::version("Upgrade to v3.0.0 rc builds today.", &["Upgrade to v3.0.0 rc builds today."])]
    #[case::figure_reference("See Fig. (2) shows the layout.", &["See Fig. (2) shows the layout."])]
    #[case::ellipsis("It waits... then it goes on.", &["It waits... then it goes on."])]
    #[case::url("Read https://example.com/a.b for it.", &["Read https://example.com/a.b for it."])]
    #[case::file_name("Open draw.io files in the editor.", &["Open draw.io files in the editor."])]
    #[case::short_word("It is on. uv is it.", &["It is on. uv is it."])]
    #[case::capitalised_word("It is Rust. uv is it.", &["It is Rust. uv is it."])]
    fn sentence_boundaries_before_a_name_or_a_numbered_alternative(
        #[case] text: &str,
        #[case] want: &[&str],
    ) {
        assert_eq!(texts(text), want);
    }

    #[test]
    fn a_sentence_starts_at_a_leading_code_span() {
        let text = "Every other row takes only the Rust tag. \0 lists the pending rows, \
                    and \0 keeps it equal to the matrix.";
        assert_eq!(
            texts(text),
            [
                "Every other row takes only the Rust tag.",
                "\0 lists the pending rows, and \0 keeps it equal to the matrix.",
            ]
        );
    }

    #[test]
    fn a_dotted_initialism_before_a_code_span_keeps_its_sentence() {
        assert_eq!(
            texts("Set a flag, e.g. \0 for the run."),
            ["Set a flag, e.g. \0 for the run."]
        );
    }

    #[test]
    fn a_dotted_initialism_two_spaces_before_a_code_span_keeps_its_sentence() {
        assert_eq!(
            texts("Set a flag, e.g.  \0 for the run."),
            ["Set a flag, e.g.  \0 for the run."]
        );
    }

    #[test]
    fn a_dotted_initialism_before_a_unit_separator_and_a_code_span_keeps_its_sentence() {
        // U+001F is not regex white space, so the reference gap stops before it.
        assert_eq!(
            texts("Set a flag, e.g.  \u{1f}\0 for the run."),
            ["Set a flag, e.g.  \u{1f}\0 for the run."]
        );
    }

    #[test]
    fn a_code_span_opens_a_sentence_only_when_words_follow_it() {
        let cases: [(&str, &[&str]); 10] = [
            ("\0. \0 runs.", &["\0. \0 runs."]),
            ("Run it! \0. \0 runs.", &["Run it! \0.", "\0 runs."]),
            ("Run this command. \0", &["Run this command. \0"]),
            ("Run it. \0 \0.", &["Run it. \0 \0."]),
            ("Run it. \0. Then stop.", &["Run it. \0.", "Then stop."]),
            ("Run it. \0 runs.", &["Run it.", "\0 runs."]),
            ("Run it.) \0 runs.", &["Run it.)", "\0 runs."]),
            ("Run it.\" \0", &["Run it.\" \0"]),
            (
                "Café ouvert. \0 é ouvert.",
                &["Café ouvert.", "\0 é ouvert."],
            ),
            ("Café ouvert. \0 — .", &["Café ouvert. \0 — ."]),
        ];
        for (text, want) in cases {
            assert_eq!(texts(text), want, "{text:?}");
        }
    }

    /// The document word total of a split, with the code-span opener on or off: the sum of
    /// the sentence word counts, as the engine reports it.
    fn words(text: &str, code_span_opens: bool) -> usize {
        let mut total = 0;
        each_sentence_with(text, &mut Work::default(), code_span_opens, |found| {
            total += count_words(found.part)?;
            Ok(true)
        })
        .unwrap();
        total
    }

    #[test]
    fn a_quote_the_word_count_finds_next_to_a_collapsed_span_is_not_cut() {
        // The count collapses `a1` before quoted spans, so it sees the quote `'a. \0'`. The
        // splitter reads quotes through the same collapse, so no cut falls inside it and the
        // word total is the same with the code-span opener on or off (slopvac-8l4.5.62).
        for text in ["'a. \0'a1", "'a. B'a1", "'a. \0'a1 a a'"] {
            assert_eq!(words(text, true), words(text, false), "{text:?}");
            assert_eq!(words(text, true), count_words(text).unwrap(), "{text:?}");
        }
        assert_eq!(texts("'a. \0'a1"), ["'a. \0'a1"]);
        assert_eq!(words("'a. \0'a1", true), 2);
    }

    /// A quote that is 200 characters long to a reader of the raw text but 201 to the count,
    /// because the count replaces `a1` with three characters, is no quote to either: the cut
    /// after `"Stop.` stands (slopvac-8l4.5.62).
    #[test]
    fn a_quote_the_count_reads_as_too_long_is_cut() {
        let text = format!("\"Stop. After {}a1\"a1 left.", "x ".repeat(93));
        let found = texts(&text);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0], "\"Stop.");
        assert_eq!(found[1], format!("After {}a1\"a1 left.", "x ".repeat(93)));
        assert_eq!(words(&text, true), count_words(&text).unwrap());
    }

    /// One char shorter, the count reads a 200-character quote, and no cut falls inside it.
    #[test]
    fn a_quote_the_count_reads_at_the_limit_is_not_cut() {
        let text = format!("\"Stop. After {}a\"a1 left.", "x ".repeat(93));
        assert_eq!(texts(&text), std::slice::from_ref(&text));
        assert_eq!(words(&text, true), count_words(&text).unwrap());
    }

    /// The count also collapses `no. 5` before quoted spans, so a quote of 202 characters in
    /// the raw text is 200 to the count and is one quote to both: no cut falls after `"Stop.`.
    #[test]
    fn a_quote_the_count_shortens_at_an_abbreviated_number_is_not_cut() {
        let text = format!("\"Stop. See no. 5 {}ab\" left.", "x ".repeat(92));
        assert_eq!(texts(&text), std::slice::from_ref(&text));
        let found = split_sentences_within(&text, 100).unwrap().unwrap();
        assert_eq!(found.iter().map(|s| s.word_count).collect::<Vec<_>>(), [2]);
        assert_eq!(words(&text, true), count_words(&text).unwrap());
    }

    /// Quote shapes: each splits into the sentences listed, and the word total is the same
    /// summed over the sentences, with the code-span opener on or off, and over the whole text.
    #[rstest::rstest]
    #[case::straight_double("He said \"stop. Go.\" Then left.", &["He said \"stop. Go.\"", "Then left."])]
    #[case::straight_single("He said 'stop. Go.' Then left.", &["He said 'stop. Go.'", "Then left."])]
    #[case::curly_double("He said “stop. Go.” Then left.", &["He said “stop. Go.”", "Then left."])]
    #[case::curly_single("He said ‘stop. Go.’ Then left.", &["He said ‘stop. Go.’", "Then left."])]
    #[case::nested("He said \"she wrote 'no. Yes.' once.\" Then left.", &["He said \"she wrote 'no. Yes.' once.\"", "Then left."])]
    #[case::apostrophe("It's late. Don't go.", &["It's late.", "Don't go."])]
    #[case::apostrophes_around_a_cut("It's late. Bob's car left.", &["It's late.", "Bob's car left."])]
    #[case::unbalanced_open("He said \"stop. Then he left.", &["He said \"stop.", "Then he left."])]
    #[case::unbalanced_close("He stopped. Then left.\" Done.", &["He stopped.", "Then left.\"", "Done."])]
    #[case::quote_ends_the_sentence("He said \"stop.\" Then left.", &["He said \"stop.\"", "Then left."])]
    #[case::quote_across_a_sentence_end("\"Stop. Go.\" He left.", &["\"Stop. Go.\"", "He left."])]
    #[case::quote_in_a_code_span("Run `say \"a. B\"` now. Then stop.", &["Run `say \"a. B\"` now.", "Then stop."])]
    #[case::code_span_in_a_quote("He said \"run `a. B` now.\" Then left.", &["He said \"run `a. B` now.\"", "Then left."])]
    #[case::quote_next_to_a_code_span("'a. B'`x` ok. Then stop.", &["'a. B'`x` ok.", "Then stop."])]
    #[case::quote_next_to_an_identifier("'a. B'a1 ok. Then stop.", &["'a. B'a1 ok.", "Then stop."])]
    #[case::abbreviation_in_a_quote("He said \"e.g. this. And that.\" Then left.", &["He said \"e.g. this. And that.\"", "Then left."])]
    #[case::abbreviation_outside("See e.g. the docs. \"Then. Go.\"", &["See e.g. the docs. \"Then. Go.\""])]
    #[case::two_quotes("\"A. B.\" and \"C. D.\" Done.", &["\"A. B.\" and \"C. D.\"", "Done."])]
    #[case::quote_over_a_line("He said \"stop.\nGo.\" Then left.", &["He said \"stop.", "Go.\"", "Then left."])]
    #[case::empty_quotes("He said \"\". Then left.", &["He said \"\".", "Then left."])]
    #[case::url_in_a_quote("See \"https://a.b/c. D\" now. Then stop.", &["See \"https://a.b/c. D\" now.", "Then stop."])]
    #[case::no_quotes("The tool stops. A user reads it.", &["The tool stops.", "A user reads it."])]
    #[case::no_quotes_with_a_code_span("Run `a. B` now. Then stop.", &["Run `a. B` now.", "Then stop."])]
    #[case::no_quotes_with_an_identifier("Set a1. Then b2. Done.", &["Set a1.", "Then b2.", "Done."])]
    fn a_quote_splits_as_the_count_reads_it(#[case] text: &str, #[case] want: &[&str]) {
        assert_eq!(texts(text), want, "{text:?}");
        let total = count_words(text).unwrap();
        assert_eq!(
            (words(text, true), words(text, false)),
            (total, total),
            "{text:?}"
        );
    }

    #[rstest::rstest]
    #[case::u001c('\u{1c}')]
    #[case::u001d('\u{1d}')]
    #[case::u001e('\u{1e}')]
    #[case::u001f('\u{1f}')]
    fn a_control_character_after_a_mark_does_not_open_a_sentence_at_a_span(#[case] c: char) {
        // U+001C to U+001F are `str.isspace` white space but not regex `\s`, so a step number
        // such as `a.` before one is not a step number to the count. The span opens no
        // sentence there, and the word total matches the opener off (slopvac-8l4.5.63).
        let text = format!("a.{c}\0a");
        assert_eq!(texts(&text), [text.as_str()]);
        let found = split_sentences_within(&text, 100).unwrap().unwrap();
        assert_eq!(found.iter().map(|s| s.word_count).collect::<Vec<_>>(), [3]);
        assert_eq!(words(&text, true), words(&text, false));
    }

    /// The retained masked spans plus word-like characters over all sentences of a split.
    fn kept(text: &str, code_span_opens: bool) -> usize {
        let mut total = 0;
        each_sentence_with(text, &mut Work::default(), code_span_opens, |found| {
            for c in found.part.chars() {
                total +=
                    usize::from(c == SENTINEL || WORDLIKE.is_match(c.encode_utf8(&mut [0; 4]))?);
            }
            Ok(true)
        })
        .unwrap();
        total
    }

    /// Pieces biased toward what the code-span opener reads, without quote characters or the
    /// control characters U+001C to U+001F. `. \0` is a piece of its own, so a cut before a
    /// code span is common.
    const PIECES: &[&str] = &[
        "\0", "\0", "\0", "\0", ".", ".", ".", "!", "?", " ", " ", " ", "  ", "\n", "e.g.", ")",
        "(", "]", "a", "run", "Z", "7", "\u{e9}", ",", "a1", "x/y", "-", ". \0", ". \0",
    ];

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(512))]
        #[test]
        fn the_code_span_opener_keeps_the_document_word_total(
            pieces in proptest::collection::vec(
                proptest::sample::select([PIECES, &["\u{1c}", "\u{1d}", "\u{1e}", "\u{1f}"]].concat()),
                0..12,
            )
        ) {
            let text = pieces.concat();
            proptest::prop_assert_eq!(words(&text, true), words(&text, false), "{:?}", text);
        }

        /// Quotes can shift which words the count reaches, but never which retained masked
        /// spans and word-like characters the sentences hold.
        #[test]
        fn the_code_span_opener_keeps_every_retained_span_and_word_character(
            pieces in proptest::collection::vec(
                proptest::sample::select(
                    [PIECES, &["'", "\"", "\u{1c}", "\u{1d}", "\u{1e}", "\u{1f}"]].concat()
                ),
                0..12,
            )
        ) {
            let text = pieces.concat();
            proptest::prop_assert_eq!(kept(&text, true), kept(&text, false), "{:?}", text);
        }
    }

    #[test]
    fn a_cell_without_words_is_no_sentence() {
        assert_eq!(
            split_sentences_within("  ---  ", 1).unwrap(),
            Some(Vec::new())
        );
    }

    fn shapes() -> Vec<(&'static str, String)> {
        let n = 3000;
        vec![
            ("a. ", "a. ".repeat(n)),
            (". ", ". ".repeat(n)),
            ("- ", "- ".repeat(n)),
            ("A ", "A ".repeat(n)),
            ("a.b.", "a.b.".repeat(n)),
            ("x:\n", "x:\n".repeat(n)),
            ("`a`. ", "`a`. ".repeat(n)),
            ("(a). ", "(a). ".repeat(n)),
            ("em space", "A.\u{2003}".repeat(n)),
            ("nbsp", "a.\u{a0}".repeat(n)),
            ("1. ", "1. ".repeat(n)),
            ("a. \0 ", "a. \0 ".repeat(n)),
            ("\0. ", "\0. ".repeat(n)),
        ]
    }

    #[test]
    fn splitting_does_linear_work_on_repetitive_input() {
        for (name, text) in shapes() {
            let mut work = Work::default();
            split_sentences_counted(&text, &mut work).unwrap();
            assert!(
                work.0 <= 8 * text.len(),
                "{name:?}: {} units for {} bytes",
                work.0,
                text.len()
            );
        }
    }

    /// Every string over a small alphabet up to this length.
    fn all_strings(alphabet: &[char], max_len: usize) -> Vec<String> {
        let mut all = vec![String::new()];
        let mut layer = vec![String::new()];
        for _ in 0..max_len {
            layer = layer
                .iter()
                .flat_map(|s| alphabet.iter().map(move |c| format!("{s}{c}")))
                .collect();
            all.extend(layer.iter().cloned());
        }
        all
    }

    #[test]
    fn nightly_the_dotted_initialism_scan_agrees_with_the_reference_pattern() {
        let pattern = re(r"(?<![A-Za-z.])(?:[A-Za-z]\.){2,}\z");
        for text in all_strings(&['a', 'B', '.', ' ', 'é'], 8) {
            let bytes = text.as_bytes();
            let runs = dotted_runs(bytes);
            for index in (0..bytes.len()).filter(|&i| bytes[i] == b'.') {
                assert_eq!(
                    ends_in_dotted_initialism(bytes, &runs, index, &mut Work::default()),
                    pattern.is_match(&text[..=index]).unwrap(),
                    "{text:?} at {index}"
                );
            }
        }
    }

    #[test]
    fn the_protected_lookup_returns_the_first_span_containing_the_byte() {
        let spans: [&[(usize, usize)]; 4] = [
            &[(0, 10), (2, 4), (5, 6)],
            &[(0, 3), (1, 9), (4, 5), (4, 12)],
            &[(2, 3), (2, 7), (8, 9)],
            &[],
        ];
        for ranges in spans {
            let protected = Protected::new(ranges.to_vec());
            for index in 0..14 {
                let expected = ranges
                    .iter()
                    .find(|&&(s, e)| s <= index && index < e)
                    .map(|&(_, e)| e);
                assert_eq!(
                    protected.end_containing(index, &mut Work::default()),
                    expected,
                    "{ranges:?} {index}"
                );
            }
        }
    }
}
