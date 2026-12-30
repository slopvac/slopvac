//! The work meter of `MeteredRegex`: every catastrophic shape that the match limit does not
//! stop ends in `MatchError::WorkBudget` under a budget that is linear in the subject, and the
//! meter changes no match. Each test asserts the outcome or the metered units, never a time.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::ops::{ControlFlow, Range};

use rstest::rstest;
use slopvac_pcre2::{MatchError, MeteredRegex, Options, Regex, SlowShape, WorkMeter};

/// The budget of a document of `bytes` bytes with one terms pattern, as `slopvac-engine` sets
/// it: 256 + 128 units per byte, plus a floor of 1 Mi units.
fn one_pattern_budget(bytes: usize) -> u64 {
    (256 + 128) * bytes as u64 + (1 << 20)
}

/// Every match of `re` in `subject` under `meter`.
fn matches(
    re: &MeteredRegex,
    subject: &str,
    meter: &mut WorkMeter,
) -> Result<Vec<Range<usize>>, MatchError> {
    let mut found = Vec::new();
    let flow = re.try_for_each_match(subject, meter, |r| {
        found.push(r);
        ControlFlow::<()>::Continue(())
    })?;
    assert!(flow.is_continue());
    Ok(found)
}

fn metered(pattern: &str) -> MeteredRegex {
    MeteredRegex::new(pattern, Options::new().ucp(true)).unwrap()
}

/// The shapes whose work grows faster than the subject: a scan retried at every start
/// position with the start-of-match skips off, a nested repeat, a backreference, a repeat
/// inside a lookahead or an atomic group, and a counted repeat that fails short of its
/// minimum. Each spends the budget of its subject and is abandoned.
#[rstest]
#[case::retried_scan(r"(*NO_JIT)(*NO_START_OPT)[a-z]*[!?]", "a".repeat(65_536))]
#[case::retried_scan_jit(r"(*NO_START_OPT)(?:a|b)*[!?]", "a".repeat(65_536))]
#[case::nested_repeat(r"(a+)+$", format!("{}!", "a".repeat(30)))]
#[case::backreference(r"(?i)(a+)\1[!?]", "a".repeat(4_000))]
#[case::lookahead(r"(?=[a-z]*)[!?]", "a".repeat(65_536))]
#[case::atomic(r"(?>[a-z]*)[!?]", "a".repeat(65_536))]
#[case::exact_repeat(r"a{4000}", format!("{}c", "a".repeat(3_999)).repeat(4))]
#[case::spaced_count(r"(*NO_JIT)(*NO_START_OPT)(?!a{ 4000 }).", "a".repeat(3_999))]
#[case::lookbehind_walk(r"(*NO_JIT)(?<!.{4000})a", "a".repeat(3_999))]
#[case::lookbehind_walk_jit(r"(?<!.{4000})a", "a".repeat(3_999))]
fn heavy_a_catastrophic_pattern_spends_the_budget_and_is_abandoned(
    #[case] pattern: &str,
    #[case] subject: String,
) {
    let re = metered(pattern);
    let limit = one_pattern_budget(subject.len());
    let mut meter = WorkMeter::new(limit);
    assert_eq!(
        matches(&re, &subject, &mut meter),
        Err(MatchError::WorkBudget { limit }),
        "{pattern}"
    );
    assert!(meter.is_spent(), "{pattern}");
}

/// The JIT runs a metered pattern whose plain compile gets JIT code, so the fallback test
/// below is not satisfied by a meter that never uses the JIT.
#[test]
fn a_metered_pattern_gets_jit_code_where_a_plain_one_does() {
    let pattern = r"\bACME-\d+\b";
    let plain = Regex::new(pattern, Options::new().ucp(true).jit(true)).unwrap();
    assert_eq!(metered(pattern).is_jit(), plain.is_jit());
}

