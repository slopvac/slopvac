//! Exception detectors: the code that drops a finding for a named reason.
//!
//! A rule lists its exceptions by name. An exception with a `detector` drops a finding on
//! its own, with no annotation in the document. [`Detectors`] resolves the detector name:
//!
//! - `quotation`, `code-span`, `negated-antecedent`, `proper-noun` and `declared-term` are built in.
//! - A name registered with [`Detectors::register`] runs that detector.
//! - Any other name is a context tag, so `requirement` and `enforced-invariant` come from
//!   the taggers in `slopvac-context`, and a plugin's own tag works the same way. The finding
//!   is dropped when that tag covers its span.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::LazyLock;

use slopvac_model::Span;
use slopvac_parse::{BlockKind, Document, Projection};
use slopvac_text::{Pattern, split_sentences_tail};

/// Where a [`MatchSite`]'s text sits in the projection it was cut from.
///
/// The projection is the exact one the engine matched in, so `base` locates a match in it
/// without going back through source bytes. A source span is lossy where one source token
/// projects to many (an MDX string literal), and it cannot tell two identical sentences
/// apart inside one token.
#[derive(Debug, Clone, Copy)]
pub struct TextOrigin<'a> {
    /// The projection that holds the site's text.
    pub projection: &'a Projection,
    /// Byte offset of the site's text in `projection.text()`.
    pub base: usize,
}

/// A candidate finding, as a detector sees it.
#[derive(Debug, Clone, Copy)]
pub struct MatchSite<'a> {
    /// The text the rule matched in: a block, a sentence or a line of projected prose.
    pub text: &'a str,
    /// The match, as byte offsets into `text`.
    pub range: &'a Range<usize>,
    /// The match in the source.
    pub span: Span,
    /// Where `text` sits in its projection, when the text is projected prose. A detector
    /// that reads text before the match needs it; `None` means `text` is all there is.
    pub origin: Option<TextOrigin<'a>>,
    /// The parsed document.
    pub document: &'a Document,
    /// Context tags that cover `span`.
    pub tags: &'a [&'a str],
}

/// Work that the built-in detectors keep between the matches of one document run. The
/// engine owns one per run and passes it to the built-in detector alone.
///
/// The scratch holds spans only, keyed by the address and length of a site's text, so
/// a lookup costs a hash and never compares text. That key names one text only while the
/// text stays alive and in place. A scratch therefore belongs to one document run: create
/// it with the run and drop it with the run, and every text of a site then outlives it.
/// Do not keep a scratch across documents, and do not share one between threads.
#[derive(Debug, Default)]
pub(crate) struct DetectorScratch {
    /// The name spans of each projection text read so far.
    names: std::cell::RefCell<std::collections::HashMap<(usize, usize), NameIndex>>,
    /// The quotations of each text read so far, or `None` when the scan failed on it.
    quotes: QuoteCache,
}

/// The quotations of each text a run read, keyed as [`DetectorScratch`] keys its texts.
type QuoteCache =
    std::cell::RefCell<std::collections::HashMap<(usize, usize), Option<Vec<Range<usize>>>>>;

impl DetectorScratch {
    /// Whether `matched` lies inside a name of `text`. The index of `text` is kept for the
    /// next match in it.
    fn holds_name(&self, text: &str, matched: &Range<usize>) -> bool {
        let key = (text.as_ptr().addr(), text.len());
        self.names
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| NameIndex::new(text))
            .holds(matched)
    }

    /// Whether `matched` lies inside a quotation of `text`. The quotations of `text` are kept
    /// for the next match in it.
    fn holds_quote(&self, text: &str, matched: &Range<usize>) -> bool {
        let key = (text.as_ptr().addr(), text.len());
        self.quotes
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| Quotation::scan(text))
            .as_deref()
            .is_some_and(|quotes| Quotation::holds(text, quotes, matched))
    }
}

/// A detector for one exception name.
pub trait Detector: Send + Sync {
    /// The exception `detector` name this answers to.
    fn name(&self) -> &str;
    /// Whether the exception holds at `site`, so the finding is dropped.
    fn detects(&self, site: &MatchSite<'_>) -> bool;
}

/// A detector name was registered twice.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", crate::messages::detector(.0))]
pub struct DuplicateDetector(String);

/// A match wholly inside a quotation on its line. A document that bans a phrase has to
/// print the phrase. The scan is line-scoped and capped at 200 characters, because a quote
/// mark is also an apostrophe, a unit of inches and a shell quote. An unbounded scan would
/// pair marks that were never a quotation and silence half a document. There is no
/// straight single-quote branch for the same reason.
struct Quotation;

// Port of `engine._QUOTED_SPAN`. The `\w` classes are rewritten by `slopvac-text`.
static QUOTED_SPAN: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(
        r#"(?<![\w"”])"[^"\n]{1,200}(?<!\s)"(?!\w)|(?<![\w“])“[^”\n]{1,200}”|(?<![\w‘])‘[^’\n]{1,200}’"#,
        false,
    )
    .expect("the quotation pattern compiles")
});

#[cfg(feature = "test-counters")]
thread_local! {
    /// Texts that `quotation` scanned for quotations on this thread.
    static QUOTATION_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(feature = "test-counters")]
fn count_quotation_scan() {
    QUOTATION_SCANS.set(QUOTATION_SCANS.get() + 1);
}

#[cfg(not(feature = "test-counters"))]
const fn count_quotation_scan() {}

/// The texts that `quotation` scanned for quotations so far on this thread. A test that
/// lints many matches on one line and reads the difference shows whether the detector scans
/// the line once or once per match.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn quotation_scans() -> usize {
    QUOTATION_SCANS.get()
}

