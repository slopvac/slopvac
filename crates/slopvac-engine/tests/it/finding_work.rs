//! Mapping the findings of one long line to source and to columns does work in proportion to
//! the line.
//!
//! The tests count the units of projection scanned to map each match to source, and the bytes
//! counted for columns, rather than timing the lint, so a loaded runner cannot make them fail
//! (slopvac-8l4.23.229). Nextest runs each test in its own process, so no other lint adds to
//! the counters.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use common::{engine, tokens};
use serde_json::json;
use slopvac_engine::Input;
use slopvac_model::column_bytes_counted;
use slopvac_parse::scan_work;

/// Units of work per finding that the mapping may do. A lookup of its span and one of the
/// source ranges it covers each look at the tokens of the match, one here: 500 findings cost
/// 1,004 units. A walk from the block start cost about 7,000 units per finding at that size.
const WORK_PER_FINDING: usize = 8;

#[test]
fn mapping_the_findings_of_one_long_line_costs_a_bounded_amount_of_work_each() {
    let engine = engine(&[tokens("pin", "pin", &json!({}))]);
    for copies in [250, 500] {
        let source = format!("{}\n", "pin it ".repeat(copies));
        let before = scan_work();
        let doc = engine.lint(&Input::markdown("a.md", &source)).unwrap();
        let work = scan_work() - before;
        assert_eq!(doc.findings.len(), copies);
        let limit = WORK_PER_FINDING * copies;
        assert!(
            work <= limit,
            "{copies} findings: {work} units of work, limit {limit}"
        );
    }
}

/// Bytes of the line the column lookups may count per finding. Each lookup counts from the
/// checkpoint before its offset, at most 1,024 bytes back: 2,000 findings counted 2,013,120
/// bytes. Counted from the line start, they counted 27,992,000.
const COLUMN_BYTES_PER_FINDING: usize = 2 * 1_024;

/// The columns of the findings of one long line are counted from a checkpoint near each
/// finding, not from the line start, so a long line of findings costs work in proportion to
/// its length (slopvac-8l4.23.229).
#[test]
fn the_columns_of_the_findings_of_one_long_line_cost_a_bounded_amount_of_work_each() {
    let engine = engine(&[tokens("pin", "pin", &json!({}))]);
    let copies = 1_000;
    let source = format!("{}\n", "pin it ".repeat(copies));
    let before = column_bytes_counted();
    let doc = engine.lint(&Input::markdown("a.md", &source)).unwrap();
    let counted = column_bytes_counted() - before;
    assert_eq!(doc.findings.len(), copies);
    let limit = COLUMN_BYTES_PER_FINDING * copies;
    assert!(
        counted <= limit,
        "{copies} findings: {counted} bytes counted, limit {limit}"
    );
}
