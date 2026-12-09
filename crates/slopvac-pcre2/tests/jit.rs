//! The opt-in JIT: its own match budget and stack, and the retry on the interpreter.
//!
//! Probing technique: the interpreter limit is made deliberately tighter than the JIT's, so
//! an error carrying the interpreter's limit proves the JIT gave up and the call was redone
//! on the interpreter, while `Ok` proves the JIT finished inside its own budget.
//!
//! These tests need real JIT code. On targets that have a JIT (x86-64 and `AArch64` on macOS
//! and glibc Linux) a missing JIT fails the test; elsewhere the test prints why it did not
//! run and returns.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(
    clippy::print_stderr,
    reason = "test code: it prints diagnostics to the test log"
)]
#![allow(
    clippy::allow_attributes_without_reason,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]

use slopvac_pcre2::{Limits, MatchError, Options, Regex};

/// Targets where PCRE2's JIT is available and the build must have produced it.
const JIT_EXPECTED: bool = cfg!(all(
    any(target_arch = "x86_64", target_arch = "aarch64"),
    any(target_os = "macos", target_os = "linux"),
    not(target_env = "musl")
));

/// A regex with confirmed JIT code, or `None` on a target without a JIT.
fn jit_regex(pattern: &str, limits: Limits) -> Option<Regex> {
    let re = Regex::with_limits(pattern, Options::new().jit(true), limits).unwrap();
    has_jit_code(&re, pattern).then_some(re)
}

#[allow(clippy::assertions_on_constants)]
/// Whether `re` has JIT code. A missing JIT fails the test on targets in `JIT_EXPECTED`.
/// Elsewhere the JIT may or may not be there (`pcre2-sys` builds it on x86-64 musl, for
/// example).
fn has_jit_code(re: &Regex, pattern: &str) -> bool {
    if re.is_jit() {
        return true;
    }
    assert!(
        !JIT_EXPECTED,
        "this target must have a PCRE2 JIT, but {pattern:?} compiled without JIT code"
    );
    eprintln!("skipped: this target has no PCRE2 JIT");
    false
}

/// Few steps for the JIT at 12 `a`s, so a budget of 100 is spent and 100,000 is not.
const SPLITS: &str = r"(a|aa)+$";

fn splits_subject() -> String {
    format!("{}b", "a".repeat(12))
}

fn tight_interpreter(jit_match_limit: u32) -> Limits {
    Limits {
        match_limit: 1,
        jit_match_limit,
        ..Limits::POLICY
    }
}

#[test]
fn a_jit_budget_that_is_enough_finishes_on_the_jit() {
    // The interpreter alone, at limit 1, fails on this input; only the JIT can answer.
    let Some(re) = jit_regex(SPLITS, tight_interpreter(100_000)) else {
        return;
    };
    assert_eq!(re.is_match(&splits_subject()), Ok(false));
}

#[test]
fn the_default_jit_budget_is_honoured_too() {
    let limits = Limits {
        match_limit: 1,
        ..Limits::POLICY
    };
    let Some(re) = jit_regex(SPLITS, limits) else {
        return;
    };
    assert_eq!(re.is_match(&splits_subject()), Ok(false));
}

#[test]
fn a_spent_jit_budget_reaches_the_tighter_interpreter_limit() {
    let Some(re) = jit_regex(SPLITS, tight_interpreter(100)) else {
        return;
    };
    assert_eq!(
        re.is_match(&splits_subject()),
        Err(MatchError::MatchLimit { limit: 1 })
    );
}

#[test]
fn a_spent_jit_budget_is_retried_and_the_interpreter_may_succeed() {
    // Same spent budget, an interpreter that can afford the work: the retry answers.
    let limits = Limits {
        jit_match_limit: 100,
        ..Limits::POLICY
    };
    let Some(re) = jit_regex(SPLITS, limits) else {
        return;
    };
    assert_eq!(re.is_match(&splits_subject()), Ok(false));
}

