//! The limits policy: a limit hit is a typed error and the JIT retries on the interpreter.
//! Each test asserts the error. Only the test of overlapping class repeats also bounds how
//! long the error takes, since a limit that fires only after quadratic work would still
//! give the right error.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(
    clippy::print_stderr,
    reason = "test code: it prints diagnostics to the test log"
)]

use std::time::{Duration, Instant};

use rstest::rstest;
use slopvac_pcre2::{Limits, MatchError, Options, Regex};

/// Targets where PCRE2's JIT is available and the build must have produced it, as in `jit.rs`.
/// Another target may have a JIT too, such as musl with the bundled PCRE2.
const JIT_EXPECTED: bool = cfg!(all(
    any(target_arch = "x86_64", target_arch = "aarch64"),
    any(target_os = "macos", target_os = "linux"),
    not(target_env = "musl")
));

const CATASTROPHIC: &str = r"^(a|aa)+$";

/// 64 `a`s then `b`: the alternation can split the run in about 2^40 ways before failing.
fn catastrophic_subject() -> String {
    format!("{}b", "a".repeat(64))
}

/// `rhetorical-question-transition` from `ai-tells-structure`, the pattern that took 597 s
/// under the JIT alone on 1 MB of spaces (slopvac-8l4.3.20).
const RHETORICAL_QUESTION: &str =
    r"(?m)^\s*(?:#{1,6}\s*)?(?:So|But|Now|And)?\s*(?:why|what|how|who)\b[^.!?\n]{0,60}\?\s*$";

fn interpreter_only(pattern: &str, limits: Limits) -> Regex {
    Regex::with_limits(pattern, Options::new().jit(false), limits).unwrap()
}

fn jit(pattern: &str, limits: Limits) -> Regex {
    Regex::with_limits(pattern, Options::new().jit(true), limits).unwrap()
}

#[test]
fn the_policy_values_are_the_recorded_ones() {
    let policy = Limits::POLICY;
    assert_eq!(policy.match_limit, 10_000_000);
    assert_eq!(policy.depth_limit, 10_000_000);
    assert_eq!(policy.heap_limit_kib, 256 * 1024);
    assert_eq!(policy.jit_match_limit, 100_000);
    assert_eq!(policy.jit_stack_bytes, 8 * 1024 * 1024);
    assert_eq!(Limits::default(), policy);
}

#[test]
fn catastrophic_backtracking_stops_at_the_match_limit_under_the_policy() {
    let re = Regex::new(CATASTROPHIC, Options::new()).unwrap();
    assert_eq!(
        re.is_match(&catastrophic_subject()),
        Err(MatchError::MatchLimit { limit: 10_000_000 })
    );
}

#[test]
fn find_all_find_and_captures_report_the_same_limit() {
    let re = Regex::new(CATASTROPHIC, Options::new()).unwrap();
    let subject = catastrophic_subject();
    let limit = MatchError::MatchLimit { limit: 10_000_000 };
    assert_eq!(re.find_all(&subject), Err(limit.clone()));
    assert_eq!(re.find(&subject), Err(limit.clone()));
    assert_eq!(re.captures(&subject), Err(limit));
}

#[test]
fn the_interpreter_alone_hits_the_same_match_limit() {
    let re = interpreter_only(CATASTROPHIC, Limits::POLICY);
    assert_eq!(
        re.is_match(&catastrophic_subject()),
        Err(MatchError::MatchLimit { limit: 10_000_000 })
    );
}

#[test]
fn the_rhetorical_question_pattern_on_a_megabyte_of_spaces_is_bounded() {
    let re = Regex::new(RHETORICAL_QUESTION, Options::new().caseless(true).ucp(true)).unwrap();
    let spaces = " ".repeat(1 << 20);
    // The interpreter limit may stop it or the scan may finish; both are bounded. It must
    // not panic, and a failure must be a limit error.
    match re.find_all(&spaces) {
        Ok(found) => assert_eq!(found, []),
        Err(e) => assert!(e.is_limit(), "{e:?}"),
    }
}

#[test]
fn a_low_match_limit_is_reported_with_its_value() {
    let limits = Limits {
        match_limit: 1_000,
        ..Limits::POLICY
    };
    let re = interpreter_only(CATASTROPHIC, limits);
    assert_eq!(
        re.is_match(&catastrophic_subject()),
        Err(MatchError::MatchLimit { limit: 1_000 })
    );
}

