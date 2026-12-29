//! Mapping the findings of one long line to source and to columns does work in proportion to
//! the line.
//!
//! The tests count the units of projection scanned to map each match to source, and the bytes
//! counted for columns, rather than timing the lint, so a loaded runner cannot make them fail
//! (slopvac-8l4.23.229). Nextest runs each test in its own process, so no other lint adds to
//! the counters.

use crate::common;

use common::{engine, tokens};
use serde_json::json;
use slopvac_engine::Input;
use slopvac_model::{BomMode, SourceIndex, column_bytes_counted};
use slopvac_parse::{projection_indexes_built, scan_work};

/// Units of work per finding that the mapping may do. The work counts every token that the
/// span lookup, the source-range lookup and the index of the projection look at. Each lookup
/// looks at the few tokens of its match, and the index looks at each token once: 500
/// findings of `pin *it* ` cost 6,000 units, 12 each, and the three findings of each sentence
/// of the paragraph test about 7 each. With the source-range lookup alone walking from the
/// block start, 250 findings of `pin *it* ` cost 65,250 units, 261 each, and the count grows
/// with the line.
const WORK_PER_FINDING: usize = 16;

#[test]
fn mapping_the_findings_of_one_long_line_costs_a_bounded_amount_of_work_each() {
    let engine = engine(&[tokens("pin", "pin", &json!({}))]);
    for copies in [250, 500] {
        // The emphasis cuts the line into tokens, so a walk from the block start looks at
        // more tokens for each later match.
        let source = format!("{}\n", "pin *it* ".repeat(copies));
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

/// The sentences of one paragraph map their matches through one index of the paragraph's
/// projection, shared by every sentence, scope and rule, so the index is built once and not
/// once for each sentence (slopvac-8l4.23.229). An index for each sentence looked at every
/// token of the paragraph for each sentence: work quadratic in the paragraph.
#[test]
fn the_sentences_of_one_paragraph_share_one_index_of_its_projection() {
    let engine = engine(&[
        tokens("pin", "pin", &json!({"scope": "sentence"})),
        tokens("tool", "tool", &json!({"scope": "body-sentence"})),
        tokens("we", "we", &json!({"scope": "paragraph"})),
    ]);
    let copy = "We pin *the* tool. ";
    for copies in [250, 500] {
        let source = format!("{}\n", copy.repeat(copies));
        let (work_before, built_before) = (scan_work(), projection_indexes_built());
        let doc = engine.lint(&Input::markdown("a.md", &source)).unwrap();
        let (work, built) = (
            scan_work() - work_before,
            projection_indexes_built() - built_before,
        );
        let mut found: Vec<(&str, usize, usize)> = doc
            .findings
            .iter()
            .map(|f| {
                let span = f.extent().unwrap().span;
                (f.rule_id().as_str(), span.start(), span.end())
            })
            .collect();
        found.sort_unstable_by_key(|&(id, start, _)| (start, id));
        let expected: Vec<(&str, usize, usize)> = (0..copies)
            .flat_map(|i| {
                let at = i * copy.len();
                [
                    ("core:cat.we", at, at + 2),
                    ("core:cat.pin", at + 3, at + 6),
                    ("core:cat.tool", at + 13, at + 17),
                ]
            })
            .collect();
        assert_eq!(found, expected);
        assert_eq!(
            built, 1,
            "{copies} sentences: {built} indexes of one projection"
        );
        let limit = WORK_PER_FINDING * found.len();
        assert!(
            work <= limit,
            "{copies} sentences: {work} units of work, limit {limit}"
        );
    }
}

/// Bytes of the line the column lookups may count per finding. Each lookup counts from the
/// checkpoint before its offset, at most 1,024 bytes back: 1,000 findings counted 1,002,528
/// bytes. Counted from the line start, 2,000 findings counted 27,992,000.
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

/// The column of an offset on a short line counts that line before the offset once, not the
/// text from the checkpoint before the line, so the findings of many short lines each cost
/// their own line (slopvac-8l4.23.229). Counting from the checkpoint read up to 1,023 bytes of
/// earlier lines for each lookup: 512 findings counted 1,000,960 bytes, where their own lines
/// give 4,608.
#[test]
fn the_columns_of_the_findings_of_short_lines_count_their_own_line_only() {
    let engine = engine(&[tokens("pin", "pin", &json!({}))]);
    let line = "We pin it.\n";
    let copies = 512;
    let source = line.repeat(copies);
    let before = column_bytes_counted();
    let doc = engine.lint(&Input::markdown("a.md", &source)).unwrap();
    let counted = column_bytes_counted() - before;
    let starts: Vec<usize> = doc.findings.iter().map(|f| f.start().column()).collect();
    assert_eq!(starts, vec![4; copies]);
    // Each lookup counts at most the line before its offset: the start and the end of the
    // match, for the finding and its extent.
    let limit = 4 * line.len() * copies;
    assert!(
        counted <= limit,
        "{copies} findings: {counted} bytes counted, limit {limit}"
    );
}

/// A lookup on a short line that a checkpoint falls inside counts the line before the offset,
/// not the text from the checkpoints (slopvac-8l4.23.229). Byte 1,024 is a checkpoint in the
/// line that starts at byte 1,022, and counting from the checkpoints read the 1,022 bytes of
/// earlier lines.
#[test]
fn a_column_on_a_short_line_across_a_checkpoint_counts_that_line_only() {
    let source = format!("{}abc\n", "x\n".repeat(511));
    let index = SourceIndex::new(&source, BomMode::Disk);
    let before = column_bytes_counted();
    let at = index.line_col(1_024).unwrap();
    let counted = column_bytes_counted() - before;
    assert_eq!((at.line(), at.column()), (512, 3));
    assert!(counted <= 2, "{counted} bytes counted, limit 2");
}
