//! Word counting per ASD-STE100 rules 8.4 to 8.7. A port of the Python reference
//! (`analyze._ste_tokens`); see `docs/metrics.md` for the contract.

use std::sync::LazyLock;

use slopvac_pcre2::Regex;

use crate::lexicon::IMPERATIVE_VERBS;
use crate::pattern::{TextError, find_all, re, re_i, re_scan, re_scan_i, replace_all};
use crate::pyrules::{lower, py_isspace, py_strip};

pub(crate) const SENTINEL: char = '\0';

const NUMBER: &str = r"[+-]?\d+(?:[.,]\d+)*(?:\.\d+)*";
const UNIT: &str = concat!(
    r"(?:",
    r"°[CF]?|K|",
    r"[numkKMGTP]?(?:m|g|s|V|W|J|N|Pa|Hz|B|bps|bit|byte|bytes|",
    r"[bB]|[iI]?B)|",
    r"ms|us|ns|ps|min|mins|second|seconds|minute|minutes|h|hr|hrs|hour|hours|",
    r"d|day|days|wk|wks|week|weeks|mo|month|months|yr|yrs|year|years|",
    r"%|px|em|rem|pt|dpi|rpm|",
    r"KiB|MiB|GiB|TiB|PiB|kB|MB|GB|TB|PB|",
    r"mm|cm|km|in|ft|yd|mi|",
    r"mg|kg|lb|lbs|oz|",
    r"mL|L|gal|",
    r"deg|degC|degF|rad|",
    r"req/s|ops/s|qps|rps|",
    r"USD|EUR|GBP",
    r")(?:\^?-?\d)?"
);

pub(crate) static WORDLIKE: LazyLock<Regex> = LazyLock::new(|| re(r"[\p{L}\p{Nd}]"));
static WORD_CHAR: LazyLock<Regex> = LazyLock::new(|| re(r"\A[\p{L}\p{Nd}\p{M}]\z"));
static MARK: LazyLock<Regex> = LazyLock::new(|| re(r"\A\p{M}\z"));

const CODE_SPAN_SRC: &str = r"(?<!`)`{1,}(?P<body>[^`\n]*?)`{1,}(?!`)";
pub(crate) static CODE_SPAN: LazyLock<Regex> = LazyLock::new(|| re_scan(CODE_SPAN_SRC));
// Path characters and the characters that may end a path. Both go into the pattern text.
macro_rules! path_class {
    () => {
        r"[\p{L}\p{Nd}_.-]"
    };
}
macro_rules! path_end {
    () => {
        r"[\p{L}\p{Nd}_]"
    };
}

// A path match that fails at one start fails at every start inside the same chain of
// path characters and slashes, because each later start sees a suffix of the same text.
// Without a rule for that, each start rescans the chain, so a long run such as `.....`
// followed by `/` costs quadratic time and no PCRE2 limit stops it. This branch runs
// only when the path match fails. It reads the rest of the chain without backtracking,
// then `(*SKIP)` moves the next start to where the branch stopped. It stops five
// characters short of the end of the last run, so the matcher still tries a `https://` or
// `ftp://` that starts inside the run. The URL alternative has no lookbehind and needs those
// characters.
//
// The `{5}` below is the margin. It equals the length of `https`, the longest scheme in
// the URL alternative (`http`, `ftp`). A scheme that starts at or after the last five
// characters of a run is still a start for the matcher. If a longer scheme is added to
// the URL alternative, grow the margin to that scheme's length, or the matcher skips the
// start of the new scheme. The `scheme_start_*` cases in the tests pin the boundary.
macro_rules! skip_failed_chain {
    () => {
        concat!(
            r"(?:",
            path_class!(),
            r"+/)*+",
            r"(?:",
            path_class!(),
            r"(?=",
            path_class!(),
            r"{5}))*+",
            r"(*SKIP)(*FAIL)"
        )
    };
}

