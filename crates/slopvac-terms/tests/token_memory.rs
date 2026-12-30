//! The token check of the term matcher allocates for the token it reads, not for the text.
//!
//! A counting global allocator measures the bytes allocated while the matcher runs over a
//! few MiB of one whitespace-free token, as in a minified bundle inside a fenced block. An
//! array per byte of text, at tens of bytes a byte, shows at once. This binary holds one
//! test, so no sibling test perturbs the count.
use std::alloc::System;

use cap::Cap;
use slopvac_terms::{TermEntry, TermSet};

#[global_allocator]
static ALLOCATOR: Cap<System> = Cap::new(System, usize::MAX);

/// Bytes of text. Large enough that a per-byte array dwarfs the budget, small enough for CI.
const TEXT: usize = 4 << 20;

fn term(t: &str) -> TermEntry {
    TermEntry {
        term: t.to_owned(),
        variants: Vec::new(),
        kind: None,
        ignore_case: false,
        case_sensitive: false,
    }
}

/// Bytes allocated by `run`.
fn allocated(run: impl FnOnce()) -> usize {
    let before = ALLOCATOR.total_allocated();
    run();
    ALLOCATOR.total_allocated() - before
}

#[test]
fn nightly_the_token_check_allocates_for_the_token_and_not_per_byte_of_text() {
    let set = TermSet::new([term("GUID")]);
    let with_none = "x".repeat(TEXT);
    let mut with_few = with_none.clone();
    // Each match sits between commas, so it passes the boundary checks and `Token::scan`
    // reads the long token. A match that touched a letter would never reach the token check.
    let spots = [(0, "GUID,"), (TEXT / 2, ",GUID,"), (TEXT - 5, ",GUID")];
    for (at, piece) in spots {
        with_few.replace_range(at..at + piece.len(), piece);
    }
    // The matcher lowercases a copy of the text, its own O(text) cost, one byte a byte. The
    // token facts may add a constant, so twice the text is the ceiling.
    let ceiling = 2 * TEXT;

    let none_check = allocated(|| assert_eq!(set.check_casing(&with_none, &[]).len(), 0));
    let none_spans = allocated(|| assert_eq!(set.exempt_spans(&with_none).len(), 0));
    let few_check = allocated(|| assert_eq!(set.check_casing(&with_few, &[]).len(), 0));
    let few_spans = allocated(|| assert_eq!(set.exempt_spans(&with_few).len(), 3));

    for (what, bytes) in [
        ("check_casing, no match", none_check),
        ("exempt_spans, no match", none_spans),
        ("check_casing, three matches", few_check),
        ("exempt_spans, three matches", few_spans),
    ] {
        assert!(bytes <= ceiling, "{what}: {bytes} bytes for {TEXT} of text");
    }
}