const STACK_PATTERN: &str = r"^(?:a|b)*$";

fn stack_subject() -> String {
    "ab".repeat(50_000)
}

#[test]
fn a_roomy_jit_stack_finishes_on_the_jit() {
    let limits = Limits {
        match_limit: 1,
        ..Limits::POLICY
    };
    let Some(re) = jit_regex(STACK_PATTERN, limits) else {
        return;
    };
    assert_eq!(re.is_match(&stack_subject()), Ok(true));
}

#[test]
fn an_exhausted_jit_stack_reaches_the_tighter_interpreter_limit() {
    let limits = Limits {
        match_limit: 1,
        jit_stack_bytes: 1024,
        ..Limits::POLICY
    };
    let Some(re) = jit_regex(STACK_PATTERN, limits) else {
        return;
    };
    assert_eq!(
        re.is_match(&stack_subject()),
        Err(MatchError::MatchLimit { limit: 1 })
    );
}

#[test]
fn an_exhausted_jit_stack_is_retried_and_the_interpreter_may_succeed() {
    let limits = Limits {
        jit_stack_bytes: 1024,
        ..Limits::POLICY
    };
    let Some(re) = jit_regex(STACK_PATTERN, limits) else {
        return;
    };
    assert_eq!(re.is_match(&stack_subject()), Ok(true));
}

#[test]
fn the_jit_and_the_interpreter_agree_after_a_retry() {
    let spent = Limits {
        jit_match_limit: 1,
        ..Limits::POLICY
    };
    let subject = "one two  three\nfour";
    let pattern = r"\b\w+\b";
    let Some(retried) = jit_regex(pattern, spent) else {
        return;
    };
    let plain = Regex::new(pattern, Options::new()).unwrap();
    assert_eq!(
        retried.find_all(subject).unwrap(),
        plain.find_all(subject).unwrap()
    );
}

/// Inside a variable-length lookbehind, PCRE2's JIT moves the subject end to the assertion
/// point, so `$`, `\z` and possessive or atomic items see a shorter subject than the
/// interpreter does (slopvac-8l4.3.99). The interpreter's answer is right: `$` does not
/// hold at offset 0 of `" "`, and `\w?+` at offset 0 of `"a"` takes the `a` and cannot
/// end at the assertion point. Each case was a proptest failure.
#[rstest::rstest]
#[case::end_of_subject(r"(?<=a?$)", " ", vec![1..1])]
#[case::possessive(r"(?<=\w?+)", "a", vec![1..1])]
#[case::absolute_end(r"(?<=a?\z)", " ", vec![1..1])]
#[case::atomic_group(r"(?<=(?>a?))", "a", vec![1..1])]
#[case::negative(r"(?<!a?$)", " ", vec![0..0])]
#[case::word_boundary(r"(?<=a?\b)", "ab", vec![0..0, 2..2])]
#[case::lookahead(r"(?<=a?(?=b))", "ab", vec![1..1])]
fn a_variable_length_lookbehind_sees_the_whole_subject_with_the_jit_on(
    #[case] pattern: &str,
    #[case] subject: &str,
    #[case] expected: Vec<std::ops::Range<usize>>,
) {
    let jit = Regex::new(pattern, Options::new().jit(true)).unwrap();
    let plain = Regex::new(pattern, Options::new().jit(false)).unwrap();
    assert_eq!(plain.find_all(subject).unwrap(), expected, "interpreter");
    assert_eq!(jit.find_all(subject).unwrap(), expected, "jit requested");
}

#[rstest::rstest]
#[case::optional(r"(?<=a?)b")]
#[case::bounded_repeat(r"(?<=a{1,2})b")]
#[case::non_atomic(r"(?<*a?)b")]
fn a_variable_length_lookbehind_compiles_without_jit_code(#[case] pattern: &str) {
    let re = Regex::new(pattern, Options::new().jit(true)).unwrap();
    assert!(!re.is_jit(), "{pattern:?} must run on the interpreter");
    assert!(re.jit_skipped_for_lookbehind(), "{pattern:?}");
    let plain = Regex::new(pattern, Options::new()).unwrap();
    assert!(
        !plain.jit_skipped_for_lookbehind(),
        "no JIT was asked for {pattern:?}, so none was skipped"
    );
}

