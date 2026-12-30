//! Deterministic diagram signals (experimental).
//!
//! These checks come from the spike `slopvac-8l4.10.1`: 37 usable human Mermaid
//! blocks, 82 draw.io files and 61 LLM Mermaid diagrams, with 60 hand-labelled
//! diagrams. They flag a label that reads as a sentence, a long note, prose that
//! points at the diagram, and prose that walks through the labels. Precision is
//! from the single-annotator sample, so every rule stays experimental.
//!
//! | rule | threshold | severity | precision (recall) on n=60 |
//! |---|---|---|---|
//! | `diagram.label-run-on` | label of 7 words or more | warning | 0.78 (0.88) |
//! | `diagram.label-title-plus-gloss` | 5 words or more, name then gloss | suggestion | untested alone |
//! | `diagram.note-long` | note of 6 words or more | warning | 1.00 (0.38) |
//! | `diagram.meta-reference` | prose that names the diagram | warning | 1.00 (0.05) |
//! | `diagram.prose-restates-labels` | 60% of 3 or more labels in 40 or more prose words | suggestion | 1.00 (0.67), lower bound about 0.77 |
//!
//! The restatement check measures overlap only: prose that names the labels and adds reasons
//! or limits fires too, so its rule is a suggestion.
//!
//! The human baseline for the prose rules is thin: only three human diagrams had
//! enough prose to score. `evals/corpus` has 50 committed human diagrams and no
//! stated-LLM diagram, so it can bound false positives but not recall.
//!
//! A [`Signal`] says which check fired. The rule id, severity and message of each
//! signal's rule live in the diagram rule plugin ([`PLUGIN`]); `slopvac-engine` loads the plugin
//! and turns a [`SignalHit`] into a finding, so suppression and severity follow its
//! configuration.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::OnceLock;

use crate::messages::DiagramMessage;
use crate::{Format, Fragment, Role};

/// A deterministic check that a rule of the diagram plugin names in `match.check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Signal {
    /// A label of seven words or more.
    LabelRunOn,
    /// A label that holds a name and a description.
    LabelTitlePlusGloss,
    /// A note of six words or more.
    NoteLong,
    /// Prose that points at the diagram.
    MetaReference,
    /// Prose that names most of the labels.
    ProseRestatesLabels,
}

impl Signal {
    /// Every signal.
    pub const ALL: [Self; 5] = [
        Self::LabelRunOn,
        Self::LabelTitlePlusGloss,
        Self::NoteLong,
        Self::MetaReference,
        Self::ProseRestatesLabels,
    ];

    /// The `match.check` name of the plugin rule that runs this signal.
    #[must_use]
    pub const fn check(self) -> &'static str {
        match self {
            Self::LabelRunOn => "diagram-label-run-on",
            Self::LabelTitlePlusGloss => "diagram-label-title-plus-gloss",
            Self::NoteLong => "diagram-note-long",
            Self::MetaReference => "diagram-meta-reference",
            Self::ProseRestatesLabels => "diagram-prose-restates-labels",
        }
    }

    /// The signal a `match.check` name selects.
    #[must_use]
    pub fn from_check(check: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.check() == check)
    }

    /// Whether the signal reads the labels and notes of a diagram. The other signals read
    /// the prose beside a fenced diagram. A rule of a label signal has the `diagram-label`
    /// scope, and a rule of a prose signal has the `prose` scope.
    #[must_use]
    pub const fn reads_labels(self) -> bool {
        matches!(
            self,
            Self::LabelRunOn | Self::LabelTitlePlusGloss | Self::NoteLong
        )
    }
}

/// One hit of a [`Signal`]. The engine decides what it becomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalHit {
    /// The check that fired.
    pub signal: Signal,
    /// Byte range in the host file.
    pub span: Range<usize>,
    /// What is wrong and what to do.
    pub message: String,
    /// The text the hit is about, when the span does not show it: a label decoded from a
    /// compressed page has a span over the payload.
    pub matched: Option<String>,
}

/// A paragraph of prose next to a diagram.
#[derive(Debug, Clone)]
pub struct ProseBlock<'a> {
    /// Byte range in the host file.
    pub span: Range<usize>,
    /// The paragraph text.
    pub text: &'a str,
}

/// The diagram rule plugin: category files as `(file name, JSON text)`, ready for
/// `RuleSet::from_sources`. It holds a rule for every [`Signal`] and the rules that need a
/// reviewer.
pub const PLUGIN: [(&str, &str); 1] = [("diagram.json", include_str!("../plugin/diagram.json"))];

const RUN_ON_WORDS: usize = 7;
const GLOSS_MIN_WORDS: usize = 5;
/// The words of the name before the first gloss separator.
const GLOSS_HEAD_WORDS: std::ops::RangeInclusive<usize> = 1..=4;
/// The fewest words of a gloss.
const GLOSS_WORDS: usize = 2;
/// A gloss of this many words or more reads as a description without a comma.
const GLOSS_LIST_WORDS: usize = 3;
/// The separators between a name and its gloss, besides a line break. The earliest one wins.
const GLOSS_SEPARATORS: [&str; 5] = [":", " - ", " \u{2013} ", " / ", "("];
const NOTE_WORDS: usize = 6;
const MIN_LABELS: usize = 3;
const MIN_PROSE_WORDS: usize = 40;
const MENTION_SHARE: f64 = 0.6;
const COVERAGE: f64 = 0.6;

/// The characters besides whitespace that split a label into words.
const WORD_SPLITS: [char; 2] = ['<', '>'];
/// Text that makes a word a code token wherever it appears.
const CODE_MARKS: [&str; 3] = ["`", "()", "::"];
/// Characters that make a word a code token when they join two parts with a letter or digit.
const CODE_JOINERS: [char; 3] = ['/', '_', '.'];

