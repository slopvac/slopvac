//! Compile a rule's `match` block into a PCRE2 matcher.
//!
//! The 2.x Python engine is the reference (`engine.rule_pattern`, `_bounded`,
//! `build_substitution_pattern`): the shared boundaries `(?<![\w-])…(?![\w-])` wrap token lists
//! and the substitution keys that carry none of their own, and keys keep 2.x's meaning (regex
//! when they hold a metacharacter, a literal otherwise).

use std::cmp::Reverse;
use std::ops::Range;

use slopvac_model::NonEmptyString;
use slopvac_text::{MAX_PATTERN_BYTES, Pattern, TextError, escape};

use crate::model::{
    Match, MatchKind, MetricMatch, PatternMatch, PlaceholderName, PlaceholderSource,
    SubstitutionMatch, TokensMatch,
};
use crate::pos::PosCandidate;

/// Values the loader substitutes into patterns, and how it compiles them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompileOptions {
    /// The locale allow list behind the `allowed-words` placeholder source.
    pub allowed_words: Vec<String>,
    /// Compile the patterns for the PCRE2 JIT, where the target has one and the load's
    /// [`crate::CompileBudget::admit_jit`] takes the JIT code. A command that matches text sets
    /// it; a command that only lists or describes rules leaves it off, because JIT code raises
    /// peak memory.
    pub jit: bool,
    /// Skip the load-time check that each rule's `bad` examples match and its `good` ones do
    /// not. Only the load of the core plugin built into the binary sets it: a load cannot change
    /// that plugin, and its tests run the same check. Every other load, including a caller's
    /// files under the `core` id, leaves it off and checks the examples. Even with it set, a rule
    /// whose pattern takes values from these options (an `allowed-words` placeholder) is still
    /// checked, because the caller's words can change what it matches.
    pub skip_example_check: bool,
    /// Skip the refusal of patterns that scan a long run inside one counted step
    /// ([`crate::LoadErrorKind::UnboundedScan`]) and of syntax that check does not model
    /// ([`crate::LoadErrorKind::UncheckedSyntax`]). Only the load of the core plugin built into
    /// the binary sets it: its patterns are trusted. Every other load, including a caller's
    /// files under the `core` id, leaves it off (threat-model.md, X1).
    pub trusted_patterns: bool,
}

/// A lexical rule's pattern did not compile.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message} (pattern: {source_text})")]
pub struct CompileError {
    message: String,
    source_text: String,
}

impl CompileError {
    /// Why the pattern did not compile, without the pattern text that the `Display` form adds.
    #[must_use]
    pub fn reason(&self) -> &str {
        &self.message
    }
}

/// The compiled form of a `tokens`, `pattern` or `substitution` match, or of the `pattern` that
/// a `pattern_per_1000_words` metric counts.
#[derive(Debug)]
pub struct LexicalMatcher {
    kind: MatchKind,
    source: String,
    pattern: Pattern,
    ignore_case: bool,
    match_all_caps: bool,
}

impl LexicalMatcher {
    /// Which kind this came from: one of the three lexical kinds, or `metric` for the pattern a
    /// metric counts.
    #[must_use]
    pub const fn kind(&self) -> MatchKind {
        self.kind
    }

    /// The PCRE2 source that was compiled, after boundaries and placeholders.
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Size in bytes of the compiled pattern, as PCRE2 reports it.
    #[must_use]
    pub fn compiled_size(&self) -> usize {
        self.pattern.compiled_size()
    }

    /// Whether the pattern runs on the PCRE2 JIT: it was compiled with
    /// [`CompileOptions::jit`], the target has a JIT, and the load's
    /// [`crate::CompileBudget::admit_jit`] took its JIT code.
    #[must_use]
    pub fn is_jit(&self) -> bool {
        self.pattern.is_jit()
    }

    /// Size in bytes of the JIT code, or zero for a pattern that runs on the interpreter.
    #[must_use]
    pub fn jit_size(&self) -> usize {
        self.pattern.jit_size()
    }

    /// The same matcher compiled again for the interpreter, with no JIT code.
    pub(crate) fn without_jit(&self) -> Result<Self, CompileError> {
        Planned {
            kind: self.kind,
            source: self.source.clone(),
            ignore_case: self.ignore_case,
            match_all_caps: self.match_all_caps,
        }
        .compile(false)
    }