impl Detector for Quotation {
    fn name(&self) -> &'static str {
        "quotation"
    }

    fn detects(&self, site: &MatchSite<'_>) -> bool {
        Self::scan(site.text).is_some_and(|quotes| Self::holds(site.text, &quotes, site.range))
    }
}

impl Quotation {
    /// The quotations of `text`, ascending and apart, or `None` when the pattern fails. A
    /// failure leaves the finding in place: the exception only ever removes.
    fn scan(text: &str) -> Option<Vec<Range<usize>>> {
        count_quotation_scan();
        QUOTED_SPAN.find_all(text).ok()
    }

    /// Whether `matched` lies inside one of `quotes`, the quotations of `text`, inside its
    /// marks. The quotations do not overlap, so only the last one that starts at or before the
    /// match can hold it, and a binary search finds it.
    fn holds(text: &str, quotes: &[Range<usize>], matched: &Range<usize>) -> bool {
        let Some(q) = quotes
            .partition_point(|q| q.start <= matched.start)
            .checked_sub(1)
            .map(|i| &quotes[i])
        else {
            return false;
        };
        // One byte for each quote mark would be wrong for the curly marks, so the bound is
        // the mark's own width, found from the text.
        let open = text[q.start..].chars().next().map_or(1, char::len_utf8);
        let close = text[..q.end].chars().next_back().map_or(1, char::len_utf8);
        q.start + open <= matched.start && matched.end + close <= q.end
    }
}

/// A match inside an inline code span.
struct CodeSpan;

impl Detector for CodeSpan {
    fn name(&self) -> &'static str {
        "code-span"
    }

    fn detects(&self, site: &MatchSite<'_>) -> bool {
        site.document
            .code_spans
            .iter()
            .any(|c| c.start() <= site.span.start() && site.span.end() <= c.end())
    }
}

/// How many sentences back `negated-antecedent` looks.
const ANTECEDENT_SENTENCES: usize = 2;

/// Words that never name the negated thing: articles, determiners, prepositions, pronouns
/// and intensifiers. Lowercase.
const FUNCTION_WORDS: &[&str] = &[
    "a", "all", "also", "always", "an", "and", "any", "anymore", "are", "as", "at", "be", "by",
    "each", "even", "ever", "every", "for", "from", "here", "his", "her", "in", "into", "is", "it",
    "its", "itself", "just", "more", "most", "much", "never", "of", "on", "one", "only", "onto",
    "other", "our", "over", "same", "some", "still", "such", "that", "the", "their", "them",
    "there", "these", "they", "this", "those", "to", "under", "very", "with", "yet", "your",
];

/// Words that end the negated clause: a conjunction or subordinator opens a new clause, so
/// what follows no longer belongs to the negated phrase.
const CLAUSE_OPENERS: &[&str] = &[
    "and", "because", "but", "if", "or", "so", "than", "that", "unless", "when", "where", "which",
    "while", "who", "whom", "whose",
];

/// Punctuation that ends the negated phrase: it opens a new clause, a list or an aside.
///
/// Quote marks are not here: they wrap a quoted object (`it does not read "YAML"`) and
/// [`words`] drops them.
const CLAUSE_PUNCTUATION: &[char] = &[';', ':', ',', '—', '–', '(', ')', '[', ']', '{', '}'];

/// The words of `text`, lowercase: runs of letters and digits, with inner `-` and `_`.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
        .map(|w| w.trim_matches(['-', '_']))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
}

/// A word reduced to a comparison key: a plural `-s` is dropped (`servers` and `server`
/// agree), and nothing else is stemmed.
fn stem(word: &str) -> &str {
    match word.strip_suffix('s') {
        Some(rest) if rest.len() >= 3 && !rest.ends_with('s') => rest,
        _ => word,
    }
}

/// The negated term of a contrastive-appositive match, as a comparison key.
///
/// The match has the form `X does A; it does not B`. The negated term is the last content
/// word of `B`, the head of its closing noun phrase: `yaml` in `it does not read YAML`,
/// `judge` in `it does not judge`. `B` ends at the first conjunction or subordinator, so
/// `it does not confirm that it started` yields `confirm`. `B` also ends at the first
/// punctuation that opens another clause or an aside ([`CLAUSE_PUNCTUATION`]), so in
/// `it does not accept YAML; it emits XML` the term is `yaml`. A content word is any word
/// that is not in [`FUNCTION_WORDS`]. A match with no `;` or `,` followed by `not` has no
/// negated term.
fn negated_term(matched: &str) -> Option<String> {
    let (_, negation) = matched.split_once([';', ','])?;
    let negation = negation
        .split(CLAUSE_PUNCTUATION)
        .next()
        .unwrap_or(negation);
    let mut tokens = words(negation);
    // The negator is `not`, alone or after a subject and an auxiliary: `it does not`.
    tokens.by_ref().take(3).find(|w| w == "not")?;
    tokens
        .take_while(|w| !CLAUSE_OPENERS.contains(&w.as_str()))
        .filter(|w| !FUNCTION_WORDS.contains(&w.as_str()))
        .last()
        .map(|w| stem(&w).to_owned())
}

/// A contrastive-appositive match whose negated term already appeared in the previous two
/// sentences. In `The server accepts sockets. Pipes are slower. It reads JSON; it does not
/// read sockets.` the reader has met the term, so the negation answers something already
/// said and the contrast is not an invented foil. A term is repeated when a word of those
/// sentences has the same lowercase form, ignoring a plural `-s`.
///
/// The sentences come from the text before the match in its own block, then, when fewer
/// than [`ANTECEDENT_SENTENCES`] are there, from the nearest earlier block that has prose.
/// A sentence three or more back does not count, and neither does a block before that.
struct NegatedAntecedent;

