//! A label reads the same whether its line breaks are `<br>` tags or newlines.

use rstest::rstest;
use slopvac_diagrams::{Format, Signal, check_labels, extract};

/// The signals `check_labels` reports for one draw.io cell with `style` and `value`.
fn cell_signals(style: &str, value: &str) -> Vec<Signal> {
    let source = format!(
        "<mxGraphModel><root><mxCell id=\"0\"/><mxCell id=\"1\" parent=\"0\"/>\
         <mxCell id=\"n\" value=\"{value}\" style=\"{style}\" vertex=\"1\" parent=\"1\"/>\
         </root></mxGraphModel>"
    );
    let found = extract(Format::Drawio, &source, 0);
    check_labels(&source, &found.fragments, Format::Drawio)
        .into_iter()
        .map(|hit| hit.signal)
        .collect()
}

// The converted form (`html=1` turns each `<br>` into a newline) and the raw form (`html=0` keeps
// the tag) split the same words, so they take the same exemption.
#[rstest]
#[case::code_and_prose("see config.yaml{b}one two three four five six seven")]
#[case::prose_only("one two three{b}four five six seven")]
#[case::short_code("see config.yaml{b}rotate keys")]
fn a_br_tag_and_a_newline_label_report_alike(#[case] template: &str) {
    let tag = cell_signals("html=0;", &template.replace("{b}", "&lt;br&gt;"));
    let converted = cell_signals("html=1;", &template.replace("{b}", "&lt;br&gt;"));
    let newline = cell_signals("html=0;", &template.replace("{b}", "&#10;"));
    assert_eq!(tag, converted, "tag vs converted");
    assert_eq!(tag, newline, "tag vs newline");
}

/// The signals for a two-line `PlantUML` note whose second line is `second`.
fn note_signals(second: &str) -> Vec<Signal> {
    let source = format!(
        "@startuml\nparticipant A\nnote over A\n  first line\n  {second}\nend note\n@enduml\n"
    );
    let found = extract(Format::PlantUml, &source, 0);
    check_labels(&source, &found.fragments, Format::PlantUml)
        .into_iter()
        .map(|hit| hit.signal)
        .collect()
}

// In a gathered block a code token exempts the words up to the next break. A `<br>` tag is a
// break like a newline, so the prose after it counts in both forms.
#[rstest]
#[case::code_then_prose("config.yaml{b}one two three four five six seven")]
#[case::prose_then_code("one two three four five six seven{b}config.yaml")]
#[case::no_code("one two three{b}four five six seven")]
fn a_br_tag_and_a_newline_in_a_joined_block_report_alike(#[case] template: &str) {
    let tag = note_signals(&template.replace("{b}", "<br>"));
    let newline = note_signals(&template.replace("{b}", "\n  "));
    assert_eq!(tag, newline);
}
