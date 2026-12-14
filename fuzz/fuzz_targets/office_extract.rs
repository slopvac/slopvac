//! An Office or `OpenDocument` container, or one XML part, must be read or refused with a
//! contract error, never panic, and hold the limits of `docs/contract/threat-model.md`
//! section 5.6.
//!
//! The first byte picks a format of `slopvac_extract::BinaryFormat::ALL`, modulo its length.
//! The second byte, modulo 3, picks the mode, and the rest of the input is the payload:
//!
//! - 0: the payload is the container. It goes to `slopvac_office::extract_with` as it is.
//! - 1: the payload is `name NUL data NUL name NUL data ...`. The target stores each pair in a
//!   ZIP container with correct checksums and extracts that, so that a mutation reaches the
//!   XML readers behind the CRC check of the `zip` crate.
//! - 2: the payload is one XML part for `slopvac_office::parse_xml`.
//!
//! The limits are the literals of `slopvac_fuzz::office`. The target stops at once when the
//! crate's default limits differ from them. A container reply must pass `validate` for the
//! final container bytes, a refusal must name a listed budget with its listed limit, and a
//! format that the crate does not read must be declined as `unknown-format`.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_extract::{BinaryFormat, Extractor, Failure, Reply, validate};
use slopvac_fuzz::office::{
    LIMITS, READ_FORMATS, budget_of, default_limits_match, is_listed_budget, is_unknown_format,
    is_xml_refusal,
};
use slopvac_fuzz::pins;
use slopvac_fuzz::zipwrite::{split_entries, stored_zip};
use slopvac_office::{extract_with, parse_xml};

fuzz_target!(|data: &[u8]| {
    pins::office();
    assert!(
        default_limits_match(),
        "the default limits are not the contract values"
    );
    let [format, mode, payload @ ..] = data else {
        return;
    };
    let format = BinaryFormat::ALL[usize::from(*format) % BinaryFormat::ALL.len()];
    match mode % 3 {
        0 => container(format, payload),
        1 => container(format, &stored_zip(&split_entries(payload))),
        _ => xml(payload),
    }
});

/// The checks run on `bytes`, the final container that the extractor sees.
fn container(format: BinaryFormat, bytes: &[u8]) {
    let reply = extract_with(format, bytes, &LIMITS);
    assert_eq!(
        is_unknown_format(&reply),
        !READ_FORMATS.contains(&format),
        "{format:?}"
    );
    if let Reply::Failed(failure) = &reply {
        if let Some((name, limit)) = budget_of(failure) {
            assert!(is_listed_budget(&name, limit), "{name} {limit}");
        }
        // A budget of the extractor is never the deadline: the target sets none.
        assert!(
            !matches!(failure, Failure::Budget { budget, .. } if budget.as_str() == "deadline")
        );
    }
    let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if let Err(error) = validate(length, reply.clone(), Extractor::BuiltIn) {
        panic!(
            "the extractor's own reply is invalid ({}): {reply:?}",
            error.code()
        );
    }
}

fn xml(bytes: &[u8]) {
    if let Err(error) = parse_xml(bytes, &LIMITS) {
        assert!(is_xml_refusal(&error), "{error:?}");
    }
}