/// Branches of different fixed lengths still count as fixed length, so they keep the JIT.
#[test]
fn a_fixed_length_lookbehind_keeps_the_jit() {
    for pattern in [r"(?<=ab|c)d", r"(?<!a)b$"] {
        let _ = jit_regex(pattern, Limits::POLICY);
        let re = Regex::new(pattern, Options::new().jit(true)).unwrap();
        assert!(!re.jit_skipped_for_lookbehind(), "{pattern:?}");
    }
}

/// The JIT code comes from the zero-cap probe compile, so that compile must use the same
/// option bits as the normal one. Caseless and UCP matching shows that they do, with and
/// without the JIT.
#[rstest::rstest]
#[case::caseless_fixed(r"(?<=A)B", Options::new().caseless(true), "ab", true, vec![1..2])]
#[case::caseless_variable(r"(?<=A?)B", Options::new().caseless(true), "ab", false, vec![1..2])]
#[case::ucp_fixed(r"(?<=\w)x", Options::new().ucp(true), "éx", true, vec![2..3])]
#[case::ascii_fixed(r"(?<=\w)x", Options::new(), "éx", true, vec![])]
fn the_jit_compile_keeps_the_option_bits(
    #[case] pattern: &str,
    #[case] options: Options,
    #[case] subject: &str,
    #[case] keeps_jit: bool,
    #[case] expected: Vec<std::ops::Range<usize>>,
) {
    let jit = Regex::new(pattern, options.jit(true)).unwrap();
    let plain = Regex::new(pattern, options.jit(false)).unwrap();
    assert_eq!(plain.find_all(subject).unwrap(), expected, "interpreter");
    assert_eq!(jit.find_all(subject).unwrap(), expected, "jit requested");
    assert_eq!(jit.jit_skipped_for_lookbehind(), !keeps_jit, "{pattern:?}");
    if keeps_jit {
        let _ = has_jit_code(&jit, pattern);
    } else {
        assert!(!jit.is_jit(), "{pattern:?} must run on the interpreter");
    }
}

/// `Regex::jit_size` reports the JIT code that a host counts against a JIT budget, and zero
/// for a pattern compiled for the interpreter.
#[test]
fn the_jit_size_counts_the_jit_code_and_is_zero_on_the_interpreter() {
    let interpreter = Regex::new(SPLITS, Options::new()).unwrap();
    assert_eq!(interpreter.jit_size(), 0);
    let Some(re) = jit_regex(SPLITS, Limits::POLICY) else {
        return;
    };
    assert!(re.jit_size() > 0);
}

/// Patterns that set a depth or heap limit in their leading option verbs. PCRE2 10.46's JIT
/// ignores `(*LIMIT_DEPTH=…)`, its synonym `(*LIMIT_RECURSION=…)` and `(*LIMIT_HEAP=…)`, so
/// these run on the interpreter even with the JIT on (slopvac-8l4.14.95). The verbs may follow
/// other leading verbs in any order.
const DECLARED_LIMITS: [&str; 5] = [
    r"(*LIMIT_DEPTH=10)(a|b)*c",
    r"(*LIMIT_RECURSION=10)(a|b)*c",
    r"(*LIMIT_HEAP=1)(a|b)*c",
    r"(*UTF)(*LIMIT_MATCH=100000)(*LIMIT_DEPTH=10)(a|b)*c",
    r"(*CRLF)(*LIMIT_HEAP=1)(*NOTEMPTY)(a|b)*c",
];

