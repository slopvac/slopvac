//! Which extracted fragments mark a gathered multi-line block as `joined`.

use rstest::rstest;
use slopvac_diagrams::{Format, extract};

/// The logical name and `joined` flag of each fragment `source` yields.
fn joined(format: Format, source: &str) -> Vec<(String, bool)> {
    extract(format, source, 0)
        .fragments
        .into_iter()
        .map(|f| (f.logical, f.joined))
        .collect()
}

// A block joins lines only when it holds more than one: a block note of one line is not
// joined, a block note of two is.
#[rstest]
#[case::plantuml_one_line(
    Format::PlantUml,
    "@startuml\nparticipant A\nnote over A\n  keys rotate\nend note\n@enduml\n",
    "plantuml.sequence/note[note]",
    false
)]
#[case::plantuml_two_lines(
    Format::PlantUml,
    "@startuml\nparticipant A\nnote over A\n  keys rotate\n  every night\nend note\n@enduml\n",
    "plantuml.sequence/note[note]",
    true
)]
#[case::mermaid_one_line(
    Format::Mermaid,
    "stateDiagram-v2\n  note left of Wait\n    keys rotate\n  end note\n",
    "mermaid.state/note[note]",
    false
)]
#[case::mermaid_two_lines(
    Format::Mermaid,
    "stateDiagram-v2\n  note left of Wait\n    keys rotate\n    every night\n  end note\n",
    "mermaid.state/note[note]",
    true
)]
fn a_block_note_is_joined_only_over_several_lines(
    #[case] format: Format,
    #[case] source: &str,
    #[case] logical: &str,
    #[case] want: bool,
) {
    assert_eq!(joined(format, source), [(logical.to_owned(), want)]);
}
