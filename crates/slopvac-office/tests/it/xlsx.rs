//! The xlsx extractor: cells, shared strings, sheet order, comments, headers and footers,
//! the locator scheme, the variants, and the threat cases (threat model C2, C7, C11, TM-67
//! and TM-76). Every reply passes through the contract validator.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use crate::budget;
use crate::fixture;

use budget::assert_tight_node_budget;
use fixture::xlsx::{
    CHART_TYPE, NS, REL, THREADED_TYPE, VML_TYPE, Xlsx, anchor, chart_frame, chart_xml,
    drawing_xml, inline, note, note_by, part_type, plot_area, ref_title, rels_xml, rich_title, row,
    shared, sheet_xml, text_shape, threaded, vml, vml_note_text, vml_shape,
};
use fixture::{Item, build};
use rstest::rstest;
use slopvac_extract::{
    BinaryFormat, BudgetName, DeclineReason, Extraction, Extractor, Failure, Outcome, ReadOutcome,
    Reply, Unsupported, validate,
};
use slopvac_office::extract;
use std::fmt::Write as _;

/// Extract `bytes` as `format` and require the validator to accept a read result.
fn read_as(format: BinaryFormat, bytes: &[u8]) -> Extraction {
    let reply = extract(format, bytes);
    let Reply::Read(extraction) = reply.clone() else {
        panic!("expected a read result, got {reply:?}");
    };
    let outcome = validate(bytes.len() as u64, reply, Extractor::BuiltIn).expect("valid output");
    assert!(matches!(outcome, Outcome::Read(_)), "{outcome:?}");
    extraction
}

fn read(bytes: &[u8]) -> Extraction {
    read_as(BinaryFormat::Xlsx, bytes)
}

/// Extract `bytes` as `format` and require a failure that the validator accepts.
fn failed_as(format: BinaryFormat, bytes: &[u8]) -> Failure {
    let reply = extract(format, bytes);
    let Reply::Failed(failure) = reply.clone() else {
        panic!("expected a failure, got {reply:?}");
    };
    let outcome = validate(bytes.len() as u64, reply, Extractor::BuiltIn).expect("valid output");
    assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
    failure
}

fn failed(bytes: &[u8]) -> Failure {
    failed_as(BinaryFormat::Xlsx, bytes)
}

/// The text and role of each segment, in order.
fn texts(extraction: &Extraction) -> Vec<(&str, &str)> {
    extraction
        .segments
        .iter()
        .map(|s| (s.text.as_str(), s.role.as_str()))
        .collect()
}

fn locators(extraction: &Extraction) -> Vec<&str> {
    extraction
        .segments
        .iter()
        .map(|s| s.locator.as_str())
        .collect()
}

fn skipped(extraction: &Extraction) -> Vec<&str> {
    extraction
        .unsupported
        .iter()
        .map(|u| u.part.as_str())
        .collect()
}

/// The legacy comment that Excel writes as the mirror of a threaded comment.
const MIRROR: &str = concat!(
    "[Threaded comment]\n\nYour version of Excel allows you to read this threaded comment; ",
    "however, any edits to it will get removed if the file is opened in a newer version of ",
    "Excel.\n\nComment:\n    Thread start.",
);
const ROOT_ID: &str = "{6F1B0C52-0000-4000-8000-000000000001}";
const REPLY_ID: &str = "{6F1B0C52-0000-4000-8000-000000000002}";

#[test]
fn one_shared_string_in_two_cells_gives_two_occurrences() {
    let xlsx = Xlsx::with_rows(&format!(
        "{}{}",
        row(1, &shared("A1", 0)),
        row(2, &shared("B2", 0))
    ))
    .strings(&["Shared text."]);
    let extraction = read(&xlsx.build());
    assert_eq!(extraction.outcome, ReadOutcome::Extracted);
    assert_eq!(
        texts(&extraction),
        [("Shared text.", "cell"), ("Shared text.", "cell")]
    );
    assert_eq!(
        locators(&extraction),
        ["xl/worksheets/sheet1.xml#A1", "xl/worksheets/sheet1.xml#B2"]
    );
    let parts: Vec<&str> = extraction
        .segments
        .iter()
        .map(|s| s.part.as_str())
        .collect();
    assert_eq!(parts, ["xl/sharedStrings.xml", "xl/sharedStrings.xml"]);
    assert_eq!(extraction.segments[0].span, extraction.segments[1].span);
    assert!(
        extraction.unsupported.is_empty(),
        "{:?}",
        extraction.unsupported
    );
}

#[test]
fn numbers_booleans_errors_dates_and_formulas_are_skipped() {
    let cells = concat!(
        r#"<c r="A1"><v>3.5</v></c>"#,
        r#"<c r="B1" t="n"><v>4</v></c>"#,
        r#"<c r="C1" t="b"><v>1</v></c>"#,
        r#"<c r="D1" t="e"><v>#DIV/0!</v></c>"#,
        r#"<c r="E1" t="d"><v>2024-01-01</v></c>"#,
        r#"<c r="F1" t="str"><v>Cached text.</v></c>"#,
        r#"<c r="G1" t="str"><f>"A"&amp;"B"</f><v>Cached formula.</v></c>"#,
        r#"<c r="H1" t="s"><f>X1</f><v>0</v></c>"#,
        r#"<c r="I1" t="inlineStr"><f>X1</f><is><t>Formula inline.</t></is></c>"#,
        r#"<c r="J1" t="s"><v>1</v></c>"#,
    );
    let xlsx = Xlsx::with_rows(&row(1, cells)).strings(&["Formula shared.", "Kept."]);
    let extraction = read(&xlsx.build());
    assert_eq!(texts(&extraction), [("Kept.", "cell")]);
    assert_eq!(locators(&extraction), ["xl/worksheets/sheet1.xml#J1"]);
}

#[test]
fn inline_strings_and_rich_text_runs_are_read_without_phonetic_runs() {
    let rich = concat!(
        r#"<r><rPr><b/></rPr><t xml:space="preserve">Rich </t></r><r><t>text.</t></r>"#,
        r#"<rPh sb="0" eb="1"><t>ルビ</t></rPh><phoneticPr fontId="1"/>"#,
    );
    let cells = format!(
        r#"{}<c r="B1" t="inlineStr"><is>{rich}</is></c>{}"#,
        inline("A1", "Inline."),
        shared("C1", 0),
    );
    let xlsx = Xlsx::with_rows(&row(1, &cells)).strings_xml(&format!("<si>{rich}</si>"));
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Inline.", "cell"),
            ("Rich text.", "cell"),
            ("Rich text.", "cell")
        ]
    );
}

#[test]
fn a_blank_text_cell_gives_no_segment() {
    let cells = format!(
        "{}{}{}",
        inline("A1", " "),
        shared("B1", 0),
        r#"<c r="C1" t="s"/>"#
    );
    let extraction = read(&Xlsx::with_rows(&row(1, &cells)).strings(&[""]).build());
    assert_eq!(extraction.outcome, ReadOutcome::Empty);
}

#[test]
fn hidden_and_very_hidden_sheets_are_unsupported() {
    let xlsx = Xlsx::new()
        .sheet(1, "Shown", &sheet_xml(&row(1, &inline("A1", "Shown.")), ""))
        .sheet(
            2,
            "Hidden",
            &sheet_xml(&row(1, &inline("A1", "Hidden.")), ""),
        )
        .sheet(
            3,
            "Deep",
            &sheet_xml(&row(1, &inline("A1", "Very hidden.")), ""),
        )
        .state(2, "hidden")
        .state(3, "veryHidden");
    let extraction = read(&xlsx.build());
    assert_eq!(texts(&extraction), [("Shown.", "cell")]);
    assert_eq!(
        skipped(&extraction),
        ["xl/worksheets/sheet2.xml", "xl/worksheets/sheet3.xml"]
    );
}