impl NegatedAntecedent {
    /// The last [`ANTECEDENT_SENTENCES`] sentences before the match, nearest last.
    fn preceding(site: &MatchSite<'_>) -> Option<Vec<String>> {
        let blocks = &site.document.blocks;
        // The projection's own offset locates the match, so a repeated sentence, a
        // sentence-scoped text and an opaque token all resolve to the right place.
        let before = match site.origin {
            Some(o) => o.projection.text().get(..o.base + site.range.start)?,
            None => site.text.get(..site.range.start)?,
        };
        let owner = site.origin.and_then(|o| {
            blocks.iter().position(|b| {
                b.projection
                    .as_ref()
                    .is_some_and(|p| std::ptr::eq(p, o.projection))
            })
        });
        let mut sentences = split_sentences_tail(before, ANTECEDENT_SENTENCES).ok()?;
        if sentences.len() < ANTECEDENT_SENTENCES
            && let Some(i) = owner
            && let Some(previous) = blocks[..i].iter().rev().find_map(|b| b.projection.as_ref())
        {
            // Only the records still missing are asked of the earlier block.
            let missing = ANTECEDENT_SENTENCES - sentences.len();
            let mut earlier = split_sentences_tail(previous.text(), missing).ok()?;
            earlier.append(&mut sentences);
            sentences = earlier;
        }
        let keep = sentences.len().saturating_sub(ANTECEDENT_SENTENCES);
        Some(
            sentences
                .split_off(keep)
                .into_iter()
                .map(|s| s.text)
                .collect(),
        )
    }
}

impl Detector for NegatedAntecedent {
    fn name(&self) -> &'static str {
        "negated-antecedent"
    }

    fn detects(&self, site: &MatchSite<'_>) -> bool {
        // Any failure leaves the finding in place: the exception only ever removes.
        let Some(term) = site.text.get(site.range.clone()).and_then(negated_term) else {
            return false;
        };
        Self::preceding(site)
            .is_some_and(|sentences| sentences.iter().any(|s| words(s).any(|w| stem(&w) == term)))
    }
}

/// Lower-case words that a Title Case label keeps in lower case.
const MINOR_WORDS: &[&str] = &[
    "a", "an", "and", "as", "at", "but", "by", "for", "from", "in", "into", "nor", "of", "on",
    "or", "per", "the", "to", "up", "via", "vs", "with",
];

/// Whether the visible words of `text` read as a Title Case label: every word that starts
/// with a lower-case letter is one of [`MINOR_WORDS`]. The words are those of
/// [`slopvac_terms::propernoun::scan_prose`], so a link destination or a URL is not read.
fn is_title_case_label(text: &str, words: &[Range<usize>]) -> bool {
    words
        .iter()
        .filter_map(|w| text.get(w.clone()))
        .filter(|w| w.starts_with(char::is_lowercase))
        .all(|w| MINOR_WORDS.contains(&w))
}

/// The spans of one text in which a match is inside a name: per capitalised run, from its
/// first counted word to its last. Built once per text and queried once per match.
#[derive(Debug)]
struct NameIndex {
    /// Disjoint and in order. Empty when the text is a Title Case label.
    spans: Vec<Range<usize>>,
}

impl NameIndex {
    fn new(text: &str) -> Self {
        count_proper_noun_scan();
        let scan = slopvac_terms::propernoun::scan_prose(text);
        let spans = if is_title_case_label(text, &scan.words) {
            Vec::new()
        } else {
            scan.runs
                .iter()
                .filter_map(|run| {
                    let words = run.words.get(usize::from(run.starts_sentence)..)?;
                    match (words.first(), words.last()) {
                        (Some(first), Some(last)) if words.len() >= 2 => {
                            Some(first.start..last.end)
                        }
                        _ => None,
                    }
                })
                .collect()
        };
        Self { spans }
    }

    /// Whether `matched` lies wholly inside one of the spans.
    fn holds(&self, matched: &Range<usize>) -> bool {
        let at = self.spans.partition_point(|s| s.end < matched.end);
        self.spans
            .get(at)
            .is_some_and(|s| s.start <= matched.start && matched.end <= s.end)
    }
}

/// A match inside a multi-word proper name in running prose, such as `Well-Architected`
/// in `the AWS Well-Architected Framework` or `Premier` in `the Premier Support option`.
/// A lexicon word that is part of a product, feature or tier name is not the writer's
/// claim, and the reader cannot rewrite the name.
///
/// The detector holds when the match lies wholly inside a run of two or more capitalised
/// words of its prose block, joined by one space or one hyphen
/// ([`slopvac_terms::propernoun::capitalised_runs`]). A capitalised word is at least two
/// characters and starts with an upper-case letter, so `Xxxx` words, acronyms such as `AWS`
/// and mixed case such as `GitHub` or `Auth0` all count: vendor names next to a product
/// name take those shapes. A capital is evidence of a name only where style does not
/// require it, so:
///
/// - The first word of a sentence, list item or block does not count. When the run starts a
///   sentence, its first word is left out, and the rest must still hold two words and the
///   whole match. So the opening `Use` of `Use Cloud Shell` is not part of a name.
/// - A heading never holds.
/// - A block that is a Title Case label never holds: a block in which every word that
///   starts with a lower-case letter is a minor word such as `of` or `the`. This covers a
///   table cell, a list item and a link-only line such as `Set Up Sales Tax`. The words
///   are the visible ones the run scan reads, so a link destination does not count.
///
/// The scan runs once per text: the run's [`DetectorScratch`] keeps the spans of each
/// projection, so every match in it is a hash lookup and a binary search.
///
/// Title Case puffery in the middle of a sentence, such as `our Instant Sync Engine`,
/// reads as a name and is dropped. Declared terms are the precise fix for a known name;
/// this detector catches names that no terms file declares.
///
/// The site's text must be the projection of one prose block, or a `raw` line. Any other
/// text, such as the joined text of the `document` scope, leaves the finding in place.
struct ProperNoun;