/// The nouns a meta reference names.
const META_NOUNS: &[&str] = &["diagram", "flowchart", "figure", "chart", "graph"];
/// The words that follow `the` or `this` and a noun in a meta reference.
const META_VERBS: &[&str] = &["above", "below", "shows", "illustrates", "depicts"];
/// The words that open a meta reference before a noun.
const META_DEMONSTRATIVES: &[&str] = &["the", "this"];
/// The participles of an `as shown in the figure` reference.
const META_PARTICIPLES: &[&str] = &["shown", "illustrated", "depicted"];
/// The words that end an `in the figure below` reference.
const META_LOCATORS: &[&str] = &["above", "below"];

const STOPWORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "in", "is", "it", "its", "of",
    "on", "or", "the", "to", "with",
];

/// The label text the rules see.
fn label_text<'a>(source: &'a str, f: &'a Fragment) -> &'a str {
    f.text.as_deref().unwrap_or_else(|| &source[f.span.clone()])
}

/// The most bytes of one `<br>` tag that [`scan_br`] reads, so an unclosed tag costs a
/// bounded scan and a label of many of them stays linear.
const MAX_BR_TAG: usize = 1024;

/// What [`scan_br`] found at the start of a string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BrScan {
    /// Not a `<br` opener. `<brand>` and `<br-x>` are other tags.
    NotBr,
    /// A whole `<br>` tag of this many bytes.
    Tag(usize),
    /// A `<br` opener that has no usable end, after this many bytes were read.
    Rejected(usize),
}

/// Read a `<br>` tag at the start of `s`: `<br` in any case, then whitespace, `/` or `>`, then
/// any attributes up to the closing `>`.
///
/// A `>` or `<` inside a quoted attribute value belongs to the value, as in
/// `<br data-note="x < y">`. The scan reads at most [`MAX_BR_TAG`] bytes, so a label of many
/// unclosed openers stays linear.
///
/// One rule covers a `<br` opener with no usable end: an unquoted `<` inside, no `>` before
/// the end, or a tag past the cap. That opener is not a tag. It is plain text, and a break
/// can start at any later position, including the `<` of a nested `<br>`. The raw word path
/// and the draw.io conversion both apply this rule, so they report the same signals.
pub(crate) fn scan_br(s: &str) -> BrScan {
    let Some(head) = s.get(..3) else {
        return BrScan::NotBr;
    };
    if !head.eq_ignore_ascii_case("<br") {
        return BrScan::NotBr;
    }
    let rest = &s[3..];
    let Some(first) = rest.chars().next() else {
        return BrScan::NotBr;
    };
    if !(first == '>' || first == '/' || first.is_whitespace()) {
        return BrScan::NotBr;
    }
    let mut quote = None;
    for (at, c) in rest.char_indices() {
        if at >= MAX_BR_TAG {
            return BrScan::Rejected(3 + at);
        }
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return BrScan::Tag(3 + at + 1),
            (None, '<') => return BrScan::Rejected(3 + at + 1),
            _ => {}
        }
    }
    BrScan::Rejected(s.len())
}

/// The length of an HTML `<br>` tag at the start of `s`, if [`scan_br`] finds one.
pub(crate) fn br_tag_len(s: &str) -> Option<usize> {
    match scan_br(s) {
        BrScan::Tag(len) => Some(len),
        BrScan::NotBr | BrScan::Rejected(_) => None,
    }
}

/// The length of a line break at the start of `s`: a newline, an HTML `<br>` tag, or, when
/// `literal_n` is set, a backslash followed by `n`. Only `PlantUML` renders that escape as a break.
fn break_len(s: &str, literal_n: bool) -> Option<usize> {
    if literal_n && s.starts_with("\\n") {
        return Some(2);
    }
    if s.starts_with('\n') {
        return Some(1);
    }
    br_tag_len(s)
}