#[test]
fn sheets_follow_the_workbook_list() {
    let xlsx = Xlsx::new()
        .sheet(
            1,
            "One",
            &sheet_xml(&row(1, &inline("A1", "First file.")), ""),
        )
        .sheet(
            2,
            "Two",
            &sheet_xml(&row(1, &inline("A1", "Second file.")), ""),
        )
        .sheet(
            3,
            "Three",
            &sheet_xml(&row(1, &inline("A1", "Third file.")), ""),
        )
        .order(&[3, 1, 2]);
    let extraction = read(&xlsx.build());
    let order: Vec<&str> = texts(&extraction).into_iter().map(|(t, _)| t).collect();
    assert_eq!(order, ["Third file.", "First file.", "Second file."]);
}

#[test]
fn threaded_comments_replace_their_legacy_mirror_and_other_notes_stay() {
    let thread = format!(
        "{}{}",
        threaded("A1", ROOT_ID, "", "Thread start."),
        threaded("A1", REPLY_ID, ROOT_ID, "A reply."),
    );
    let legacy = format!("{}{}", note("A1", MIRROR), note("B2", "A note."));
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .threaded(1, &thread)
        .comments(1, &legacy)
        .vml(1, &format!("{}{}", vml_shape("Note"), vml_shape("Note")));
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Cell.", "cell"),
            ("Thread start.", "comment"),
            ("A reply.", "comment"),
            ("A note.", "comment"),
        ]
    );
    assert_eq!(
        &locators(&extraction)[1..],
        [
            format!("xl/threadedComments/threadedComment1.xml#threadedComment[@id={ROOT_ID}]"),
            format!("xl/threadedComments/threadedComment1.xml#threadedComment[@id={REPLY_ID}]"),
            "xl/comments1.xml#B2".to_owned(),
        ]
    );
    assert!(
        extraction.unsupported.is_empty(),
        "{:?}",
        extraction.unsupported
    );
}

#[test]
fn legacy_comments_are_read_when_a_sheet_has_no_threaded_comments() {
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .comments(
            1,
            &format!("{}{}", note("C3", "First note."), note("A1", "Second.")),
        )
        .vml(1, &vml_shape("Note"));
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Cell.", "cell"),
            ("First note.", "comment"),
            ("Second.", "comment")
        ]
    );
    assert_eq!(
        &locators(&extraction)[1..],
        ["xl/comments1.xml#C3", "xl/comments1.xml#A1"]
    );
    assert!(
        extraction.unsupported.is_empty(),
        "{:?}",
        extraction.unsupported
    );
}

#[test]
fn a_vml_drawing_with_other_shapes_is_unsupported() {
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .comments(1, &note("A1", "A note."))
        .vml(1, &format!("{}{}", vml_shape("Note"), vml_shape("Button")));
    let extraction = read(&xlsx.build());
    assert_eq!(skipped(&extraction), ["xl/drawings/vmlDrawing1.vml"]);
}

#[test]
fn a_vml_drawing_of_notes_without_comments_is_unsupported() {
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell."))).vml(1, &vml_shape("Note"));
    let extraction = read(&xlsx.build());
    assert_eq!(skipped(&extraction), ["xl/drawings/vmlDrawing1.vml"]);
}

#[test]
fn a_vml_drawing_that_is_not_xml_is_unsupported() {
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .comments(1, &note("A1", "A note."))
        .sheet_part(
            1,
            &format!("{REL}vmlDrawing"),
            "xl/drawings/vmlDrawing1.vml",
            Some(VML_TYPE),
            b"<xml><br></xml>",
        );
    let extraction = read(&xlsx.build());
    assert_eq!(skipped(&extraction), ["xl/drawings/vmlDrawing1.vml"]);
}

/// A commented sheet whose VML drawing is `vml`.
fn commented_with_vml(vml: &str) -> Xlsx {
    Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .comments(1, &note("A1", "A note."))
        .sheet_part(
            1,
            &format!("{REL}vmlDrawing"),
            "xl/drawings/vmlDrawing1.vml",
            Some(VML_TYPE),
            vml.as_bytes(),
        )
}

#[test]
fn a_doctype_without_an_internal_subset_in_the_vml_drawing_is_skipped() {
    let xlsx = commented_with_vml(&format!("<!DOCTYPE xml>{}", vml(&vml_shape("Note"))));
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [("Cell.", "cell"), ("A note.", "comment")]
    );
    assert!(
        extraction.unsupported.is_empty(),
        "{:?}",
        extraction.unsupported
    );
}

/// Every DOCTYPE the XML reader refuses fails the read, even in a VML drawing whose other
/// XML errors only leave it unsupported.
#[rstest]
#[case::internal_subset(r#"<!DOCTYPE xml [<!ENTITY a "x">]>"#)]
#[case::no_name("<!DOCTYPE>")]
#[case::lower_case("<!doctype xml>")]
#[case::unclosed("<!DOCTYPE xml [")]
#[case::before_the_declaration(r#"<!DOCTYPE xml><?xml version="1.0"?>"#)]
fn a_refused_doctype_in_the_vml_drawing_of_a_commented_sheet_fails_the_read(#[case] doctype: &str) {
    let xlsx = commented_with_vml(&format!("{doctype}{}", vml(&vml_shape("Note"))));
    assert_eq!(failed(&xlsx.build()), Failure::Malformed);
}

#[test]
fn a_vml_drawing_over_an_xml_limit_fails_on_the_budget() {
    let deep = format!("{}{}", "<div>".repeat(300), "</div>".repeat(300));
    let xlsx = commented_with_vml(&vml(&vml_note_text("Note", &deep)));
    assert_eq!(
        failed(&xlsx.build()),
        Failure::Budget {
            budget: BudgetName::parse("xml-depth"),
            limit: 256,
        }
    );
}

#[test]
fn a_note_shape_with_textbox_text_leaves_the_vml_drawing_unsupported() {
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .comments(1, &note("A1", "A note."))
        .vml(1, &vml_note_text("Note", "Prose only the drawing holds."));
    let extraction = read(&xlsx.build());
    assert_eq!(skipped(&extraction), ["xl/drawings/vmlDrawing1.vml"]);
}

#[test]
fn a_note_shape_with_a_blank_textbox_counts_as_read() {
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .comments(1, &note("A1", "A note."))
        .vml(1, &vml_note_text("Note", " <br/> "));
    let extraction = read(&xlsx.build());
    assert!(
        extraction.unsupported.is_empty(),
        "{:?}",
        extraction.unsupported
    );
}

/// A note shape with an empty textbox, the shape attributes `attributes` and the markup
/// `inner` beside its textbox.
fn note_shape(attributes: &str, inner: &str) -> String {
    format!(
        r##"<v:shape id="_x0000_s1025" type="#_x0000_t202"{attributes}><v:textbox><div style="text-align:left"></div></v:textbox>{inner}<x:ClientData ObjectType="Note"><x:Row>0</x:Row><x:Column>0</x:Column></x:ClientData></v:shape>"##
    )
}

/// Only the markup a note is known to carry counts as read: text anywhere else in a note
/// drawing, such as a text path, an alternate text or an element no note carries, is
/// content that no reader reads, so the drawing is reported (threat model C11).
#[rstest]
#[case::text_path_string(note_shape(
    "",
    r#"<v:textpath on="t" string="Prose only the path holds."/>"#
))]
#[case::text_path_content(note_shape("", "<v:textpath>Prose only the path holds.</v:textpath>"))]
#[case::alternate_text(note_shape(r#" alt="Prose only the shape holds.""#, ""))]
#[case::unknown_element(format!("{}<o:extra>Prose only the drawing holds.</o:extra>", vml_shape("Note")))]
fn text_outside_the_known_note_markup_leaves_the_vml_drawing_unsupported(#[case] shapes: String) {
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .comments(1, &note("A1", "A note."))
        .vml(1, &shapes);
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [("Cell.", "cell"), ("A note.", "comment")]
    );
    assert_eq!(skipped(&extraction), ["xl/drawings/vmlDrawing1.vml"]);
}