#[cfg(feature = "test-counters")]
thread_local! {
    /// Texts that `proper-noun` scanned for capitalised runs on this thread.
    static PROPER_NOUN_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(feature = "test-counters")]
fn count_proper_noun_scan() {
    PROPER_NOUN_SCANS.set(PROPER_NOUN_SCANS.get() + 1);
}

#[cfg(not(feature = "test-counters"))]
const fn count_proper_noun_scan() {}

/// The texts that `proper-noun` scanned for capitalised runs so far on this thread. A
/// test that lints many matches in one paragraph and reads the difference shows whether the
/// detector scans the paragraph once or once per match.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn proper_noun_scans() -> usize {
    PROPER_NOUN_SCANS.get()
}

impl ProperNoun {
    /// The prose block whose span holds `span`, found by binary search: blocks are in source
    /// order, and the blocks with a projection (paragraphs, headings and table cells) do not
    /// nest. `None` when no such block holds it.
    fn leaf_at(document: &Document, span: Span) -> Option<&slopvac_parse::Block> {
        let blocks = &document.blocks;
        let after = blocks.partition_point(|b| b.span.start() <= span.start());
        blocks
            .get(..after)?
            .iter()
            .rev()
            .find(|b| b.projection.is_some())
            .filter(|b| span.end() <= b.span.end())
    }

    /// The text of the block that holds the match, and the match's range in it. `None`
    /// when the match sits in a heading or in text that is not one block.
    fn block<'a>(site: &MatchSite<'a>) -> Option<(&'a str, Range<usize>)> {
        let leaf = Self::leaf_at(site.document, site.span);
        if leaf.is_some_and(|b| matches!(b.kind, BlockKind::Heading { .. })) {
            return None;
        }
        let (text, range) = match site.origin {
            Some(o) => {
                // Only a block's own projection is one block of prose.
                leaf.and_then(|b| b.projection.as_ref())
                    .filter(|p| std::ptr::eq(*p, o.projection))?;
                let range = o.base + site.range.start..o.base + site.range.end;
                (o.projection.text(), range)
            }
            None => (site.text, site.range.clone()),
        };
        text.get(range.clone())?;
        Some((text, range))
    }
}

impl Detector for ProperNoun {
    fn name(&self) -> &'static str {
        "proper-noun"
    }

    fn detects(&self, site: &MatchSite<'_>) -> bool {
        // Any failure leaves the finding in place: the exception only ever removes.
        Self::detects_with(site, &DetectorScratch::default())
    }
}

impl ProperNoun {
    /// [`Detector::detects`], with the run's scratch so that one scan serves every match.
    fn detects_with(site: &MatchSite<'_>, scratch: &DetectorScratch) -> bool {
        let Some((text, matched)) = Self::block(site) else {
            return false;
        };
        scratch.holds_name(text, &matched)
    }
}