static URL_OR_PATH_SRC: &str = concat!(
    r"(?:https?://|ftp://)[^\s<>]+|",
    r"(?<!\w)/(?:(?:",
    path_class!(),
    r"+/)+",
    path_class!(),
    r"*",
    path_end!(),
    r"|",
    skip_failed_chain!(),
    r")|",
    r"(?<!\w)(?:(?:\./)?(?:",
    path_class!(),
    r"+/)+",
    path_class!(),
    r"*",
    path_end!(),
    r"|",
    skip_failed_chain!(),
    r")"
);
pub(crate) static URL_OR_PATH: LazyLock<Regex> = LazyLock::new(|| re_scan(URL_OR_PATH_SRC));
const FLAG_OR_ENV_SRC: &str = r"--[A-Za-z][A-Za-z0-9-]*|\$[A-Z][A-Z0-9_]*";
static FLAG_OR_ENV: LazyLock<Regex> = LazyLock::new(|| re_scan(FLAG_OR_ENV_SRC));
const IDENTIFIER_SRC: &str = r"(?<!\w)[\p{L}_][\p{L}\p{Nd}_]*(?:(?:\.|::)[\p{L}\p{Nd}_]+)+(?!\w)";
pub(crate) static IDENTIFIER: LazyLock<Regex> = LazyLock::new(|| re_scan(IDENTIFIER_SRC));
const MIXED_IDENTIFIER_SRC: &str = concat!(
    r"(?<!\w)(?=[A-Za-z0-9_]*[A-Za-z])(?=[A-Za-z0-9_]*\d)",
    r"[A-Za-z][A-Za-z0-9_]*\d[A-Za-z0-9_]*(?!\w)"
);
static MIXED_IDENTIFIER: LazyLock<Regex> = LazyLock::new(|| re_scan(MIXED_IDENTIFIER_SRC));
/// The patterns the count collapses, in this order, before it reads quoted spans. An
/// abbreviated number such as `no. 5` is among them, so a quote is as long to the splitter
/// as to the count.
fn collapsed_before_quotes() -> [Pass; 6] {
    [
        Pass::of(&CODE_SPAN),
        Pass::needing(&URL_OR_PATH, Needs::Slash),
        Pass::of(&FLAG_OR_ENV),
        Pass::of(&IDENTIFIER),
        Pass::of(&MIXED_IDENTIFIER),
        Pass::of(&ABBREVIATION_NUMBER),
    ]
}

/// What a text must hold for a pattern to match in it.
#[derive(Clone, Copy)]
enum Needs {
    /// Nothing is known to be needed: the pattern is always run.
    Nothing,
    /// A `/`: every alternative of the pattern has one.
    Slash,
    /// A decimal digit: the pattern needs `\d`, which in Unicode mode is any `Nd` character.
    Digit,
}

/// A pattern of a collapsing pass, with what a text must hold for the pass to find a span.
#[derive(Clone, Copy)]
struct Pass {
    regex: &'static Regex,
    needs: Needs,
}

impl Pass {
    fn of(regex: &'static Regex) -> Self {
        Self::needing(regex, Needs::Nothing)
    }

    fn needing(regex: &'static Regex, needs: Needs) -> Self {
        Self { regex, needs }
    }

    /// False only when the pattern cannot match in `text`, so the pass would change nothing.
    /// A text of mostly blank lines holds neither a slash nor a digit, and the scan of the
    /// PCRE2 JIT over it costs more than a search for one byte.
    fn can_match(self, text: &str) -> bool {
        match self.needs {
            Needs::Nothing => true,
            Needs::Slash => text.contains('/'),
            // A byte above ASCII may be the start of a digit of another script: not skipped.
            Needs::Digit => text.bytes().any(|b| b.is_ascii_digit() || !b.is_ascii()),
        }
    }
}
const QUOTED_SPAN_SRC: &str = concat!(
    r#"(?<![\w'])"[^"\n]{1,200}"(?!\w)|"#,
    r"(?<![\w'])'[^'\n]{2,200}'(?!\w)|",
    r"(?<!\w)“[^”\n]{1,200}”(?!\w)|(?<!\w)‘[^’\n]{1,200}’(?!\w)"
);
pub(crate) static QUOTED_SPAN: LazyLock<Regex> = LazyLock::new(|| re_scan(QUOTED_SPAN_SRC));
const PAREN_SPAN_SRC: &str = r"\([^()\n]{1,200}\)";
pub(crate) static PAREN_SPAN: LazyLock<Regex> = LazyLock::new(|| re_scan(PAREN_SPAN_SRC));

