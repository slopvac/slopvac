//! Benchmark for the claim comparison of `slopvac review`, `slopvac_agents::claims::compare`.
//!
//! Run it with `cargo bench -p slopvac-agents --bench claims`. `CodSpeed` runs it in simulation
//! mode (`.github/workflows/codspeed.yml`) with `--features codspeed`, which swaps divan for its
//! compat crate, and reports; no benchmark asserts a time.
//!
//! The comparison aligns every sentence of the original with every sentence of the revision, so
//! its cost grows with the square of the sentence count. The benchmarks use repeated sentences,
//! the worst case for the alignment. `repeated_sentences` compares a text with an identical
//! copy: it takes the identity fast path (`Matching::identity`), with no pair scoring.
//! `near_repeated_sentences` compares a text with a copy that changes one term in each
//! sentence (the pair of `tests/claims.rs`, "a terminology edit across repeated requirements"):
//! it is the dense alignment case. The sizes stay within the comparison's work budget. Both
//! texts are built before the timer starts.
#![allow(clippy::expect_used, reason = "bench code: a panic is a failed run")]

// The `codspeed` feature swaps the benchmark harness for CodSpeed's compat crate. Outside CodSpeed
// simulation the macros of both crates expand to `::divan`, so the compat crate takes that name
// here, in place of the plain dev-dependency.
#[cfg(feature = "codspeed")]
extern crate codspeed_divan_compat as divan;
use divan::{Bencher, black_box};
use slopvac_agents::claims::compare;

/// Sentences on each side of a comparison.
const SIZES: [usize; 3] = [50, 200, 500];

fn main() {
    divan::main();
}

/// A text of `n` copies of `sentence`, which ends with a space.
fn repeated(sentence: &str, n: usize) -> String {
    sentence.repeat(n)
}

fn run(bencher: Bencher<'_, '_>, original: &str, revised: &str) {
    bencher.bench_local(|| {
        compare(black_box(original), black_box(revised)).expect("within the work budget")
    });
}

/// The original and an identical revision.
#[divan::bench(args = SIZES, sample_count = 10)]
fn repeated_sentences(bencher: Bencher<'_, '_>, n: usize) {
    let text = repeated("The service logs the event. ", n);
    run(bencher, &text, &text);
}

/// The original and a revision that changes one word in every sentence.
#[divan::bench(args = SIZES, sample_count = 10)]
fn near_repeated_sentences(bencher: Bencher<'_, '_>, n: usize) {
    let original = repeated("The service logs the event. ", n);
    let revised = repeated("The service records the event. ", n);
    run(bencher, &original, &revised);
}

/// Bytes of blank lines after the revision's one sentence.
#[expect(
    clippy::unreadable_literal,
    reason = "CodSpeed names a case by its value, and tests/test_codspeed_plan.py reads the literal"
)]
const BLANK_SIZES: [usize; 2] = [1048576, 4194304];

/// A dropped sentence against a revision that is mostly blank lines (bead slopvac-8l4.11.39):
/// the revision is tokenized in whole, which cost 276 ns for each byte on the PCRE2
/// interpreter.
#[divan::bench(args = BLANK_SIZES, sample_count = 3)]
fn dropped_sentence_against_blank_lines(bencher: Bencher<'_, '_>, bytes: usize) {
    let original = "The service logs the event.\n\nThe cache holds the entry.\n";
    let revised = format!("The service logs the event.{}", "\n".repeat(bytes));
    run(bencher, original, &revised);
}
