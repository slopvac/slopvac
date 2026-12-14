//! A word list from another tool, and a blocklist file, must import or be refused with a
//! typed error, never panic, and hold the 1 MiB cap of a terms file.
//!
//! The first two bytes pick the entry point and its format (`slopvac_fuzz::terms::Mode`).
//! The rest is the file text. The target calls `import::parse` for Vale, cspell and codespell
//! lists, `Blocklist::parse` for TOML, JSON and YAML, and `Blocklist::load_labeled` on a
//! scratch file that it fills with spaces to the cap or one byte over it. A file over the cap
//! must give `terms-file-too-large` with the 1,048,576-byte cap, and a file at the cap must
//! be read. The caps and the invariants are the literals of `slopvac_fuzz::terms`.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::pins;
use slopvac_fuzz::terms::{Mode, case_dir, check_blocklist, check_import, check_load};
use slopvac_fuzz::text::prefix;

fuzz_target!(|data: &[u8]| {
    pins::terms_file_cap();
    let [first, second, rest @ ..] = data else {
        return;
    };
    // The longest valid UTF-8 prefix of the rest is the file text.
    let text = prefix(rest);
    match Mode::from_bytes(*first, *second) {
        Mode::Load(fill) => {
            // One directory for this input, removed when the guard drops at the end of the case.
            let dir = case_dir();
            check_load(dir.path(), "toml", fill, text);
        }
        Mode::Blocklist(format) => check_blocklist(format, text),
        Mode::Import(source, path) => check_import(source, path, text),
    }
});
