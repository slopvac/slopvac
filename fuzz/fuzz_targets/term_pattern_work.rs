//! A terms pattern's search must do no more backtracking steps than the work units its meter
//! counts allow (`slopvac_pcre2::MeteredRegex`): the deterministic oracle of
//! [`slopvac_fuzz::term_work`], which compares two counts of one search and reads no time.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::term_work::{EngineProbe, SlowestSearch, WORK_LIMIT, WorkProbe, parse, verdict};

/// The slowest search of this process by time per unit, a benchmark that no verdict reads.
static SLOWEST: SlowestSearch = SlowestSearch::new();

fuzz_target!(|data: &[u8]| {
    let Some((pattern, text)) = parse(data) else {
        return;
    };
    // The pattern as written, on the JIT where it can: for a panic or an engine bug.
    if let Some(searched) = EngineProbe.metered(pattern, &text, WORK_LIMIT)
        && let Some(line) = SLOWEST.note(pattern, &text, searched)
    {
        eprintln!("{line}");
    }
    if let Err(failed) = verdict(&EngineProbe, pattern, &text) {
        panic!("{failed}");
    }
});