    /// Whether this is a core pattern that runs on the interpreter despite a JIT request,
    /// because it has a variable-length lookbehind (see `slopvac_pcre2::Options::jit`). A test
    /// seam: it exists only with the `test-support` feature.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn jit_skipped_for_lookbehind(&self) -> bool {
        self.pattern.jit_skipped_for_lookbehind()
    }

    /// Whether matching ignores case.
    #[must_use]
    pub const fn ignore_case(&self) -> bool {
        self.ignore_case
    }

    /// Whether a match written entirely in capitals still counts.
    #[must_use]
    pub const fn match_all_caps(&self) -> bool {
        self.match_all_caps
    }

    /// Byte ranges of every non-overlapping match, left to right.
    ///
    /// # Errors
    /// A match limit was exhausted.
    pub fn find_all(&self, text: &str) -> Result<Vec<Range<usize>>, TextError> {
        self.pattern.find_all(text)
    }

    /// Hand each non-overlapping match, left to right, to `f` as it is found, keeping none.
    /// `f` must not search.
    ///
    /// # Errors
    /// A match limit was exhausted.
    pub fn for_each_match(&self, text: &str, f: impl FnMut(Range<usize>)) -> Result<(), TextError> {
        self.pattern.for_each_match(text, f)
    }

    /// Whether the pattern matches anywhere in `text`.
    ///
    /// # Errors
    /// A match limit was exhausted.
    pub fn is_match(&self, text: &str) -> Result<bool, TextError> {
        self.pattern.is_match(text)
    }

    /// The index of the capture group that `name` names, or `None` when the pattern defines
    /// no group of that name or more than one.
    #[must_use]
    pub fn group_index(&self, name: &str) -> Option<usize> {
        self.pattern.group_index(name)
    }

    /// Every non-overlapping match, left to right, with the byte range of each group of
    /// `groups`, by index: `None` for an unset group.
    ///
    /// # Errors
    /// A match limit was exhausted.
    pub fn find_all_with_groups(
        &self,
        text: &str,
        groups: &[usize],
    ) -> Result<Vec<PosCandidate>, TextError> {
        Ok(self
            .pattern
            .captures_all(text)?
            .into_iter()
            .filter_map(|caps| {
                let range = caps.first().cloned().flatten()?;
                let groups = groups
                    .iter()
                    .map(|&i| caps.get(i).cloned().flatten())
                    .collect();
                Some(PosCandidate { range, groups })
            })
            .collect())
    }
}

/// A lexical match with its pattern text built and nothing compiled yet.
pub(crate) struct Planned {
    kind: MatchKind,
    source: String,
    ignore_case: bool,
    match_all_caps: bool,
}

impl Planned {
    /// Bytes of the pattern that [`Planned::compile`] will compile.
    pub(crate) fn source_len(&self) -> usize {
        self.source.len()
    }

    /// Compile the pattern, for the PCRE2 JIT when `jit` is set and the target has one.
    pub(crate) fn compile(&self, jit: bool) -> Result<LexicalMatcher, CompileError> {
        let pattern =
            Pattern::with_jit(&self.source, self.ignore_case, jit).map_err(|e| CompileError {
                message: e.to_string(),
                source_text: self.source.clone(),
            })?;
        Ok(LexicalMatcher {
            kind: self.kind,
            source: self.source.clone(),
            pattern,
            ignore_case: self.ignore_case,
            match_all_caps: self.match_all_caps,
        })
    }
}

/// Compile the lexical kinds; every other kind has nothing to compile.
#[cfg(test)]
pub(crate) fn compile(
    m: &Match,
    options: &CompileOptions,
) -> Result<Option<LexicalMatcher>, CompileError> {
    plan(m, options)?.map(|p| p.compile(false)).transpose()
}

/// Whether the compiled pattern of `m` takes values from [`CompileOptions`]: a `pattern` with
/// a placeholder whose source is the caller's `allowed_words`.
pub(crate) fn depends_on_options(m: &Match) -> bool {
    let Match::Pattern(p) = m else { return false };
    p.placeholders
        .iter()
        .flat_map(|ps| ps.values())
        .any(|source| match source {
            PlaceholderSource::AllowedWords => true,
        })
}

