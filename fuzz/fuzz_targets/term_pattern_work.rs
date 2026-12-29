//! A terms pattern's search work must stay within the work units its meter counts: no shape
//! may pass the meter (`slopvac_pcre2::MeteredRegex`) and still do much more work.
//!
//! A case is the pattern, a NUL byte, the unit of the text, a NUL byte and one byte that says
//! how many times the unit repeats, 1 to 256. The text is the unit repeated in one
//! paragraph after a key that `history-internal-reference` flags, so the pattern searches the
//! whole paragraph.
//! The case lints the text with the pattern under a work budget of 2^22 units, and once without
//! a pattern. The time the pattern adds must stay under 200 ns per unit of that budget, plus
//! 50 ms. The fastest shapes cost 0.5 ns a unit and the slowest measured 12 ns, so only work that
//! the meter does not count can pass the bound: a scan inside one item, or a retry across start
//! positions. Wall time is the oracle on purpose, as it is the work the meter stands for.

#![no_main]

use std::time::Instant;

use libfuzzer_sys::fuzz_target;
use slopvac_engine::{EngineError, Input, Mode};
use slopvac_fuzz::document::{assert_not_a_bug, core_engine};
use slopvac_terms::TermPattern;

/// The work budget of each case: about 4.2 million units.
const WORK_LIMIT: u64 = 1 << 22;
/// The time a unit may take before the case fails: 17 times the slowest shape measured.
const NS_PER_UNIT: u128 = 200;
/// Time the case may take on top of the units, for the engine around the search.
const SLACK_NS: u128 = 50_000_000;

/// The parts of a case, or `None` for input that is not one.
fn parse(data: &[u8]) -> Option<(&str, String)> {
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

/// The nanoseconds that linting `text` takes, with `pattern` as the one terms pattern or with
/// none, or `None` when the engine refuses the pattern.
fn lint_ns(pattern: Option<&str>, text: &str) -> Option<u128> {
    let engine = core_engine(Mode::Prose);
    let engine = match pattern {
        Some(source) => engine
            .with_term_patterns(
                "terms.toml",
                &[TermPattern {
                    pattern: source.to_owned(),
                    description: None,
                }],
            )
            .ok()?
            .with_term_pattern_work_budget(WORK_LIMIT),
        None => engine,
    };
    let input = Input::markdown("fuzz.md", text);
    let start = Instant::now();
    let linted = engine.lint(&input);
    let elapsed = start.elapsed().as_nanos();
    match linted {
        Ok(_)
        | Err(
            EngineError::TermPatternWorkBudget { .. }
            | EngineError::TermPatternMatch { .. }
            | EngineError::TermPatternBudget { .. },
        ) => {}
        Err(err) => assert_not_a_bug(&err),
    }
    Some(elapsed)
}

fuzz_target!(|data: &[u8]| {
    let Some((pattern, text)) = parse(data) else {
        return;
    };
    let Some(with) = lint_ns(Some(pattern), &text) else {
        return;
    };
    let without = lint_ns(None, &text).unwrap_or(0);
    let added = with.saturating_sub(without);
    let bound = u128::from(WORK_LIMIT) * NS_PER_UNIT + SLACK_NS;
    assert!(
        added <= bound,
        "pattern {pattern:?} on {} bytes took {added} ns over its lint, past {bound} ns",
        text.len()
    );
});
