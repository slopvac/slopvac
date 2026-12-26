//! Bounded work: a message with a long unbroken word lays out on a terminal in work linear in
//! its length.
//!
//! A counting global allocator measures the bytes allocated while `pretty` renders. A layout
//! that breaks the word one line at a time and copies the rest of it for each line allocates
//! in proportion to the square of its length. A linear layout allocates a small multiple of
//! the length. The tests run one at a time behind a lock, because the allocator counts every
//! thread.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use std::alloc::System;
use std::sync::{Mutex, PoisonError};

use cap::Cap;
use serde_json::{Value, json};
use slopvac_model::Report;
use slopvac_report::{Format, HumanStyle, NoSources, RenderOptions, render_human};

#[global_allocator]
static ALLOCATOR: Cap<System> = Cap::new(System, usize::MAX);

/// Holds the tests of this binary to one at a time, because the allocator counts every
/// thread.
static SERIAL: Mutex<()> = Mutex::new(());

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../schemas/v3/conformance/lint-report/valid/multi-document.json"
);

/// The bytes of the long word. Its width stays under the 65 535 columns that the table
/// library can count, so the old layout, which split the word itself, runs to the end.
const WORD_BYTES: usize = 32 * 1024;

/// Bytes the render may allocate for each byte of the word. The table allocates a few short
/// strings for each line it lays out, about 40 bytes for each byte of a narrow word on 80
/// columns. The old layout allocated about 700.
const BYTES_PER_WORD_BYTE: usize = 64;

/// A one-document report with one finding whose message is `Replace <word> here.`.
fn report_with_word(word: &str) -> Report {
    let mut base: Value = serde_json::from_str(&std::fs::read_to_string(FIXTURE).unwrap()).unwrap();
    let mut doc = base["documents"][0].clone();
    doc["path"] = json!("a.md");
    doc["findings"] = json!([{
        "rule_id": "core:test.rule", "plugin": "core", "category": "orwell",
        "severity": "warning", "message": format!("Replace {word} here."), "line": 1,
        "column": 1, "contexts": ["prose"], "ai_signal": "none", "matched_text": "x",
    }]);
    doc["total_findings"] = json!(1);
    doc["unchecked"] = json!([]);
    doc["gate"] = json!({"passed": true, "reasons": []});
    base["documents"] = json!([doc]);
    base["notices"] = json!([]);
    serde_json::from_value(base).unwrap()
}

/// `report` in `pretty` on an 80-column terminal.
fn on_a_terminal(report: &Report) -> String {
    on_a_terminal_of(report, 80)
}

/// `report` in `pretty` on a terminal `width` columns wide.
fn on_a_terminal_of(report: &Report, width: u16) -> String {
    let style = HumanStyle::default().with_terminal(true).with_width(width);
    render_human(
        Format::Pretty,
        report,
        &NoSources,
        &RenderOptions::default(),
        style,
    )
    .unwrap()
}

/// `rendered` holds every character of `word`, and each of its lines fits 80 columns.
fn assert_whole_and_inside(rendered: &str, word: &str, unit: char) {
    assert_eq!(
        rendered.matches(unit).count(),
        word.chars().count(),
        "the word is whole"
    );
    for line in rendered.lines() {
        assert!(common::display_width(line) <= 80, "{line:?}");
    }
}

/// A word of [`WORD_BYTES`] bytes, of a narrow or a wide character, renders on an 80-column
/// terminal with an allocation bounded by a multiple of its length.
#[rstest::rstest]
#[case::narrow('q')]
#[case::wide('界')]
fn a_long_word_lays_out_in_linear_work(#[case] unit: char) {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let word = unit.to_string().repeat(WORD_BYTES / unit.len_utf8());
    let report = report_with_word(&word);

    let before = ALLOCATOR.total_allocated();
    let rendered = on_a_terminal(&report);
    let allocated = ALLOCATOR.total_allocated() - before;

    assert!(
        allocated < BYTES_PER_WORD_BYTE * WORD_BYTES,
        "the render allocated {allocated} bytes for a word of {WORD_BYTES} bytes"
    );
    assert_whole_and_inside(&rendered, &word, unit);
}

/// A message wider than the 65 535 columns that the table library counts renders whole on a
/// terminal, inside the width.
#[test]
fn a_message_wider_than_the_table_counts_renders_whole() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let word = "q".repeat(128 * 1024);

    let rendered = on_a_terminal(&report_with_word(&word));

    assert_whole_and_inside(&rendered, &word, 'q');
}

/// A word wider than the 4096-column line cap but narrower than its column stays whole: on a
/// 4200-column terminal the message column holds it, so nothing splits it.
#[test]
fn a_word_wider_than_the_line_cap_stays_whole_in_a_wide_enough_column() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let word = "q".repeat(4097);

    let rendered = on_a_terminal_of(&report_with_word(&word), 4200);

    assert!(rendered.contains(&word), "the word split");
}

/// A word that starts with `::` and holds a long run of zero-width marks lays out in work
/// linear in its length, after another word.
///
/// The guard turns a leading `::` into `\u{3a}:`, which is five columns wider, so the first
/// piece that fits the column as raw text may not fit as a string. The run of marks adds bytes
/// and no columns, so a split that probes the piece length by length works over the whole run
/// for each probe.
#[test]
fn a_word_the_guard_widens_lays_out_in_linear_work() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let mark = '\u{301}';
    let marks = mark.to_string().repeat(WORD_BYTES / mark.len_utf8());
    let word = format!("::{}{marks}{}", "q".repeat(9), "q".repeat(60));
    let report = report_with_word(&format!("first {word}"));

    let before = ALLOCATOR.total_allocated();
    let rendered = on_a_terminal(&report);
    let allocated = ALLOCATOR.total_allocated() - before;

    assert!(
        allocated < BYTES_PER_WORD_BYTE * WORD_BYTES,
        "the render allocated {allocated} bytes for a word of {} bytes",
        word.len()
    );
    assert_eq!(rendered.matches(mark).count(), word.matches(mark).count());
    for line in rendered.lines() {
        assert!(common::display_width(line) <= 80, "{line:?}");
    }
}