/// Build the pattern text of the lexical kinds and of a metric's counted pattern; every other
/// kind has nothing to compile. A counted pattern compiles as written: its `(?i)` sets the case.
///
/// # Errors
/// A pattern's placeholders would make it longer than [`MAX_PATTERN_BYTES`].
pub(crate) fn plan(m: &Match, options: &CompileOptions) -> Result<Option<Planned>, CompileError> {
    let (kind, source, ignore_case, match_all_caps) = match m {
        Match::Tokens(t) => (
            MatchKind::Tokens,
            tokens_source(t),
            t.ignore_case,
            t.match_all_caps,
        ),
        Match::Pattern(p) => (
            MatchKind::Pattern,
            pattern_source(p, options)?,
            p.ignore_case,
            p.match_all_caps,
        ),
        Match::Substitution(s) => (
            MatchKind::Substitution,
            substitution_source(s),
            s.ignore_case,
            s.match_all_caps,
        ),
        Match::Metric(MetricMatch {
            pattern: Some(p), ..
        }) => (MatchKind::Metric, p.as_str().to_owned(), false, true),
        _ => return Ok(None),
    };
    Ok(Some(Planned {
        kind,
        source,
        ignore_case,
        match_all_caps,
    }))
}

/// One word-edge pair around a group of alternatives.
fn bounded(alternatives: &[String]) -> String {
    format!(r"(?<![\w-])(?:{})(?![\w-])", alternatives.join("|"))
}

fn tokens_source(t: &TokensMatch) -> String {
    let mut tokens: Vec<&str> = t.tokens.iter().map(NonEmptyString::as_str).collect();
    // Longest first, so "in order to" wins over "order". The sort is stable, as Python's is.
    tokens.sort_by_key(|s| Reverse(s.chars().count()));
    let alternatives: Vec<String> = tokens.into_iter().map(escape).collect();
    bounded(&alternatives)
}

fn has_own_boundary(key: &str) -> bool {
    [r"\b", r"\B", "(?<", "(?=", "(?!"]
        .iter()
        .any(|m| key.contains(m))
        || key.starts_with('^')
        || key.ends_with('$')
}

fn has_metacharacter(key: &str) -> bool {
    key.contains([
        '\\', '(', ')', '{', '}', '[', ']', '|', '?', '*', '+', '^', '$',
    ])
}

/// One alternation over every key, longest first. Keys that need the default word-edge
/// guard share one pair per run; a key with its own boundary ends the run, so the
/// longest-first order is kept.
fn substitution_source(s: &SubstitutionMatch) -> String {
    let mut keys: Vec<&str> = s
        .substitutions
        .entries()
        .iter()
        .map(|(k, _)| k.as_str())
        .collect();
    keys.sort_by_key(|k| Reverse(k.chars().count()));
    let mut parts: Vec<String> = Vec::new();
    let mut run: Vec<String> = Vec::new();
    for key in keys {
        if has_own_boundary(key) {
            if !run.is_empty() {
                parts.push(bounded(&std::mem::take(&mut run)));
            }
            parts.push(format!("(?:{key})"));
        } else if has_metacharacter(key) {
            run.push(format!("(?:{key})"));
        } else {
            run.push(escape(key));
        }
    }
    if !run.is_empty() {
        parts.push(bounded(&run));
    }
    parts.join("|")
}

/// Replace each placeholder with one group of the allowed words, `(?:…|…)`: single ASCII
/// alphabetic words, which need no escape, sorted without regard to case. The group keeps the
/// alternation from splitting the pattern around it. With none, the placeholder becomes `(?!)`.
///
/// # Errors
/// The pattern with the words would be longer than [`MAX_PATTERN_BYTES`]. Nothing is built then.
fn pattern_source(p: &PatternMatch, options: &CompileOptions) -> Result<String, CompileError> {
    let pattern = p.pattern.as_str();
    let Some(placeholders) = &p.placeholders else {
        return Ok(pattern.to_owned());
    };
    let mut words: Vec<&str> = options
        .allowed_words
        .iter()
        .map(String::as_str)
        .filter(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_alphabetic()))
        .collect();
    words.sort_by_key(|w| w.to_ascii_lowercase());
    words.dedup();
    let names: Vec<&str> = placeholders.keys().map(PlaceholderName::as_str).collect();
    expand(pattern, &names, &words, MAX_PATTERN_BYTES).map_err(|len| CompileError {
        message: crate::messages::pattern_too_long(len, MAX_PATTERN_BYTES).to_string(),
        source_text: pattern.to_owned(),
    })
}

/// The placeholder text when no allowed word is left: a group that never matches.
const NO_WORDS: &str = "(?!)";