/// A pattern the JIT refuses once it holds callouts, an assertion condition, compiles and runs
/// on the interpreter under the same meter.
#[test]
fn heavy_a_pattern_the_jit_refuses_runs_metered_on_the_interpreter() {
    let re = metered(r"(?(?=[a-z]*!)[a-z]+|\d+)");
    assert!(!re.is_jit());
    let mut meter = WorkMeter::new(u64::MAX);
    assert_eq!(matches(&re, "abc! 12", &mut meter).unwrap(), [0..3, 5..7]);
    assert!(meter.used() > 0);
    let subject = "a".repeat(65_536);
    let limit = one_pattern_budget(subject.len());
    let mut meter = WorkMeter::new(limit);
    assert_eq!(
        matches(&re, &subject, &mut WorkMeter::new(limit)).err(),
        Some(MatchError::WorkBudget { limit })
    );
    assert!(matches(&re, "abc", &mut meter).is_ok());
}

/// The meter changes no match: the metered search finds what the plain search finds, on the
/// JIT and, for a variable-length lookbehind, on the interpreter.
#[rstest]
#[case::identifier(r"\bACME-\d+\b", "ACME-1 and ACME-22, not ACME-x.")]
#[case::lookbehind(r"(?<=\bv|\bversion )\d+(?:\.\d+)*", "version 1.2 and v3 not xv4")]
#[case::alternation(r"\b(?:RFC|PEP) \d+\b", "RFC 9110, PEP 8 and RFC9110")]
#[case::unicode(r"\p{Lu}\p{Ll}+", "Élan and Ölfass")]
fn the_meter_changes_no_match(#[case] pattern: &str, #[case] subject: &str) {
    let plain = Regex::new(pattern, Options::new().ucp(true)).unwrap();
    let mut meter = WorkMeter::new(u64::MAX);
    assert_eq!(
        matches(&metered(pattern), subject, &mut meter).unwrap(),
        plain.find_all(subject).unwrap(),
        "{pattern}"
    );
}

/// One meter spans many searches: a second search goes on from what the first spent, and
/// stops once the total passes the limit.
#[test]
fn one_meter_spans_the_searches_of_several_patterns() {
    let text = "ACME-1 ".repeat(1_000);
    let first = metered(r"\bACME-\d+\b");
    let mut meter = WorkMeter::new(u64::MAX);
    matches(&first, &text, &mut meter).unwrap();
    let once = meter.used();
    assert!(once > 0);
    matches(&metered(r"\bACME\b"), &text, &mut meter).unwrap();
    assert!(meter.used() > once);
    let limit = once + once / 2;
    let mut meter = WorkMeter::new(limit);
    matches(&first, &text, &mut meter).unwrap();
    assert_eq!(
        matches(&first, &text, &mut meter),
        Err(MatchError::WorkBudget { limit })
    );
}

/// A search that finds nothing still pays for the text its start-of-match scan reads, one
/// unit per byte, so a pattern that never starts a match is not free.
#[test]
fn a_search_that_finds_nothing_pays_for_the_text_it_scans() {
    let text = "x".repeat(10_000);
    let mut meter = WorkMeter::new(u64::MAX);
    assert_eq!(
        matches(&metered(r"\bACME\b"), &text, &mut meter).unwrap(),
        []
    );
    assert!(meter.used() >= 10_000, "{}", meter.used());
}

/// A realistic identifier pattern stays far inside the budget: on 100 KB of prose that holds
/// an identifier in every sentence, it spends fewer than 16 units per byte.
#[test]
fn an_identifier_pattern_spends_a_few_units_per_byte() {
    let text = "The service reads ACME-STD-12 before it writes the record. ".repeat(1_700);
    let mut meter = WorkMeter::new(u64::MAX);
    let found = matches(&metered(r"\bACME-STD-\d+\b"), &text, &mut meter).unwrap();
    assert_eq!(found.len(), 1_700);
    assert!(
        meter.used() < 16 * text.len() as u64,
        "{} units on {} bytes",
        meter.used(),
        text.len()
    );
}