#[test]
fn a_low_depth_limit_is_reported_as_a_depth_error() {
    let limits = Limits {
        depth_limit: 5,
        ..Limits::POLICY
    };
    // Each repetition of the group nests one backtracking frame.
    let re = interpreter_only(r"^(?:a|b)*$", limits);
    assert_eq!(
        re.is_match(&format!("{}!", "ab".repeat(100))),
        Err(MatchError::DepthLimit { limit: 5 })
    );
}

#[test]
fn a_low_heap_limit_is_reported_as_a_heap_error() {
    let limits = Limits {
        heap_limit_kib: 1,
        ..Limits::POLICY
    };
    let re = interpreter_only(r"^(?:a|b)*$", limits);
    assert_eq!(
        re.is_match(&format!("{}!", "ab".repeat(100_000))),
        Err(MatchError::HeapLimit { kib: 1 })
    );
}

#[test]
fn limit_errors_are_limits_and_other_errors_are_not() {
    assert!(MatchError::MatchLimit { limit: 1 }.is_limit());
    assert!(MatchError::DepthLimit { limit: 1 }.is_limit());
    assert!(MatchError::HeapLimit { kib: 1 }.is_limit());
    assert!(!MatchError::OutOfMemory.is_limit());
    assert!(!MatchError::InvalidOffsets.is_limit());
}

#[test]
fn regexes_with_different_limits_do_not_share_a_stale_context() {
    // Alternate on one thread: the cached per-thread contexts must follow the regex.
    let tight = Limits {
        match_limit: 1_000,
        ..Limits::POLICY
    };
    let strict = interpreter_only(CATASTROPHIC, tight);
    let policy = interpreter_only(CATASTROPHIC, Limits::POLICY);
    let subject = catastrophic_subject();
    for _ in 0..3 {
        assert_eq!(
            strict.is_match(&subject),
            Err(MatchError::MatchLimit { limit: 1_000 })
        );
        assert_eq!(
            policy.is_match(&subject),
            Err(MatchError::MatchLimit { limit: 10_000_000 })
        );
    }
}

#[test]
fn a_limit_error_on_one_thread_leaves_the_others_unaffected() {
    let heavy = Regex::new(CATASTROPHIC, Options::new()).unwrap();
    let light = Regex::new(r"\d+", Options::new()).unwrap();
    let subject = catastrophic_subject();
    std::thread::scope(|scope| {
        scope.spawn(|| assert!(heavy.is_match(&subject).unwrap_err().is_limit()));
        scope.spawn(|| {
            for _ in 0..1_000 {
                assert_eq!(light.find("ab 12").unwrap(), Some(3..5));
            }
        });
    });
}

/// Overlapping greedy repetitions with a failing suffix, on a long run that matches the
/// repetitions but never the suffix. The options switch off the start optimisations that
/// would reject the subject at once. Backtracking is quadratic in the subject length; under
/// the JIT that work does not count against the JIT match limit.
const QUADRATIC: &str = r"(*NO_AUTO_POSSESS)(*NO_START_OPT)a*a*b";

#[test]
fn quadratic_backtracking_returns_a_limit_error_on_the_default_engine() {
    let re = Regex::new(QUADRATIC, Options::new()).unwrap();
    assert!(!re.is_jit());
    // About 20,000^2 / 2 = 2e8 steps without a limit; the policy stops at 1e7.
    let subject = "a".repeat(20_000);
    assert_eq!(
        re.is_match(&subject),
        Err(MatchError::MatchLimit { limit: 10_000_000 })
    );
    assert_eq!(
        re.find_all(&subject),
        Err(MatchError::MatchLimit { limit: 10_000_000 })
    );
}

#[test]
fn the_default_engine_is_the_interpreter_for_every_pattern() {
    for pattern in [r"\d+", CATASTROPHIC, QUADRATIC] {
        assert!(!Regex::new(pattern, Options::new()).unwrap().is_jit());
    }
}

/// A limit that a pattern can set with a verb at its start.
#[derive(Clone, Copy, Debug)]
enum Verb {
    Match,
    Depth,
    Heap,
}

