//! The core rules must lint any text in any form without a panic, and every finding's byte
//! range must lie inside the text.
//!
//! The first byte picks the form (`slopvac_fuzz::document::Form::from_byte`): Markdown, MDX,
//! HTML, plain text, or the comments of a source file in one language. The rest is the
//! document.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::cases::lint_document;
use slopvac_fuzz::document::Case;

fuzz_target!(init: slopvac_fuzz::known_panics::install(), |case: Case<'_>| {
    lint_document(&case);
});
