//! `Lockfile::parse` must return a lock or an error on any text, never panic, and hold its
//! 1 MiB cap.
//!
//! The first byte picks a fill (`slopvac_fuzz::cap::Pad`), then the rest is the lock text. The
//! cap is a literal of `slopvac_fuzz::contract`, not the constant of the parser. A text over it
//! must give exactly the `larger than 1048576 bytes` error. A text at or under it must not give
//! that error, and a text that parses without the fill must parse to the same lock with it.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::cap::Pad;
use slopvac_fuzz::contract::{LOCK_MAX_BYTES, lock_too_large};
use slopvac_plugins::lock::Lockfile;

fuzz_target!(|data: &[u8]| {
    slopvac_fuzz::contract::check_pins();
    let Some((&first, rest)) = data.split_first() else {
        return;
    };
    let mut buf = rest.to_vec();
    // Spaces are TOML whitespace, so the fill never changes what the text means. The cap is
    // the 1 MiB of `docs/contract/policies.md:224`, pinned in `slopvac_fuzz::contract`.
    Pad::from_byte(first).apply(&mut buf, LOCK_MAX_BYTES, b' ');
    let Ok(text) = std::str::from_utf8(&buf) else {
        return;
    };
    let result = Lockfile::parse(text);
    if text.len() > LOCK_MAX_BYTES {
        // The one refusal for a text over the cap: a whole-file error that names the cap.
        assert_eq!(
            result,
            Err(lock_too_large()),
            "a text over the cap is refused for its size"
        );
        return;
    }
    // A text that parsed before the fill still parses after it, to the same lock, up to and
    // including the cap.
    if let Ok(plain) = std::str::from_utf8(rest)
        && plain.len() != text.len()
        && let Ok(lock) = Lockfile::parse(plain)
    {
        assert_eq!(result.as_ref(), Ok(&lock), "the fill changed a valid lock");
    }
    match result {
        // `lock/model.rs:457`: the model is canonical, so its text parses back to it.
        Ok(lock) => assert_eq!(Lockfile::parse(&lock.to_toml()), Ok(lock)),
        Err(err) => assert_ne!(
            err,
            lock_too_large(),
            "a lock within the cap is not too large"
        ),
    }
});