/// The probe of one verb: a pattern that sets the verb one above the policy constant, the
/// regex's own lower limit of that kind, a subject that costs more than the regex's limit but
/// less than the verb's value, and the error that the regex's limit gives.
fn probe(verb: Verb) -> (String, Limits, String, MatchError) {
    match verb {
        Verb::Match => (
            format!("(*LIMIT_MATCH={}){QUADRATIC}", Limits::MATCH + 1),
            Limits {
                match_limit: 1_000,
                ..Limits::POLICY
            },
            "a".repeat(200),
            MatchError::MatchLimit { limit: 1_000 },
        ),
        Verb::Depth => (
            format!("(*LIMIT_DEPTH={})^(?:a|b)*$", Limits::DEPTH + 1),
            Limits {
                depth_limit: 5,
                ..Limits::POLICY
            },
            format!("{}!", "ab".repeat(100)),
            MatchError::DepthLimit { limit: 5 },
        ),
        Verb::Heap => (
            format!("(*LIMIT_HEAP={})^(?:a|b)*$", Limits::HEAP_KIB + 1),
            Limits {
                heap_limit_kib: 1,
                ..Limits::POLICY
            },
            format!("{}!", "ab".repeat(100_000)),
            MatchError::HeapLimit { kib: 1 },
        ),
    }
}

/// PCRE2 takes the smaller of a pattern's limit verb and the limit of the match context, so a
/// verb above the policy keeps the regex's own limit. If the verb raised the limit, the search
/// would end with no match instead. The regex runs under a limit below the policy value,
/// because a subject that crosses the policy's 256 MiB heap limit is too costly for a test.
/// PCRE2 caps all three limits by that one rule, so these cases cover depth and heap, and
/// `a_limit_verb_above_the_policy_keeps_the_policy_match_limit` covers the match limit at the
/// shipped values.
#[rstest]
#[case::match_limit(Verb::Match)]
#[case::depth_limit(Verb::Depth)]
#[case::heap_limit(Verb::Heap)]
fn a_limit_verb_above_the_policy_does_not_raise_the_regex_limit(#[case] verb: Verb) {
    let (pattern, limits, subject, expected) = probe(verb);
    let re = Regex::with_limits(&pattern, Options::new(), limits).unwrap();
    assert_eq!(re.is_match(&subject), Err(expected));
}

/// At the shipped limits, a `(*LIMIT_MATCH=…)` verb one above the policy value leaves the
/// policy match limit in force on the default path.
#[test]
fn a_limit_verb_above_the_policy_keeps_the_policy_match_limit() {
    let pattern = format!("(*LIMIT_MATCH={}){CATASTROPHIC}", Limits::MATCH + 1);
    let re = Regex::new(&pattern, Options::new()).unwrap();
    let limit = Limits::POLICY.match_limit;
    assert_eq!(
        re.is_match(&catastrophic_subject()),
        Err(MatchError::MatchLimit { limit })
    );
}

/// Anchored overlapping greedy repetitions with a failing suffix. The anchor leaves one
/// start position, so the work is fixed by the subject whatever the limit: on `n` `a`s the
/// interpreter takes about `n^2 / 2` match steps and then finds no match.
const ANCHORED_QUADRATIC: &str = r"(*NO_AUTO_POSSESS)(*NO_START_OPT)^a*a*b";

/// This test checks the match limit that PCRE2 applies, not only the value that the error
/// reports, which the wrapper takes from its own limits. On 6,000 `a`s the search takes about
/// 1.8e7 steps: 1.8 times the policy limit of 1e7, and a fifth of the verb's 1e8. So the search
/// fails at the policy limit and ends with no match under the verb's. If the verb raised the
/// applied limit to about 1.8e7 or more, the search would end with no match and the test would
/// fail. A smaller rise goes unseen: the search still hits a limit, and the error carries the
/// wrapper's policy value whatever limit PCRE2 applied.
#[test]
fn a_limit_verb_ten_times_the_policy_leaves_the_applied_match_limit_at_the_policy() {
    let verb = Limits::MATCH * 10;
    let pattern = format!("(*LIMIT_MATCH={verb}){ANCHORED_QUADRATIC}");
    let subject = "a".repeat(6_000);
    let re = Regex::new(&pattern, Options::new()).unwrap();
    assert_eq!(
        re.is_match(&subject),
        Err(MatchError::MatchLimit {
            limit: Limits::POLICY.match_limit
        })
    );
    let raised = Limits {
        match_limit: verb,
        ..Limits::POLICY
    };
    let witness = Regex::with_limits(&pattern, Options::new(), raised).unwrap();
    assert_eq!(witness.is_match(&subject), Ok(false));
}

