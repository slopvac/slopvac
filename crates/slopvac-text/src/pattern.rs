#[cfg(feature = "test-support")]
use slopvac_pcre2::Limits;
use slopvac_pcre2::{CompileError, MatchError, MeteredRegex, Options, Regex};
pub use slopvac_pcre2::{MAX_PATTERN_BYTES, SlowShape, WorkMeter};

use crate::messages::TextMessage;
use crate::rewrite::compat_shared;

/// A pattern failed at match time, for example by exhausting a PCRE2 match, depth or
/// heap limit. The text is then not fully analysed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", match_text(.0))]
pub struct TextError(String);

fn match_text(reason: &str) -> String {
    TextMessage::MatchFailed {
        reason: reason.to_owned(),
    }
    .to_string()
}

fn invalid_text(reason: &str) -> String {
    TextMessage::PatternInvalid {
        reason: reason.to_owned(),
    }
    .to_string()
}

impl From<MatchError> for TextError {
    fn from(e: MatchError) -> Self {
        Self(e.to_string())
    }
}

impl TextError {
    /// Why the match failed: the `slopvac-pcre2` text of the limit or fault, such as `match
    /// limit of 10000000 exceeded`. It holds no document text and no pattern.
    #[must_use]
    pub fn reason(&self) -> &str {
        &self.0
    }
}

/// Compile a pattern in UTF and Unicode-property mode, as the Python reference's
/// `regex` module reads it.
pub(crate) fn re(pattern: &str) -> Regex {
    build(pattern, false)
}

/// Same as [`re`], case-insensitive.
pub(crate) fn re_i(pattern: &str) -> Regex {
    build(pattern, true)
}

/// Same as [`re`], for a pattern that scans a whole text, on the PCRE2 JIT where the target
/// has one. The JIT is what keeps a scan of a very large text near linear time in a small
/// constant; the matches are the interpreter's, and a call the JIT gives up runs again on the
/// interpreter under its limits (see [`Pattern::with_jit`]).
pub(crate) fn re_scan(pattern: &str) -> Regex {
    build_with(pattern, false, true)
}

/// Same as [`re_scan`], case-insensitive.
pub(crate) fn re_scan_i(pattern: &str) -> Regex {
    build_with(pattern, true, true)
}

fn try_build(pattern: &str, caseless: bool, jit: bool) -> Result<Regex, CompileError> {
    Regex::new(
        &compat_shared(pattern),
        Options::new().caseless(caseless).ucp(true).jit(jit),
    )
}

fn build(pattern: &str, caseless: bool) -> Regex {
    build_with(pattern, caseless, false)
}

fn build_with(pattern: &str, caseless: bool, jit: bool) -> Regex {
    try_build(pattern, caseless, jit)
        .unwrap_or_else(|e| panic!("built-in pattern {pattern:?} must compile: {e}"))
}

/// A pattern did not compile.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", invalid_text(.0))]
pub struct PatternError(String);

/// A PCRE2 pattern compiled in UTF and Unicode-property mode, for rule data.
///
/// `\w`, `\W`, `\b` and `\B` follow the Python `regex` module (UTS #18), as in the
/// built-in patterns. Offsets are UTF-8 byte offsets. Matching runs under the limits
/// policy of `slopvac-pcre2`: reaching a limit is a [`TextError`], never a panic.
#[derive(Debug)]
pub struct Pattern(Regex);

impl Pattern {
    /// Compile `source`; `caseless` turns on case-insensitive matching. Matching runs on the
    /// PCRE2 interpreter, whose limits bound the work of every call.
    pub fn new(source: &str, caseless: bool) -> Result<Self, PatternError> {
        Self::with_jit(source, caseless, false)
    }

    /// Like [`Pattern::new`], with the PCRE2 JIT switched on or off. The JIT is faster, and a
    /// call it gives up on runs again on the interpreter under its limits.
    pub fn with_jit(source: &str, caseless: bool, jit: bool) -> Result<Self, PatternError> {
        try_build(source, caseless, jit)
            .map(Self)
            .map_err(|e| PatternError(e.to_string()))
    }

    /// Size in bytes of the compiled pattern (`PCRE2_INFO_SIZE`).
    #[must_use]
    pub fn compiled_size(&self) -> usize {
        self.0.compiled_size()
    }

