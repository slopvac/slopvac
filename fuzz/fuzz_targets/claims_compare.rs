//! `slopvac_agents::claims::compare` must give a report or a typed budget or text error for
//! any two texts, never panic, and report counts that agree with its claims.
//!
//! The input is the original text, a NUL byte, then the revised text. Without a NUL byte the
//! revision is the original, which must give no claim and no dropped sentence. Both texts keep
//! their longest valid UTF-8 prefix. The checks are in `slopvac_fuzz::claims`.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::claims::{check, split};
use slopvac_fuzz::pins;

fuzz_target!(init: slopvac_fuzz::known_panics::install(), |data: &[u8]| {
    pins::claims_work();
    let (original, revised) = split(data);
    check(original, revised);
});