/// Nested repeats and backreferences are the slow shapes; an anchored identifier is none.
#[rstest]
#[case::nested(r"(a+)+$", Some(SlowShape::NestedRepeat))]
#[case::nested_class(r"(?:[a-z]+\s)*!", Some(SlowShape::NestedRepeat))]
#[case::backreference(r"(\w)\1", Some(SlowShape::Backreference))]
#[case::named_backreference(r"(?<w>\w)\k<w>", Some(SlowShape::Backreference))]
#[case::identifier(r"\bACME-STD-\d+\b", None)]
#[case::optional_group(r"\bv(?:\d+)?\b", None)]
fn the_slow_shapes_are_nested_repeats_and_backreferences(
    #[case] pattern: &str,
    #[case] shape: Option<SlowShape>,
) {
    assert_eq!(metered(pattern).slow_shape(), shape, "{pattern}");
}

/// `\` and three digits with no capture group is an octal escape, not a backreference
/// (PCRE2's Perl-style disambiguation): `\141` is `a`. It is charged as the literal it is.
#[test]
fn an_octal_escape_is_charged_as_a_literal() {
    let subject = "a".repeat(4_000);
    let re = metered(r"\141");
    assert_eq!(re.slow_shape(), None);
    let mut meter = WorkMeter::new(one_pattern_budget(subject.len()));
    assert_eq!(matches(&re, &subject, &mut meter).unwrap().len(), 4_000);
    assert!(meter.used() < 16 * subject.len() as u64, "{}", meter.used());
}

/// The start-of-match optimizations are off, so PCRE2 scans no text outside a callout: the
/// required caseless `z` is not searched for ahead of each match, and every start position
/// runs its callouts, which the meter charges.
#[test]
fn every_start_position_runs_its_callouts() {
    let re = metered(r"(*NO_JIT)a[0-9](?i:z)");
    let subject = "a0Z".repeat(30_000);
    let mut meter = WorkMeter::new(one_pattern_budget(subject.len()));
    let found = matches(&re, &subject, &mut meter).unwrap();
    let expected: Vec<Range<usize>> = (0..30_000).map(|i| 3 * i..3 * i + 3).collect();
    assert_eq!(found, expected);
    // With a first code unit `a`, PCRE2 would skip this text without a callout and the
    // meter would charge one unit a byte, for the scan of the one call.
    let text = "x".repeat(10_000);
    let mut meter = WorkMeter::new(u64::MAX);
    assert_eq!(matches(&re, &text, &mut meter).unwrap(), []);
    assert!(meter.used() >= 2 * text.len() as u64, "{}", meter.used());
}

/// A recursion or a subroutine call compiles and runs metered; the pattern says it calls a
/// group, for the host that refuses such authored patterns. The meter reads the text, not
/// PCRE2's items, so a quoted spelling counts too; one that a backslash escapes does not.
#[rstest]
#[case::define(r"(?(DEFINE)(?<A>a(?&B)(?&A)?)(?<B>b?))(?&A)", true)]
#[case::recursion(r"\((?:[^()]|(?R))*\)", true)]
#[case::numbered(r"(a)(?1)", true)]
#[case::relative(r"(a)(?-1)", true)]
#[case::oniguruma(r"(?<w>a)\g<w>", true)]
#[case::backreference(r"(a)\g{1}", false)]
#[case::option(r"(?-i)a", false)]
#[case::quoted(r"\Q(?1)\E", true)]
#[case::escaped(r"\(?1", false)]
#[case::escaped_literal(r"\(\?R\)", false)]
fn a_metered_pattern_says_whether_it_calls_a_group(#[case] pattern: &str, #[case] calls: bool) {
    let re = metered(pattern);
    assert_eq!(re.calls_group(), calls, "{pattern}");
    let mut meter = WorkMeter::new(u64::MAX);
    assert!(matches(&re, "(a(b)) aab", &mut meter).is_ok(), "{pattern}");
}

