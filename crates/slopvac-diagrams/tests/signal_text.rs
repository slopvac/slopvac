//! The sentence of each signal hit, as the caller reads it.

use slopvac_diagrams::{Format, ProseBlock, Signal, check_labels, check_prose, extract};

fn label_hits(source: &str) -> Vec<(Signal, String)> {
    let found = extract(Format::Mermaid, source, 0);
    check_labels(source, &found.fragments, Format::Mermaid)
        .into_iter()
        .map(|hit| (hit.signal, hit.message))
        .collect()
}

#[test]
fn a_run_on_label_reports_its_word_count() {
    assert_eq!(
        label_hits("flowchart TD\n  A[one two three four five six seven]\n"),
        [(
            Signal::LabelRunOn,
            "This label has 7 words. Use a short noun phrase and move the detail to the text."
                .to_owned()
        )]
    );
}

#[test]
fn prose_that_points_at_the_diagram_is_told_to_say_what_the_system_does() {
    let source = "flowchart TD\n  A[One] --> B[Two]\n";
    let found = extract(Format::Mermaid, source, 0);
    let text = "Requests fan out, as shown in the diagram.";
    let prose = [ProseBlock {
        span: 0..text.len(),
        text,
    }];
    let hits = check_prose(source, &found.fragments, &prose, Format::Mermaid);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].signal, Signal::MetaReference);
    assert_eq!(
        hits[0].message,
        "This sentence points at the diagram. Say what the system does and let the diagram show the shape."
    );
}

fn signals(format: Format, source: &str) -> Vec<Signal> {
    let found = extract(format, source, 0);
    check_labels(source, &found.fragments, format)
        .into_iter()
        .map(|hit| hit.signal)
        .collect()
}

// Each line holds three words, under the six-word limit, and the note holds six.
#[rstest::rstest]
#[case::plantuml(
    Format::PlantUml,
    "@startuml\nparticipant A\nnote over A\n  keys rotate every\n  night at midnight\nend note\n@enduml\n"
)]
#[case::mermaid_state(
    Format::Mermaid,
    "stateDiagram-v2\n  [*] --> Wait\n  note left of Wait\n    keys rotate every\n    night at midnight\n  end note\n"
)]
// A note line that reads like an accessibility opener is note text, not a new block.
#[case::mermaid_state_acc_opener_line(
    Format::Mermaid,
    "stateDiagram-v2\n  [*] --> Wait\n  note left of Wait\n    keys rotate every\n    accDescr {\n    night at midnight\n  end note\n"
)]
fn a_long_note_written_over_several_lines_is_reported(
    #[case] format: Format,
    #[case] source: &str,
) {
    assert_eq!(signals(format, source), [Signal::NoteLong]);
}

fn hits(format: Format, source: &str) -> Vec<(Signal, std::ops::Range<usize>)> {
    let found = extract(format, source, 0);
    check_labels(source, &found.fragments, format)
        .into_iter()
        .map(|hit| (hit.signal, hit.span))
        .collect()
}

// The first line holds six prose words, at the limit; the second is a filename. A code line
// exempts only itself, so the prose line still makes the note long, and the one finding covers
// the whole note.
#[rstest::rstest]
#[case::plantuml(
    Format::PlantUml,
    "@startuml\nparticipant A\nnote over A\n  Keys rotate every night at midnight\n  config.yaml\nend note\n@enduml\n",
    Signal::NoteLong
)]
#[case::mermaid_state(
    Format::Mermaid,
    "stateDiagram-v2\n  [*] --> Wait\n  note left of Wait\n    Keys rotate every night at midnight\n    config.yaml\n  end note\n",
    Signal::NoteLong
)]
// A multi-line action is one node label: the seven prose words of its first line run on,
// whatever the code line under them holds.
#[case::plantuml_action(
    Format::PlantUml,
    "@startuml\nstart\n:send the request to the remote service now\nsrc/api/handler.rs;\nstop\n@enduml\n",
    Signal::LabelRunOn
)]
fn a_code_line_in_a_multi_line_label_exempts_only_itself(
    #[case] format: Format,
    #[case] source: &str,
    #[case] signal: Signal,
) {
    let found = hits(format, source);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, signal);
    let (first, last) = if signal == Signal::NoteLong {
        ("Keys", "config.yaml")
    } else {
        ("send", "handler.rs")
    };
    let start = source.find(first).expect("first word in source");
    let end = source.find(last).expect("last word in source") + last.len();
    assert_eq!(found[0].1, start..end);
}

// Every line of the note is code, so nothing in it counts as prose.
#[rstest::rstest]
#[case::plantuml(
    Format::PlantUml,
    "@startuml\nparticipant A\nnote over A\n  run src/keys/rotate.rs nightly\n  then reload config.yaml for every node\nend note\n@enduml\n"
)]
#[case::mermaid_state(
    Format::Mermaid,
    "stateDiagram-v2\n  [*] --> Wait\n  note left of Wait\n    run src/keys/rotate.rs nightly\n    then reload config.yaml for every node\n  end note\n"
)]
fn a_multi_line_note_of_code_lines_is_exempt(#[case] format: Format, #[case] source: &str) {
    assert_eq!(signals(format, source), Vec::<Signal>::new());
}
