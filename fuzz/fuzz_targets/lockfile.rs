//! `Lockfile::parse` must return a lock or an error on any text, never panic, and hold its
//! 1 MiB cap.
//!
//! The first byte picks a fill (`slopvac_fuzz::cap::Pad`), then the rest is the lock text.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::cap::Pad;
use slopvac_plugins::lock::{LockError, Lockfile, MAX_LOCK_BYTES};

/// What `Lockfile::parse` says to a text one byte over the cap
/// (`crates/slopvac-plugins/src/lock/parse.rs:59`).
fn over_cap() -> &'static LockError {
    static ERR: std::sync::OnceLock<LockError> = std::sync::OnceLock::new();
    ERR.get_or_init(|| {
        let text = " ".repeat(MAX_LOCK_BYTES + 1);
        Lockfile::parse(&text).expect_err("a text over the cap is refused")
    })
}

fuzz_target!(|data: &[u8]| {
    let Some((&first, rest)) = data.split_first() else {
        return;
    };
    let mut buf = rest.to_vec();
    // Spaces are TOML whitespace, so the fill never changes what the text means.
    Pad::from_byte(first).apply(&mut buf, MAX_LOCK_BYTES, b' ');
    let Ok(text) = std::str::from_utf8(&buf) else {
        return;
    };
    let result = Lockfile::parse(text);
    if text.len() > MAX_LOCK_BYTES {
        let err = result.expect_err("a lock over 1 MiB is refused");
        if text.len() == MAX_LOCK_BYTES + 1 {
            assert_eq!(&err, over_cap(), "the cap error is the same for every text");
        }
        return;
    }
    match result {
        // `lock/model.rs:457`: the model is canonical, so its text parses back to it.
        Ok(lock) => assert_eq!(Lockfile::parse(&lock.to_toml()), Ok(lock)),
        Err(err) => assert_ne!(&err, over_cap(), "a lock within the cap is not too large"),
    }
});
