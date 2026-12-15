//! A 2.x config and a document with 2.x `slopvac-allow` directives must migrate or be refused
//! with a typed error, never panic.
//!
//! The first byte picks the entry point (`slopvac_fuzz::migrate::Mode`): `migrate_config`
//! with and without `preserve_behavior`, or `rewrite_directives` with the bundled rename
//! table or an empty one. The rest is the text. A migrated config must read as 3.0 on a
//! second run, a rewrite must keep the line count of its document, and an empty rename table
//! must leave the document as it is.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::migrate::{Mode, body, run};
use slopvac_fuzz::pins;

fuzz_target!(init: slopvac_fuzz::known_panics::install(), |data: &[u8]| {
    pins::migrate_nesting();
    let Some((first, rest)) = data.split_first() else {
        return;
    };
    run(Mode::from_byte(*first), body(rest));
});