    /// Whether the pattern has JIT code. False when it was compiled for the interpreter, and
    /// on a target without a JIT.
    #[must_use]
    pub fn is_jit(&self) -> bool {
        self.0.is_jit()
    }

    /// Size in bytes of the JIT code (`PCRE2_INFO_JITSIZE`), or zero without JIT code.
    #[must_use]
    pub fn jit_size(&self) -> usize {
        self.0.jit_size()
    }

    /// Whether [`Pattern::with_jit`] requested the JIT but the pattern runs on the interpreter
    /// because it has a variable-length lookbehind, where PCRE2's JIT and interpreter
    /// disagree. False without a JIT request. A test seam: it exists only with the
    /// `test-support` feature.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn jit_skipped_for_lookbehind(&self) -> bool {
        self.0.jit_skipped_for_lookbehind()
    }

    /// Like [`Pattern::new`] with the interpreter match limit set to `match_limit`, so a test
    /// can count the work of a call without a clock: a call that needs more steps than the
    /// limit fails with the limit error. A test seam: it exists only with the `test-support`
    /// feature.
    #[cfg(feature = "test-support")]
    pub fn with_match_limit(
        source: &str,
        caseless: bool,
        match_limit: u32,
    ) -> Result<Self, PatternError> {
        let limits = Limits {
            match_limit,
            ..Limits::POLICY
        };
        Regex::with_limits(
            &compat_shared(source),
            Options::new().caseless(caseless).ucp(true),
            limits,
        )
        .map(Self)
        .map_err(|e| PatternError(e.to_string()))
    }

    /// Byte ranges of every non-overlapping match, left to right.
    pub fn find_all(&self, text: &str) -> Result<Vec<std::ops::Range<usize>>, TextError> {
        Ok(self.0.find_all(text)?)
    }

    /// Hand each non-overlapping match, left to right, to `f` as it is found, keeping none.
    /// `f` must not search.
    pub fn for_each_match(
        &self,
        text: &str,
        f: impl FnMut(std::ops::Range<usize>),
    ) -> Result<(), TextError> {
        Ok(self.0.for_each_match(text, f)?)
    }

    /// Whether the pattern matches anywhere in `text`.
    pub fn is_match(&self, text: &str) -> Result<bool, TextError> {
        Ok(self.0.is_match(text)?)
    }

    /// The index of the capture group that `name` names, or `None` when no group has that
    /// name or several groups share it.
    #[must_use]
    pub fn group_index(&self, name: &str) -> Option<usize> {
        self.0.group_index(name)
    }

    /// Every non-overlapping match, left to right, as [`Pattern::find_all`] finds them, each
    /// with the byte range of every capture group: index 0 is the match, and an unset group
    /// is `None`.
    pub fn captures_all(
        &self,
        text: &str,
    ) -> Result<Vec<Vec<Option<std::ops::Range<usize>>>>, TextError> {
        Ok(self
            .0
            .captures_all(text)?
            .into_iter()
            .map(|c| (0..c.len()).map(|i| c.get(i)).collect())
            .collect())
    }
}

/// Why a search of a [`MeteredPattern`] did not complete.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MeteredError {
    /// The searches spent the [`WorkMeter`] they shared, which allowed `limit` units.
    #[error("{}", match_text(&format!("work budget of {limit} units exceeded")))]
    WorkBudget {
        /// The units the meter allowed.
        limit: u64,
    },
    /// The search failed otherwise, for example at a match limit.
    #[error(transparent)]
    Match(TextError),
}

/// A PCRE2 pattern in UTF and Unicode-property mode (`PCRE2_UCP`), whose searches spend a
/// [`WorkMeter`] (`slopvac_pcre2::MeteredRegex`). A host that shares one meter across the
/// searches of a document bounds their work by the meter's limit, whatever the pattern. It
/// runs on the JIT when PCRE2 gives it JIT code, else on the interpreter, under the same meter.
///
/// Unlike [`Pattern`], the source compiles as written, without the rewrite that gives `\w`
/// and `\b` the Python `regex` semantics: that rewrite turns each `\b` into a subroutine call
/// and makes a search spend about four times the units (`docs/contract/policies.md`,
/// section 1.9, `term-pattern-work`).
#[derive(Debug)]
pub struct MeteredPattern(MeteredRegex);

