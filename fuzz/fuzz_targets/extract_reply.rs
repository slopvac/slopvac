//! `slopvac_extract::validate` must give a verdict on any reply, never panic, and agree with
//! the rules of `docs/contract/plugin-protocol.md` sections 5.5.3 to 5.5.5.
//!
//! The input is the text form of `slopvac_fuzz::reply`: a header line, then one line for each
//! segment or skipped entry. The target compares `validate` with `reply::expected`, which
//! restates the budgets and the field rules with their literal values. A reply the oracle
//! accepts must give `Ok` with the same segments in the same order, and a reply it refuses
//! must give exactly its code: `extract-budget` over a budget, `extract-output-invalid` or
//! `plugin-output-invalid` for any other broken rule.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_extract::{Outcome, Reply, validate};
use slopvac_fuzz::reply::{decode, expected};

fuzz_target!(|text: &str| {
    let Some(decoded) = decode(text) else {
        return;
    };
    let result = validate(
        decoded.byte_length,
        decoded.reply.clone(),
        decoded.extractor,
    );
    match (expected(&decoded), result) {
        (Ok(()), Ok(outcome)) => {
            let (Reply::Read(sent), Outcome::Read(valid)) = (&decoded.reply, &outcome) else {
                return;
            };
            assert_eq!(valid.segments().len(), sent.segments.len());
            assert_eq!(valid.unsupported(), sent.unsupported.as_slice());
            // `plugin-protocol.md:269`: the segments are numbered s1 to sN in reading order.
            for (n, (got, was)) in valid.segments().iter().zip(&sent.segments).enumerate() {
                assert_eq!(got.id().as_str(), format!("s{}", n + 1));
                assert_eq!(
                    (got.part(), got.locator(), got.text()),
                    (&*was.part, &*was.locator, &*was.text)
                );
            }
        }
        (Err(code), Err(error)) => assert_eq!(error.code(), code, "{error}"),
        (want, got) => panic!("oracle {want:?}, validate {got:?}"),
    }
});