/// A leading step or paragraph number. Rule 8.6: it is not counted.
pub(crate) static STEP_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    re_i(concat!(
        r"^\s*(?:(?:step\s+\d+(?:\.\d+)*[.:)]?)|",
        r"(?:\([A-Za-z0-9ivxIVX]+\)|(?:[A-Za-z]|[ivxIVX]+|\d+)[.)])|",
        r"(?:\d+(?:\.\d+)+\.?)\s*)(?=\s|$)"
    ))
});

const ABBREVIATION_NUMBER_SRC: &str =
    r"(?<!\w)(?:no|number|fig|figure|sec|section|ref)\.\s+\d+(?!\w)";
static ABBREVIATION_NUMBER: LazyLock<Regex> = LazyLock::new(|| re_scan_i(ABBREVIATION_NUMBER_SRC));
const ABBREVIATION_SRC: &str = r"(?<!\w)(?:[A-Za-z]\.){2,}(?!\w)";
static ABBREVIATION: LazyLock<Regex> = LazyLock::new(|| re_scan(ABBREVIATION_SRC));
fn number_with_unit_src() -> String {
    format!(
        r"(?<!\w){NUMBER}(?:\s+(?:degrees?\s+(?:Celsius|Fahrenheit)|degrees?))?(?:\s+(?:{UNIT}))?(?!\w)"
    )
}
static NUMBER_WITH_UNIT: LazyLock<Regex> = LazyLock::new(|| re_scan(&number_with_unit_src()));
const PROPER_NAME_SRC: &str = concat!(
    r"(?<!\w)(?:[A-Z][A-Za-z0-9'’-]*|of|and|for|the)",
    r"(?:\s+(?:[A-Z][A-Za-z0-9'’-]*|of|and|for|the)){1,}(?!\w)"
);
static PROPER_NAME: LazyLock<Regex> = LazyLock::new(|| re_scan(PROPER_NAME_SRC));
static CAPITALISED: LazyLock<Regex> = LazyLock::new(|| re(r"\b[A-Z][A-Za-z0-9'’-]*"));

const TOKEN_JOINERS: [char; 9] = ['\'', '’', 'ʼ', '＇', '-', '‐', '‑', '﹣', '－'];

fn is_word(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphanumeric();
    }
    let mut buf = [0u8; 4];
    WORD_CHAR.is_match(c.encode_utf8(&mut buf)).unwrap_or(false)
}

fn is_mark(c: char) -> bool {
    if c.is_ascii() {
        return false;
    }
    let mut buf = [0u8; 4];
    MARK.is_match(c.encode_utf8(&mut buf)).unwrap_or(false)
}

fn collapse(text: &str, passes: &[Pass]) -> Result<String, TextError> {
    let mut text = text.to_owned();
    for pass in passes {
        if pass.can_match(&text) {
            text = replace_all(pass.regex, &text, |_, _| Ok(format!(" {SENTINEL} ")))?;
        }
    }
    Ok(text)
}

/// The characters a quoted span of [`QUOTED_SPAN`] opens with.
const QUOTE_OPENERS: [char; 4] = ['"', '\'', '“', '‘'];

/// The stream the count reads quoted spans in: `text` with [`collapsed_before_quotes`]
/// collapsed exactly as [`collapse`] collapses it, with the spans each pass collapsed, so a
/// boundary of the stream maps back to the byte offset in `text` it stands for (see
/// [`QuoteStream::source`]). The map holds one entry for each collapsed span, not one for
/// each byte.
pub(crate) struct QuoteStream {
    pub(crate) stream: String,
    /// For each pass, in order, the spans it collapsed, by start in its output.
    passes: Vec<Vec<Collapsed>>,
}

/// One span a pass collapsed: where its replacement starts in the pass's output, and the span
/// it replaced in the pass's input.
struct Collapsed {
    at: usize,
    from: usize,
    to: usize,
}

/// The length of the replacement [`collapse`] writes for a span.
const REPLACEMENT_LEN: usize = 2 + SENTINEL.len_utf8();