#[cfg(test)]
thread_local! {
    /// How many times [`find_break`] ran on this thread, so a test can bound the work.
    static BREAK_SEARCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The first line break in `label` as `(start, length)`.
fn find_break(label: &str, literal_n: bool) -> Option<(usize, usize)> {
    #[cfg(test)]
    BREAK_SEARCHES.with(|n| n.set(n.get() + 1));
    label
        .char_indices()
        .find_map(|(at, _)| break_len(&label[at..], literal_n).map(|len| (at, len)))
}

/// The text between line breaks in `label`, each with its byte offset. The iterator finds each
/// break only when the caller reads the next segment, so it stores no entry per break.
fn segments(label: &str, literal_n: bool) -> impl Iterator<Item = (usize, &str)> {
    let mut next = Some(0);
    std::iter::from_fn(move || {
        let at = next?;
        let rest = &label[at..];
        let Some((b, len)) = find_break(rest, literal_n) else {
            next = None;
            return Some((at, rest));
        };
        next = Some(at + b + len);
        Some((at, &rest[..b]))
    })
}

/// The words of one segment. Tokens without a letter or digit are dropped.
fn segment_words(segment: &str) -> impl Iterator<Item = &str> {
    segment
        .split(|c: char| c.is_whitespace() || WORD_SPLITS.contains(&c))
        .filter(|w| w.chars().any(char::is_alphanumeric))
}

/// The words of a label. Line breaks separate words, and tokens without a letter or digit are
/// dropped. The words are found as the caller reads them, so none are stored.
fn words(label: &str, literal_n: bool) -> impl Iterator<Item = &str> {
    segments(label, literal_n).flat_map(|(_, segment)| segment_words(segment))
}

fn word_count(label: &str, literal_n: bool) -> usize {
    words(label, literal_n).count()
}

#[cfg(test)]
thread_local! {
    /// How many times [`is_code_token`] ran on this thread, so a test can bound the work.
    static CODE_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn is_code_token(word: &str) -> bool {
    #[cfg(test)]
    CODE_CHECKS.with(|n| n.set(n.get() + 1));
    let inner = |sep: char| {
        word.split(sep).count() > 1
            && word
                .split(sep)
                .all(|part| part.chars().any(char::is_alphanumeric))
    };
    CODE_MARKS.iter().any(|mark| word.contains(mark)) || CODE_JOINERS.into_iter().any(inner)
}

/// The counted words of `label` and whether it holds a code token, in one pass.
///
/// A code token in a gathered multi-line block (`joined`) exempts only the words between its
/// two nearest breaks, so a prose line beside a filename still counts. A `<br>` tag breaks
/// a line as a newline does, so a label reads the same in either form. In any other label, the
/// caller skips the whole label on a code token, so every word counts here.
fn label_words(label: &str, joined: bool, literal_n: bool) -> (usize, bool) {
    let (mut counted, mut any_code) = (0, false);
    for (_, segment) in segments(label, literal_n) {
        // Once a code token is known, no later word of its scope needs the check: the rest of
        // the label when it is not joined, the rest of the segment when it is.
        let mut known = any_code && !joined;
        let (mut n, mut code) = (0, false);
        for word in segment_words(segment) {
            n += 1;
            if !known && is_code_token(word) {
                (code, known) = (true, true);
            }
        }
        any_code |= code;
        if !(joined && code) {
            counted += n;
        }
    }
    (counted, any_code)
}

fn gloss_split(label: &str, literal_n: bool) -> Option<(&str, &str)> {
    let line = find_break(label, literal_n).map(|(at, len)| (at, len, true));
    let other = GLOSS_SEPARATORS
        .iter()
        .filter_map(|sep| label.find(sep).map(|at| (at, sep.len(), false)))
        .min_by_key(|&(at, ..)| at);
    let (at, len, is_break) = match (line, other) {
        (Some(l), Some(o)) => {
            if o.0 < l.0 {
                o
            } else {
                l
            }
        }
        (l, o) => l.or(o)?,
    };
    let (head, gloss) = (&label[..at], &label[at + len..]);
    // A line break between two names lists components, as in "Istio Sidecar" over
    // "Envoy Pilot". It is a gloss only when the second line is not all capitalised words.
    (!is_break || !all_capitalised(gloss, literal_n)).then_some((head, gloss))
}

/// Every word starts with a capital letter, so the text reads as a name.
fn all_capitalised(text: &str, literal_n: bool) -> bool {
    let mut list = words(text, literal_n).peekable();
    list.peek().is_some()
        && list.all(|w| {
            w.chars()
                .find(|c| c.is_alphanumeric())
                .is_some_and(char::is_uppercase)
        })
}

/// Check the labels of one diagram written in `format`.
///
/// The format matters for the literal `\n` escape, which only `PlantUML` renders as a line break.
#[must_use]
pub fn check_labels(source: &str, fragments: &[Fragment], format: Format) -> Vec<SignalHit> {
    let literal_n = format == Format::PlantUml;
    let mut out = Vec::new();
    for f in fragments {
        let label = label_text(source, f);
        let (count, has_code) = label_words(label, f.joined, literal_n);
        if has_code
            && !f.joined
            && matches!(f.role, Role::Node | Role::Edge | Role::Group | Role::Note)
        {
            continue;
        }
        let finding = |signal, message: String| SignalHit {
            signal,
            span: f.span.clone(),
            message,
            matched: f.text.clone(),
        };
        match f.role {
            Role::Note => {
                if count >= NOTE_WORDS {
                    out.push(finding(
                        Signal::NoteLong,
                        DiagramMessage::NoteLong { count }.to_string(),
                    ));
                }
            }
            Role::Node | Role::Edge | Role::Group => {
                if count >= RUN_ON_WORDS {
                    out.push(finding(
                        Signal::LabelRunOn,
                        DiagramMessage::LabelRunOn { count }.to_string(),
                    ));
                } else if f.role != Role::Edge
                    && !has_code
                    && count >= GLOSS_MIN_WORDS
                    && let Some((head, gloss)) = gloss_split(label, literal_n)
                {
                    let head_words = word_count(head, literal_n);
                    let gloss_words = word_count(gloss, literal_n);
                    let list = gloss.contains(',') || gloss_words >= GLOSS_LIST_WORDS;
                    if GLOSS_HEAD_WORDS.contains(&head_words) && gloss_words >= GLOSS_WORDS && list
                    {
                        out.push(finding(
                            Signal::LabelTitlePlusGloss,
                            DiagramMessage::LabelTitlePlusGloss.to_string(),
                        ));
                    }
                }
            }
            Role::Message | Role::Title | Role::Text | Role::Member => {}
        }
    }
    out
}

/// A word with its byte range in a paragraph.
fn spans(text: &str) -> Vec<(Range<usize>, String)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text
        .char_indices()
        .chain(std::iter::once((text.len(), ' ')))
    {
        let part = c.is_alphanumeric() || c == '\'';
        match (part, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push((s..i, text[s..i].to_lowercase()));
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// Whether the phrase ends at word `k`: no word follows, sentence punctuation comes first, or
/// the next word starts a new phrase. "See the diagram for the components" ends at `diagram`;
/// in "See the diagram editor" the noun modifies `editor`, so the phrase does not point at the
/// diagram. A hyphen, slash, underscore or dot glued between the two words joins them into one
/// compound ("diagram-rendering", "diagram.svg"), so it does not end the phrase either.
fn phrase_ends_after(text: &str, w: &[(Range<usize>, String)], k: usize) -> bool {
    const FOLLOWERS: &[&str] = &["for", "of", "to", "and", "or", "in", "on", "at", "with"];
    const JOINERS: &[char] = &['-', '\u{2010}', '\u{2011}', '/', '_', '.'];
    let Some((next, word)) = w.get(k + 1) else {
        return true;
    };
    let gap = &text[w[k].0.end..next.start];
    if !gap.is_empty() && gap.chars().all(|c| JOINERS.contains(&c)) {
        return false;
    }
    !gap.trim().is_empty() || FOLLOWERS.contains(&word.as_str())
}

/// Find phrases that point at the diagram, as byte ranges in `text`. Each match is a complete phrase that ends in a
/// diagram noun or a locating word, so "as shown in the logs" and a cut-off prefix do not match.
fn meta_references(text: &str) -> Vec<Range<usize>> {
    const NOUNS: &[&str] = META_NOUNS;
    const VERBS: &[&str] = META_VERBS;
    const DEMONSTRATIVES: &[&str] = META_DEMONSTRATIVES;
    let w = spans(text);
    let mut out = Vec::new();
    let mut i = 0;
    while i < w.len() {
        let at = |k: usize| w.get(i + k).map_or("", |(_, s)| s.as_str());
        let len = if DEMONSTRATIVES.contains(&at(0))
            && NOUNS.contains(&at(1))
            && VERBS.contains(&at(2))
        {
            3
        } else if at(0) == "see"
            && DEMONSTRATIVES.contains(&at(1))
            && NOUNS.contains(&at(2))
            && !VERBS.contains(&at(3))
            && phrase_ends_after(text, &w, i + 2)
        {
            // "See the figure below" is left to the first branch, one word on.
            3
        } else if at(0) == "as"
            && META_PARTICIPLES.contains(&at(1))
            && at(2) == "in"
            && DEMONSTRATIVES.contains(&at(3))
            && NOUNS.contains(&at(4))
        {
            5
        } else if at(0) == "in"
            && DEMONSTRATIVES.contains(&at(1))
            && NOUNS.contains(&at(2))
            && META_LOCATORS.contains(&at(3))
        {
            4
        } else {
            i += 1;
            continue;
        };
        out.push(w[i].0.start..w[i + len - 1].0.end);
        i += len;
    }
    out
}

/// Paragraph analyses made so far in this process.
#[cfg(feature = "test-counters")]
static PROSE_ANALYSES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The number of paragraphs the prose signals have analysed so far in this process. A test
/// that lints many diagrams around one paragraph and reads the difference shows whether the
/// paragraph is analysed once or once per diagram.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn prose_analyses() -> usize {
    PROSE_ANALYSES.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(feature = "test-counters")]
fn count_prose_analysis() {
    PROSE_ANALYSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(not(feature = "test-counters"))]
fn count_prose_analysis() {}

fn content_tokens(text: &str) -> Vec<String> {
    spans(text)
        .into_iter()
        .map(|(_, w)| w)
        .filter(|w| !STOPWORDS.contains(&w.as_str()))
        .collect()
}

/// The content tokens of a label: its words as [`check_labels`] splits them, so a line break
/// separates two words and is not a token, then tokenised and filtered as prose is.
fn label_tokens(label: &str, literal_n: bool) -> Vec<String> {
    words(label, literal_n).flat_map(content_tokens).collect()
}

/// What the prose signals read from one paragraph, computed once and shared by every diagram
/// that has the paragraph nearby.
///
/// The paragraph is analysed on first use, so a paragraph no check reads costs nothing. Share
/// one value among all the diagrams beside the paragraph instead of making one for each.
#[derive(Debug)]
pub struct ProseAnalysis<'a> {
    text: &'a str,
    read: OnceLock<Read>,
}

#[derive(Debug)]
struct Read {
    words: usize,
    /// Byte ranges in the paragraph text.
    meta: Vec<Range<usize>>,
    tokens: HashSet<String>,
}

impl<'a> ProseAnalysis<'a> {
    /// A paragraph, not yet analysed.
    #[must_use]
    pub const fn new(text: &'a str) -> Self {
        Self {
            text,
            read: OnceLock::new(),
        }
    }

    fn read(&self) -> &Read {
        self.read.get_or_init(|| {
            count_prose_analysis();
            Read {
                words: word_count(self.text, false),
                meta: meta_references(self.text),
                tokens: content_tokens(self.text).into_iter().collect(),
            }
        })
    }
}

/// Check the prose next to one diagram.
///
/// `prose` holds the nearest paragraph before and after the diagram. A meta
/// reference is reported per phrase. A restatement is reported once, on the
/// first paragraph.
///
/// Label text is split into words the way [`check_labels`] splits it, so a line break in a
/// label written in `format` separates two words and is not a word itself.
///
/// This analyses each paragraph afresh. To check many diagrams that share a paragraph, build
/// one [`ProseAnalysis`] per paragraph and call [`check_prose_analysed`].
#[must_use]
pub fn check_prose(
    source: &str,
    fragments: &[Fragment],
    prose: &[ProseBlock<'_>],
    format: Format,
) -> Vec<SignalHit> {
    let analyses: Vec<_> = prose.iter().map(|b| ProseAnalysis::new(b.text)).collect();
    let refs: Vec<_> = analyses.iter().collect();
    check_prose_analysed(source, fragments, prose, &refs, format)
}

/// [`check_prose`] with the analysis of each paragraph supplied by the caller.
///
/// `analyses[i]` must be the analysis of `prose[i].text`; the two slices must be the same
/// length, and a hit is dropped for a block that has no analysis.
#[must_use]
pub fn check_prose_analysed(
    source: &str,
    fragments: &[Fragment],
    prose: &[ProseBlock<'_>],
    analyses: &[&ProseAnalysis<'_>],
    format: Format,
) -> Vec<SignalHit> {
    let literal_n = format == Format::PlantUml;
    let mut out = Vec::new();
    for (block, analysis) in prose.iter().zip(analyses) {
        for span in &analysis.read().meta {
            out.push(SignalHit {
                signal: Signal::MetaReference,
                span: block.span.start + span.start..block.span.start + span.end,
                matched: None,
                message: DiagramMessage::MetaReference.to_string(),
            });
        }
    }
    let prose_words: usize = analyses.iter().map(|a| a.read().words).sum();
    let labels: Vec<Vec<String>> = fragments
        .iter()
        .filter(|f| matches!(f.role, Role::Node | Role::Group))
        .map(|f| label_tokens(label_text(source, f), literal_n))
        .collect();
    if let Some(first) = prose.first()
        && labels.len() >= MIN_LABELS
        && prose_words >= MIN_PROSE_WORDS
    {
        let known = |t: &String| analyses.iter().any(|a| a.read().tokens.contains(t));
        let mentioned = labels
            .iter()
            .filter(|tokens| {
                !tokens.is_empty()
                    && count_f64(tokens.iter().filter(|t| known(t)).count())
                        >= MENTION_SHARE * count_f64(tokens.len())
            })
            .count();
        if count_f64(mentioned) >= COVERAGE * count_f64(labels.len()) {
            out.push(SignalHit {
                signal: Signal::ProseRestatesLabels,
                span: first.span.clone(),
                matched: None,
                message: DiagramMessage::ProseRestatesLabels {
                    mentioned,
                    labels: labels.len(),
                }
                .to_string(),
            });
        }
    }
    out
}

#[allow(clippy::cast_precision_loss)]
fn count_f64(n: usize) -> f64 {
    n as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frag(role: Role, source: &str, label: &str) -> Fragment {
        let start = source.find(label).unwrap();
        Fragment {
            span: start..start + label.len(),
            text: None,
            role,
            logical: String::new(),
            joined: false,
        }
    }

    fn rules_in(format: Format, source: &str, parts: &[(Role, &str)]) -> Vec<Signal> {
        let fragments: Vec<_> = parts.iter().map(|(r, l)| frag(*r, source, l)).collect();
        check_labels(source, &fragments, format)
            .iter()
            .map(|f| f.signal)
            .collect()
    }

    fn rules(source: &str, parts: &[(Role, &str)]) -> Vec<Signal> {
        rules_in(Format::Mermaid, source, parts)
    }

    // The iterator finds each segment only when the caller reads it, so a label of many breaks
    // and no words stores no entry per break: reading the first segment searches for one break.
    #[test]
    fn segments_search_for_a_break_only_when_read() {
        let label = "<br>".repeat(100_000);
        BREAK_SEARCHES.with(|n| n.set(0));
        let first = segments(&label, true).next();
        assert_eq!(first, Some((0, "")));
        assert_eq!(BREAK_SEARCHES.with(std::cell::Cell::get), 1);
    }

    // A code token settles the whole label when it is not joined, so the words after it need no
    // check: one filename and a hundred thousand words cost one check, not one per word.
    #[rstest::rstest]
    #[case::unjoined(false, 1)]
    #[case::joined_one_segment(true, 1)]
    fn a_known_code_token_ends_the_code_checks(#[case] joined: bool, #[case] want: usize) {
        let label = format!("see config.yaml {}", "a ".repeat(100_000));
        CODE_CHECKS.with(|n| n.set(0));
        let (count, code) = label_words(&label, joined, false);
        assert!(code);
        assert_eq!(count, if joined { 0 } else { 100_002 });
        // "see", then "config.yaml", which is the code token, then nothing more.
        assert_eq!(CODE_CHECKS.with(std::cell::Cell::get), want + 1);
    }

    #[test]
    fn run_on_flags_seven_words_not_six() {
        let src = "one two three four five six\none two three four five six seven\n";
        assert_eq!(
            rules(
                src,
                &[
                    (Role::Node, "one two three four five six"),
                    (Role::Node, "one two three four five six seven"),
                ]
            ),
            [Signal::LabelRunOn]
        );
    }

    #[test]
    fn run_on_exempts_message_member_text_and_code_tokens() {
        let long = "send the request to the remote service now";
        let code = "call src/api/handler.rs for the retry logic path";
        let src = format!("{long}\n{code}\n");
        assert_eq!(
            rules(
                &src,
                &[
                    (Role::Message, long),
                    (Role::Member, long),
                    (Role::Text, long),
                    (Role::Node, code),
                ]
            ),
            Vec::<Signal>::new()
        );
    }

    // "Order Service" is 2 words and "handles checkout and refunds" is 4, so each label has
    // 6 words: below the run-on threshold of 7, and a name plus a gloss of 3 words or more.
    #[rstest::rstest]
    #[case::self_closing("Order Service<br/>handles checkout and refunds")]
    #[case::spaced_self_closing("Order Service<br />handles checkout and refunds")]
    #[case::bare("Order Service<br>handles checkout and refunds")]
    #[case::upper_case("Order Service<BR/>handles checkout and refunds")]
    #[case::inner_space("Order Service<br / >handles checkout and refunds")]
    fn a_br_variant_separates_name_from_gloss_and_is_not_a_word(#[case] label: &str) {
        let src = format!("{label}\n");
        assert_eq!(
            rules(&src, &[(Role::Node, label)]),
            [Signal::LabelTitlePlusGloss]
        );
    }

    // Five visible words. If `<br class=x>` were not a break, `br` and `class=x` would add two
    // words and the label would read as seven: a run-on.
    #[test]
    fn a_br_tag_with_attributes_is_a_break_not_two_words() {
        let label = "Order Service<br class=x>handles checkout refunds";
        let src = format!("{label}\n");
        assert_eq!(
            rules(&src, &[(Role::Node, label)]),
            [Signal::LabelTitlePlusGloss]
        );
    }

    // Six visible words and no separator. A matcher that stops at the `<br` prefix would split
    // after "Order Service" and report a gloss.
    #[rstest::rstest]
    #[case::brand("Order Service<brand>handles checkout refunds")]
    #[case::hyphenated("Order Service<br-x>handles checkout refunds")]
    fn a_tag_that_only_starts_with_br_is_not_a_break(#[case] label: &str) {
        let src = format!("{label}\n");
        assert_eq!(rules(&src, &[(Role::Node, label)]), Vec::<Signal>::new());
    }

    // The same 6-word label with a literal backslash-n. Only PlantUML renders the escape as a break.
    #[rstest::rstest]
    #[case::plantuml(Format::PlantUml, vec![Signal::LabelTitlePlusGloss])]
    #[case::mermaid(Format::Mermaid, vec![])]
    #[case::drawio(Format::Drawio, vec![])]
    fn a_literal_backslash_n_is_a_break_only_in_plantuml(
        #[case] format: Format,
        #[case] want: Vec<Signal>,
    ) {
        let label = r"Order Service\nhandles checkout and refunds";
        let src = format!("{label}\n");
        assert_eq!(rules_in(format, &src, &[(Role::Node, label)]), want);
    }

    #[test]
    fn title_plus_gloss_needs_a_separator_and_a_list() {
        let a = "Clean Data: remove duplicates, nulls";
        let b = "Raw Data Storage Temporary Holding";
        let c = "Monitoring and Logging - latency, errors, drift";
        let src = format!("{a}\n{b}\n{c}\n");
        assert_eq!(
            rules(&src, &[(Role::Node, a), (Role::Node, b), (Role::Node, c)]),
            [Signal::LabelTitlePlusGloss, Signal::LabelTitlePlusGloss]
        );
    }

    #[test]
    fn a_line_break_between_component_names_is_not_a_gloss() {
        let names = "Istio Sidecar\nEnvoy / Pilot Engine";
        let gloss = "Clean Data\nremove duplicates, nulls";
        let note = "Merge\n(32 + 2048 + 2048 values)";
        let src = format!("{names}\n{gloss}\n{note}\n");
        assert_eq!(
            rules(
                &src,
                &[(Role::Node, names), (Role::Node, gloss), (Role::Node, note)]
            ),
            [Signal::LabelTitlePlusGloss, Signal::LabelTitlePlusGloss]
        );
    }

    #[test]
    fn a_decoded_label_is_the_matched_text_and_the_span_stays_on_the_source() {
        let source = "<diagram>cGF5bG9hZA==</diagram>";
        let start = source.find("cGF5").unwrap();
        let fragment = Fragment {
            span: start..start + "cGF5bG9hZA==".len(),
            text: Some("one two three four five six seven".to_string()),
            role: Role::Node,
            logical: String::new(),
            joined: false,
        };
        let hits = check_labels(source, std::slice::from_ref(&fragment), Format::Mermaid);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].span, fragment.span);
        assert_eq!(
            hits[0].matched.as_deref(),
            Some("one two three four five six seven")
        );
    }

    #[test]
    fn code_tokens_exempt_long_notes_too() {
        let note = "reads config from src/app/config.rs on every start";
        assert_eq!(rules(note, &[(Role::Note, note)]), Vec::<Signal>::new());
    }

    #[test]
    fn note_long_flags_six_words() {
        let five = "keys rotate every night here";
        let six = "keys rotate every night at midnight";
        let src = format!("{five}\n{six}\n");
        assert_eq!(
            rules(&src, &[(Role::Note, five), (Role::Note, six)]),
            [Signal::NoteLong]
        );
    }

    #[test]
    fn converted_text_is_what_counts() {
        let src = "x";
        let f = Fragment {
            span: 0..1,
            text: Some("a b c d e f g".to_string()),
            role: Role::Node,
            logical: String::new(),
            joined: false,
        };
        assert_eq!(
            check_labels(src, &[f], Format::Mermaid)[0].signal,
            Signal::LabelRunOn
        );
    }

    fn prose_rules(source: &str, labels: &[&str], text: &str) -> Vec<SignalHit> {
        let fragments: Vec<_> = labels.iter().map(|l| frag(Role::Node, source, l)).collect();
        let block = ProseBlock {
            span: 100..100 + text.len(),
            text,
        };
        check_prose(source, &fragments, &[block], Format::Mermaid)
    }

    #[test]
    fn meta_reference_reports_the_phrase_span() {
        let text = "Overall, the diagram above shows the flow. Next, retries.";
        let found = prose_rules("", &[], text);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].signal, Signal::MetaReference);
        let start = text.find("the diagram above").unwrap() + 100;
        assert_eq!(found[0].span, start..start + "the diagram above".len());
    }

    #[test]
    fn meta_reference_needs_a_complete_phrase_ending_in_a_diagram_noun() {
        for text in [
            "As shown in the logs, requests fan out.",
            "As shown in the",
            "As shown in the diagrams team notes.",
            "In the diagram",
            "The diagram",
            "This chart is blue.",
            "as shown in",
        ] {
            assert_eq!(prose_rules("", &[], text), Vec::new(), "{text}");
        }
        let text = "Requests fan out, as shown in the diagram.";
        let found = prose_rules("", &[], text);
        let start = text.find("as shown").unwrap() + 100;
        assert_eq!(
            found[0].span,
            start..start + "as shown in the diagram".len()
        );
    }

    #[test]
    fn meta_reference_reads_a_see_instruction() {
        let text = "See the diagram for the components.";
        let found = prose_rules("", &[], text);
        assert_eq!(found.len(), 1, "{text}");
        assert_eq!(found[0].signal, Signal::MetaReference);
        assert_eq!(found[0].span, 100..100 + "See the diagram".len());
        for text in [
            "See the docs for the components.",
            "See the diagram editor to change labels.",
            // A hyphen, slash, underscore or dot glued between two words joins a compound noun.
            "See the diagram-rendering settings.",
            "See the diagram\u{2010}rendering settings.",
            "See the diagram/flow docs.",
            "See the diagram_export option.",
            "See the diagram.svg file.",
        ] {
            assert_eq!(prose_rules("", &[], text), Vec::new(), "{text}");
        }
        // Sentence punctuation still ends the phrase.
        for text in [
            "See the diagram, then read the notes.",
            "See the diagram. It lists the components.",
            "See the diagram (it is short).",
        ] {
            let found = prose_rules("", &[], text);
            assert_eq!(found.len(), 1, "{text}");
            assert_eq!(found[0].signal, Signal::MetaReference, "{text}");
            assert_eq!(found[0].span, 100..100 + "See the diagram".len(), "{text}");
        }
    }

    #[test]
    fn two_distinct_meta_references_are_reported_once_each() {
        let text = "In the diagram above and the figure below, requests retry.";
        let found = prose_rules("", &[], text);
        let got: Vec<_> = found.iter().map(|f| (f.signal, f.span.clone())).collect();
        assert_eq!(
            got,
            [
                (Signal::MetaReference, 100..120),
                (Signal::MetaReference, 125..141),
            ]
        );
    }

    #[test]
    fn meta_reference_variants_report_rule_and_exact_span() {
        for (text, phrase) in [
            (
                "As shown in the diagram, requests fan out.",
                "As shown in the diagram",
            ),
            (
                "Requests fan out, as illustrated in the diagram.",
                "as illustrated in the diagram",
            ),
            (
                "Requests fan out, as depicted in this figure.",
                "as depicted in this figure",
            ),
            ("See the figure below for details.", "the figure below"),
            (
                "This flowchart illustrates retries.",
                "This flowchart illustrates",
            ),
            ("The chart depicts the retry path.", "The chart depicts"),
            ("Details are in the diagram above.", "in the diagram above"),
        ] {
            let found = prose_rules("", &[], text);
            assert_eq!(found.len(), 1, "{text}");
            assert_eq!(found[0].signal, Signal::MetaReference, "{text}");
            let start = text.find(phrase).unwrap() + 100;
            assert_eq!(found[0].span, start..start + phrase.len(), "{text}");
        }
        assert_eq!(
            prose_rules("", &[], "The diagrams team owns this.").len(),
            0
        );
    }

    const LABELS: &str = "Load Balancer\nAPI Gateway\nAuth Service\nUser Database\n";
    const RESTATING: &str = "Requests reach the load balancer first. The balancer forwards each request to the API gateway. The gateway asks the auth service to check the token, and then the user database returns the account record for that user. Responses travel back through the same path to the client over the network connection.";

    #[test]
    fn prose_that_names_most_labels_is_flagged_once() {
        let labels = [
            "Load Balancer",
            "API Gateway",
            "Auth Service",
            "User Database",
        ];
        let found = prose_rules(LABELS, &labels, RESTATING);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].signal, Signal::ProseRestatesLabels);
        assert_eq!(found[0].span, 100..100 + RESTATING.len());
    }

    #[test]
    fn prose_that_adds_information_passes() {
        let text = "We cap each tenant at 200 requests per second because the shared cache saturates beyond that point. When the cache fails, reads fall back to the primary at a latency cost of roughly 40 milliseconds, so alerts fire on the hit ratio instead of errors.";
        let labels = [
            "Load Balancer",
            "API Gateway",
            "Auth Service",
            "User Database",
        ];
        assert_eq!(prose_rules(LABELS, &labels, text), Vec::new());
    }

    /// Three labels of three words, with a line break after the first word, written with
    /// `brk`. The prose names the last two words of each label and never the first, so a
    /// label is mentioned at 2 of 3 words (0.67, above the 0.6 share). A break read as a word
    /// (`br`) adds a token the prose never names (2 of 4), and a break glued to the next word
    /// (`nload`) hides a named word (1 of 3), so either drops the label below the share.
    fn broken_labels(brk: &str) -> [String; 3] {
        [
            format!("Primary{brk}Load Balancer"),
            format!("Public{brk}API Gateway"),
            format!("Internal{brk}Auth Service"),
        ]
    }

    const NAMES_TWO_WORDS: &str = "Requests reach the load balancer first. The balancer forwards each request to the API gateway, which asks the auth service to check the token before anything else happens. Responses travel back through the same path to the client over the network connection, and the gateway records the latency of every call it makes.";

    fn restatements(format: Format, labels: &[String], text: &str) -> Vec<(Signal, Range<usize>)> {
        let source = labels.join("\n");
        let fragments: Vec<_> = labels
            .iter()
            .map(|l| frag(Role::Node, &source, l))
            .collect();
        let block = ProseBlock {
            span: 100..100 + text.len(),
            text,
        };
        check_prose(&source, &fragments, &[block], format)
            .into_iter()
            .map(|hit| (hit.signal, hit.span))
            .collect()
    }

    // A label break written as `<br>`, `<br/>` or, in PlantUML, a literal backslash-n is the
    // same break as a newline, for the prose check as for the label checks.
    #[rstest::rstest]
    #[case::br(Format::Mermaid, "<br>")]
    #[case::br_self_closing(Format::Mermaid, "<br/>")]
    #[case::br_spaced(Format::Drawio, "<br />")]
    #[case::plantuml_literal_n(Format::PlantUml, r"\n")]
    fn a_label_break_reads_as_a_newline_in_the_prose_check(
        #[case] format: Format,
        #[case] brk: &str,
    ) {
        let newline = restatements(format, &broken_labels("\n"), NAMES_TWO_WORDS);
        assert_eq!(
            newline,
            [(
                Signal::ProseRestatesLabels,
                100..100 + NAMES_TWO_WORDS.len()
            )]
        );
        assert_eq!(
            restatements(format, &broken_labels(brk), NAMES_TWO_WORDS),
            newline
        );
        let unrelated = "We cap each tenant at 200 requests per second because the shared cache saturates beyond that point. When the cache fails, reads fall back to the primary at a latency cost of roughly 40 milliseconds, so alerts fire on the hit ratio instead of errors.";
        assert_eq!(restatements(format, &broken_labels(brk), unrelated), []);
        assert_eq!(restatements(format, &broken_labels("\n"), unrelated), []);
    }

    #[rstest::rstest]
    #[case::br(Format::Mermaid, "<br>")]
    #[case::br_self_closing(Format::Mermaid, "<br/>")]
    #[case::plantuml_literal_n(Format::PlantUml, r"\n")]
    fn a_label_break_reads_as_a_newline_in_the_label_checks(
        #[case] format: Format,
        #[case] brk: &str,
    ) {
        let hits = |brk: &str| {
            let note = format!("keys rotate{brk}every night at midnight");
            let node = format!("Order Service{brk}handles checkout and refunds");
            let source = format!("{note}\n{node}\n");
            let fragments = [
                frag(Role::Note, &source, &note),
                frag(Role::Node, &source, &node),
            ];
            check_labels(&source, &fragments, format)
                .into_iter()
                .map(|hit| (hit.signal, hit.message))
                .collect::<Vec<_>>()
        };
        let newline = hits("\n");
        assert_eq!(
            newline.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
            [Signal::NoteLong, Signal::LabelTitlePlusGloss]
        );
        assert_eq!(hits(brk), newline);
    }

    #[test]
    fn restatement_needs_enough_labels_and_prose() {
        let labels = ["Load Balancer", "API Gateway"];
        assert_eq!(prose_rules(LABELS, &labels, RESTATING), Vec::new());
        let labels = ["Load Balancer", "API Gateway", "Auth Service"];
        assert_eq!(
            prose_rules(
                LABELS,
                &labels,
                "The load balancer, API gateway and auth service."
            ),
            Vec::new()
        );
    }

    /// The markers around the block of `docs/guides/diagram-rules.md` that
    /// [`thresholds_block`] renders.
    const GUIDE_BEGIN: &str = "<!-- generated:diagram-thresholds begin: the test the_thresholds_guide_matches_the_rule_data in crates/slopvac-diagrams/src/signals.rs renders this block from the rule data -->\n";
    const GUIDE_END: &str = "<!-- generated:diagram-thresholds end -->";

    /// `items` joined as a list that ends in `or`, each one passed through `show`.
    fn or_list<T: Copy>(items: &[T], show: impl Fn(T) -> String) -> String {
        let shown: Vec<String> = items.iter().map(|&i| show(i)).collect();
        match shown.split_last() {
            Some((last, [])) => last.clone(),
            Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
            None => String::new(),
        }
    }

    /// `text` as a Markdown code span. A separator with a space on each side says so, because
    /// a code span drops one space at each end. An en dash is named, not shown, as the prose
    /// gate asks.
    fn code(text: &str) -> String {
        let fence = if text.contains('`') { "``" } else { "`" };
        let pad = if fence == "``" { " " } else { "" };
        let inner = text.trim();
        if inner == "\u{2013}" {
            "an en dash with a space on each side".to_owned()
        } else if text.len() > 2 && text.starts_with(' ') && text.ends_with(' ') {
            format!("{fence}{pad}{inner}{pad}{fence} with a space on each side")
        } else {
            format!("{fence}{pad}{text}{pad}{fence}")
        }
    }

    fn quoted(word: &str) -> String {
        format!("\"{word}\"")
    }

    fn percent(share: f64) -> String {
        format!("{:.0}%", share * 100.0)
    }

    /// The thresholds section of the diagram rules guide, from the constants and word lists
    /// that the checks use.
    fn thresholds_block() -> String {
        let splits = or_list(&WORD_SPLITS, |c| code(&c.to_string())).replace(" or ", " and ");
        let marks = or_list(&CODE_MARKS, code);
        let joiners = or_list(&CODE_JOINERS, |c| code(&c.to_string()));
        let separators = or_list(&GLOSS_SEPARATORS, code);
        let nouns = or_list(META_NOUNS, str::to_owned).replace(" or ", " and ");
        let demonstratives = or_list(META_DEMONSTRATIVES, quoted);
        let verbs = or_list(META_VERBS, str::to_owned);
        let participles = or_list(META_PARTICIPLES, quoted);
        let locators = or_list(META_LOCATORS, str::to_owned);
        let (head_min, head_max) = (GLOSS_HEAD_WORDS.start(), GLOSS_HEAD_WORDS.end());
        let gloss_max = RUN_ON_WORDS - 1;
        let (labels, prose) = (MIN_LABELS, MIN_PROSE_WORDS);
        let (coverage, mention) = (percent(COVERAGE), percent(MENTION_SHARE));
        format!(
            "{GUIDE_BEGIN}\
A word is a run of text between whitespace, {splits}. A token with no letter or digit is not a word. \
A line break separates two words and counts as none: a newline, an HTML `<br>` tag, and in PlantUML the literal `\\n`.

| Rule | Reads | Fires when |
|---|---|---|
| `diagram.label-run-on` | Node, edge and group labels | The label has {RUN_ON_WORDS} words or more. |
| `diagram.label-title-plus-gloss` | Node and group labels | The label has {GLOSS_MIN_WORDS} to {gloss_max} words. A label of {RUN_ON_WORDS} or more is a run-on and is not checked for a gloss. The label splits at its first separator into a name of {head_min} to {head_max} words and a gloss. The gloss has {GLOSS_WORDS} words or more, and holds a comma or has {GLOSS_LIST_WORDS} words or more. |
| `diagram.note-long` | Notes | The note has {NOTE_WORDS} words or more. |
| `diagram.meta-reference` | Prose beside a diagram | A phrase points at the diagram, in one of the shapes of the meta reference item in the next list. |
| `diagram.prose-restates-labels` | Prose beside a diagram | The diagram has {labels} node or group labels or more and the prose has {prose} words or more. At least {coverage} of the labels must have {mention} of their content words in the prose. |

Details that change the count:

- A code token holds {marks}, or has {joiners} between two parts that each hold a letter or digit. A node, edge, group or note label with a code token is skipped by the label checks. A gathered multi-line block, such as a note over several lines, is the exception. In such a block, the words between the two line breaks around the token are not counted, and the title-plus-gloss check does not run.
- The title-plus-gloss separators are a line break, {separators}. The earliest one wins. A line break counts only when the text after the first break is not all capitalised words, so a stacked list of component names is not a gloss. Any lowercase word after the break, on any line, makes it a gloss. Edge labels are not read by this rule.
- A meta reference needs a complete phrase. The nouns are {nouns}. The phrases are:
  - {demonstratives}, a noun, then {verbs};
  - \"see\", {demonstratives}, then a noun that ends the phrase;
  - \"as\", then {participles}, then \"in\", {demonstratives} and a noun;
  - \"in\", {demonstratives}, a noun, then {locators}.
- The restatement check uses the nearest paragraph before and after the diagram. It reports once, on the first paragraph. It measures overlap only, which is why it is a suggestion.
{GUIDE_END}"
        )
    }

    /// The thresholds section of the guide is rendered from the rule data, so a change to a
    /// threshold or a word list that leaves the guide behind fails here.
    #[test]
    fn the_thresholds_guide_matches_the_rule_data() {
        // A Windows checkout may convert the committed guide to CRLF.
        let guide = include_str!("../../../docs/guides/diagram-rules.md").replace("\r\n", "\n");
        let block = guide.find(GUIDE_BEGIN).and_then(|start| {
            let end = guide[start..].find(GUIDE_END)? + start + GUIDE_END.len();
            guide.get(start..end)
        });
        let want = thresholds_block();
        assert_eq!(
            block,
            Some(want.as_str()),
            "replace the generated block of docs/guides/diagram-rules.md with:\n{want}"
        );
    }
}