/// The note drawing as Excel writes it, with its shape layout, the text box shape type and
/// the fill, shadow, path and client data of the note, counts as read.
#[test]
fn a_note_drawing_as_excel_writes_it_counts_as_read() {
    let drawing = concat!(
        r#"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:x="urn:schemas-microsoft-com:office:excel">"#,
        r#"<o:shapelayout v:ext="edit"><o:idmap v:ext="edit" data="1"/></o:shapelayout>"#,
        r#"<v:shapetype id="_x0000_t202" coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe">"#,
        r#"<v:stroke joinstyle="miter"/><v:path gradientshapeok="t" o:connecttype="rect"/></v:shapetype>"#,
        r##"<v:shape id="_x0000_s1025" type="#_x0000_t202" style="position:absolute;margin-left:59.25pt;visibility:hidden" fillcolor="#ffffe1" o:insetmode="auto">"##,
        r##"<v:fill color2="#ffffe1"/><v:shadow on="t" color="black" obscured="t"/><v:path o:connecttype="none"/>"##,
        r#"<v:textbox style="mso-direction-alt:auto"><div style="text-align:left"></div></v:textbox>"#,
        r#"<x:ClientData ObjectType="Note"><x:MoveWithCells/><x:SizeWithCells/>"#,
        r#"<x:Anchor>1, 15, 0, 2, 3, 15, 3, 16</x:Anchor><x:AutoFill>False</x:AutoFill>"#,
        r#"<x:Row>0</x:Row><x:Column>0</x:Column></x:ClientData></v:shape></xml>"#,
    );
    let extraction = read(&commented_with_vml(drawing).build());
    assert_eq!(
        texts(&extraction),
        [("Cell.", "cell"), ("A note.", "comment")]
    );
    assert!(
        extraction.unsupported.is_empty(),
        "{:?}",
        extraction.unsupported
    );
}

#[test]
fn a_note_on_a_cell_whose_thread_is_blank_is_read() {
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .threaded(1, &threaded("A1", ROOT_ID, "", ""))
        .comments(1, &note("A1", "A real note."));
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [("Cell.", "cell"), ("A real note.", "comment")]
    );
}

#[test]
fn an_independent_note_on_a_threaded_cell_is_read() {
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .threaded(1, &threaded("A1", ROOT_ID, "", "Thread start."))
        .comments(1, &note("A1", "Independent."));
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Cell.", "cell"),
            ("Thread start.", "comment"),
            ("Independent.", "comment"),
        ]
    );
}

/// MS-XLSX, "Legacy Comment Placeholders": the author of the placeholder is `tc={uid}`.
#[test]
fn a_mirror_named_by_its_tc_author_is_not_output() {
    let author = format!("tc={ROOT_ID}");
    let legacy = format!(
        "{}{}",
        note_by("A1", 1, "Thread start."),
        note_by("A1", 0, "A note.")
    );
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .threaded(1, &threaded("A1", ROOT_ID, "", "Thread start."))
        .comments_by(1, &["A", &author], &legacy);
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Cell.", "cell"),
            ("Thread start.", "comment"),
            ("A note.", "comment"),
        ]
    );
}

#[test]
fn mirror_text_on_a_sheet_without_threaded_comments_is_read() {
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell."))).comments(1, &note("A1", MIRROR));
    let extraction = read(&xlsx.build());
    assert_eq!(texts(&extraction), [("Cell.", "cell"), (MIRROR, "comment")]);
}

/// A GUID that no threaded comment of the fixtures uses.
const OTHER_ID: &str = "{6F1B0C52-0000-4000-8000-0000000000FF}";

/// The `tc={GUID}` author is no proof of a mirror unless a thread of the sheet has that id.
#[test]
fn a_note_by_an_unmatched_tc_author_is_read_beside_an_unrelated_thread() {
    let author = format!("tc={OTHER_ID}");
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .threaded(1, &threaded("A1", ROOT_ID, "", "Thread start."))
        .comments_by(1, &[&author], &note_by("C3", 0, "A genuine note."));
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Cell.", "cell"),
            ("Thread start.", "comment"),
            ("A genuine note.", "comment"),
        ]
    );
}

/// The mirror text is no proof of a mirror unless a thread covers the note's cell.
#[test]
fn a_note_with_mirror_text_on_another_cell_is_read_beside_an_unrelated_thread() {
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .threaded(1, &threaded("A1", ROOT_ID, "", "Thread start."))
        .comments(1, &note("B2", MIRROR));
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Cell.", "cell"),
            ("Thread start.", "comment"),
            (MIRROR, "comment"),
        ]
    );
}

/// A blank thread is not output, so a note that names it, by author or by cell, is read.
#[test]
fn a_note_that_points_at_a_blank_thread_is_read() {
    let author = format!("tc={ROOT_ID}");
    let legacy = format!(
        "{}{}",
        note_by("A1", 0, "By author."),
        note_by("A1", 1, MIRROR)
    );
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .threaded(1, &threaded("A1", ROOT_ID, "", " "))
        .comments_by(1, &[&author, "A"], &legacy);
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Cell.", "cell"),
            ("By author.", "comment"),
            (MIRROR, "comment"),
        ]
    );
}

/// The author matches the thread id whatever the case of its hexadecimal digits, and on
/// any cell: the placeholder's `ref` only SHOULD match the thread's.
#[test]
fn a_mirror_matched_by_its_thread_id_is_not_output_on_any_cell() {
    let author = format!("tc={}", ROOT_ID.to_ascii_lowercase());
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .threaded(1, &threaded("A1", ROOT_ID, "", "Thread start."))
        .comments_by(1, &[&author], &note_by("D4", 0, "Thread start."));
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [("Cell.", "cell"), ("Thread start.", "comment")]
    );
}

#[test]
fn a_defined_name_with_a_comment_is_unsupported() {
    let workbook = format!(
        concat!(
            r#"<workbook{}><sheets><sheet name="Sheet1" sheetId="1" r:id="s1"/></sheets>"#,
            r#"<definedNames><definedName name="A">Sheet1!$A$1</definedName>"#,
            r#"<definedName name="B" comment="Prose about B.">Sheet1!$B$1</definedName>"#,
            r#"<definedName name="C" comment="">Sheet1!$C$1</definedName>"#,
            "</definedNames></workbook>",
        ),
        NS
    );
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell."))).workbook(&workbook);
    let extraction = read(&xlsx.build());
    assert_eq!(
        extraction.unsupported,
        [Unsupported::new("xl/workbook.xml").with_locator("definedName[2]")]
    );
}

#[test]
fn a_number_cell_claims_its_reference() {
    let cells = format!(r#"<c r="A1"><v>1</v></c>{}"#, inline("A1", "Text."));
    let extraction = read(&Xlsx::with_rows(&row(1, &cells)).build());
    assert_eq!(locators(&extraction), ["xl/worksheets/sheet1.xml#c[2]"]);
}

/// ECMA-376 part 1, section 22.9.2.19 (`ST_Xstring`).
#[test]
fn spreadsheetml_escapes_are_decoded() {
    let cells = format!(
        "{}{}{}",
        shared("A1", 0),
        shared("A2", 1),
        inline("A3", "_xD83D__xDE00_ _xD83D_ _x00zz_")
    );
    let xlsx = Xlsx::new()
        .sheet(
            1,
            "Sheet1",
            &sheet_xml(
                &row(1, &cells),
                "<headerFooter><oddHeader>&amp;CHead_x0009_er</oddHeader></headerFooter>",
            ),
        )
        .strings(&["Line_x000D_break", "_x005F_x000D_"])
        .comments(1, &note("B1", "Tab_x0009_here"));
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Line\rbreak", "cell"),
            ("_x000D_", "cell"),
            ("\u{1F600} _xD83D_ _x00zz_", "cell"),
            ("Head\ter", "header"),
            ("Tab\there", "comment"),
        ]
    );
}

