//! The `term_pattern_work` target: how it reads a case, and the deterministic oracle it
//! asserts.
//!
//! A case is the pattern, a NUL byte, the unit of the text, a NUL byte and one byte that says
//! how many times the unit repeats, 1 to 256. The text is the unit repeated in one paragraph
//! after a key that `history-internal-reference` flags.
//!
//! The oracle compares two counts of the same search, never a time. The meter of
//! `slopvac_pcre2::MeteredRegex` charges at least one unit at each callout, and PCRE2 puts a
//! callout before every item, so every backtracking step of the interpreter (a call of its
//! internal `match()`, which the match limit counts) runs a charged callout. The case searches
//! the text with `(*NO_JIT)` and the pattern under the work budget and counts the units, then
//! searches again with `(*LIMIT_MATCH=n)`, where `n` is [`step_limit`] of those units. A
//! search that needs more steps in one call than its units allow did work the meter did not
//! count, and the case fails. The JIT search of the pattern as written runs as well, for a
//! panic or a bug of the engine.
//!
//! The time of a case is no part of the verdict: libFuzzer's slow-unit report and its
//! `-timeout` remain the benchmark of the scans inside one item. [`SlowestSearch`] reports the
//! time per unit of the slowest search, so host work the meter does not count shows as a
//! number before it shows as a timeout.

use std::ops::ControlFlow;
use std::sync::atomic::{AtomicU64, Ordering};

use slopvac_engine::{MeteredError, WorkMeter, check_term_pattern};

/// The work budget of each case: about 4.2 million units.
pub const WORK_LIMIT: u64 = 1 << 22;

/// Steps that one search call may take on top of twice its units: the start of each call and
/// the end of the pattern.
pub const STEP_SLACK: u64 = 64;

/// The parts of a case, the pattern and the text, or `None` for input that is not one.
#[must_use]
pub fn parse(data: &[u8]) -> Option<(&str, String)> {
    let mut parts = data.splitn(3, |&b| b == 0);
    let pattern = std::str::from_utf8(parts.next()?).ok()?;
    let unit = std::str::from_utf8(parts.next()?).ok()?;
    let repeat = usize::from(*parts.next()?.first()?) + 1;
    if pattern.len() > 256 || unit.is_empty() || unit.len() > 64 {
        return None;
    }
    let unit: String = unit
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    Some((
        pattern,
        format!("The key ACME-1042 {}\n", unit.repeat(repeat)),
    ))
}

/// The match-limit steps that one search call of a pattern charged `units` may take: twice
/// the units, plus [`STEP_SLACK`], within PCRE2's `u32` limit.
#[must_use]
pub fn step_limit(units: u64) -> u32 {
    u32::try_from(units.saturating_mul(2).saturating_add(STEP_SLACK)).unwrap_or(u32::MAX)
}

/// How one search of a case ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Searched {
    /// The search finished; the meter counted `units`.
    Done {
        /// The units the meter counted.
        units: u64,
        /// The time the search took, a benchmark only: no verdict reads it.
        nanos: u128,
    },
    /// The search spent the work budget: the meter bounded it.
    Spent {
        /// The units the meter counted, one charge past the budget at most.
        units: u64,
        /// The time the search took, a benchmark only: no verdict reads it.
        nanos: u128,
    },
    /// The search failed otherwise, at a match, depth or heap limit.
    Failed,
}

/// The slowest search of one fuzz process by host time per unit of its meter, which no verdict
/// reads. A unit stands for a few subject bytes of work, so work that the meter does not
/// count, such as a reading of the pattern text at each callout, raises the time per unit
/// with the length of the pattern.
#[derive(Debug, Default)]
pub struct SlowestSearch {
    nanos_per_unit: AtomicU64,
}

impl SlowestSearch {
    /// No search noted yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            nanos_per_unit: AtomicU64::new(0),
        }
    }

    /// Note `searched`, a search of `pattern` on `text`: the line to report when it took more
    /// nanoseconds a unit than every search noted before it, else `None`.
    pub fn note(&self, pattern: &str, text: &str, searched: Searched) -> Option<String> {
        let (Searched::Done { units, nanos } | Searched::Spent { units, nanos }) = searched else {
            return None;
        };
        let per_unit = u64::try_from(nanos / u128::from(units.max(1))).unwrap_or(u64::MAX);
        let before = self.nanos_per_unit.fetch_max(per_unit, Ordering::Relaxed);
        (per_unit > before).then(|| {
            format!(
                "term_pattern_work: slowest search so far, {per_unit} ns a unit ({units} units in \
                 {nanos} ns), pattern of {} bytes on {} bytes of text: {pattern:?}",
                pattern.len(),
                text.len()
            )
        })
    }
}

/// The two searches the oracle compares, so a test can stand in for PCRE2.
pub trait WorkProbe {
    /// Search `text` with `pattern` under a meter of `limit` units.
    fn metered(&self, pattern: &str, text: &str, limit: u64) -> Option<Searched>;
}

/// The searches of the engine: [`check_term_pattern`] and its metered search. A pattern the
/// engine refuses gives `None`.
pub struct EngineProbe;

impl WorkProbe for EngineProbe {
    fn metered(&self, pattern: &str, text: &str, limit: u64) -> Option<Searched> {
        let pattern = check_term_pattern(pattern).ok()?;
        let mut meter = WorkMeter::new(limit);
        let start = std::time::Instant::now();
        let searched =
            pattern.try_for_each_match(text, &mut meter, |_| ControlFlow::<()>::Continue(()));
        let nanos = start.elapsed().as_nanos();
        Some(match searched {
            Ok(_) => Searched::Done {
                units: meter.used(),
                nanos,
            },
            Err(MeteredError::WorkBudget { .. }) => Searched::Spent {
                units: meter.used(),
                nanos,
            },
            Err(MeteredError::Match(_)) => Searched::Failed,
        })
    }
}

