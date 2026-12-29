//! A terms pattern's search must do no more backtracking steps than the work units its meter
//! counts allow (`slopvac_pcre2::MeteredRegex`): the deterministic oracle of
//! [`slopvac_fuzz::term_work`], which compares two counts of one search and reads no time.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::term_work::{EngineProbe, WORK_LIMIT, WorkProbe, parse, verdict};

fuzz_target!(|data: &[u8]| {
    let Some((pattern, text)) = parse(data) else {
        return;
    };
    // The pattern as written, on the JIT where it can: for a panic or an engine bug.
    let _ = EngineProbe.metered(pattern, &text, WORK_LIMIT);
    if let Err(failed) = verdict(&EngineProbe, pattern, &text) {
        panic!("{failed}");
    }
});
