//! The fragments of a multi-line `PlantUML` block, read through the public `extract`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a failed test"
)]

use std::ops::Range;

use rstest::rstest;
use slopvac_diagrams::{Format, extract};

/// The span, converted text and logical name of each fragment of `src`.
fn blocks_of(src: &str) -> Vec<(Range<usize>, Option<String>, String)> {
    extract(Format::PlantUml, src, 0)
        .fragments
        .into_iter()
        .map(|f| (f.span, f.text, f.logical))
        .collect()
}

/// The range of `part` in `src`, which holds it once.
fn at(src: &str, part: &str) -> Range<usize> {
    let start = src.find(part).expect("the test source holds the part");
    start..start + part.len()
}

// A block over several lines is one fragment from the first kept byte to the last. The
// indent and terminators between its lines are not label text, so it carries its trimmed
// lines joined by newlines. A block of one line keeps its exact span and no text.
#[rstest]
#[case::note(
    "@startuml\nparticipant A\nnote over A\n  keys rotate\n  every night\nend note\n@enduml\n",
    "plantuml.sequence/note[note]"
)]
#[case::legend(
    "@startuml\nA -> B\nlegend\n  keys rotate\n  every night\nendlegend\n@enduml\n",
    "plantuml.sequence/text[legend]"
)]
#[case::title(
    "@startuml\nA -> B\ntitle\n  keys rotate\n  every night\nend title\n@enduml\n",
    "plantuml.sequence/title[title]"
)]
#[case::footer(
    "@startuml\nA -> B\nfooter\n  keys rotate\n  every night\nend footer\n@enduml\n",
    "plantuml.sequence/title[title]"
)]
#[case::action(
    "@startuml\nstart\n:keys rotate\n  every night;\nstop\n@enduml\n",
    "plantuml.activity/node[action]"
)]
#[case::unterminated_note(
    "@startuml\nparticipant A\nnote over A\n  keys rotate\n\n  every night\n@enduml\n",
    "plantuml.sequence/note[note]"
)]
fn a_block_over_several_lines_is_one_fragment(#[case] src: &str, #[case] logical: &str) {
    let span = at(src, "keys").start..at(src, "night").end;
    assert_eq!(
        blocks_of(src),
        [(
            span,
            Some("keys rotate\nevery night".to_owned()),
            logical.to_owned()
        )]
    );
}

#[test]
fn a_block_of_one_line_keeps_its_exact_span() {
    let src = "@startuml\nparticipant A\nnote over A\n  keys rotate\nend note\n@enduml\n";
    assert_eq!(
        blocks_of(src),
        [(
            at(src, "keys rotate"),
            None,
            "plantuml.sequence/note[note]".to_owned()
        )]
    );
}
