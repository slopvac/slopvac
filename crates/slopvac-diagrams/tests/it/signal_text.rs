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

fn messages(format: Format, source: &str) -> Vec<(Signal, String)> {
    let found = extract(format, source, 0);
    check_labels(source, &found.fragments, format)
        .into_iter()
        .map(|hit| (hit.signal, hit.message))
        .collect()
}

// A `<br/>` tag split over two lines of an action is one break, as it is on one line, so `br`
// is not a word. The six-word action stays under the run-on limit and the seven-word one
// counts seven, whatever the line ending.
#[rstest::rstest]
fn a_break_tag_split_over_two_lines_counts_as_one_break(
    #[values("\n", "\r\n", "\r")] end: &str,
    #[values("all", "all the")] middle: &str,
) {
    let split = [
        "@startuml",
        "start",
        ":Send the request<br",
        &format!("/>to {middle} nodes;"),
        "stop",
        "@enduml",
        "",
    ]
    .join(end);
    let one_line = [
        "@startuml",
        "start",
        &format!(":Send the request<br/>to {middle} nodes;"),
        "stop",
        "@enduml",
        "",
    ]
    .join(end);
    let expected = messages(Format::PlantUml, &one_line);
    assert_eq!(messages(Format::PlantUml, &split), expected);
    let run_on = expected
        .iter()
        .any(|(signal, _)| *signal == Signal::LabelRunOn);
    assert_eq!(run_on, middle == "all the", "{expected:?}");
}

// A draw.io HTML label turns `<br>` into a line break, but it is one label, not a gathered
// block: a code token anywhere in it exempts the whole label, as before.
#[test]
fn a_drawio_label_with_a_code_token_after_a_break_is_exempt() {
    let source = "<mxfile><diagram name=\"P\"><mxGraphModel><root><mxCell id=\"2\" \
         value=\"Keys rotate every night at the edge&lt;br&gt;config.yaml\" \
         style=\"html=1;\" vertex=\"1\" parent=\"1\"/></root></mxGraphModel></diagram></mxfile>";
    assert_eq!(signals(Format::Drawio, source), Vec::<Signal>::new());
}