/// A character reference inside an escape splits the text into XML text runs, yet the
/// escape decodes as the plain spelling does, and the span still covers the source.
#[test]
fn an_escape_with_a_character_reference_in_it_decodes_like_the_plain_spelling() {
    let split = "Line_x&#48;00D_break";
    let cells = format!("{}{}", inline("A1", split), shared("A2", 0));
    let xlsx = Xlsx::new()
        .sheet(
            1,
            "Sheet1",
            &sheet_xml(
                &row(1, &cells),
                "<headerFooter><oddHeader>&amp;CHead_x&#48;009_er</oddHeader></headerFooter>",
            ),
        )
        .strings(&["Shared_x000&#68;_break"])
        .comments(1, &note("B1", "Tab_x&#x30;009_here"))
        .stored();
    let bytes = xlsx.build();
    let extraction = read(&bytes);
    assert_eq!(
        texts(&extraction),
        [
            ("Line\rbreak", "cell"),
            ("Shared\rbreak", "cell"),
            ("Head\ter", "header"),
            ("Tab\there", "comment"),
        ]
    );
    let source: Vec<Vec<u8>> = extraction
        .segments
        .iter()
        .map(|s| {
            let start = usize::try_from(s.span.start()).expect("small");
            let end = usize::try_from(s.span.end()).expect("small");
            bytes[start..end].to_vec()
        })
        .collect();
    assert_eq!(
        source,
        [
            split.as_bytes(),
            b"Shared_x000&#68;_break",
            b"&amp;CHead_x&#48;009_er",
            b"Tab_x&#x30;009_here",
        ]
    );
}

#[test]
fn headers_and_footers_drop_their_format_codes() {
    let hf = concat!(
        "<headerFooter differentFirst=\"1\">",
        "<oddHeader>&amp;L&amp;\"Arial,Bold\"&amp;12Left &amp;&amp; co&amp;C&amp;B&amp;IBold ",
        "title&amp;R&amp;D &amp;T</oddHeader>",
        "<oddFooter>&amp;CPage&amp;P+1 &amp;KFF0000red&amp;U&amp;E&amp;S&amp;X&amp;Y&amp;F",
        "&amp;A&amp;Z&amp;G&amp;N</oddFooter>",
        "<firstHeader>&amp;CFirst page</firstHeader>",
        "<firstFooter>&amp;P</firstFooter>",
        "</headerFooter>",
    );
    let xlsx = Xlsx::new().sheet(1, "Sheet1", &sheet_xml(&row(1, &inline("A1", "Cell.")), hf));
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Cell.", "cell"),
            ("Left & co\nBold title", "header"),
            ("Page red", "footer"),
            ("First page", "header"),
        ]
    );
    assert_eq!(
        &locators(&extraction)[1..],
        [
            "xl/worksheets/sheet1.xml#headerFooter/oddHeader",
            "xl/worksheets/sheet1.xml#headerFooter/oddFooter",
            "xl/worksheets/sheet1.xml#headerFooter/firstHeader",
        ]
    );
}

#[test]
fn a_missing_reference_is_derived_from_the_row_and_the_cell_before() {
    let rows = concat!(
        r#"<row r="3"><c t="inlineStr"><is><t>a</t></is></c>"#,
        r#"<c r="D3" t="inlineStr"><is><t>b</t></is></c>"#,
        r#"<c t="inlineStr"><is><t>c</t></is></c></row>"#,
        r#"<row><c t="inlineStr"><is><t>d</t></is></c></row>"#,
    );
    let extraction = read(&Xlsx::with_rows(rows).build());
    assert_eq!(
        locators(&extraction),
        [
            "xl/worksheets/sheet1.xml#A3",
            "xl/worksheets/sheet1.xml#D3",
            "xl/worksheets/sheet1.xml#E3",
            "xl/worksheets/sheet1.xml#A4",
        ]
    );
}

#[test]
fn a_repeated_or_malformed_reference_gets_its_position() {
    let cells = format!(
        "{}{}{}{}{}{}{}{}",
        inline("A1", "first"),
        inline("A1", "repeat"),
        inline("a2", "lower case"),
        inline("XFE1", "past the last column"),
        inline("A0", "row zero"),
        inline("A1048577", "past the last row"),
        inline("A01", "leading zero"),
        inline("XFD1048576", "last cell"),
    );
    let extraction = read(&Xlsx::with_rows(&row(1, &cells)).build());
    assert_eq!(
        locators(&extraction),
        [
            "xl/worksheets/sheet1.xml#A1",
            "xl/worksheets/sheet1.xml#c[2]",
            "xl/worksheets/sheet1.xml#c[3]",
            "xl/worksheets/sheet1.xml#c[4]",
            "xl/worksheets/sheet1.xml#c[5]",
            "xl/worksheets/sheet1.xml#c[6]",
            "xl/worksheets/sheet1.xml#c[7]",
            "xl/worksheets/sheet1.xml#XFD1048576",
        ]
    );
}

#[test]
fn the_same_bytes_give_the_same_segments() {
    let bytes = Xlsx::with_rows(&row(
        1,
        &format!("{}{}", shared("A1", 0), inline("B1", "x")),
    ))
    .strings(&["Shared."])
    .threaded(1, &threaded("A1", ROOT_ID, "", "Thread."))
    .build();
    assert_eq!(
        extract(BinaryFormat::Xlsx, &bytes),
        extract(BinaryFormat::Xlsx, &bytes)
    );
}

#[test]
fn two_sheets_may_reuse_a_reference() {
    let xlsx = Xlsx::new()
        .sheet(1, "One", &sheet_xml(&row(1, &inline("A1", "One.")), ""))
        .sheet(2, "Two", &sheet_xml(&row(1, &inline("A1", "Two.")), ""));
    assert_eq!(
        locators(&read(&xlsx.build())),
        ["xl/worksheets/sheet1.xml#A1", "xl/worksheets/sheet2.xml#A1"]
    );
}

#[test]
fn a_repeated_comment_reference_or_id_gets_its_position() {
    let legacy = format!(
        "{}{}{}",
        note("A1", "One."),
        note("A1", "Two."),
        note("bad", "Three.")
    );
    let thread = format!(
        "{}{}{}",
        threaded("C1", ROOT_ID, "", "T1."),
        threaded("C1", ROOT_ID, "", "T2."),
        threaded("C1", "7", "", "T3."),
    );
    let xlsx = Xlsx::new()
        .sheet(1, "One", &sheet_xml("", ""))
        .sheet(2, "Two", &sheet_xml("", ""))
        .comments(1, &legacy)
        .threaded(2, &thread);
    assert_eq!(
        locators(&read(&xlsx.build())),
        [
            "xl/comments1.xml#A1",
            "xl/comments1.xml#comment[2]",
            "xl/comments1.xml#comment[3]",
            &format!("xl/threadedComments/threadedComment2.xml#threadedComment[@id={ROOT_ID}]"),
            "xl/threadedComments/threadedComment2.xml#threadedComment[2]",
            "xl/threadedComments/threadedComment2.xml#threadedComment[3]",
        ]
    );
}

#[test]
fn a_sheet_name_with_a_bidirectional_control_reaches_no_locator() {
    let xlsx = Xlsx::new().sheet(
        1,
        "Evil\u{202E}txt.exe",
        &sheet_xml(&row(1, &inline("A1", "Cell.")), ""),
    );
    let extraction = read(&xlsx.build());
    assert_eq!(locators(&extraction), ["xl/worksheets/sheet1.xml#A1"]);
}

#[rstest]
#[case::override_control("sheet\u{202E}1.xml")]
#[case::lrm("sheet\u{200E}1.xml")]
#[case::rlm("sheet\u{200F}1.xml")]
#[case::alm("sheet\u{61C}1.xml")]
fn a_part_name_with_a_bidirectional_control_or_mark_is_malformed(#[case] name: &str) {
    let workbook = format!(
        r#"<workbook{NS}><sheets><sheet name="S" sheetId="1" r:id="z1"/></sheets></workbook>"#
    );
    let xlsx = Xlsx::new()
        .workbook(&workbook)
        .raw_rel(&format!(
            r#"<Relationship Id="z1" Type="{REL}worksheet" Target="worksheets/{name}"/>"#
        ))
        .entry(
            &format!("xl/worksheets/{name}"),
            Some(&part_type("worksheet")),
            sheet_xml(&row(1, &inline("A1", "Cell.")), "").as_bytes(),
        );
    assert_eq!(failed(&xlsx.build()), Failure::Malformed);
}