/// Patterns that hold the verb text but declare no depth or heap limit: a match limit, an
/// escaped parenthesis, a verb text inside a class or a quoted run after the start. PCRE2 reads only leading
/// verbs, so these keep the JIT.
const NO_DECLARED_LIMIT: [&str; 4] = [
    r"(*LIMIT_MATCH=100000)(a|b)*c",
    r"\(*LIMIT_DEPTH=10\)(a|b)*c",
    r"[(*LIMIT_HEAP=1)](a|b)*c",
    r"x|\Q(*LIMIT_DEPTH=10)\E(a|b)*c",
];

#[test]
fn a_declared_depth_or_heap_limit_keeps_the_pattern_on_the_interpreter() {
    for pattern in DECLARED_LIMITS {
        let re = Regex::new(pattern, Options::new().jit(true)).unwrap();
        assert!(!re.is_jit(), "{pattern:?} must run on the interpreter");
        assert_eq!(re.jit_size(), 0, "{pattern:?}");
    }
    for pattern in NO_DECLARED_LIMIT {
        let re = Regex::new(pattern, Options::new().jit(true)).unwrap();
        if !has_jit_code(&re, pattern) {
            return;
        }
    }
}

/// With the JIT on, a pattern that declares a depth or heap limit reports the same limit error
/// as without it, where the JIT would have run past the limit and matched. PCRE2 reports which
/// limit stopped the match, and the error carries the limit of the regex's own policy.
#[rstest::rstest]
#[case::depth(r"(*LIMIT_DEPTH=10)(a|b)*c", DEPTH_HIT)]
#[case::recursion(r"(*LIMIT_RECURSION=10)(a|b)*c", DEPTH_HIT)]
#[case::heap(r"(*LIMIT_HEAP=1)(a|b)*c", HEAP_HIT)]
#[case::depth_after_verbs(r"(*UTF)(*LIMIT_MATCH=100000)(*LIMIT_DEPTH=10)(a|b)*c", DEPTH_HIT)]
#[case::heap_between_verbs(r"(*CRLF)(*LIMIT_HEAP=1)(*NOTEMPTY)(a|b)*c", HEAP_HIT)]
fn a_declared_depth_or_heap_limit_gives_the_interpreter_result_with_the_jit_on(
    #[case] pattern: &str,
    #[case] expected: MatchError,
    #[values(false, true)] jit: bool,
) {
    let subject = format!("{}c", "ab".repeat(5_000));
    let re = Regex::new(pattern, Options::new().jit(jit)).unwrap();
    assert_eq!(re.find(&subject), Err(expected), "{pattern:?}, jit {jit}");
}

const DEPTH_HIT: MatchError = MatchError::DepthLimit {
    limit: Limits::DEPTH,
};
const HEAP_HIT: MatchError = MatchError::HeapLimit {
    kib: Limits::HEAP_KIB,
};

/// When this thread's JIT stack or context cannot be built, a JIT pattern runs on the
/// interpreter instead of failing. A zero-byte JIT stack makes `pcre2_jit_stack_create`
/// return null, the same path as an allocation failure.
#[test]
fn a_jit_stack_that_cannot_be_built_runs_the_call_on_the_interpreter() {
    if jit_regex(SPLITS, Limits::POLICY).is_none() {
        return;
    }
    let unbuildable = Limits {
        jit_stack_bytes: 0,
        ..Limits::POLICY
    };
    let re = Regex::with_limits(SPLITS, Options::new().jit(true), unbuildable).unwrap();
    assert!(re.is_jit());
    let subject = splits_subject();
    assert_eq!(re.is_match(&subject), Ok(false));
    assert_eq!(re.find("aaa"), Ok(Some(0..3)));

    let tight = Limits {
        match_limit: 1,
        ..unbuildable
    };
    let re = Regex::with_limits(SPLITS, Options::new().jit(true), tight).unwrap();
    assert_eq!(
        re.is_match(&subject),
        Err(MatchError::MatchLimit { limit: 1 }),
        "the interpreter ran under its own limits"
    );
}