#[cfg(test)]
thread_local! {
    /// Spans that `declared-term` inspected while masking: the work counter of the tests.
    static SPAN_INSPECTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A heading whose capitals are declared terms (built-in and project). `title-case-heading`
/// reads two capitalised words as title case, and the name of a product, such as `MegaLinter`
/// or `Vale`, is no such word. The detector holds when the heading reads as sentence case
/// once each occurrence of a declared term is set aside: fewer than two capitalised words
/// remain, or none after the first is a plain `Xxxx` word. A public identifier such as
/// `RFC 9110` or `CVE-2024-3094` is set aside the same way.
///
/// The terms are the engine's term set, which [`Detectors::with_terms`] hands over. A match
/// in a text with no declared term and no public identifier is left in place.
struct DeclaredTerm {
    terms: slopvac_terms::TermSet,
}

impl Default for DeclaredTerm {
    /// An engine with no terms of its own still knows the built-in ones.
    fn default() -> Self {
        Self {
            terms: slopvac_terms::TermSet::builtin(),
        }
    }
}

/// The prefixes of the public identifiers that `declared-term` sets aside, longest first:
/// the numbered documents of standards bodies and vulnerability catalogues.
const IDENTIFIER_PREFIXES: [&str; 14] = [
    "ISO/IEC", "CAPEC", "FIPS", "IEEE", "ECMA", "RFC", "BCP", "STD", "ISO", "IEC", "CVE", "CWE",
    "PEP", "JEP",
];

impl DeclaredTerm {
    /// The heading with each declared term replaced by a lower-case filler of its length.
    /// The spans may overlap and come in any order. One pass over the text and the sorted
    /// spans, so a heading with many identifiers stays linear.
    fn without_terms(text: &str, mut spans: Vec<Range<usize>>) -> String {
        spans.sort_unstable_by_key(|s| s.start);
        let mut spans = spans.into_iter().peekable();
        // The furthest end of the spans that have started.
        let mut masked_to = 0;
        text.char_indices()
            .map(|(i, c)| {
                while let Some(span) = spans.next_if(|s| {
                    #[cfg(test)]
                    SPAN_INSPECTIONS.set(SPAN_INSPECTIONS.get() + 1);
                    s.start <= i
                }) {
                    masked_to = masked_to.max(span.end);
                }
                if i < masked_to { 'x' } else { c }
            })
            .collect()
    }

    /// The public identifiers in `text`: a prefix of the closed list `IDENTIFIER_PREFIXES`,
    /// written in capitals, then spaces or tabs (as the `title-case-heading` pattern reads
    /// them) or a hyphen, and a number such as `9110`, `2024-3094` or `8.1`. A prefix with no number, and a prefix inside a longer word, are no match.
    fn identifier_spans(text: &str) -> Vec<Range<usize>> {
        let bytes = text.as_bytes();
        let mut spans = Vec::new();
        let mut at = 0;
        while at < bytes.len() {
            let word_start = at == 0 || !bytes[at - 1].is_ascii_alphanumeric();
            let end = word_start.then(|| Self::identifier_end(text, at)).flatten();
            if let Some(end) = end {
                spans.push(at..end);
                at = end;
            } else {
                at += 1;
            }
        }
        spans
    }

    /// The end of the public identifier that starts at `at`, if one does.
    fn identifier_end(text: &str, at: usize) -> Option<usize> {
        let rest = &text.as_bytes()[at..];
        let prefix = IDENTIFIER_PREFIXES
            .iter()
            .find(|p| rest.starts_with(p.as_bytes()))?;
        let number = &rest[prefix.len()..];
        let digits_at = match number.first() {
            Some(b'-') => 1,
            _ => number
                .iter()
                .take_while(|&&b| matches!(b, b' ' | b'\t'))
                .count(),
        };
        if digits_at == 0 || !number.get(digits_at).is_some_and(u8::is_ascii_digit) {
            return None;
        }
        // Digits, and the dots, colons and hyphens that sit between digits.
        let mut len = digits_at;
        while let Some(&b) = number.get(len) {
            let joins = matches!(b, b'.' | b':' | b'-')
                && number.get(len + 1).is_some_and(u8::is_ascii_digit);
            if b.is_ascii_digit() || joins {
                len += 1;
            } else {
                break;
            }
        }
        let end = at + prefix.len() + len;
        let after = text.as_bytes().get(end);
        after
            .is_none_or(|b| !b.is_ascii_alphanumeric())
            .then_some(end)
    }

    /// Whether `text` still reads as Title Case: two capitalised words, and one after the
    /// first that is a plain `Xxxx` word.
    fn reads_as_title_case(text: &str) -> bool {
        let words: Vec<&str> = text
            .split_whitespace()
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
            .collect();
        let capitalised = |w: &str| w.starts_with(|c: char| c.is_ascii_uppercase());
        let plain = |w: &str| {
            let mut chars = w.chars();
            chars.next().is_some_and(|c| c.is_ascii_uppercase())
                && chars.clone().next().is_some()
                && chars.all(|c| c.is_ascii_lowercase())
        };
        words.iter().filter(|w| capitalised(w)).count() >= 2
            && words.iter().skip(1).any(|w| plain(w))
    }
}

impl Detector for DeclaredTerm {
    fn name(&self) -> &'static str {
        "declared-term"
    }

    fn detects(&self, site: &MatchSite<'_>) -> bool {
        let mut spans = self.terms.exempt_spans(site.text);
        spans.extend(Self::identifier_spans(site.text));
        if spans.is_empty() {
            return false;
        }
        !Self::reads_as_title_case(&Self::without_terms(site.text, spans))
    }
}

/// The detectors of a run.
pub struct Detectors {
    by_name: BTreeMap<String, Box<dyn Detector>>,
}

impl Default for Detectors {
    fn default() -> Self {
        Self::builtin()
    }
}

impl Detectors {
    /// The built-in detectors: `quotation`, `code-span`, `negated-antecedent`, `proper-noun` and
    /// `declared-term`.
    #[must_use]
    pub fn builtin() -> Self {
        let mut detectors = Self {
            by_name: BTreeMap::new(),
        };
        for detector in [
            Box::new(Quotation) as Box<dyn Detector>,
            Box::new(CodeSpan),
            Box::new(NegatedAntecedent),
            Box::new(ProperNoun),
            Box::new(DeclaredTerm::default()),
        ] {
            detectors
                .register(detector)
                .expect("built-in detector names are distinct");
        }
        detectors
    }

    /// Hand the engine's declared terms to the `declared-term` detector.
    pub fn with_terms(&mut self, terms: &slopvac_terms::TermSet) {
        self.by_name.insert(
            "declared-term".to_owned(),
            Box::new(DeclaredTerm {
                terms: terms.clone(),
            }),
        );
    }

    /// Add a detector.
    pub fn register(&mut self, detector: Box<dyn Detector>) -> Result<(), DuplicateDetector> {
        let name = detector.name().to_owned();
        if self.by_name.contains_key(&name) {
            return Err(DuplicateDetector(name));
        }
        self.by_name.insert(name, detector);
        Ok(())
    }

