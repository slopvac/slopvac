//! Counting the words of a label stores none of them.
//!
//! A counting global allocator measures the bytes allocated while `check_labels` runs. A
//! label of short words has far more words than bytes of memory to spare, so an allocation
//! per word shows at once.
//!
//! This measures allocation directly, not through a `test-counters` counter, because the
//! property is the bytes allocated, whatever code allocates them. A counter on `words()` would
//! miss a new `Vec` elsewhere on the path.
//!
//! The `it` binary holds 12 sibling modules, and this counting allocator is global to the
//! process. Nextest runs each test in its own process, so no sibling test changes the count.
//! Run this test under nextest: `cargo test` runs the binary's tests in parallel threads that
//! share its allocator, and an allocation in a sibling test then counts against this one.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::alloc::System;

use cap::Cap;
use slopvac_diagrams::{Format, Fragment, Role, check_labels};

#[global_allocator]
static ALLOCATOR: Cap<System> = Cap::new(System, usize::MAX);

/// The words in the label. Each is one byte, so the label holds twice as many bytes.
const WORDS: usize = 500_000;

/// Bytes the check may allocate. The label is far larger than this, and a vector of its
/// words alone is sixteen bytes a word.
const BUDGET: usize = 64 * 1024;

#[test]
fn counting_the_words_of_a_large_label_allocates_nothing_per_word() {
    // A code token exempts the label after its words are counted, so the check reports
    // nothing and builds no message that holds the text.
    let source = format!("config.yaml {}", "a ".repeat(WORDS));
    let fragment = Fragment {
        span: 0..source.len(),
        text: None,
        role: Role::Node,
        logical: String::new(),
        joined: false,
    };
    let fragments = [fragment];
    let before = ALLOCATOR.total_allocated();
    let hits = check_labels(&source, &fragments, Format::Mermaid);
    let allocated = ALLOCATOR.total_allocated() - before;
    assert_eq!(hits.len(), 0);
    assert!(
        allocated <= BUDGET,
        "{allocated} bytes allocated for {WORDS} words"
    );
}