impl MeteredPattern {
    /// Compile `source`; `caseless` turns on case-insensitive matching.
    ///
    /// # Errors
    /// The pattern does not compile.
    pub fn new(source: &str, caseless: bool) -> Result<Self, PatternError> {
        MeteredRegex::new(source, Options::new().caseless(caseless).ucp(true))
            .map(Self)
            .map_err(|e| PatternError(e.to_string()))
    }

    /// Size in bytes of the compiled pattern (`PCRE2_INFO_SIZE`).
    #[must_use]
    pub fn compiled_size(&self) -> usize {
        self.0.compiled_size()
    }

    /// Whether the pattern has JIT code.
    #[must_use]
    pub fn is_jit(&self) -> bool {
        self.0.is_jit()
    }

    /// Whether the pattern might match an empty string, as PCRE2 reports it. A pattern that
    /// `\K` ends can still give an empty match when this is false.
    #[must_use]
    pub fn may_match_empty(&self) -> bool {
        self.0.may_match_empty()
    }

    /// The first nested repeat or backreference of the pattern, whose search work can grow
    /// fast with the text.
    #[must_use]
    pub fn slow_shape(&self) -> Option<SlowShape> {
        self.0.slow_shape()
    }

    /// Whether the pattern calls a group: a recursion such as `(?R)` or a subroutine call such
    /// as `(?1)`, `(?&name)` or `\g<name>`, whose work the meter does not bound in full
    /// ([`MeteredRegex::calls_group`]).
    #[must_use]
    pub fn calls_group(&self) -> bool {
        self.0.calls_group()
    }

    /// Whether the pattern holds a script run such as `(*sr:…)`, whose rescans the meter does
    /// not charge ([`MeteredRegex::holds_script_run`]).
    #[must_use]
    pub fn holds_script_run(&self) -> bool {
        self.0.holds_script_run()
    }

    /// Whether the pattern matches an extended grapheme cluster with `\X`, whose read the
    /// meter does not charge ([`MeteredRegex::holds_grapheme_cluster`]).
    #[must_use]
    pub fn holds_grapheme_cluster(&self) -> bool {
        self.0.holds_grapheme_cluster()
    }

    /// Hand each non-overlapping match, left to right, to `f` as it is found, charging the
    /// search to `meter`. A `Break` from `f` stops the scan and is returned.
    ///
    /// # Errors
    /// [`MeteredError::WorkBudget`] once `meter` is spent, or the [`TextError`] of any other
    /// failure.
    pub fn try_for_each_match<B>(
        &self,
        text: &str,
        meter: &mut WorkMeter,
        f: impl FnMut(std::ops::Range<usize>) -> std::ops::ControlFlow<B>,
    ) -> Result<std::ops::ControlFlow<B>, MeteredError> {
        self.0
            .try_for_each_match(text, meter, f)
            .map_err(|e| match e {
                MatchError::WorkBudget { limit } => MeteredError::WorkBudget { limit },
                other => MeteredError::Match(other.into()),
            })
    }
}

/// Byte ranges of every non-overlapping match.
pub(crate) fn find_all(re: &Regex, text: &str) -> Result<Vec<(usize, usize)>, TextError> {
    #[cfg(test)]
    SCANNED.with_borrow_mut(|scanned| scanned.push(std::ptr::from_ref(re).addr()));
    Ok(re
        .find_all(text)?
        .into_iter()
        .map(|m| (m.start, m.end))
        .collect())
}