/// A script run compiles and runs metered; the pattern says it holds one, for the host that
/// refuses such authored patterns. A quoted or a class `(*sr:` counts too, as the meter reads
/// the text, not PCRE2's items; one that a backslash escapes does not.
#[rstest]
#[case::short(r"\A(*sr:\w+)", true)]
#[case::long(r"(*script_run:\d+)", true)]
#[case::atomic_short(r"(*asr:\w+)", true)]
#[case::atomic_long(r"x(*atomic_script_run:\d+)", true)]
#[case::lookahead(r"(*pla:a)a", false)]
#[case::atomic_group(r"(*atomic:a+)", false)]
#[case::quoted(r"\Q(*sr:a)\E", true)]
#[case::class(r"[(*sr:)]", true)]
#[case::escaped(r"\(*sr:", false)]
fn a_metered_pattern_says_whether_it_holds_a_script_run(
    #[case] pattern: &str,
    #[case] holds: bool,
) {
    let re = metered(pattern);
    assert_eq!(re.holds_script_run(), holds, "{pattern}");
    let mut meter = WorkMeter::new(u64::MAX);
    assert!(matches(&re, "(*sr:a) x12", &mut meter).is_ok(), "{pattern}");
}

/// `\X` compiles and runs metered; the pattern says it holds one, for the host that refuses
/// such authored patterns. A quoted `\X` counts too, as the meter reads the text, not PCRE2's
/// items; one whose backslash a backslash escapes does not.
#[rstest]
#[case::bare(r"\X", true)]
#[case::counted(r"a\X{2}", true)]
#[case::quoted(r"\Q\X\E", true)]
#[case::escaped(r"\\X", false)]
#[case::letter("X", false)]
fn a_metered_pattern_says_whether_it_holds_a_grapheme_cluster(
    #[case] pattern: &str,
    #[case] holds: bool,
) {
    let re = metered(pattern);
    assert_eq!(re.holds_grapheme_cluster(), holds, "{pattern}");
    let mut meter = WorkMeter::new(u64::MAX);
    assert!(
        matches(&re, "ae\u{301}x \\X", &mut meter).is_ok(),
        "{pattern}"
    );
}

/// Whether this build of PCRE2 compiles JIT code: the bundled build leaves the JIT out on
/// some targets (`aarch64-unknown-linux-musl`), where every pattern runs on the interpreter.
/// `limits.rs` requires it on the targets that must have it.
fn jit_available() -> bool {
    Regex::new("a", Options::new().jit(true)).unwrap().is_jit()
}

/// A class that lists several Unicode properties checks each in turn at every character it
/// reads above U+00FF (`PRIV(xclass)`, `pcre2_xclass.c`), which the match limit does not
/// count. At each start position the class reads one character and the `!` after it fails, so
/// three scripts pay at least two more units than one for each start position, on the JIT and
/// on the interpreter alike.
#[rstest]
#[case::interpreter("(*NO_JIT)", false)]
#[case::jit("", true)]
fn a_class_of_several_unicode_properties_pays_for_each_property(
    #[case] mode: &str,
    #[case] jit: bool,
) {
    let subject = "ā".repeat(128);
    let searched = |class: &str| {
        let re = metered(&format!("{mode}{class}!"));
        assert_eq!(re.is_jit(), jit && jit_available(), "{mode}{class}!");
        let mut meter = WorkMeter::new(u64::MAX);
        let found = matches(&re, &subject, &mut meter).unwrap();
        (found, meter.used())
    };
    let (one_found, one) = searched(r"[\p{Latin}]");
    let (three_found, three) = searched(r"[\p{Latin}\p{Greek}\p{Cyrillic}]");
    assert_eq!(one_found, []);
    assert_eq!(three_found, []);
    assert!(
        three >= one + 2 * 128,
        "{three} units for three properties, {one} for one"
    );
}

/// A class the match never reaches costs nothing: here the first branch takes the whole
/// document and the class of 500 properties in the other branch is never tried, so an ordinary
/// document completes inside the budget of its size.
#[test]
fn an_unvisited_class_of_many_properties_charges_nothing() {
    let class = r"\pL".repeat(500);
    let re = metered(&format!(r"(?s)\A(?:Document:.*|[{class}])"));
    let text = format!(
        "Document:\n{}",
        "The quick brown fox jumps over the lazy dog.\n".repeat(512)
    );
    let mut meter = WorkMeter::new(one_pattern_budget(text.len()));
    assert_eq!(
        matches(&re, &text, &mut meter).unwrap(),
        vec![0..text.len()]
    );
}