impl QuoteStream {
    /// The byte offset in the original text that boundary `offset` of the stream stands for.
    /// A boundary inside a replacement maps to the start of the replaced span when it is the
    /// replacement's first byte and to its end otherwise, so a quote that closes before a
    /// replacement or opens after one maps to its own offsets.
    pub(crate) fn source(&self, offset: usize) -> usize {
        self.passes.iter().rev().fold(offset, |offset, spans| {
            let before = spans.partition_point(|span| span.at <= offset);
            match before.checked_sub(1).map(|i| &spans[i]) {
                None => offset,
                Some(span) if offset == span.at => span.from,
                Some(span) if offset < span.at + REPLACEMENT_LEN => span.to,
                Some(span) => span.to + (offset - span.at - REPLACEMENT_LEN),
            }
        })
    }

    /// How many offset entries the map holds.
    #[cfg(test)]
    pub(crate) fn entries(&self) -> usize {
        self.passes.iter().map(Vec::len).sum()
    }
}

/// The [`QuoteStream`] of `text`, or `None` when `text` holds no quote delimiter: then no
/// quoted span is found in it, and nothing is collapsed or mapped.
pub(crate) fn quote_stream(text: &str) -> Result<Option<QuoteStream>, TextError> {
    if !text.contains(QUOTE_OPENERS) {
        return Ok(None);
    }
    let mut stream = text.to_owned();
    let mut passes = Vec::new();
    let replacement = format!(" {SENTINEL} ");
    debug_assert_eq!(replacement.len(), REPLACEMENT_LEN);
    for pass in collapsed_before_quotes() {
        if !pass.can_match(&stream) {
            continue;
        }
        let found = find_all(pass.regex, &stream)?;
        if found.is_empty() {
            continue;
        }
        let mut next = String::with_capacity(stream.len());
        let mut spans = Vec::with_capacity(found.len());
        let mut last = 0;
        for (start, end) in found {
            next.push_str(&stream[last..start]);
            spans.push(Collapsed {
                at: next.len(),
                from: start,
                to: end,
            });
            next.push_str(&replacement);
            last = end;
        }
        next.push_str(&stream[last..]);
        stream = next;
        passes.push(spans);
    }
    Ok(Some(QuoteStream { stream, passes }))
}

/// Phase 4: a run of two or more capitalised tokens is one word. The first two
/// capitalised tokens of the text are not a name, because sentence case explains them.
fn collapse_proper_names(text: &str) -> Result<String, TextError> {
    replace_all(&PROPER_NAME, text, |start, end| {
        let matched = &text[start..end];
        let first = lower(
            matched
                .split(py_isspace)
                .find(|part| !part.is_empty())
                .unwrap_or(""),
        );
        if IMPERATIVE_VERBS.contains(&first.as_str()) {
            return Ok(matched.to_owned());
        }
        let capitalised = find_all(&CAPITALISED, matched)?.len();
        if capitalised < 2 || (capitalised == 2 && py_strip(&text[..start]).is_empty()) {
            return Ok(matched.to_owned());
        }
        Ok(format!(" {SENTINEL} "))
    })
}

/// Remove the leading step number, once.
pub(crate) fn strip_step_number(text: &str) -> Result<&str, TextError> {
    Ok(match STEP_NUMBER.find(text)? {
        Some(m) => &text[m.end..],
        None => text,
    })
}

/// The canonical token stream for `text`.
pub fn tokens(text: &str) -> Result<Vec<String>, TextError> {
    stepless_tokens(strip_step_number(text)?)
}

pub(crate) fn stepless_tokens(text: &str) -> Result<Vec<String>, TextError> {
    let text = collapse(text, &collapsed_before_quotes())?;
    let text = collapse(&text, &[Pass::of(&QUOTED_SPAN)])?;
    let text = collapse_proper_names(&text)?;
    let text = collapse(&text, &[Pass::of(&PAREN_SPAN)])?;
    let text = collapse(
        &text,
        &[
            Pass::needing(&NUMBER_WITH_UNIT, Needs::Digit),
            Pass::of(&ABBREVIATION),
        ],
    )?;
    Ok(split_words(&text))
}

