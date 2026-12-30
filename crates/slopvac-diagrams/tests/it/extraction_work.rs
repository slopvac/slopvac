//! The work the `PlantUML` and Mermaid extractors do once the fragment cap is reached, read
//! through the `test-counters` work counter after a call to the public `extract`. An
//! extraction that stops at the cap does the same work however much source follows it, so a
//! source with a long tail past the cap costs what the source cut at the cap costs.
#![cfg(feature = "test-counters")]
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fmt::Write as _;

use slopvac_diagrams::{ExtractionWork, Format, MAX_FRAGMENTS, extract, take_extraction_work};

/// The work of one extraction of `src` through the public `extract`.
fn work(format: Format, src: &str) -> ExtractionWork {
    let _ = take_extraction_work();
    let _ = extract(format, src, 0);
    let work = take_extraction_work();
    // A counter that stops recording reads zero on both sides of every comparison below, so
    // each measured extraction must show some work.
    assert_ne!(
        work,
        ExtractionWork::default(),
        "{format:?} extraction recorded no work"
    );
    work
}

/// Each channel that an extractor counts records work for an ordinary source, so a channel
/// that stops recording fails here rather than passing every comparison with zeros. `PlantUML`
/// counts only steps; Mermaid counts steps and searched bytes.
#[test]
fn an_ordinary_source_records_work_in_every_counted_channel() {
    let plantuml = work(Format::PlantUml, "@startuml\nA -> B : m\n@enduml\n");
    assert!(plantuml.steps > 0, "PlantUML recorded no steps");
    let mermaid = work(Format::Mermaid, "flowchart TD\n  A[x] --> B[y]\n");
    assert!(mermaid.steps > 0, "Mermaid recorded no steps");
    assert!(mermaid.searched > 0, "Mermaid recorded no searched bytes");
}

/// A `PlantUML` source of `n` message lines.
fn plantuml_doc(n: usize) -> String {
    format!("@startuml\n{}@enduml\n", "A -> B : m\n".repeat(n))
}

#[test]
fn heavy_plantuml_reading_stops_at_the_fragment_cap_instead_of_scanning_the_tail() {
    let head = plantuml_doc(MAX_FRAGMENTS + 1);
    let full = plantuml_doc(MAX_FRAGMENTS + 1 + 50_000);
    assert_eq!(work(Format::PlantUml, &full), work(Format::PlantUml, &head));
}

#[test]
fn nightly_plantuml_blocks_after_the_fragment_cap_are_not_detected() {
    let full = "A -> B : m\n".repeat(MAX_FRAGMENTS + 1);
    let doc = |extra: usize| {
        format!(
            "@startuml\n{full}@enduml\n{}",
            "@startuml\nA -> B : x\n@enduml\n".repeat(extra)
        )
    };
    assert_eq!(
        work(Format::PlantUml, &doc(50)),
        work(Format::PlantUml, &doc(1))
    );
}

#[test]
fn plantuml_parenthesised_labels_on_one_line_stop_at_the_fragment_cap() {
    let doc = |n: usize| format!("@startuml\nif {}\n@enduml\n", "(x) ".repeat(n));
    let head = doc(MAX_FRAGMENTS + 1);
    let full = doc(MAX_FRAGMENTS + 1 + 50_000);
    assert_eq!(work(Format::PlantUml, &full), work(Format::PlantUml, &head));
}

#[test]
fn mermaid_reading_stops_at_the_fragment_cap_instead_of_scanning_the_tail() {
    let mut head = String::from("flowchart TD\n");
    for i in 0..=MAX_FRAGMENTS {
        writeln!(head, "  A{i}[L{i}]").unwrap();
    }
    let mut full = head.clone();
    full.push_str(&"  B[tail]\n".repeat(50_000));
    let (full, head) = (work(Format::Mermaid, &full), work(Format::Mermaid, &head));
    assert_eq!(full.steps, head.steps);
    assert_eq!(full, head);
}

#[test]
fn mermaid_a_single_line_of_nodes_stops_at_the_fragment_cap() {
    let head = format!("flowchart TD\n{}", "A[x] ".repeat(MAX_FRAGMENTS + 1));
    let full = format!("{head}{}", "B[y] ".repeat(50_000));
    assert_eq!(work(Format::Mermaid, &full), work(Format::Mermaid, &head));
}

#[test]
fn mermaid_repeated_front_matter_titles_stop_at_the_fragment_cap() {
    let titles = |n: usize| format!("---\n{}---\nflowchart TD\n", "title: t\n".repeat(n));
    let head = titles(MAX_FRAGMENTS + 1);
    let full = titles(MAX_FRAGMENTS + 1 + 50_000);
    assert_eq!(work(Format::Mermaid, &full), work(Format::Mermaid, &head));
}

/// A quoted label that fills the sink ends the line: its closer is not searched for. The
/// unclosed tail is long, so a search that ran on would add its length to the work.
#[test]
fn mermaid_a_quoted_label_that_fills_the_sink_does_not_search_the_rest_of_the_line() {
    let head = format!("flowchart TD\n{}A[\"x\"", "A[\"x\"] ".repeat(MAX_FRAGMENTS));
    let full = format!("{head}{}", "z".repeat(50_000));
    assert_eq!(work(Format::Mermaid, &full), work(Format::Mermaid, &head));
}

/// Once the front-matter titles fill the sink, the header tail is not dispatched.
#[test]
fn mermaid_a_header_tail_is_not_dispatched_after_the_front_matter_fills_the_sink() {
    let src = |tail: &str| {
        format!(
            "---\n{}---\nflowchart TD{tail}\n",
            "title: t\n".repeat(MAX_FRAGMENTS + 1)
        )
    };
    assert_eq!(
        work(Format::Mermaid, &src("; A[x] --> B[y]")),
        work(Format::Mermaid, &src(""))
    );
}

#[test]
fn mermaid_malformed_repeated_openers_examine_a_linear_number_of_bytes() {
    for unit in ["A[ ", "A@{ ", "A-- ", "A[\"", "A-->|", "A[/ ", "A(("] {
        let src = format!("flowchart LR\n{}\n", unit.repeat(5_000));
        let searched = work(Format::Mermaid, &src).searched;
        assert!(
            searched <= 4 * src.len(),
            "{unit:?}: examined {searched} bytes of {}",
            src.len()
        );
    }
}