/// A mark in a path component that `..` normalisation drops leaves an unmarked part name.
/// Only the relationship-target check in `opc.rs` sees the mark: the member name is clean.
fn sheet_via(target: &str) -> Xlsx {
    let workbook = format!(
        r#"<workbook{NS}><sheets><sheet name="S" sheetId="1" r:id="z1"/></sheets></workbook>"#
    );
    Xlsx::new()
        .workbook(&workbook)
        .raw_rel(&format!(
            r#"<Relationship Id="z1" Type="{REL}worksheet" Target="{target}"/>"#
        ))
        .entry(
            "xl/worksheets/sheet9.xml",
            Some(&part_type("worksheet")),
            sheet_xml(&row(1, &inline("A1", "Cell.")), "").as_bytes(),
        )
}

#[rstest]
#[case::lrm("\u{200E}x/../worksheets/sheet9.xml")]
#[case::rlm("\u{200F}x/../worksheets/sheet9.xml")]
#[case::alm("\u{61C}x/../worksheets/sheet9.xml")]
fn a_marked_target_component_that_normalisation_drops_is_malformed(#[case] target: &str) {
    assert_eq!(failed(&sheet_via(target).build()), Failure::Malformed);
}

#[test]
fn a_clean_target_that_normalises_to_the_same_member_is_accepted() {
    let extraction = read(&sheet_via("x/../worksheets/sheet9.xml").build());
    assert_eq!(locators(&extraction), ["xl/worksheets/sheet9.xml#A1"]);
}

/// A marked ZIP member that no relationship names reaches the output guard alone: the
/// relationship check in `opc.rs` never sees it.
#[rstest]
#[case::lrm("xl/note\u{200E}.xml")]
#[case::rlm("xl/note\u{200F}.xml")]
#[case::alm("xl/note\u{61C}.xml")]
fn an_unreferenced_member_with_a_bidirectional_mark_is_malformed(#[case] name: &str) {
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell."))).entry(
        name,
        Some("application/xml"),
        b"<note>Hidden prose.</note>",
    );
    assert_eq!(failed(&xlsx.build()), Failure::Malformed);
}

#[test]
fn a_stored_part_gives_the_span_of_its_text() {
    let bytes = Xlsx::with_rows(&row(
        1,
        &format!("{}{}", inline("A1", "Inline text."), shared("B1", 0)),
    ))
    .strings(&["Shared text."])
    .stored()
    .build();
    let extraction = read(&bytes);
    let at = |i: usize| {
        let span = extraction.segments[i].span;
        let start = usize::try_from(span.start()).expect("small");
        let end = usize::try_from(span.end()).expect("small");
        bytes[start..end].to_vec()
    };
    assert_eq!(at(0), b"Inline text.");
    assert_eq!(at(1), b"Shared text.");
}

#[rstest]
#[case::xlsm(
    BinaryFormat::Xlsm,
    "application/vnd.ms-excel.sheet.macroEnabled.main+xml"
)]
#[case::xltx(
    BinaryFormat::Xltx,
    "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml"
)]
#[case::xltm(
    BinaryFormat::Xltm,
    "application/vnd.ms-excel.template.macroEnabled.main+xml"
)]
fn each_variant_reads_like_xlsx(#[case] format: BinaryFormat, #[case] main_type: &str) {
    let bytes = Xlsx::with_rows(&row(1, &inline("A1", "Variant.")))
        .main_type(main_type)
        .build();
    assert_eq!(texts(&read_as(format, &bytes)), [("Variant.", "cell")]);
    assert_eq!(failed(&bytes), Failure::Malformed);
}

#[test]
fn a_strict_workbook_is_declined_as_a_variant() {
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "S.")))
        .office_document("http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument");
    assert_eq!(
        failed(&xlsx.build()),
        Failure::Declined(DeclineReason::VariantUnsupported)
    );
}

#[test]
fn drawings_charts_and_external_links_are_not_followed() {
    let drawing = "application/vnd.openxmlformats-officedocument.drawing+xml";
    let chart = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
    let external = part_type("externalLink");
    let xlsx = Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .sheet_rel(1, &format!("{REL}hyperlink"), "http://127.0.0.1:9/x", true)
        .sheet_rel(
            1,
            &format!("{REL}comments"),
            "http://127.0.0.1:9/c.xml",
            true,
        )
        .sheet_rel(1, &format!("{REL}oleObject"), "file:///etc/passwd", true)
        .sheet_part(
            1,
            &format!("{REL}drawing"),
            "xl/drawings/drawing1.xml",
            Some(drawing),
            b"<xdr:wsDr/>",
        )
        .entry("xl/charts/chart1.xml", Some(chart), b"<c:chartSpace/>")
        .related(
            "externalLink",
            "xl/externalLinks/externalLink1.xml",
            Some(&external),
            b"<externalLink/>",
        );
    let extraction = read(&xlsx.build());
    assert_eq!(texts(&extraction), [("Cell.", "cell")]);
    let skipped: Vec<(&str, Option<&str>)> = extraction
        .unsupported
        .iter()
        .map(|u| (u.part.as_str(), u.media_type.as_deref()))
        .collect();
    assert_eq!(
        skipped,
        [
            ("xl/drawings/drawing1.xml", Some(drawing)),
            ("xl/charts/chart1.xml", Some(chart)),
            (
                "xl/externalLinks/externalLink1.xml",
                Some(external.as_str())
            ),
        ]
    );
}

#[test]
fn other_sheet_kinds_are_unsupported_and_metadata_parts_are_quiet() {
    let mut list = String::from(r#"<sheet name="Sheet1" sheetId="1" r:id="s1"/>"#);
    let mut xlsx = Xlsx::new();
    let kinds = [
        (
            format!("{REL}chartsheet"),
            "xl/chartsheets/sheet1.xml",
            part_type("chartsheet"),
        ),
        (
            format!("{REL}dialogsheet"),
            "xl/dialogsheets/sheet1.xml",
            part_type("dialogsheet"),
        ),
        (
            "http://schemas.microsoft.com/office/2006/relationships/xlMacrosheet".to_owned(),
            "xl/macrosheets/sheet1.xml",
            "application/vnd.ms-excel.macrosheet+xml".to_owned(),
        ),
    ];
    for (i, (kind, name, content_type)) in kinds.iter().enumerate() {
        write!(
            list,
            r#"<sheet name="K{i}" sheetId="{}" r:id="k{i}"/>"#,
            i + 2
        )
        .expect("write to a String");
        xlsx = xlsx
            .raw_rel(&format!(
                r#"<Relationship Id="k{i}" Type="{kind}" Target="/{name}"/>"#
            ))
            .entry(name, Some(content_type), b"<x/>");
    }
    let xlsx = xlsx
        .sheet(1, "Sheet1", &sheet_xml(&row(1, &inline("A1", "Cell.")), ""))
        .workbook(&format!("<workbook{NS}><sheets>{list}</sheets></workbook>"))
        .related(
            "styles",
            "xl/styles.xml",
            Some(&part_type("styles")),
            b"<styleSheet/>",
        )
        .related(
            "calcChain",
            "xl/calcChain.xml",
            Some(&part_type("calcChain")),
            b"<calcChain/>",
        )
        .related(
            "sheetMetadata",
            "xl/metadata.xml",
            Some(&part_type("sheetMetadata")),
            b"<metadata/>",
        )
        .related(
            "person",
            "xl/persons/person.xml",
            Some("application/vnd.ms-excel.person+xml"),
            b"<personList/>",
        )
        .related(
            "printerSettings",
            "xl/printerSettings/printerSettings1.bin",
            Some("application/vnd.openxmlformats-officedocument.spreadsheetml.printerSettings"),
            b"\x00",
        )
        .related(
            "theme",
            "xl/theme/theme1.xml",
            Some("application/vnd.openxmlformats-officedocument.theme+xml"),
            b"<a:theme/>",
        );
    let extraction = read(&xlsx.build());
    assert_eq!(texts(&extraction), [("Cell.", "cell")]);
    assert_eq!(
        skipped(&extraction),
        [
            "xl/chartsheets/sheet1.xml",
            "xl/dialogsheets/sheet1.xml",
            "xl/macrosheets/sheet1.xml",
        ]
    );
}

#[test]
fn a_worksheet_the_list_does_not_name_is_unsupported() {
    let xlsx = Xlsx::new()
        .sheet(1, "One", &sheet_xml(&row(1, &inline("A1", "Listed.")), ""))
        .sheet(
            2,
            "Two",
            &sheet_xml(&row(1, &inline("A1", "Unlisted.")), ""),
        )
        .order(&[1]);
    let extraction = read(&xlsx.build());
    assert_eq!(texts(&extraction), [("Listed.", "cell")]);
    assert_eq!(skipped(&extraction), ["xl/worksheets/sheet2.xml"]);
}

#[rstest]
#[case::shared_index_out_of_range(
    Xlsx::with_rows(&row(1, &shared("A1", 1))).strings(&["Only one."]))]