    /// Registered names, sorted.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.by_name.keys().map(String::as_str)
    }

    /// Whether the exception `detector` holds at `site`. A name that is not registered is
    /// a context tag.
    #[must_use]
    pub fn detects(&self, detector: &str, site: &MatchSite<'_>) -> bool {
        self.by_name
            .get(detector)
            .map_or_else(|| site.tags.contains(&detector), |d| d.detects(site))
    }

    /// [`Self::detects`] for the engine, which passes the run's scratch to the built-in
    /// `proper-noun` and `quotation` detectors. Names are unique, so those names are always
    /// the built-in ones.
    pub(crate) fn detects_with(
        &self,
        detector: &str,
        site: &MatchSite<'_>,
        scratch: &DetectorScratch,
    ) -> bool {
        if detector == ProperNoun.name() && self.by_name.contains_key(detector) {
            return ProperNoun::detects_with(site, scratch);
        }
        if detector == Quotation.name() && self.by_name.contains_key(detector) {
            return scratch.holds_quote(site.text, site.range);
        }
        self.detects(detector, site)
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use slopvac_parse::{parse_markdown, parse_mdx};

    use super::*;

    #[test]
    fn declared_term_masks_many_identifiers_in_linear_work() {
        let heading = format!("{}Semantics", "RFC 9110 ".repeat(256));
        let document = parse_markdown("", Span::new(0, 0).unwrap()).unwrap();
        let range = 0..heading.len();
        let site = MatchSite {
            text: &heading,
            range: &range,
            span: Span::new(0, heading.len()).unwrap(),
            origin: None,
            document: &document,
            tags: &[],
        };
        SPAN_INSPECTIONS.set(0);
        assert!(DeclaredTerm::default().detects(&site));
        // One inspection per character and one per span taken: at most two spans an identifier.
        assert!(SPAN_INSPECTIONS.get() <= heading.len() + 2 * 256);
    }

    const NEEDLE: &str = "The parser reads JSON; it does not read YAML";

    /// Whether `negated-antecedent` drops the `nth` match (from 0) of `needle` in the prose
    /// of `document`, counting across blocks in order. As the engine does for a sentence
    /// rule, the site's text is the sentence that holds the match, and its origin is the
    /// block's projection.
    fn detects_in(document: &Document, needle: &str, nth: usize) -> bool {
        detector_holds("negated-antecedent", document, needle, nth)
    }

    /// Whether `detector` drops the `nth` match of `needle`, with the site built as
    /// [`detects_in`] builds it.
    #[expect(
        clippy::disallowed_methods,
        reason = "test: the document is a few lines"
    )]
    fn detector_holds(detector: &str, document: &Document, needle: &str, nth: usize) -> bool {
        let mut seen = 0;
        for block in &document.blocks {
            let Some(projection) = &block.projection else {
                continue;
            };
            let text = projection.text();
            let found = text.match_indices(needle).nth(nth - seen);
            let Some((at, _)) = found else {
                seen += text.matches(needle).count();
                continue;
            };
            let sentence = slopvac_text::split_sentences(text)
                .unwrap()
                .into_iter()
                .find(|s| s.start <= at && at < s.end)
                .expect("a sentence holds the match");
            let range = at - sentence.start..at - sentence.start + needle.len();
            let site = MatchSite {
                text: &text[sentence.start..sentence.end],
                range: &range,
                span: block.span,
                origin: Some(TextOrigin {
                    projection,
                    base: sentence.start,
                }),
                document,
                tags: &[],
            };
            return Detectors::builtin().detects(detector, &site);
        }
        panic!("the document has no match number {nth} of {needle:?}");
    }

    fn detects_nth(source: &str, needle: &str, nth: usize) -> bool {
        let document = parse_markdown(source, Span::new(0, source.len()).unwrap()).unwrap();
        detects_in(&document, needle, nth)
    }

    fn detects(source: &str, needle: &str) -> bool {
        detects_nth(source, needle, 0)
    }

    /// The look-back asks the earlier block for the records still missing, not for two more,
    /// and that block was split during preparation. The match sits after one sentence of its
    /// own block, so one antecedent is missing. The earlier block holds three sentences, so a
    /// look-back that asked it for two would hold two records at once.
    #[test]
    fn the_look_back_asks_the_earlier_block_for_only_the_missing_records() {
        let source = format!("Alpha one. Beta two. Gamma three.\n\nIntro line. {NEEDLE}.\n");
        let document = parse_markdown(&source, Span::new(0, source.len()).unwrap()).unwrap();
        let block = document.blocks.last().unwrap();
        let projection = block.projection.as_ref().unwrap();
        // The site is built by hand, so the counter sees only the look-back.
        let at = projection.text().find(NEEDLE).unwrap();
        let range = 0..NEEDLE.len();
        let site = MatchSite {
            text: &projection.text()[at..],
            range: &range,
            span: block.span,
            origin: Some(TextOrigin {
                projection,
                base: at,
            }),
            document: &document,
            tags: &[],
        };
        let _ = slopvac_text::take_peak_sentences_held();
        let sentences = NegatedAntecedent::preceding(&site).unwrap();
        let held = slopvac_text::take_peak_sentences_held();
        assert_eq!(sentences, ["Gamma three.", "Intro line."]);
        assert_eq!(held, 1, "{held} records at the peak of one split");
    }

    #[test]
    fn a_term_in_the_previous_sentence_of_the_same_block_is_detected() {
        let doc = format!("The module loads YAML files. {NEEDLE}.\n");
        assert!(detects(&doc, NEEDLE));
    }

    #[test]
    fn a_plural_and_a_different_case_count_as_the_same_term() {
        let doc = "Teams edit yaml by hand. The parser reads JSON; it does not read YAMLs.\n";
        assert!(detects(
            doc,
            "The parser reads JSON; it does not read YAMLs"
        ));
    }

    #[test]
    fn a_term_two_sentences_back_is_detected() {
        let doc = format!("We ship YAML. It is small. {NEEDLE}.\n");
        assert!(detects(&doc, NEEDLE));
    }

    #[test]
    fn a_term_three_sentences_back_is_not_detected() {
        let doc = format!("We ship YAML. It is small. It is fast. {NEEDLE}.\n");
        assert!(!detects(&doc, NEEDLE));
    }

    #[test]
    fn a_term_that_never_appeared_is_not_detected() {
        let doc = format!("The module loads files. {NEEDLE}.\n");
        assert!(!detects(&doc, NEEDLE));
    }

    #[test]
    fn a_term_in_the_preceding_block_is_detected() {
        let doc = format!("The module loads YAML files.\n\n{NEEDLE}.\n");
        assert!(detects(&doc, NEEDLE));
    }

    #[test]
    fn the_sentence_budget_runs_across_the_block_boundary() {
        // Two sentences back: the last two of the previous block reach the term.
        let near = format!("We ship YAML. It is small.\n\n{NEEDLE}.\n");
        assert!(detects(&near, NEEDLE));
        // Three sentences back: the first sentence of the previous block is out of range.
        let far = format!("We ship YAML. It is small. It is fast.\n\n{NEEDLE}.\n");
        assert!(!detects(&far, NEEDLE));
    }

    #[test]
    fn a_block_two_back_is_not_read() {
        let doc = format!("We ship YAML.\n\nThe module loads files.\n\n{NEEDLE}.\n");
        assert!(!detects(&doc, NEEDLE));
    }

    #[test]
    fn a_match_without_a_negated_clause_is_not_detected() {
        let doc = "The module loads YAML files. The parser reads JSON.\n";
        assert!(!detects(doc, "The parser reads JSON"));
    }

    #[test]
    fn a_repeated_contrast_checks_the_sentences_before_its_own_occurrence() {
        // The first copy follows "We ship YAML."; the second follows two sentences that
        // never name it.
        let doc = format!("We ship YAML. {NEEDLE}. It is fast. It is big. {NEEDLE}.\n");
        assert!(detects_nth(&doc, NEEDLE, 0));
        assert!(!detects_nth(&doc, NEEDLE, 1));
    }

    #[test]
    fn the_term_is_the_head_of_the_closing_phrase_of_the_negated_clause() {
        let needle = "The client speaks HTTP, not the old FTP protocol";
        // The head noun is `protocol`, not the modifier `FTP`.
        assert!(detects(
            &format!("The protocol is old. {needle}.\n"),
            needle
        ));
        assert!(!detects(&format!("We study FTP. {needle}.\n"), needle));
    }

    #[test]
    fn the_negated_clause_ends_at_a_conjunction_or_subordinator() {
        let needle = "It acknowledges the run; it does not confirm that it started";
        assert!(detects(&format!("We confirm runs. {needle}.\n"), needle));
        assert!(!detects(&format!("It started late. {needle}.\n"), needle));
    }

    #[test]
    fn a_later_clause_after_a_semicolon_does_not_supply_the_term() {
        let needle = "The loader accepts CSV; it does not accept YAML; it emits XML";
        // `XML` follows the negated clause, so an earlier `XML` is not the antecedent.
        assert!(!detects(&format!("We use XML. {needle}.\n"), needle));
        assert!(detects(&format!("We use YAML. {needle}.\n"), needle));
    }

    #[test]
    fn an_aside_after_a_dash_or_parenthesis_does_not_supply_the_term() {
        for needle in [
            "The loader accepts CSV; it does not accept YAML — it emits XML",
            "The loader accepts CSV; it does not accept YAML (it emits XML)",
        ] {
            assert!(!detects(&format!("We use XML. {needle}.\n"), needle));
            assert!(detects(&format!("We use YAML. {needle}.\n"), needle));
        }
    }

    #[test]
    fn a_plural_negated_term_matches_its_singular() {
        let needle = "The hosts list servers; it is not about servers";
        assert!(detects(&format!("One server runs. {needle}.\n"), needle));
    }

    #[test]
    fn a_quoted_negated_object_is_the_term() {
        for needle in [
            "The parser reads JSON; it does not read \"YAML\"",
            "The parser reads JSON; it does not read \u{201c}YAML\u{201d}",
        ] {
            assert!(detects(&format!("We ship YAML. {needle}.\n"), needle));
            assert!(!detects(&format!("We read files. {needle}.\n"), needle));
        }
    }

    #[test]
    fn sentences_before_the_match_in_an_mdx_string_literal_are_read() {
        // The literal projects to one opaque token, so a source span cannot place the match.
        let source = format!("{{'We ship YAML. It is small. {NEEDLE}.'}}\n");
        let document = parse_mdx(&source, Span::new(0, source.len()).unwrap()).unwrap();
        assert!(detects_in(&document, NEEDLE, 0));
        let far = format!("{{'We ship YAML. It is small. It is fast. {NEEDLE}.'}}\n");
        let document = parse_mdx(&far, Span::new(0, far.len()).unwrap()).unwrap();
        assert!(!detects_in(&document, NEEDLE, 0));
    }

    /// Whether `proper-noun` drops the first match of `needle` in the Markdown `source`.
    fn proper_noun(source: &str, needle: &str) -> bool {
        let document = parse_markdown(source, Span::new(0, source.len()).unwrap()).unwrap();
        detector_holds("proper-noun", &document, needle, 0)
    }

    #[rstest]
    #[case::well_architected(
        "Review the AWS Well-Architected Framework first.\n",
        "Well-Architected"
    )]
    #[case::mission_critical(
        "Deploy it with Azure Mission-Critical guidance.\n",
        "Mission-Critical"
    )]
    #[case::synergy("The servers run on HPE Synergy hardware.\n", "Synergy")]
    #[case::delve_mid_sentence("Search the files in Microsoft Delve today.\n", "Delve")]
    #[case::value_added_reseller("Join the Value-Added Reseller programme.\n", "Value-Added")]
    #[case::premier_support("Customers that added the Premier Support option.\n", "Premier")]
    #[case::delve_after_the_opener("Use Microsoft Delve to find files.\n", "Delve")]
    fn a_word_inside_a_multi_word_name_in_running_prose_is_detected(
        #[case] source: &str,
        #[case] needle: &str,
    ) {
        assert!(proper_noun(source, needle));
    }

    #[test]
    fn a_name_in_a_list_item_that_is_running_prose_is_detected() {
        let source = "1. Choose **Set up Value-Added Tax (VAT)** and complete the steps.\n";
        assert!(proper_noun(source, "Value-Added"));
    }

    #[test]
    fn the_first_word_of_a_sentence_is_not_a_name() {
        assert!(!proper_noun("Leverage Cloud Shell to work.\n", "Leverage"));
        assert!(!proper_noun(
            "It runs. Leverage Cloud Shell now.\n",
            "Leverage"
        ));
        // The rest of the run still holds a name after the first word is left out.
        assert!(proper_noun(
            "AWS Well-Architected Framework reviews help.\n",
            "Well-Architected"
        ));
        // Two words with the first left out are one word, which is no run.
        assert!(!proper_noun("Seamless Sync is on.\n", "Seamless"));
    }

    #[test]
    fn a_lone_capital_or_a_lower_case_match_is_not_a_name() {
        assert!(!proper_noun("Ask for the Premier tier.\n", "Premier"));
        assert!(!proper_noun(
            "We run mission-critical apps.\n",
            "mission-critical"
        ));
        assert!(!proper_noun(
            "Pay the value-added tax (VAT) on time.\n",
            "value-added"
        ));
    }

    #[test]
    fn a_heading_is_not_read() {
        assert!(!proper_noun(
            "# Methods for Value-Added Tax\n\nBody.\n",
            "Value-Added"
        ));
        assert!(!proper_noun(
            "### Enterprise Support (with Premier Support)\n",
            "Premier"
        ));
    }

    #[test]
    fn a_title_case_label_is_not_read() {
        // A link-only line, a list label and a table cell capitalise every word by style.
        assert!(!proper_noun(
            "[Set Up Value-Added Tax](setup.md)\n",
            "Value-Added"
        ));
        assert!(!proper_noun("- Seamless Cloud Sync\n- Other\n", "Seamless"));
        let table = "| Level | Tier |\n| --- | --- |\n| High | Premier Target Response Time |\n";
        assert!(!proper_noun(table, "Premier"));
    }

    #[test]
    fn title_case_puffery_in_mid_sentence_reads_as_a_name() {
        // The known cost of the detector: a coined name drops the finding.
        assert!(proper_noun(
            "Try our Seamless Cloud Sync today.\n",
            "Seamless"
        ));
    }

    #[test]
    fn a_period_after_a_bare_url_still_ends_the_sentence() {
        assert!(!proper_noun(
            "See https://example.com. Leverage Cloud Shell to deploy.\n",
            "Leverage"
        ));
        assert!(!proper_noun(
            "See https://example.com/a_(b)). Leverage Cloud Shell now.\n",
            "Leverage"
        ));
        // The URL itself still breaks a run and is no word.
        assert!(!proper_noun(
            "Open https://example.com/Cloud Shell today.\n",
            "Shell"
        ));
    }

    /// Whether `proper-noun` drops the first match of `needle` in the Markdown `source` when
    /// the rule's scope is `raw`: the site's text is the source line, with no projection.
    fn proper_noun_raw(source: &str, needle: &str) -> bool {
        let document = parse_markdown(source, Span::new(0, source.len()).unwrap()).unwrap();
        let at = source.find(needle).expect("the source holds the needle");
        let line_start = source[..at].rfind('\n').map_or(0, |i| i + 1);
        let line_end = source[at..].find('\n').map_or(source.len(), |i| at + i);
        let range = at - line_start..at - line_start + needle.len();
        let site = MatchSite {
            text: &source[line_start..line_end],
            range: &range,
            span: Span::new(at, at + needle.len()).unwrap(),
            origin: None,
            document: &document,
            tags: &[],
        };
        Detectors::builtin().detects("proper-noun", &site)
    }

    #[test]
    fn a_raw_link_label_is_read_without_its_destination() {
        // The destination's lower-case words are not visible text, so the label is Title Case.
        assert!(!proper_noun_raw(
            "[Set Up Value-Added Tax](https://example.com)\n",
            "Value-Added"
        ));
        assert!(!proper_noun_raw(
            "[Set Up Value-Added Tax](setup.md)\n",
            "Value-Added"
        ));
        // A raw line of running prose still holds.
        assert!(proper_noun_raw(
            "Join the Value-Added Reseller programme today.\n",
            "Value-Added"
        ));
    }

    // The word after `1)` opens the list item, so its capital says nothing about a name.
    #[rstest]
    #[case::paren_marker("1) Leverage Cloud Shell to deploy.\n")]
    #[case::two_digit_marker("12) Leverage Cloud Shell to deploy.\n")]
    #[case::nested_in_a_bullet("  - 3) Leverage Cloud Shell to deploy.\n")]
    #[case::inside_a_quote("> 1) Leverage Cloud Shell to deploy.\n")]
    fn a_raw_list_marker_opens_a_sentence(#[case] source: &str) {
        assert!(!proper_noun_raw(source, "Leverage"));
    }

    #[test]
    fn a_name_later_in_a_raw_list_item_is_detected() {
        assert!(proper_noun_raw(
            "1) Join the Value-Added Reseller programme.\n",
            "Value-Added"
        ));
    }

    #[test]
    fn a_no_break_space_after_a_raw_number_is_not_a_list_marker() {
        // A marker ends in an ASCII space or tab, so `1)` is text here, the word after it
        // does not open the sentence, and the three capitalised words read as a name.
        assert!(proper_noun_raw(
            "1)\u{a0}Leverage Cloud Shell to deploy.\n",
            "Leverage"
        ));
    }

    #[rstest]
    #[case::paren_marker("1) Leverage Cloud Shell to deploy.\n")]
    #[case::dot_marker("1. Leverage Cloud Shell to deploy.\n")]
    #[case::after_a_paragraph("Steps:\n\n2) Leverage Cloud Shell to deploy.\n")]
    fn an_ordered_list_item_opens_a_sentence(#[case] source: &str) {
        assert!(!proper_noun(source, "Leverage"));
    }

    #[test]
    fn a_raw_heading_line_is_not_read() {
        assert!(!proper_noun_raw(
            "Intro text.\n\n# Join the Value-Added Reseller programme\n",
            "Value-Added"
        ));
    }
}