/// The words of `text` with no collapsing: the same character rules that end the token
/// stream. A joiner (hyphen or apostrophe) stays only with a word character directly on
/// both sides, so `well-known` is one word and `a--b` is two.
#[must_use]
pub fn joined_words(text: &str) -> Vec<String> {
    split_words(text)
        .into_iter()
        .filter(|w| !w.starts_with(SENTINEL))
        .collect()
}

fn split_words(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut current = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c == SENTINEL {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            out.push(SENTINEL.to_string());
            continue;
        }
        if is_word(c) && (!is_mark(c) || !current.is_empty()) {
            current.push(c);
            continue;
        }
        if TOKEN_JOINERS.contains(&c) {
            let prev = i.checked_sub(1).map(|p| chars[p]);
            let next = chars.get(i + 1).copied();
            if !current.is_empty() && prev.is_some_and(is_word) && next.is_some_and(is_word) {
                current.push(c);
                continue;
            }
        }
        if !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Count words per the ordered phases in `docs/metrics.md`.
pub fn count_words(text: &str) -> Result<usize, TextError> {
    Ok(tokens(text)?.len())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::LazyLock;

    use proptest::prelude::*;
    use rstest::rstest;
    use slopvac_pcre2::{Limits, Options, Regex};

    use super::{
        ABBREVIATION, ABBREVIATION_NUMBER, ABBREVIATION_NUMBER_SRC, ABBREVIATION_SRC, CODE_SPAN,
        CODE_SPAN_SRC, FLAG_OR_ENV, FLAG_OR_ENV_SRC, IDENTIFIER, IDENTIFIER_SRC, MIXED_IDENTIFIER,
        MIXED_IDENTIFIER_SRC, NUMBER_WITH_UNIT, Needs, PAREN_SPAN, PAREN_SPAN_SRC, PROPER_NAME,
        PROPER_NAME_SRC, Pass, QUOTED_SPAN, QUOTED_SPAN_SRC, URL_OR_PATH, URL_OR_PATH_SRC,
        find_all, number_with_unit_src, tokens,
    };
    use crate::pattern::{Pattern, scans_during};
    use crate::rewrite::compat;

    /// The pattern before it learned to skip a failed chain. It is the reference for
    /// "the same matches".
    const OLD_SRC: &str = concat!(
        r"(?:https?://|ftp://)[^\s<>]+|(?<!\w)/(?:[\p{L}\p{Nd}_.-]+/)+[\p{L}\p{Nd}_.-]*[\p{L}\p{Nd}_]|",
        r"(?<!\w)(?:\./)?(?:[\p{L}\p{Nd}_.-]+/)+[\p{L}\p{Nd}_.-]*[\p{L}\p{Nd}_]"
    );

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn compile(src: &str) -> Result<Regex, slopvac_pcre2::CompileError> {
        Regex::with_limits(&compat(src), Options::new().ucp(true), Limits::POLICY)
    }

    fn matched<'a>(text: &'a str, ranges: &[(usize, usize)]) -> Vec<&'a str> {
        ranges.iter().map(|&(s, e)| &text[s..e]).collect()
    }

    /// A text with no quote delimiter has no quoted span, so no stream and no offset map is
    /// built for it, though it has spans that a stream would collapse.
    #[test]
    fn a_quote_free_text_builds_no_offset_map() -> TestResult {
        let text = "Run the `tool` at /usr/bin now, no. 5 first.";
        assert!(super::quote_stream(text)?.is_none());
        Ok(())
    }

    /// The offset map of a quoted text holds one entry for each collapsed span, not one for
    /// each byte, and still maps each quote to its own offsets in the text.
    #[test]
    fn a_quoted_text_maps_its_collapsed_spans_only() -> TestResult {
        let text = "say \"take `x` and no. 5 now\" ok, 'two words' done";
        let quotes = super::quote_stream(text)?.ok_or("a quoted text has a stream")?;
        // `x`, `no. 5`: two collapsed spans.
        assert_eq!(quotes.entries(), 2);
        let spans: Vec<&str> = find_all(&super::QUOTED_SPAN, &quotes.stream)?
            .into_iter()
            .map(|(s, e)| &text[quotes.source(s)..quotes.source(e)])
            .collect();
        assert_eq!(spans, ["\"take `x` and no. 5 now\"", "'two words'"]);
        Ok(())
    }

    #[rstest]
    #[case::url("see https://example.com/a?b=1 now", &["https://example.com/a?b=1"])]
    #[case::ftp("get ftp://host/file now", &["ftp://host/file"])]
    #[case::absolute("open /usr/local/bin now", &["/usr/local/bin"])]
    #[case::dot_relative("edit ./src/main.rs please", &["./src/main.rs"])]
    #[case::relative("edit src/lib.rs", &["src/lib.rs"])]
    #[case::alternatives("and/or", &["and/or"])]
    #[case::trailing_slash_dropped("see src/lib/ now", &["src/lib"])]
    #[case::url_inside_failed_chain("a.http://x", &["http://x"])]
    #[case::chain_without_word_character("./././", &[])]
    #[case::start_after_mark("e\u{301}.foo/bar", &["foo/bar"])]
    #[case::double_slash_restarts("a//b/c", &["/b/c"])]
    #[case::plain_words("no paths here", &[])]
    #[case::scheme_start_inside_long_run("....................https://x.io/a", &["https://x.io/a"])]
    #[case::scheme_start_after_multibyte_prefix("ééééééééééééhttps://x.io/a", &["https://x.io/a"])]
    #[case::scheme_start_after_backslash_prefix(r"....\\..........https://x.io/a", &["https://x.io/a"])]
    #[case::ftp_start_in_long_run("....................ftp://h/f", &["ftp://h/f"])]
    fn url_or_path_matches(#[case] text: &str, #[case] expected: &[&str]) -> TestResult {
        let ranges = find_all(&URL_OR_PATH, text)?;
        assert_eq!(matched(text, &ranges), expected);
        Ok(())
    }

    const PIECES: &[&str] = &[
        "a", "Z", "1", "_", ".", "-", "/", "//", "./", "http", "https", "ftp", ":", "://", " ",
        "<", "\u{301}", "é", "x",
    ];

    proptest! {
        #[test]
        fn new_pattern_matches_what_the_old_one_did(
            pieces in proptest::collection::vec(proptest::sample::select(PIECES), 0..40)
        ) {
            let text = pieces.concat();
            let old = compile(OLD_SRC)?.find_all(&text)?;
            let new = compile(URL_OR_PATH_SRC)?.find_all(&text)?;
            prop_assert_eq!(old, new, "text {:?}", text);
        }
    }

    /// Scaling guard. The old pattern spent its time scanning, outside PCRE2's counted
    /// match calls, so the match limit stayed silent. `slopvac-pcre2` has no call
    /// counter, so the guard is a size. The old pattern took 0.33 s at 20 000 characters
    /// on a release build and four times that at 40 000, which is many minutes at this
    /// length. The fixed pattern finishes in well under a second. A regression shows as a
    /// test that nextest terminates for running too long. No assertion reads a clock.
    const N: usize = 1_000_000;

    #[rstest]
    #[case::dots(".".repeat(N) + "/")]
    #[case::letter_dot_pairs("a.".repeat(N / 2) + "/")]
    #[case::dot_slash_pairs("./".repeat(N / 2))]
    #[case::absolute_dot_slash_pairs(format!("/{}", "./".repeat(N / 2)))]
    #[case::hyphen_run_before_url("-".repeat(N) + "http://x")]
    fn nightly_long_punctuation_runs_finish(#[case] text: String) -> TestResult {
        find_all(&URL_OR_PATH, &text)?;
        Ok(())
    }

    /// The patterns the count scans a whole text with: source, case rule and the compiled
    /// static of each.
    fn scanners() -> Vec<(&'static str, String, bool, &'static Regex)> {
        vec![
            ("code span", CODE_SPAN_SRC.into(), false, &*CODE_SPAN),
            ("url or path", URL_OR_PATH_SRC.into(), false, &*URL_OR_PATH),
            ("flag or env", FLAG_OR_ENV_SRC.into(), false, &*FLAG_OR_ENV),
            ("identifier", IDENTIFIER_SRC.into(), false, &*IDENTIFIER),
            (
                "mixed identifier",
                MIXED_IDENTIFIER_SRC.into(),
                false,
                &*MIXED_IDENTIFIER,
            ),
            (
                "abbreviation number",
                ABBREVIATION_NUMBER_SRC.into(),
                true,
                &*ABBREVIATION_NUMBER,
            ),
            ("quoted span", QUOTED_SPAN_SRC.into(), false, &*QUOTED_SPAN),
            ("paren span", PAREN_SPAN_SRC.into(), false, &*PAREN_SPAN),
            ("proper name", PROPER_NAME_SRC.into(), false, &*PROPER_NAME),
            (
                "abbreviation",
                ABBREVIATION_SRC.into(),
                false,
                &*ABBREVIATION,
            ),
            (
                "number with unit",
                number_with_unit_src(),
                false,
                &*NUMBER_WITH_UNIT,
            ),
        ]
    }

    /// The same patterns on the interpreter, in the order of [`scanners`].
    static INTERPRETED: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
        scanners()
            .iter()
            .map(|(name, source, caseless, _)| {
                Pattern::with_jit(source, *caseless, false)
                    .unwrap_or_else(|e| panic!("{name} compiles: {e}"))
            })
            .collect()
    });

    /// Every scanning pattern finds on the JIT what it finds on the interpreter.
    fn same_matches(text: &str) -> Result<(), String> {
        for ((name, _, _, compiled), reference) in scanners().iter().zip(INTERPRETED.iter()) {
            let fast = find_all(compiled, text).map_err(|e| format!("{name}: {e}"))?;
            let slow = reference
                .find_all(text)
                .map_err(|e| format!("{name}: {e}"))?;
            let slow: Vec<(usize, usize)> = slow.into_iter().map(|r| (r.start, r.end)).collect();
            if fast != slow {
                return Err(format!("{name} on {text:?}: {fast:?} against {slow:?}"));
            }
        }
        Ok(())
    }

    /// A text of 64 MiB took 20 s to tokenize on the interpreter, which is the cost of every
    /// pass over a text that is mostly blank lines. The scans run on the JIT where the target
    /// has one.
    #[test]
    fn the_scanning_patterns_run_on_the_jit() -> TestResult {
        // Probed apart from the builder the scanners share: a builder that drops the JIT option
        // would answer this probe "no JIT here" and pass the test unchecked.
        if !Regex::new("a", Options::new().jit(true))?.is_jit() {
            return Ok(());
        }
        let on_interpreter: Vec<&str> = scanners()
            .iter()
            .filter(|(_, _, _, compiled)| !compiled.is_jit())
            .map(|(name, ..)| *name)
            .collect();
        assert_eq!(on_interpreter, Vec::<&str>::new());
        Ok(())
    }

    /// The JIT finds the interpreter's matches on the eval corpus (every fortieth file, to
    /// keep the interpreter's half short).
    #[test]
    fn the_jit_finds_the_matches_of_the_interpreter_on_the_corpus() -> TestResult {
        let mut files = Vec::new();
        corpus_files(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evals/corpus"),
            &mut files,
        )?;
        assert!(files.len() > 100, "the corpus is there");
        for path in files.iter().step_by(40) {
            same_matches(&std::fs::read_to_string(path)?)?;
        }
        Ok(())
    }

    fn corpus_files(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
        let mut entries = std::fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(std::fs::DirEntry::path);
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                corpus_files(&path, out)?;
            } else if path.extension().is_some_and(|e| e == "corpus") {
                out.push(path);
            }
        }
        Ok(())
    }

    /// Pieces that start, continue or end a span of each scanning pattern.
    const SCAN_PIECES: &[&str] = &[
        "`",
        "``",
        "--",
        "$",
        "$HOME",
        "-v",
        "no. 5",
        "Fig.",
        "ref. 12",
        "e.g.",
        "i.e",
        "a.b",
        "::",
        "x::y",
        ".",
        ",",
        "/",
        "./",
        "http://",
        "A",
        "Alice",
        "Cooper",
        "of",
        "the",
        "and",
        "for",
        "1",
        "12",
        "3.5",
        "-4",
        "°C",
        "ms",
        "MiB",
        "%",
        "degrees Celsius",
        "m",
        "٣",
        "(",
        ")",
        "\"",
        "'",
        "“",
        "”",
        "‘",
        "’",
        "é",
        "\u{301}",
        "ab1",
        "a1b",
        "_",
        " ",
        "\n",
        "\t",
    ];

    proptest! {
        #[test]
        fn the_jit_finds_the_matches_of_the_interpreter_on_random_text(
            pieces in proptest::collection::vec(proptest::sample::select(SCAN_PIECES), 0..60)
        ) {
            prop_assert_eq!(same_matches(&pieces.concat()), Ok(()));
        }
    }

    /// Counting the words of a text scans it for paths only when it holds a `/`.
    #[rstest]
    #[case::slash_missing("no path, only words\n\n", 0)]
    #[case::slash_present("see a/b now", 1)]
    fn tokens_scans_for_paths_only_with_a_slash(
        #[case] text: &str,
        #[case] expected: usize,
    ) -> TestResult {
        let (words, scans) = scans_during(&URL_OR_PATH, || tokens(text));
        words?;
        assert_eq!(scans, expected);
        Ok(())
    }

    /// Counting the words of a text scans it for numbers only when it may hold a digit.
    #[rstest]
    #[case::digit_missing("words and\n\n blanks.", 0)]
    #[case::ascii_digit("words 5", 1)]
    #[case::digit_of_another_script("words \u{663}", 1)]
    fn tokens_scans_for_numbers_only_with_a_digit(
        #[case] text: &str,
        #[case] expected: usize,
    ) -> TestResult {
        let (words, scans) = scans_during(&NUMBER_WITH_UNIT, || tokens(text));
        words?;
        assert_eq!(scans, expected);
        Ok(())
    }

    /// The stream the quoted spans are read in skips the path scan as the count does.
    #[rstest]
    #[case::slash_missing("say 'two words'\n\n", 0)]
    #[case::slash_present("say 'see a/b' now", 1)]
    fn the_quote_stream_scans_for_paths_only_with_a_slash(
        #[case] text: &str,
        #[case] expected: usize,
    ) -> TestResult {
        let (stream, scans) = scans_during(&URL_OR_PATH, || super::quote_stream(text));
        assert!(stream?.is_some(), "a quoted text has a stream");
        assert_eq!(scans, expected);
        Ok(())
    }

    /// The precondition is a promise: a pass that is skipped would have found nothing.
    /// Returns, for the path pass and the number pass, whether `text` skipped it.
    fn skipped_passes_find_nothing(text: &str) -> Result<[bool; 2], String> {
        let passes = [
            Pass::needing(&URL_OR_PATH, Needs::Slash),
            Pass::needing(&NUMBER_WITH_UNIT, Needs::Digit),
        ];
        let skipped = passes.map(|pass| !pass.can_match(text));
        for (pass, _) in passes.into_iter().zip(skipped).filter(|&(_, skip)| skip) {
            let found = find_all(pass.regex, text).map_err(|e| e.to_string())?;
            if !found.is_empty() {
                return Err(format!("skipped, but found {found:?} in {text:?}"));
            }
        }
        Ok(skipped)
    }

    #[test]
    fn a_skipped_pass_finds_nothing_on_the_corpus() -> TestResult {
        let mut files = Vec::new();
        corpus_files(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evals/corpus"),
            &mut files,
        )?;
        let mut skips = [0_usize; 2];
        for path in files.iter().step_by(40) {
            // Cut each file into lines, so that some lines hold no slash and no digit.
            for line in std::fs::read_to_string(path)?.lines() {
                for (count, skip) in skips.iter_mut().zip(skipped_passes_find_nothing(line)?) {
                    *count += usize::from(skip);
                }
            }
        }
        // Without a skipped line the loop above checks nothing for that pass.
        assert!(
            skips.iter().all(|&count| count > 0),
            "skipped lines: {skips:?}"
        );
        Ok(())
    }

    proptest! {
        #[test]
        fn a_skipped_pass_finds_nothing_on_random_text(
            pieces in proptest::collection::vec(proptest::sample::select(SCAN_PIECES), 0..60)
        ) {
            prop_assert!(skipped_passes_find_nothing(&pieces.concat()).is_ok());
        }
    }

    #[test]
    fn tokenizer_counts_a_long_run_as_plain_text() -> TestResult {
        let text = ".".repeat(N) + "/";
        assert_eq!(tokens(&text)?, Vec::<String>::new());
        Ok(())
    }
}