#[case::shared_index_not_decimal(
    Xlsx::with_rows(&row(1, r#"<c r="A1" t="s"><v>-1</v></c>"#)).strings(&["S."]))]
#[case::shared_without_part(Xlsx::with_rows(&row(1, &shared("A1", 0))))]
#[case::sheet_type(Xlsx::with_rows(&row(1, &inline("A1", "S."))).raw_type(
    r#"<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/xml"/>"#))]
#[case::sheet_root(Xlsx::new().sheet(1, "S", &format!("<chartsheet{NS}/>")))]
#[case::strings_type(Xlsx::with_rows(&row(1, &shared("A1", 0))).strings(&["S."]).raw_type(
    r#"<Override PartName="/xl/sharedStrings.xml" ContentType="application/xml"/>"#))]
#[case::strings_root(Xlsx::with_rows(&row(1, &shared("A1", 0)))
    .strings_part(&format!("<si{NS}><t>S.</t></si>")))]
#[case::comments_type(Xlsx::with_rows(&row(1, &inline("A1", "S."))).sheet_part(
    1, &format!("{REL}comments"), "xl/comments1.xml", Some("application/xml"), b"<comments/>"))]
#[case::threaded_root(Xlsx::with_rows(&row(1, &inline("A1", "S."))).sheet_part(
    1, "http://schemas.microsoft.com/office/2017/10/relationships/threadedComment",
    "xl/threadedComments/t.xml", Some(THREADED_TYPE), format!("<comments{NS}/>").as_bytes()))]
#[case::missing_comments(Xlsx::with_rows(&row(1, &inline("A1", "S.")))
    .sheet_rel(1, &format!("{REL}comments"), "/xl/none.xml", false))]
#[case::dangling_sheet_id(Xlsx::new().workbook(&format!(
    r#"<workbook{NS}><sheets><sheet name="S" sheetId="1" r:id="nope"/></sheets></workbook>"#)))]
#[case::sheet_id_names_strings(Xlsx::with_rows("").strings(&["S."]).workbook(&format!(
    r#"<workbook{NS}><sheets><sheet name="S" sheetId="1" r:id="sst"/></sheets></workbook>"#)))]
#[case::external_worksheet(Xlsx::with_rows("").raw_rel(&format!(
    r#"<Relationship Id="x9" Type="{REL}worksheet" Target="http://example.com/s.xml" TargetMode="External"/>"#)))]
#[case::outside(Xlsx::with_rows("").raw_rel(&format!(
    r#"<Relationship Id="x9" Type="{REL}worksheet" Target="../../x.xml"/>"#)))]
#[case::workbook_root(Xlsx::new().workbook(&format!("<worksheet{NS}/>")))]
#[case::repeated_header(Xlsx::new().sheet(1, "S", &sheet_xml("",
    "<headerFooter><oddHeader>A</oddHeader><oddHeader>B</oddHeader></headerFooter>")))]
#[case::no_main(Xlsx::with_rows("").office_document(&format!("{REL}other")))]
fn a_part_that_fails_its_type_or_relationship_check_is_malformed(#[case] xlsx: Xlsx) {
    assert_eq!(failed(&xlsx.build()), Failure::Malformed);
}

#[rstest]
#[case::sheet(Xlsx::new().sheet(1, "S", &format!(
    r#"<!DOCTYPE worksheet [<!ENTITY a "x">]><worksheet{NS}><sheetData/></worksheet>"#)))]
#[case::strings(Xlsx::with_rows(&row(1, &shared("A1", 0))).strings_part(&format!(
    r#"<!DOCTYPE sst [<!ENTITY a "x">]><sst{NS}><si><t>S.</t></si></sst>"#)))]
#[case::comments(Xlsx::with_rows("").sheet_part(
    1, &format!("{REL}comments"), "xl/comments1.xml", Some(&part_type("comments")),
    format!(r#"<!DOCTYPE comments [<!ENTITY a "x">]><comments{NS}/>"#).as_bytes()))]
fn an_internal_subset_in_any_part_is_refused(#[case] xlsx: Xlsx) {
    assert_eq!(failed(&xlsx.build()), Failure::Malformed);
}

/// A DOCTYPE without an internal subset is skipped and its part is read.
#[rstest]
#[case::sheet(Xlsx::new().sheet(1, "S", &format!(
    "<!DOCTYPE worksheet>{}", sheet_xml(&row(1, &inline("A1", "S.")), ""))))]
#[case::strings(Xlsx::with_rows(&row(1, &shared("A1", 0))).strings_part(&format!(
    "<!DOCTYPE sst><sst{NS}><si><t>S.</t></si></sst>")))]
fn a_doctype_without_an_internal_subset_is_skipped(#[case] xlsx: Xlsx) {
    assert_eq!(texts(&read(&xlsx.build())), [("S.", "cell")]);
}

#[test]
fn an_encrypted_entry_gives_encrypted() {
    let mut item = Item::stored(b"xl/workbook.xml", b"<workbook/>");
    item.flags = 1;
    assert_eq!(failed(&build(&[item])), Failure::Encrypted);
}

#[test]
fn a_workbook_with_no_text_cells_is_empty() {
    let cells = r#"<c r="A1"><v>1</v></c><c r="B1" t="str"><f>A1</f><v>x</v></c>"#;
    let extraction = read(&Xlsx::with_rows(&row(1, cells)).build());
    assert_eq!(extraction.outcome, ReadOutcome::Empty);
    assert_eq!(extraction.segments, []);
}

#[test]
fn a_workbook_with_no_sheets_is_empty() {
    let extraction = read(&Xlsx::new().build());
    assert_eq!(extraction.outcome, ReadOutcome::Empty);
}

/// A one-cell anchor around `object`.
fn one_cell_anchor(object: &str) -> String {
    format!(
        r#"<xdr:oneCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>0</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="10" cy="10"/>{object}<xdr:clientData/></xdr:oneCellAnchor>"#
    )
}

/// An absolute anchor around a group whose `cNvPr` id is `id` and that holds `inner`.
fn grouped(id: u32, inner: &str) -> String {
    format!(
        r#"<xdr:absoluteAnchor><xdr:pos x="0" y="0"/><xdr:ext cx="10" cy="10"/><xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="{id}" name="Group {id}"/><xdr:cNvGrpSpPr/></xdr:nvGrpSpPr><xdr:grpSpPr/>{inner}</xdr:grpSp><xdr:clientData/></xdr:absoluteAnchor>"#
    )
}

/// A sheet with the cell `Cell.` and `rest` after its `sheetData`, whose drawing holds
/// `anchors`, relates the charts `charts` (each `(id, target, external)`) and whose package
/// holds the chart part `xl/charts/chart1.xml` with the XML `chart`, when given.
fn drawn(rest: &str, anchors: &str, charts: &[(&str, &str, bool)], chart: Option<&str>) -> Xlsx {
    let kind = format!("{REL}chart");
    let rels: Vec<(&str, &str, &str, bool)> = charts
        .iter()
        .map(|(id, target, external)| (*id, kind.as_str(), *target, *external))
        .collect();
    let mut xlsx = Xlsx::new()
        .sheet(
            1,
            "Sheet1",
            &sheet_xml(&row(1, &inline("A1", "Cell.")), rest),
        )
        .drawing(1, &drawing_xml(anchors));
    if !rels.is_empty() {
        xlsx = xlsx.entry(
            "xl/drawings/_rels/drawing1.xml.rels",
            None,
            rels_xml(&rels).as_bytes(),
        );
    }
    if let Some(chart) = chart {
        xlsx = xlsx.entry("xl/charts/chart1.xml", Some(CHART_TYPE), chart.as_bytes());
    }
    xlsx
}

