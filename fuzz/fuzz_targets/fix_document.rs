//! A safe fix of the core rules' findings must be idempotent and stay inside its findings.
//!
//! The target lints the text, fixes it with `fix_document`, then lints and fixes the fixed
//! text again. It asserts:
//!
//! - no panic, and every finding's byte range lies inside the text it was found in;
//! - containment: every edit of a fix lies inside the byte range of the finding it fixes;
//! - idempotence: the second fix leaves the fixed text as it is.
//!
//! The input is the same as for `lint_document`: a form byte, then the document.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::cases::fix_document_case;
use slopvac_fuzz::document::Case;

fuzz_target!(init: slopvac_fuzz::known_panics::install(), |case: Case<'_>| {
    fix_document_case(&case);
});
