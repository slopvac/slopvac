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

/// `text` as an XML attribute value.
fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

// The converted form (`html=1` turns each `<br>` into a newline), the raw form (`html=0` keeps
// the tag) and the newline form split the same words, so each reports the signals written here.
// A code token exempts the whole label, and a quoted `<` inside a `<br>` tag does not end it.
#[rstest]
#[case::code_and_prose("see config.yaml{b}one two three four five six seven", "<br>", &[])]
#[case::prose_only("one two three{b}four five six seven", "<br>", &[Signal::LabelRunOn])]
#[case::short_code("see config.yaml{b}rotate keys", "<br>", &[])]
#[case::quoted_angle_bracket(
    "one two three four five six seven{b}",
    "<br data-note=\"x.y < y\">",
    &[Signal::LabelRunOn]
)]
fn a_br_tag_and_a_newline_label_report_alike(
    #[case] template: &str,
    #[case] tag_text: &str,
    #[case] want: &[Signal],
) {
    let tagged = template.replace("{b}", &xml(tag_text));
    let tag = cell_signals("html=0;", &tagged);
    let converted = cell_signals("html=1;", &tagged);
    let newline = cell_signals("html=0;", &template.replace("{b}", "&#10;"));
    assert_eq!(tag, want, "raw tag");
    assert_eq!(converted, want, "converted");
    assert_eq!(newline, want, "newline");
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

// In a gathered block a code token exempts the words up to the next break, and no more. A
// `<br>` tag is a break like a newline. The note has two words on its first line. The last
// case holds five counted words, so it reaches the six-word limit only if the exempt
// `config.yaml` line is counted too.
#[rstest]
#[case::code_then_prose(
    "config.yaml{b}one two three four five six seven",
    &[Signal::NoteLong]
)]
#[case::prose_then_code(
    "one two three four five six seven{b}config.yaml",
    &[Signal::NoteLong]
)]
#[case::no_code("one two three{b}four five six seven", &[Signal::NoteLong])]
#[case::exempt_line_is_not_counted("one two three{b}config.yaml", &[])]
fn a_br_tag_and_a_newline_in_a_joined_block_report_alike(
    #[case] template: &str,
    #[case] want: &[Signal],
) {
    let tag = note_signals(&template.replace("{b}", "<br>"));
    let newline = note_signals(&template.replace("{b}", "\n  "));
    assert_eq!(tag, want, "tag");
    assert_eq!(newline, want, "newline");
}

// A `<br` opener with no usable end is plain text, in the raw label and the converted one. A
// later `<br>` still breaks. Each form is checked on its own.
#[rstest]
#[case::nested_opener("one two three{b}four five six seven", "<br <br>", &[Signal::LabelRunOn])]
#[case::unclosed_at_end("one two three four five six seven{b}", "<br", &[Signal::LabelRunOn])]
#[case::unclosed_in_middle("one two three{b}four five six seven", "<br ", &[Signal::LabelRunOn])]
// A tag inside the opener: stripping `<b>` must not join `<br ` and `>` into a break. The `br`
// of the opener is a word, so the converted label has seven words; the raw label also counts `b`.
#[case::tag_inside_opener("one two three{b}four five six", "<br <b>>", &[Signal::LabelRunOn])]
// A dash before the opener: the converted label must not read `-` and the opener's `br` as a
// spaced separator that the raw label lacks. Five words, no separator, in both forms.
#[case::dash_before_opener("Name -{b} four five six", "<br", &[])]
fn a_malformed_br_opener_is_text_in_every_form(
    #[case] template: &str,
    #[case] tag_text: &str,
    #[case] want: &[Signal],
) {
    let tagged = template.replace("{b}", &xml(tag_text));
    assert_eq!(cell_signals("html=0;", &tagged), want, "raw tag");
    assert_eq!(cell_signals("html=1;", &tagged), want, "converted");
}

// A well-formed tag past the scan cap is text too, so its attribute words count in both forms.
// Three words and a long tag then four words reach seven only when the tag's words count; with
// a real break between them the run is split.
#[test]
fn an_over_limit_br_tag_is_text_in_both_forms() {
    let tag = format!("<br title=\"{}\">", "x".repeat(2_000));
    let label = format!("one two three{}four five", xml(&tag));
    let raw = cell_signals("html=0;", &label);
    let converted = cell_signals("html=1;", &label);
    assert_eq!(raw, converted);
    assert_eq!(raw, [Signal::LabelRunOn]);
    // The same tag under the cap is a break, so the words split.
    let short = format!("one two three{}four five", xml("<br title=\"x\">"));
    assert_eq!(cell_signals("html=0;", &short), []);
    assert_eq!(cell_signals("html=1;", &short), []);
}