/// `pcre2-sys` 0.2.10 has no binding for `pcre2_set_callout`, so the wrapper sets no callout
/// function, and PCRE2 passes over a callout. It changes no match: `ab` is found at bytes 0..2
/// and 4..6 of `ab xab`, on either engine. An interpreter case checks that the regex has no JIT
/// code. A JIT case checks that it has JIT code, so it cannot pass on the interpreter. JIT code
/// is required on the targets of `JIT_EXPECTED` and accepted on any other target; where a target
/// has no JIT, the JIT case prints that it did not run and returns.
#[rstest]
#[case::numbered_interpreter(r"a(?C1)b", false)]
#[case::numbered_jit(r"a(?C1)b", true)]
#[case::string_interpreter(r#"a(?C"tag")b"#, false)]
#[case::string_jit(r#"a(?C"tag")b"#, true)]
fn a_callout_changes_no_match(#[case] pattern: &str, #[case] jit: bool) {
    let re = Regex::new(pattern, Options::new().jit(jit)).unwrap();
    if jit {
        assert!(
            re.is_jit() || !JIT_EXPECTED,
            "this target must have a PCRE2 JIT, but {pattern:?} compiled without JIT code"
        );
        if !re.is_jit() {
            eprintln!("skipped: this target has no PCRE2 JIT");
            return;
        }
    } else {
        assert!(
            !re.is_jit(),
            "{pattern:?} has JIT code without the JIT option"
        );
    }
    assert_eq!(re.find_all("ab xab"), Ok(vec![0..2, 4..6]));
}

#[test]
fn a_no_jit_pattern_under_the_jit_option_runs_under_the_interpreter_limits() {
    // `(*NO_JIT)` makes JIT compilation "succeed" with no JIT code. The wrapper must see
    // that, so the heap limit applies instead of PCRE2's default of about 20 GB.
    let limits = Limits {
        heap_limit_kib: 1,
        ..Limits::POLICY
    };
    let re = jit(r"(*NO_JIT)^(?:a|b)*$", limits);
    assert!(!re.is_jit());
    assert_eq!(
        re.is_match(&format!("{}!", "ab".repeat(100_000))),
        Err(MatchError::HeapLimit { kib: 1 })
    );
}

/// Two overlapping class repeats before a class they never match. PCRE2 makes the second
/// repeat possessive by itself (auto-possessification) unless told not to, and a possessive
/// repeat scans its run of characters inside one counted step. The match limit then counts
/// about one step per character while the scans cost about n²/2 characters: 25.7 s on
/// 256 KB with the limit never reached.
const OVERLAPPING_CLASS_REPEATS: &str = r"^[a-z]*[a-z]*[!?]";

/// The time the limit error may take. With every repeat counted, the policy limit of 10^7
/// steps stops the call after about 0.15 s in the unoptimised test build on arm64 macOS. The
/// bound leaves a margin of about 60 times for a slower or loaded CI runner. Without the fix
/// the call returns no match after 109 s in that build, and after 25.7 s in a release build.
const OVERLAPPING_CLASS_REPEATS_BOUND: Duration = Duration::from_secs(10);

#[rstest]
#[case::interpreter(false)]
#[case::jit(true)]
fn overlapping_class_repeats_on_256_kb_end_at_the_match_limit(#[case] jit_on: bool) {
    let re = Regex::new(OVERLAPPING_CLASS_REPEATS, Options::new().jit(jit_on)).unwrap();
    if JIT_EXPECTED {
        assert_eq!(re.is_jit(), jit_on);
    }
    let subject = "a".repeat(256 * 1024);
    let started = Instant::now();
    let found = re.find_all(&subject);
    let elapsed = started.elapsed();
    assert_eq!(found, Err(MatchError::MatchLimit { limit: 10_000_000 }));
    assert!(
        elapsed < OVERLAPPING_CLASS_REPEATS_BOUND,
        "the limit error took {elapsed:?}"
    );
}