/// The `<drawing>` element that names the first relationship of a sheet.
const DRAWING: &str = r#"<drawing r:id="rId1"/>"#;

/// A shape, a text box and a shape inside a group, under each kind of anchor, are read
/// after the sheet's cells, headers, comments and data validations, with locators that
/// carry the drawing part, and the drawing gives no unsupported entry.
#[test]
fn drawing_shapes_and_text_boxes_are_read_after_the_sheet_text() {
    let rest = concat!(
        r#"<dataValidations count="1"><dataValidation type="list" sqref="B2:B9" prompt="Pick one."><formula1>$D$1:$D$3</formula1></dataValidation></dataValidations>"#,
        "<headerFooter><oddHeader>Head.</oddHeader></headerFooter>",
        r#"<drawing r:id="rId2"/>"#,
    );
    let anchors = [
        anchor(&text_shape(2, "Shape text.")),
        one_cell_anchor(&text_shape(3, "Box text.")),
        grouped(4, &text_shape(5, "Grouped text.")),
    ]
    .concat();
    let xlsx = Xlsx::new()
        .sheet(
            1,
            "Sheet1",
            &sheet_xml(&row(1, &inline("A1", "Cell.")), rest),
        )
        .comments(1, &note("A1", "Note."))
        .drawing(1, &drawing_xml(&anchors));
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Cell.", "cell"),
            ("Head.", "header"),
            ("Note.", "comment"),
            ("Pick one.", "body"),
            ("Shape text.", "body"),
            ("Box text.", "body"),
            ("Grouped text.", "body"),
        ]
    );
    assert_eq!(
        locators(&extraction),
        [
            "xl/worksheets/sheet1.xml#A1",
            "xl/worksheets/sheet1.xml#headerFooter/oddHeader",
            "xl/comments1.xml#A1",
            "xl/worksheets/sheet1.xml#dataValidation[sqref=B2:B9]@prompt",
            "xl/drawings/drawing1.xml#xdr:sp[@id=2]/a:p[1]",
            "xl/drawings/drawing1.xml#xdr:sp[@id=3]/a:p[1]",
            "xl/drawings/drawing1.xml#xdr:sp[@id=5]/a:p[1]",
        ]
    );
    assert_eq!(skipped(&extraction), Vec::<&str>::new());
}

/// The chart title is a heading and each axis title is body text, with locators that
/// carry the chart part. A chart that holds only titles and cell references counts as
/// read, with the drawing.
#[test]
fn chart_and_axis_titles_are_read() {
    let chart = chart_xml(&format!(
        "{}{}",
        rich_title("Revenue by year"),
        plot_area("", &rich_title("Year"), &rich_title("Revenue"))
    ));
    let xlsx = drawn(
        DRAWING,
        &anchor(&chart_frame(2, "rId1")),
        &[("rId1", "../charts/chart1.xml", false)],
        Some(&chart),
    );
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Cell.", "cell"),
            ("Revenue by year", "heading"),
            ("Year", "body"),
            ("Revenue", "body"),
        ]
    );
    assert_eq!(
        locators(&extraction)[1..],
        [
            "xl/charts/chart1.xml#c:title/a:p[1]",
            "xl/charts/chart1.xml#c:catAx[1]/c:title/a:p[1]",
            "xl/charts/chart1.xml#c:valAx[1]/c:title/a:p[1]",
        ]
    );
    assert_eq!(skipped(&extraction), Vec::<&str>::new());
}

/// The planted text of an extension, shaped like a cached cell reference.
const PLANTED: &str = "<c:extLst><c:ext uri=\"{x}\"><c:strRef><c:f>Sheet1!$A$9</c:f><c:strCache><c:pt idx=\"0\"><c:v>Planted prose.</c:v></c:pt></c:strCache></c:strRef></c:ext></c:extLst>";

/// Text that the reader does not account for leaves the chart part reported, whatever its
/// shape: a cached reference planted in an extension, at any level, prose in a data label
/// or a literal series name, and an extension inside a reference (threat model C11).
#[rstest]
#[case::chart_space_extension(chart_xml(&rich_title("T")).replace("</c:chartSpace>", &format!("{PLANTED}</c:chartSpace>")))]
#[case::chart_extension(chart_xml(&format!("{}{PLANTED}", rich_title("T"))))]
#[case::series_extension(chart_xml(&plot_area(PLANTED, "", "")))]
#[case::title_extension(chart_xml(&rich_title("T").replace("</c:title>", &format!("{PLANTED}</c:title>"))))]
#[case::reference_extension(chart_xml(&ref_title("Sheet1!$A$1", "Cached").replace("</c:strCache>", "</c:strCache><c:extLst><c:ext uri=\"{x}\"><c:v>Planted prose.</c:v></c:ext></c:extLst>")))]
#[case::data_label(chart_xml(&plot_area("<c:dLbls><c:dLbl><c:idx val=\"0\"/><c:tx><c:rich><a:p><a:r><a:t>Planted prose.</a:t></a:r></a:p></c:rich></c:tx></c:dLbl></c:dLbls>", "", "")))]
#[case::literal_series_name(chart_xml(&plot_area("<c:tx><c:v>Planted prose.</c:v></c:tx>", "", "")))]
#[case::title_reference_without_formula(chart_xml(&ref_title("x", "Planted prose.").replace("<c:f>x</c:f>", "")))]
#[case::title_reference_with_empty_formula(chart_xml(&ref_title("", "Planted prose.")))]
#[case::title_reference_with_blank_formula(chart_xml(&ref_title(" ", "Planted prose.")))]
#[case::series_reference_without_formula(chart_xml(&plot_area("", "", "").replace("<c:f>Sheet1!$B$1</c:f>", "").replace("Sales", "Planted prose.")))]
#[case::unknown_element_in_a_cache(chart_xml(&ref_title("Sheet1!$A$1", "Cached").replace("<c:strCache>", "<c:strCache><c:note>Planted prose.</c:note>")))]
fn text_the_reader_does_not_account_for_leaves_the_chart_reported(#[case] chart: String) {
    let xlsx = drawn(
        DRAWING,
        &anchor(&chart_frame(2, "rId1")),
        &[("rId1", "../charts/chart1.xml", false)],
        Some(&chart),
    );
    let extraction = read(&xlsx.build());
    assert_eq!(skipped(&extraction), ["xl/charts/chart1.xml"]);
    assert!(
        texts(&extraction)
            .iter()
            .all(|(text, _)| !text.contains("Planted")),
        "{:?}",
        texts(&extraction)
    );
}

/// A title given only as a cell reference is formula-backed: its cached text is not read,
/// as a formula cell's is not, and the chart counts as read.
#[test]
fn a_title_given_as_a_cell_reference_is_skipped() {
    let chart = chart_xml(&format!(
        "{}{}",
        ref_title("Sheet1!$A$1", "Cached title"),
        plot_area("", &ref_title("Sheet1!$A$2", "Cached axis"), "")
    ));
    let xlsx = drawn(
        DRAWING,
        &anchor(&chart_frame(2, "rId1")),
        &[("rId1", "../charts/chart1.xml", false)],
        Some(&chart),
    );
    let extraction = read(&xlsx.build());
    assert_eq!(texts(&extraction), [("Cell.", "cell")]);
    assert_eq!(skipped(&extraction), Vec::<&str>::new());
}