#[cfg(test)]
thread_local! {
    /// The address of the pattern of each [`find_all`] call on this thread.
    static SCANNED: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// How many times [`find_all`] scans with `re` while `run` runs on this thread.
#[cfg(test)]
pub(crate) fn scans_during<T>(re: &Regex, run: impl FnOnce() -> T) -> (T, usize) {
    SCANNED.with_borrow_mut(Vec::clear);
    let out = run();
    let address = std::ptr::from_ref(re).addr();
    let scans = SCANNED.with_borrow(|scanned| scanned.iter().filter(|&&a| a == address).count());
    (out, scans)
}

/// Whether `re` matches in `text`. Patterns passed here begin with `^`.
pub(crate) fn matches_start(re: &Regex, text: &str) -> Result<bool, TextError> {
    Ok(re.is_match(text)?)
}

/// Replace each match with the result of `f(range)`.
pub(crate) fn replace_all(
    re: &Regex,
    text: &str,
    mut f: impl FnMut(usize, usize) -> Result<String, TextError>,
) -> Result<String, TextError> {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (s, e) in find_all(re, text)? {
        out.push_str(&text[last..s]);
        out.push_str(&f(s, e)?);
        last = e;
    }
    out.push_str(&text[last..]);
    Ok(out)
}

/// Put a backslash before every ASCII character that is not a letter, digit or underscore,
/// so the text matches itself literally inside a PCRE2 pattern. Non-ASCII characters stay
/// as they are: they are never regex syntax.
#[must_use]
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        if c.is_ascii() && !c.is_ascii_alphanumeric() && c != '_' {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::single_range_in_vec_init)]

    use super::*;

    #[test]
    fn escape_marks_ascii_punctuation_and_keeps_word_and_non_ascii_characters() {
        assert_eq!(escape(r"a.b*c_d-1 é(ü)"), r"a\.b\*c_d\-1\ é\(ü\)");
    }

    #[test]
    fn exhausting_the_match_limit_is_an_error_not_a_panic() {
        let re = re(r"^(a|aa)+$");
        let text = format!("{}b", "a".repeat(64));
        let err = find_all(&re, &text).unwrap_err();
        assert_eq!(
            err.to_string(),
            "pattern match failed: match limit of 10000000 exceeded"
        );
    }

    #[test]
    fn nightly_rule_data_that_exhausts_a_limit_is_a_text_error_on_every_entry_point() {
        let pattern = Pattern::new(r"^(a|aa)+$", false).unwrap();
        let text = format!("{}b", "a".repeat(64));
        assert!(pattern.find_all(&text).is_err());
        assert!(pattern.is_match(&text).is_err());
    }

    #[test]
    fn a_pattern_over_the_length_cap_is_a_compile_error() {
        let long = "a".repeat(slopvac_pcre2::MAX_PATTERN_BYTES + 1);
        let err = Pattern::new(&long, false).unwrap_err();
        assert!(err.to_string().contains("over the limit"), "{err}");
    }

    #[test]
    fn an_empty_match_may_follow_a_match_like_python() {
        // Python: re.finditer("a*", "baac") yields '', 'aa', '', ''.
        assert_eq!(spans("a*", "baac"), [0..0, 1..3, 3..3, 4..4]);
    }

    /// A metered pattern compiles as written, with PCRE2's Unicode classes: `²` is a word
    /// character there (`\p{No}`), so `\bm\b` does not match in `m²`. A rule pattern gets the
    /// Python `regex` word class, which holds only decimal digits, so it matches.
    #[test]
    fn a_metered_pattern_keeps_pcre2_word_semantics_where_a_rule_pattern_follows_python() {
        let text = "an area of 5 m² here";
        let mut meter = WorkMeter::new(u64::MAX);
        let mut metered = Vec::new();
        let flow = MeteredPattern::new(r"\bm\b", false)
            .unwrap()
            .try_for_each_match(text, &mut meter, |r| {
                metered.push(r);
                std::ops::ControlFlow::<()>::Continue(())
            })
            .unwrap();
        assert!(flow.is_continue());
        assert_eq!(metered, []);
        let rule = Pattern::new(r"\bm\b", false)
            .unwrap()
            .find_all(text)
            .unwrap();
        assert_eq!(rule, [13..14]);
    }

    #[test]
    fn word_class_includes_spacing_marks_like_python() {
        let re = re(r"(?<!\w)x(?!\w)");
        assert_eq!(find_all(&re, "x").unwrap().len(), 1);
        assert_eq!(find_all(&re, "\u{903}x").unwrap(), []);
    }

    fn no_spans() -> Vec<std::ops::Range<usize>> {
        Vec::new()
    }

    fn spans(pattern: &str, text: &str) -> Vec<std::ops::Range<usize>> {
        Pattern::new(pattern, false)
            .unwrap()
            .find_all(text)
            .unwrap()
    }

    #[test]
    fn an_escaped_backslash_before_w_is_not_a_word_class() {
        assert_eq!(spans(r"\\w", r"a\w"), [1..3]);
    }

    #[test]
    fn a_hyphen_after_a_class_word_escape_stays_a_literal() {
        assert_eq!(spans(r"[\w-.]+", "ab-c.d e"), [0..6, 7..8]);
    }

    #[test]
    fn a_word_escape_in_a_class_includes_marks_like_python() {
        assert_eq!(spans(r"[\w]+", "a\u{903}b c"), [0..5, 6..7]);
    }

    #[test]
    fn a_boundary_sits_between_a_mark_and_a_space() {
        assert_eq!(spans(r"a\x{903}\b", "a\u{903} x"), [0..4]);
    }

    #[test]
    fn a_non_boundary_is_the_negation_of_a_boundary() {
        assert_eq!(spans(r"\Bb", "ab b"), [1..2]);
    }

    #[test]
    fn a_pattern_that_does_not_compile_is_an_error() {
        assert!(Pattern::new("(unclosed", false).is_err());
    }

    #[test]
    fn non_word_is_the_complement_of_the_python_word_class() {
        // U+0903 is a spacing mark and U+200D a joiner: word characters for Python, so `\W`
        // skips them, though native PCRE2 `\W` takes U+0903.
        assert_eq!(spans(r"\W", "a\u{903}b-"), [5..6]);
        assert_eq!(spans(r"\W", "a\u{200d}b-"), [5..6]);
    }

    #[test]
    fn a_not_boundary_ignores_marks_and_joiners_like_python() {
        assert_eq!(spans(r"a\B\x{903}", "a\u{903}"), [0..4]);
    }

    #[test]
    fn a_negated_class_with_a_non_word_escape_keeps_marks_and_joiners() {
        // `[^\W_]` is a word character that is not an underscore.
        assert_eq!(spans(r"[^\W_]+", "a\u{903}_b\u{200d}"), [0..4, 5..9]);
    }

    #[test]
    fn a_positive_class_with_a_non_word_escape_mixes_with_other_members() {
        assert_eq!(spans(r"[\W\d]+", "a\u{903}-5x"), [4..6]);
        assert_eq!(spans(r"[\Wx]+", "\u{903}-x\u{200d}"), [3..5]);
    }

    #[test]
    fn a_non_word_class_alone_is_the_complement() {
        assert_eq!(spans(r"[\W]+", "a\u{903}-,b"), [4..6]);
        assert_eq!(spans(r"[^\W]+", "-a\u{903}-"), [1..5]);
    }

    #[test]
    fn a_caret_left_first_by_a_removed_non_word_escape_stays_literal() {
        assert_eq!(spans(r"[\W^]+", "a^-b"), [1..3]);
    }

    #[test]
    fn quoted_text_is_matched_literally() {
        assert_eq!(spans(r"\Q\W\E", r"a\W"), [1..3]);
        assert_eq!(spans(r"\Q\w\E", r"a\w"), [1..3]);
        assert_eq!(spans(r"\Q[\Ex\b", "[x "), [0..2]);
    }

    #[test]
    fn an_unterminated_quote_runs_to_the_end() {
        assert_eq!(spans(r"a\Q\w", r"a\w"), [0..3]);
    }

    #[test]
    fn a_bracket_in_a_comment_does_not_open_a_class() {
        assert_eq!(spans(r"(?#[)a\x{903}\b", "a\u{903} b"), [0..4]);
        assert_eq!(
            spans("(?x) a\\x{903} \\b # [ comment", "a\u{903} b"),
            [0..4]
        );
    }

    #[test]
    fn extended_mode_ends_with_its_group() {
        // Outside the group `#` is a literal and `[\w]` a class again.
        assert_eq!(spans("(?x: a #c\n)#[\\w]", "a#\u{903}"), [0..5]);
    }

    #[test]
    fn extended_mode_set_inline_lasts_to_the_end_of_the_group() {
        assert_eq!(spans("(?:(?x) a # [\n)b", "ab"), [0..2]);
    }

    #[test]
    fn a_control_escape_does_not_open_a_class() {
        assert_eq!(spans(r"\c[\x{903}\b", "\u{1b}\u{903} "), [0..4]);
    }

    #[test]
    fn a_closing_bracket_first_in_a_class_is_a_member() {
        assert_eq!(spans(r"[]\w]+", "]a\u{903}-"), [0..5]);
        assert_eq!(spans(r"[^]\w]+", "]a-,"), [2..4]);
    }

    #[test]
    fn a_posix_class_inside_a_class_is_kept() {
        assert_eq!(spans(r"[[:digit:]\w]+", "1a\u{903}-"), [0..5]);
    }

    #[test]
    fn a_marker_verb_argument_is_opaque_in_extended_mode() {
        // The `#` belongs to the marker name, not to a comment, so `\w` still rewrites.
        assert_eq!(spans(r"(?x)(*MARK:#tag)\w+", "a\u{903}-"), [0..4]);
        assert_eq!(spans(r"(?x)(*MARK:[a)\w+", "a\u{903}-"), [0..4]);
    }

    #[test]
    fn a_verb_without_an_argument_is_opaque() {
        assert_eq!(spans(r"(*UCP)\w+", "a\u{903}-"), [0..4]);
        assert_eq!(spans(r"a(*COMMIT)\w+", "a\u{903}-"), [0..4]);
    }

    #[test]
    fn an_alphabetic_assertion_still_opens_a_group() {
        assert_eq!(spans("(*pla:(?x) a # c\n)a\\w", "a\u{903}b"), [0..4]);
        assert_eq!(spans(r"(*positive_lookahead:\w)\w", "a"), [0..1]);
        assert_eq!(spans(r"(*atomic:\w+)-", "a\u{903}-"), [0..5]);
    }

    #[test]
    fn named_groups_and_assertions_open_groups() {
        for open in [
            "(?<n>", "(?P<n>", "(?'n'", "(?|", "(?>", "(?=", "(?!", "(?<=", "(?<!",
        ] {
            let pattern = format!("(?x: {open}a # c\n){close}\\w", close = ")");
            assert!(Pattern::new(&pattern, false).is_ok(), "{pattern}");
        }
    }

    #[test]
    fn removing_a_non_word_escape_does_not_merge_octal_members() {
        // `\0` then `0` are two members; joined they would read as the octal `\00`.
        assert_eq!(spans(r"[\0\W0]+", "0-a"), [0..2]);
        assert_eq!(spans(r"[^\0\W0]+", "0-a"), [2..3]);
        assert_eq!(spans(r"[\1\W1]+", "1\u{1}-a"), [0..3]);
    }

    #[test]
    fn numeric_escapes_in_a_class_keep_their_meaning_next_to_a_non_word_escape() {
        assert_eq!(spans(r"[\101\W]+", "A-b"), [0..2]);
        assert_eq!(spans(r"[\x41\W1]+", "A1-b"), [0..3]);
        assert_eq!(spans(r"[\x4\W1]+", "\u{4}1-b"), [0..3]);
        assert_eq!(spans(r"[\x\W1]+", "\u{0}1-b"), [0..3]);
    }

    #[test]
    fn an_opening_bracket_does_not_join_a_posix_class_across_a_removed_escape() {
        assert_eq!(spans(r"[[\W:alpha:]+", "[:a]"), [0..4]);
        assert_eq!(spans(r"[[\W:alpha:]+", "z"), no_spans());
    }

    /// PCRE2 10.43 added variable-length lookbehind. The rule data relies on it
    /// (`prose-craft.future-tense`), so a build that links an older system library fails
    /// here. `.cargo/config.toml` sets `PCRE2_SYS_STATIC=1` and the workspace pins
    /// `pcre2-sys` so the vendored PCRE2 is linked (slopvac-8l4.3.20).
    #[test]
    fn the_linked_pcre2_supports_a_bounded_variable_length_lookbehind() {
        let pattern = Pattern::new(r"(?<=a{1,3}|bc)x", false).unwrap_or_else(|e| {
            panic!(
                "PCRE2 is older than 10.43 ({e}); build with PCRE2_SYS_STATIC=1, see \
                 .cargo/config.toml and slopvac-8l4.3.20"
            )
        });
        assert_eq!(pattern.find_all("aax bcx dx").unwrap(), [2..3, 6..7]);
    }
}