/// `pattern` with each of `names` replaced by the group of `words`, in one pass from the left,
/// the longest name at a place first, so a word that spells a name is never replaced again.
/// `Err` holds the length the result would have when that is over `cap` bytes. The length is
/// counted before any byte is copied.
fn expand(pattern: &str, names: &[&str], words: &[&str], cap: usize) -> Result<String, usize> {
    let bytes = pattern.as_bytes();
    let mut places: Vec<Range<usize>> = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let longest = names
            .iter()
            .filter(|name| bytes[at..].starts_with(name.as_bytes()))
            .map(|name| name.len())
            .max();
        match longest {
            Some(len) => {
                places.push(at..at + len);
                at += len;
            }
            None => at += 1,
        }
    }
    // `(?:`, each word with the `|` or `)` after it.
    let group_len = if words.is_empty() {
        NO_WORDS.len()
    } else {
        3 + words.iter().map(|w| w.len() + 1).sum::<usize>()
    };
    let kept = pattern.len() - places.iter().map(Range::len).sum::<usize>();
    let len = group_len
        .checked_mul(places.len())
        .and_then(|groups| groups.checked_add(kept))
        .unwrap_or(usize::MAX);
    if len > cap {
        return Err(len);
    }
    let mut out = String::with_capacity(len);
    if places.is_empty() {
        out.push_str(pattern);
        return Ok(out);
    }
    // The check above bounds the group too: it fits inside the result at least once.
    let group = if words.is_empty() {
        NO_WORDS.to_owned()
    } else {
        format!("(?:{})", words.join("|"))
    };
    let mut last = 0;
    for place in places {
        // A name is ASCII, so each place starts and ends on a character boundary.
        out.push_str(&pattern[last..place.start]);
        out.push_str(&group);
        last = place.end;
    }
    out.push_str(&pattern[last..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::single_range_in_vec_init)]

    use super::*;
    use serde_json::json;

    fn matcher(m: serde_json::Value) -> LexicalMatcher {
        let m: Match = serde_json::from_value(m).unwrap();
        compile(&m, &CompileOptions::default()).unwrap().unwrap()
    }

    fn spans<'a>(m: &LexicalMatcher, text: &'a str) -> Vec<&'a str> {
        m.find_all(text)
            .unwrap()
            .into_iter()
            .map(|r| &text[r])
            .collect()
    }

    #[test]
    fn tokens_match_whole_words_only() {
        let m = matcher(json!({"kind": "tokens", "tokens": ["order", "in order to"]}));
        assert_eq!(
            spans(&m, "In order to sort, order it; reorder, in-order."),
            ["In order to", "order"]
        );
    }

    #[test]
    fn tokens_keep_their_punctuation_literal() {
        let m = matcher(json!({"kind": "tokens", "tokens": ["a.b", "c+d"]}));
        assert_eq!(spans(&m, "a.b axb c+d ccd"), ["a.b", "c+d"]);
    }

    #[test]
    fn substitution_keys_with_dots_are_literal_and_bounded() {
        let m = matcher(json!({"kind": "substitution", "substitutions": {
            "i.e.": "that is", "e.g.": "for example", "whitelist": "allowlist"
        }}));
        // "iXeX" would match if the dots were wildcards; "whitelisted" and "anti-whitelist"
        // would match without the word-and-hyphen edges.
        assert_eq!(
            spans(
                &m,
                "Use i.e. or e.g. here, not iXeX, whitelisted or anti-whitelist, but a whitelist."
            ),
            ["i.e.", "e.g.", "whitelist"]
        );
    }

    #[test]
    fn substitution_keys_that_are_regex_are_regex() {
        let m = matcher(json!({"kind": "substitution", "substitutions": {
            "white-?list(?:ed)?": "allow"
        }}));
        assert_eq!(
            spans(&m, "whitelisted and white-list and whitelists"),
            ["whitelisted", "white-list"]
        );
    }

    #[test]
    fn a_key_with_its_own_boundary_gets_no_shared_edge() {
        let m = matcher(json!({"kind": "substitution", "substitutions": {
            r"\bfeatures(?=\s+the)": "has", "plain": "p"
        }}));
        assert_eq!(
            spans(&m, "It features the car; plainly plain"),
            ["features", "plain"]
        );
    }

    #[test]
    fn a_longer_substitution_key_wins_over_a_prefix() {
        let m = matcher(json!({"kind": "substitution", "substitutions": {
            "order": "o", "in order to": "to"
        }}));
        assert_eq!(spans(&m, "in order to"), ["in order to"]);
    }

    #[test]
    fn ignore_case_is_on_unless_turned_off() {
        let on = matcher(json!({"kind": "tokens", "tokens": ["Foo"]}));
        let off = matcher(json!({"kind": "tokens", "tokens": ["Foo"], "ignore_case": false}));
        assert_eq!(spans(&on, "foo FOO"), ["foo", "FOO"]);
        assert_eq!(spans(&off, "foo FOO Foo"), ["Foo"]);
    }

    #[test]
    fn an_expansion_at_the_cap_is_built_and_one_byte_over_is_refused() {
        // `x` + `(?:ab|c)` + `y` is 10 bytes.
        assert_eq!(
            expand("xAy", &["A"], &["ab", "c"], 10).as_deref(),
            Ok("x(?:ab|c)y")
        );
        assert_eq!(expand("xAy", &["A"], &["ab", "c"], 9), Err(10));
        assert_eq!(expand("AxA", &["A"], &[], 9).as_deref(), Ok("(?!)x(?!)"));
        assert_eq!(expand("AxA", &["A"], &[], 8), Err(9));
    }

    #[test]
    fn each_placeholder_is_one_group_of_the_allowed_words() {
        let m: Match = serde_json::from_value(json!({
            "kind": "pattern", "pattern": r"\bALLOWED blorpet\b",
            "placeholders": {"ALLOWED": "allowed-words"}, "ignore_case": false
        }))
        .unwrap();
        let options = CompileOptions {
            allowed_words: vec!["Acme".to_owned(), "Other".to_owned()],
            ..CompileOptions::default()
        };
        let c = compile(&m, &options).unwrap().unwrap();
        // Without the group, `Acme` alone would match: `\bAcme|Other blorpet\b`.
        assert_eq!(
            spans(&c, "Acme blorpet, Other blorpet, Acme alone, Other alone."),
            ["Acme blorpet", "Other blorpet"]
        );
    }

    #[test]
    fn a_placeholder_becomes_the_allowed_words_sorted_without_case() {
        let m: Match = serde_json::from_value(json!({
            "kind": "pattern", "pattern": r"\b(?!(?:ALLOWED)\b)[A-Z][a-z]+",
            "placeholders": {"ALLOWED": "allowed-words"}, "ignore_case": false
        }))
        .unwrap();
        let words = ["Zeta", "Alpha", "not a word", "Beta1", "beta"];
        let options = CompileOptions {
            allowed_words: words.map(String::from).to_vec(),
            ..CompileOptions::default()
        };
        let c = compile(&m, &options).unwrap().unwrap();
        assert!(
            c.source().contains(r"(?!(?:(?:Alpha|beta|Zeta))\b)"),
            "{}",
            c.source()
        );
        // "Beta" is not exempt: only the lowercase "beta" is on the list.
        assert_eq!(
            c.find_all("Alpha Gamma Zeta Beta").unwrap(),
            [6..11, 17..21]
        );
    }

    #[test]
    fn a_placeholder_without_words_never_matches() {
        let m: Match = serde_json::from_value(json!({
            "kind": "pattern", "pattern": r"(?!ALLOWED)Foo",
            "placeholders": {"ALLOWED": "allowed-words"}
        }))
        .unwrap();
        let c = compile(&m, &CompileOptions::default()).unwrap().unwrap();
        assert_eq!(c.find_all("Foo").unwrap(), [0..3]);
    }

    #[test]
    fn a_pattern_that_does_not_compile_is_an_error() {
        let m: Match = serde_json::from_value(json!({"kind": "pattern", "pattern": "(a"})).unwrap();
        assert!(compile(&m, &CompileOptions::default()).is_err());
    }

    #[test]
    fn a_lookbehind_without_a_bound_is_rejected() {
        let m: Match =
            serde_json::from_value(json!({"kind": "pattern", "pattern": "(?<=a+)b"})).unwrap();
        assert!(compile(&m, &CompileOptions::default()).is_err());
    }

    #[test]
    fn other_kinds_have_no_matcher() {
        let m: Match =
            serde_json::from_value(json!({"kind": "judgement", "question": "q?"})).unwrap();
        assert!(compile(&m, &CompileOptions::default()).unwrap().is_none());
    }
}