/// A drawing object that holds text the reader does not read, such as the alternate text
/// of a picture or a `SmartArt` frame, leaves the drawing reported; its shape text is
/// still read. A picture without alternate text holds no prose (threat model C11).
#[rstest]
#[case::picture_alt_text(
    r#"<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="3" name="Picture 3" descr="A photo of the team."/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="rId9"/></xdr:blipFill><xdr:spPr/></xdr:pic>"#,
    &["xl/drawings/drawing1.xml"]
)]
#[case::smartart(
    r#"<xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="3" name="Diagram 3"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/diagram"/></a:graphic></xdr:graphicFrame>"#,
    &["xl/drawings/drawing1.xml"]
)]
#[case::shape_alt_text(
    r#"<xdr:sp><xdr:nvSpPr><xdr:cNvPr id="3" name="Shape 3" title="A caption only the drawing holds."/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr/></xdr:sp>"#,
    &["xl/drawings/drawing1.xml"]
)]
#[case::picture_without_alt_text(
    r#"<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="3" name="Picture 3" descr=""/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="rId9"/></xdr:blipFill><xdr:spPr/></xdr:pic>"#,
    &[]
)]
fn unread_drawing_content_leaves_the_drawing_reported(
    #[case] object: &str,
    #[case] expected: &[&str],
) {
    let anchors = format!(
        "{}{}",
        anchor(&text_shape(2, "Shape text.")),
        anchor(object)
    );
    let extraction = read(&drawn(DRAWING, &anchors, &[], None).build());
    assert_eq!(
        texts(&extraction),
        [("Cell.", "cell"), ("Shape text.", "body")]
    );
    assert_eq!(skipped(&extraction), expected);
}

/// An external chart target is never followed, so the drawing that names it stays
/// reported; its shapes are still read.
#[test]
fn an_external_chart_is_not_followed() {
    let anchors = format!(
        "{}{}",
        anchor(&text_shape(2, "Shape text.")),
        anchor(&chart_frame(3, "rId1"))
    );
    let xlsx = drawn(
        DRAWING,
        &anchors,
        &[("rId1", "http://127.0.0.1:9/chart1.xml", true)],
        None,
    );
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [("Cell.", "cell"), ("Shape text.", "body")]
    );
    assert_eq!(skipped(&extraction), ["xl/drawings/drawing1.xml"]);
}

/// An external drawing target is never followed.
#[test]
fn an_external_drawing_is_not_followed() {
    let xlsx = Xlsx::new()
        .sheet(
            1,
            "Sheet1",
            &sheet_xml(&row(1, &inline("A1", "Cell.")), DRAWING),
        )
        .sheet_rel(
            1,
            &format!("{REL}drawing"),
            "http://127.0.0.1:9/drawing1.xml",
            true,
        );
    let extraction = read(&xlsx.build());
    assert_eq!(texts(&extraction), [("Cell.", "cell")]);
    assert_eq!(skipped(&extraction), Vec::<&str>::new());
}

/// A drawing that two sheets share, and a chart that two frames share, are read once.
#[test]
fn a_shared_drawing_and_a_shared_chart_are_read_once() {
    let anchors = format!(
        "{}{}{}",
        anchor(&text_shape(2, "Shape text.")),
        anchor(&chart_frame(3, "rId1")),
        anchor(&chart_frame(4, "rId2"))
    );
    let chart = chart_xml(&rich_title("Title."));
    let xlsx = drawn(
        DRAWING,
        &anchors,
        &[
            ("rId1", "../charts/chart1.xml", false),
            ("rId2", "/xl/charts/chart1.xml", false),
        ],
        Some(&chart),
    )
    .sheet(2, "Sheet2", &sheet_xml("", DRAWING))
    .sheet_rel(
        2,
        &format!("{REL}drawing"),
        "/xl/drawings/drawing1.xml",
        false,
    );
    let extraction = read(&xlsx.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Cell.", "cell"),
            ("Shape text.", "body"),
            ("Title.", "heading")
        ]
    );
    assert_eq!(skipped(&extraction), Vec::<&str>::new());
}

/// A sheet whose `dataValidations` holds `inner`.
fn validated(inner: &str) -> Xlsx {
    Xlsx::new().sheet(
        1,
        "Sheet1",
        &sheet_xml(
            "",
            &format!(r#"<dataValidations count="1">{inner}</dataValidations>"#),
        ),
    )
}

/// Each non-empty prose attribute of a data validation is one body segment, in the order
/// prompt title, prompt, error title, error, with a locator that carries the sheet part
/// and the validation's `sqref`. Escapes decode as in cell text.
#[test]
fn a_data_validation_gives_its_prompt_and_error_text() {
    let extraction = read(&validated(concat!(
        r#"<dataValidation type="list" allowBlank="1" showInputMessage="1" showErrorMessage="1" "#,
        r#"errorTitle="Wrong value" error="Pick a listed value._x000A_Try again." "#,
        r#"promptTitle="Choose" prompt="Pick from the list." sqref="B2:B9">"#,
        "<formula1>$D$1:$D$3</formula1></dataValidation>",
    ))
    .build());
    assert_eq!(
        texts(&extraction),
        [
            ("Choose", "body"),
            ("Pick from the list.", "body"),
            ("Wrong value", "body"),
            ("Pick a listed value.\nTry again.", "body"),
        ]
    );
    let at = "xl/worksheets/sheet1.xml#dataValidation[sqref=B2:B9]";
    assert_eq!(
        locators(&extraction),
        [
            format!("{at}@promptTitle"),
            format!("{at}@prompt"),
            format!("{at}@errorTitle"),
            format!("{at}@error"),
        ]
    );
}

/// Empty or absent prose attributes give nothing.
#[test]
fn a_data_validation_with_empty_text_gives_nothing() {
    let extraction = read(&validated(concat!(
        r#"<dataValidation type="list" promptTitle="" prompt="" errorTitle="" error="" sqref="B2"/>"#,
        r#"<dataValidation type="whole" sqref="C2"/>"#,
    ))
    .build());
    assert_eq!(extraction.outcome, ReadOutcome::Empty);
    assert_eq!(skipped(&extraction), Vec::<&str>::new());
}

/// A validation whose `sqref` an earlier one used is named by its position.
#[test]
fn a_repeated_sqref_gives_the_position() {
    let extraction = read(
        &validated(concat!(
            r#"<dataValidation prompt="First." sqref="B2"/>"#,
            r#"<dataValidation prompt="Second." sqref="B2"/>"#,
        ))
        .build(),
    );
    assert_eq!(
        locators(&extraction),
        [
            "xl/worksheets/sheet1.xml#dataValidation[sqref=B2]@prompt",
            "xl/worksheets/sheet1.xml#dataValidation[2]@prompt",
        ]
    );
}

/// A shape whose text links to a cell holds a cached copy of that cell, which may sit on a
/// sheet the reader does not read. The reader does not read the cached text, so the drawing
/// stays reported (threat model C11).
#[test]
fn a_shape_linked_to_a_cell_leaves_the_drawing_reported() {
    let linked = text_shape(2, "Cached cell text.").replacen(
        r#"textlink="""#,
        r#"textlink="Hidden!$A$1""#,
        1,
    );
    let extraction = read(&drawn(DRAWING, &anchor(&linked), &[], None).build());
    assert_eq!(texts(&extraction), [("Cell.", "cell")]);
    assert_eq!(skipped(&extraction), ["xl/drawings/drawing1.xml"]);
}

/// C5: the parts of one container share one `xml-nodes` budget, and a part that the read
/// does not charge would let the total pass one node short.
#[test]
fn the_parts_of_a_container_share_one_node_budget() {
    let bytes = Xlsx::with_rows(&row(1, &inline("A1", "Cell.")))
        .comments(1, &note("A1", "A note."))
        .strings(&["Text."])
        .build();
    assert_tight_node_budget(BinaryFormat::Xlsx, &bytes);
}

/// A mixed-shape VML drawing that two relationships target is inspected, and its nodes
/// charged, once.
#[test]
fn a_vml_drawing_that_two_relationships_target_is_charged_once() {
    let vml = vml(&format!("{}{}", vml_shape("Note"), vml_shape("Button")));
    let bytes = commented_with_vml(&vml)
        .sheet_rel(
            1,
            &format!("{REL}vmlDrawing"),
            "/xl/drawings/vmlDrawing1.vml",
            false,
        )
        .build();
    assert_tight_node_budget(BinaryFormat::Xlsx, &bytes);
}
