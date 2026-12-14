//! `trust::parse_store` must return a snapshot or an error on any bytes, never panic, and hold
//! its 8 MiB cap.
//!
//! The first byte picks a fill (`slopvac_fuzz::cap::Pad`), then the rest is the store file.

#![no_main]

use std::path::Path;

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::cap::Pad;
use slopvac_plugins::trust::parse_store;

/// `MAX_STORE_BYTES` in `crates/slopvac-plugins/src/trust.rs:72`, which is private; the contract
/// pins the 8 MiB at `docs/contract/policies.md:583` (`plugins-store-failed`). The first
/// input checks it against the public `MAX_STORE_FILE_BYTES`, so a changed cap fails the run.
const MAX_STORE_BYTES: usize = 8 << 20;

/// The text of the refusal of a store one byte over the cap (`trust.rs:622`).
fn over_cap() -> &'static str {
    static MSG: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    MSG.get_or_init(|| {
        let raw = vec![b' '; MAX_STORE_BYTES + 1];
        parse_store(&raw, Path::new("trust.json"))
            .expect_err("a store over the cap is refused")
            .to_string()
    })
}

fuzz_target!(|data: &[u8]| {
    static PIN: std::sync::Once = std::sync::Once::new();
    PIN.call_once(|| {
        assert_eq!(
            MAX_STORE_BYTES as u64,
            slopvac_plugins::trust::MAX_STORE_FILE_BYTES,
            "the shipped trust store cap drifted from the 8 MiB contract"
        );
    });
    let Some((&first, rest)) = data.split_first() else {
        return;
    };
    let mut buf = rest.to_vec();
    // Spaces are JSON whitespace.
    Pad::from_byte(first).apply(&mut buf, MAX_STORE_BYTES, b' ');
    let result = parse_store(&buf, Path::new("trust.json"));
    if buf.len() > MAX_STORE_BYTES {
        let err = result.expect_err("a store over 8 MiB is refused");
        assert_eq!(err.to_string(), over_cap());
    } else if let Err(err) = result {
        assert_ne!(
            err.to_string(),
            over_cap(),
            "a store within the cap is not too large"
        );
    }
});