/// The verdict of the case `pattern` on `text`, from the counts of `probe`: an error names
/// the pattern whose steps passed what its units allow.
///
/// # Errors
/// The pattern, the units and the step limit, when the search with the step limit fails
/// where the metered search finished.
pub fn verdict(probe: &impl WorkProbe, pattern: &str, text: &str) -> Result<(), String> {
    let interpreted = format!("(*NO_JIT){pattern}");
    // A pattern the engine refuses, or a search that the meter or a limit stopped, has no
    // count of units to hold its steps to.
    let Some(Searched::Done { units, .. }) = probe.metered(&interpreted, text, WORK_LIMIT) else {
        return Ok(());
    };
    let steps = step_limit(units);
    let limited = format!("(*NO_JIT)(*LIMIT_MATCH={steps}){pattern}");
    match probe.metered(&limited, text, u64::MAX) {
        Some(Searched::Failed) => Err(format!(
            "pattern {pattern:?} on {} bytes was charged {units} units but needs more than \
             {steps} match steps in one call",
            text.len()
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A probe that reports `units` and the time `nanos` for every search, and a step-limited
    /// search that fails when the pattern needs `steps` steps past its limit.
    struct Fake {
        units: u64,
        steps: u64,
        nanos: u128,
    }

    impl WorkProbe for Fake {
        fn metered(&self, pattern: &str, _text: &str, _limit: u64) -> Option<Searched> {
            let limit = pattern
                .split_once("(*LIMIT_MATCH=")
                .and_then(|(_, rest)| rest.split_once(')'))
                .map(|(n, _)| n.parse::<u64>().expect("a step limit"));
            Some(match limit {
                Some(limit) if self.steps > limit => Searched::Failed,
                _ => Searched::Done {
                    units: self.units,
                    nanos: self.nanos,
                },
            })
        }
    }

    #[test]
    fn the_verdict_depends_on_the_counts_and_not_on_the_time() {
        // The old oracle allowed 200 ns a unit plus 50 ms; samples on both sides of it.
        let bound = u128::from(WORK_LIMIT) * 200 + 50_000_000;
        for nanos in [0, bound - 1, bound + 1, u128::MAX / 2] {
            let probe = Fake {
                units: 1_000,
                steps: 1_500,
                nanos,
            };
            assert_eq!(verdict(&probe, "a+", "aaa"), Ok(()), "{nanos} ns");
        }
    }

    #[test]
    fn steps_that_the_units_do_not_cover_fail_the_case() {
        let probe = Fake {
            units: 10,
            steps: 100_000,
            nanos: 0,
        };
        let failed = verdict(&probe, "a+", "aaa").expect_err("uncharged steps fail");
        assert!(failed.contains("charged 10 units"), "{failed}");
    }

    /// The engine's own counts pass the oracle for the shapes of the seeds.
    #[test]
    fn the_engine_counts_pass_for_the_catastrophic_shapes() {
        for (pattern, text) in [
            (r"\bACME-\d+\b", "ACME-1 ACME-22 ".repeat(200)),
            ("(a+)+$", format!("{}!", "a".repeat(18))),
            (r"(?:a|b)*[!?]", "ab".repeat(300)),
            (r"(?<=\bv|\bversion )\d+", "version 1 and v3 ".repeat(100)),
            (r"(?i)(a+)\1[!?]", "a".repeat(200)),
            (r"[\p{Latin}\p{Greek}\p{Cyrillic}]+[!?]", "ā".repeat(128)),
        ] {
            assert_eq!(verdict(&EngineProbe, pattern, &text), Ok(()), "{pattern}");
        }
    }

    /// The timeout of fuzz campaign 4: a backreference item that holds a comment, which the
    /// meter read again at each callout. The case passes the oracle.
    #[test]
    fn the_backreference_comment_seed_passes() {
        let path = format!(
            "{}/seeds/term_pattern_work/backreference-comment",
            env!("CARGO_MANIFEST_DIR")
        );
        let data = std::fs::read(&path).expect("the seed");
        let (pattern, text) = parse(&data).expect("a case");
        assert!(pattern.contains(r"\1?(?#"), "{pattern}");
        assert_eq!(verdict(&EngineProbe, pattern, &text), Ok(()));
    }

    /// Only a search slower per unit than every one before it is reported; a failed search has
    /// no units to divide by.
    #[test]
    fn the_slowest_search_is_reported_by_its_time_per_unit() {
        let slowest = SlowestSearch::new();
        let done = |units, nanos| Searched::Done { units, nanos };
        let line = slowest.note("a+", "aaa", done(10, 50)).expect("the first");
        assert!(line.contains("5 ns a unit"), "{line}");
        assert!(line.contains("pattern of 2 bytes on 3 bytes"), "{line}");
        assert_eq!(
            slowest.note("a+", "aaa", done(100, 500)),
            None,
            "not slower"
        );
        assert_eq!(slowest.note("a+", "aaa", Searched::Failed), None);
        let spent = Searched::Spent {
            units: 4,
            nanos: 4_000,
        };
        let line = slowest.note("(a+)+", "aaa", spent).expect("slower");
        assert!(line.contains("1000 ns a unit"), "{line}");
        assert!(
            slowest.note("a", "a", done(0, 2_000)).is_some(),
            "zero units count as one"
        );
    }

    #[test]
    fn the_step_limit_is_twice_the_units_and_the_slack_within_u32() {
        assert_eq!(step_limit(0), 64);
        assert_eq!(step_limit(1_000), 2_064);
        assert_eq!(step_limit(u64::MAX), u32::MAX);
    }
}
