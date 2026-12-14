//! `slopvac_extract::validate` must give a verdict on any reply, never panic, and agree with
//! the rules of `docs/contract/plugin-protocol.md` sections 5.5.3 to 5.5.5.
//!
//! The input is the text form of `slopvac_fuzz::reply`: a header line, then one line for each
//! segment or skipped entry. No input is dropped: a malformed header or record becomes a
//! field value that the reply carries, so `validate` sees it. The target compares `validate`
//! with `reply::expected`, which restates the budgets and the field rules with their literal
//! values. A reply the oracle accepts must give `Ok` with the outcome that was sent (a read
//! document with the same segments in the same order, or the same failure), and a reply it
//! refuses must give exactly its code: `extract-budget` with the budget name and limit that
//! the oracle names, `extract-output-invalid` or `plugin-output-invalid` for any other
//! broken rule. The shipped budget constants are checked against their literals once, on the
//! first input.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::pins;
use slopvac_fuzz::reply::judge;

fuzz_target!(|text: &str| {
    pins::extract_budgets();
    if let Err(message) = judge(text) {
        panic!("{message}");
    }
});