/// A lookbehind spelling inside a class is literal text, not a lookbehind: the class is charged
/// as one, and an ordinary document completes inside the budget of its size, though the class
/// holds a `|` and the pattern's real lookbehind reaches 1024 characters back.
#[test]
fn a_lookbehind_spelling_in_a_class_charges_no_walk() {
    let re = metered(r"(*NO_JIT)[(?<=|](?<=.{1024})Z");
    let text = "The quick brown fox jumps over the lazy dog.\n".repeat(512);
    let mut meter = WorkMeter::new(one_pattern_budget(text.len()));
    assert_eq!(matches(&re, &text, &mut meter), Ok(vec![]));
}

/// A mebibyte of ordinary prose, with a doubled word planted in it at three places: the text
/// of each plant, in document order.
fn prose_with_doubled_words() -> (String, [&'static str; 3]) {
    const SENTENCES: [&str; 4] = [
        "The quick brown fox jumps over a lazy dog near the river bank. ",
        "Our café serves coffee, tea and pastries to every visitor before noon. ",
        "Each request reads the record, checks its owner and writes a new version.\n",
        "An island is land with water on all sides; this one has two small harbours. ",
    ];
    let plants = ["is is", "Paris paris", "the  THE"];
    let mut text = String::new();
    let mut sentence = 0;
    while text.len() < 1 << 20 {
        match sentence {
            1_000 => text.push_str("Here it is is ready. "),
            6_000 => text.push_str("We met in Paris paris last spring. "),
            12_000 => text.push_str("Then the  THE end came. "),
            _ => text.push_str(SENTENCES[sentence % SENTENCES.len()]),
        }
        sentence += 1;
    }
    (text, plants)
}

/// A backreference pays for what its group captured, not for the rest of the subject: a
/// doubled-word search, caseless, of a mebibyte of ordinary prose completes under the budget
/// of one pattern and finds the planted doubled words, on the JIT and on the interpreter, with
/// a numbered and with a named backreference.
#[rstest]
#[case::jit("", r"(\w+)\s+\1", true)]
#[case::interpreter("(*NO_JIT)", r"(\w+)\s+\1", false)]
#[case::jit_named("", r"(?<w>\w+)\s+\k<w>", true)]
fn a_doubled_word_search_of_a_mebibyte_completes_under_the_budget(
    #[case] mode: &str,
    #[case] doubled: &str,
    #[case] jit: bool,
) {
    let re = metered(&format!(r"{mode}(?i)\b{doubled}\b"));
    assert_eq!(re.is_jit(), jit && jit_available(), "{mode}");
    let (text, plants) = prose_with_doubled_words();
    let mut meter = WorkMeter::new(one_pattern_budget(text.len()));
    let found: Vec<&str> = matches(&re, &text, &mut meter)
        .unwrap()
        .into_iter()
        .map(|range| &text[range])
        .collect();
    assert_eq!(found, plants, "{mode}");
}

/// The case of [`a_doubled_word_search_of_a_mebibyte_completes_under_the_budget`] that takes 1 s or more, for the merge queue.
#[rstest]
#[case::interpreter_named("(*NO_JIT)", r"(?<w>\w+)\s+\k<w>", false)]
fn heavy_a_doubled_word_search_of_a_mebibyte_completes_under_the_budget(
    #[case] mode: &str,
    #[case] doubled: &str,
    #[case] jit: bool,
) {
    a_doubled_word_search_of_a_mebibyte_completes_under_the_budget(mode, doubled, jit);
}

/// A class of six characters from U+4E00 up stores its character lists ahead of the compiled
/// code. PCRE2 10.46's `pcre2_callout_enumerate` read them as code (the `term_pattern_work`
/// fuzz crash, PCRE2 10.47 change log, item 16); the meter no longer calls it, and the pattern
/// compiles and runs metered.
#[test]
fn a_class_of_wide_characters_compiles_and_runs_metered() {
    let re = metered("[一与乐乒乔乶]");
    let mut meter = WorkMeter::new(u64::MAX);
    assert_eq!(
        matches(&re, "x乐y一", &mut meter).unwrap(),
        vec![1..4, 5..8]
    );
}
