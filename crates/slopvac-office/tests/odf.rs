//! The `OpenDocument` extractor: one fixture per format and part, the accepted view of
//! tracked changes, the locator scheme, the templates, the package checks, and the threat
//! cases (threat model C2, C5, C7, C11, TM-67 and TM-76). Every reply passes through the
//! contract validator.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

mod fixture;

use std::collections::HashSet;

use fixture::odf::{self, MANIFEST, ODP, ODS, ODT, OTP, OTS, OTT, Odf, cell, p, row, sheet};
use fixture::xml_nodes;
use rstest::rstest;
use slopvac_extract::{
    BinaryFormat, BudgetName, Extraction, Extractor, Failure, MAX_TEXT_BYTES, OriginKind, Outcome,
    ReadOutcome, Reply, validate,
};
use slopvac_office::{Limits, extract, extract_with};

/// Extract `bytes` as `format` and require the validator to accept a read result.
fn read(format: BinaryFormat, bytes: &[u8]) -> Extraction {
    let reply = extract(format, bytes);
    let Reply::Read(extraction) = reply.clone() else {
        panic!("expected a read result, got {reply:?}");
    };
    let outcome = validate(bytes.len() as u64, reply, Extractor::BuiltIn).expect("valid output");
    assert!(matches!(outcome, Outcome::Read(_)), "{outcome:?}");
    extraction
}

/// Extract `bytes` as `format` and require a failure that the validator accepts.
fn failed(format: BinaryFormat, bytes: &[u8]) -> Failure {
    let reply = extract(format, bytes);
    let Reply::Failed(failure) = reply.clone() else {
        panic!("expected a failure, got {reply:?}");
    };
    let outcome = validate(bytes.len() as u64, reply, Extractor::BuiltIn).expect("valid output");
    assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
    failure
}

/// The text and role of each segment, in order.
fn texts(extraction: &Extraction) -> Vec<(&str, &str)> {
    extraction
        .segments
        .iter()
        .map(|s| (s.text.as_str(), s.role.as_str()))
        .collect()
}

/// The text and locator of each segment, in order.
fn located(extraction: &Extraction) -> Vec<(&str, &str)> {
    extraction
        .segments
        .iter()
        .map(|s| (s.text.as_str(), s.locator.as_str()))
        .collect()
}

/// The part of each unsupported entry, in order.
fn skipped(extraction: &Extraction) -> Vec<&str> {
    extraction
        .unsupported
        .iter()
        .map(|u| u.part.as_str())
        .collect()
}

const FOOTNOTE: &str = r#"<text:note text:id="n1" text:note-class="footnote"><text:note-citation>1</text:note-citation><text:note-body><text:p>A footnote.</text:p></text:note-body></text:note>"#;
const ENDNOTE: &str = r#"<text:note text:id="n2" text:note-class="endnote"><text:note-citation>i</text:note-citation><text:note-body><text:p>An endnote.</text:p></text:note-body></text:note>"#;
const ANNOTATION: &str = "<office:annotation><dc:creator>Ann Author</dc:creator><dc:date>2024-01-02T03:04:05</dc:date><text:p>A remark.</text:p></office:annotation>";
const TEXT_BOX: &str = r#"<draw:frame draw:name="Frame1" text:anchor-type="as-char"><draw:text-box><text:p>In the box.</text:p></draw:text-box></draw:frame>"#;
const MASTER: &str = concat!(
    r#"<style:master-page style:name="Standard" style:page-layout-name="pm1">"#,
    "<style:header><text:p>A header.</text:p></style:header>",
    "<style:header-left><text:p>A left header.</text:p></style:header-left>",
    "<style:header-first><text:p>A first header.</text:p></style:header-first>",
    "<style:footer><text:p>A footer.</text:p></style:footer>",
    "<style:footer-left><text:p>A left footer.</text:p></style:footer-left>",
    "<style:footer-first><text:p>A first footer.</text:p></style:footer-first>",
    "</style:master-page>",
);

#[rstest]
#[case::heading_and_body(
    r#"<text:h text:outline-level="1">A title.</text:h><text:p>Body text.</text:p>"#,
    &[("A title.", "heading"), ("Body text.", "body")],
)]
#[case::spans_links_and_fields(
    r#"<text:p>One <text:span text:style-name="T1">two</text:span> <text:a xlink:href="https://example.com/">three</text:a>, page <text:page-number>4</text:page-number>.</text:p>"#,
    &[("One two three, page 4.", "body")],
)]
#[case::spaces_tabs_and_line_breaks(
    r#"<text:p>a<text:s/>b<text:s text:c="3"/>c<text:tab/>d<text:line-break/>e<text:soft-page-break/>f</text:p>"#,
    &[("a b   c\td\nef", "body")],
)]
#[case::white_space_collapses(
    "<text:p>\n   Several   words\n\tand  <text:span> more </text:span>  words.  \n</text:p>",
    &[("Several words and more words.", "body")],
)]
#[case::markers_hold_no_text(
    r#"<text:p>A<text:bookmark text:name="b0"/>B<text:bookmark-start text:name="b1"/>C<text:bookmark-end text:name="b1"/>D<text:reference-mark text:name="r0"/>E<text:reference-mark-start text:name="r1"/>F<text:reference-mark-end text:name="r1"/>G</text:p>"#,
    &[("ABCDEFG", "body")],
)]
#[case::list_items(
    "<text:list><text:list-item><text:p>First.</text:p></text:list-item><text:list-item><text:list><text:list-item><text:p>Nested.</text:p></text:list-item></text:list></text:list-item></text:list>",
    &[("First.", "list-item"), ("Nested.", "list-item")],
)]
#[case::table_cells(
    "<table:table><table:table-column/><table:table-row><table:table-cell><text:p>A cell.</text:p></table:table-cell></table:table-row></table:table>",
    &[("A cell.", "table-cell")],
)]
#[case::footnote_and_endnote(
    &format!("<text:p>Body{FOOTNOTE} and{ENDNOTE}.</text:p>"),
    &[("Body and.", "body"), ("A footnote.", "footnote"), ("An endnote.", "endnote")],
)]
#[case::annotation(
    &format!(r#"<text:p>Body{ANNOTATION} text.<office:annotation-end office:name="a"/></text:p>"#),
    &[("Body text.", "body"), ("A remark.", "comment")],
)]
#[case::text_box(
    &format!("<text:p>Anchor.{TEXT_BOX}</text:p>"),
    &[("Anchor.", "body"), ("In the box.", "text-box")],
)]
#[case::sections(
    r#"<text:section text:name="S"><text:p>In a section.</text:p></text:section>"#,
    &[("In a section.", "body")],
)]
fn odt_parts_are_read_with_their_roles(#[case] body: &str, #[case] expected: &[(&str, &str)]) {
    let extraction = read(BinaryFormat::Odt, &Odf::text(body).build());
    assert_eq!(texts(&extraction), expected);
    assert!(
        extraction.unsupported.is_empty(),
        "{:?}",
        extraction.unsupported
    );
}

#[test]
fn odt_master_page_headers_and_footers_are_read_from_styles() {
    let odt = Odf::text(&p("Body.")).master_styles(MASTER);
    let extraction = read(BinaryFormat::Odt, &odt.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Body.", "body"),
            ("A header.", "header"),
            ("A left header.", "header"),
            ("A first header.", "header"),
            ("A footer.", "footer"),
            ("A left footer.", "footer"),
            ("A first footer.", "footer"),
        ]
    );
    assert_eq!(extraction.segments[1].part, "styles.xml");
    assert_eq!(extraction.segments[1].locator, "styles.xml#text:p[1]");
    assert!(
        extraction.unsupported.is_empty(),
        "{:?}",
        extraction.unsupported
    );
}

#[test]
fn text_in_styles_outside_the_master_pages_is_not_read() {
    let odt = Odf::text(&p("Body.")).styles(&format!(
        "<office:document-styles{}><office:styles><style:style style:name=\"S\"><text:p>Not a page.</text:p></style:style></office:styles><office:master-styles>{MASTER}</office:master-styles></office:document-styles>",
        odf::NS
    ));
    let extraction = read(BinaryFormat::Odt, &odt.build());
    assert!(
        extraction.segments.iter().all(|s| s.text != "Not a page."),
        "{:?}",
        texts(&extraction)
    );
}

/// A paragraph in a note, an annotation or a text box is its own segment, and the
/// paragraph that holds it keeps only its own text.
#[test]
fn a_nested_paragraph_is_its_own_segment_and_absent_from_its_container() {
    let body = format!("<text:p>Outer{FOOTNOTE} words{ANNOTATION} here.{TEXT_BOX}</text:p>");
    let extraction = read(BinaryFormat::Odt, &Odf::text(&body).build());
    assert_eq!(
        texts(&extraction),
        [
            ("Outer words here.", "body"),
            ("A footnote.", "footnote"),
            ("A remark.", "comment"),
            ("In the box.", "text-box"),
        ]
    );
    let all: String = extraction
        .segments
        .iter()
        .map(|s| s.text.as_str())
        .collect();
    assert!(
        !all.contains("Ann Author") && !all.contains("2024"),
        "{all}"
    );
    assert!(!all.contains('1'), "the note citation is dropped: {all}");
}

#[test]
fn tracked_changes_give_the_accepted_view() {
    let body = concat!(
        "<text:tracked-changes>",
        r#"<text:changed-region text:id="c1"><text:deletion><office:change-info><dc:creator>Editor</dc:creator><dc:date>2024-01-01T00:00:00</dc:date></office:change-info><text:p>Deleted words.</text:p></text:deletion></text:changed-region>"#,
        r#"<text:changed-region text:id="c2"><text:insertion><office:change-info><dc:creator>Editor</dc:creator><dc:date>2024-01-01T00:00:00</dc:date></office:change-info></text:insertion></text:changed-region>"#,
        r#"<text:changed-region text:id="c3"><text:format-change><office:change-info><dc:creator>Editor</dc:creator><dc:date>2024-01-01T00:00:00</dc:date></office:change-info></text:format-change></text:changed-region>"#,
        "</text:tracked-changes>",
        r#"<text:p>Kept <text:change text:change-id="c1"/><text:change-start text:change-id="c2"/>inserted<text:change-end text:change-id="c2"/> text.</text:p>"#,
    );
    let extraction = read(BinaryFormat::Odt, &Odf::text(body).build());
    assert_eq!(texts(&extraction), [("Kept inserted text.", "body")]);
    let all: String = extraction
        .segments
        .iter()
        .map(|s| s.text.as_str())
        .collect();
    assert!(!all.contains("Deleted") && !all.contains("Editor"), "{all}");
    assert_eq!(all.matches("inserted").count(), 1);
}

const SLIDE: &str = concat!(
    r#"<presentation:header-decl presentation:name="hdr1">A deck header.</presentation:header-decl>"#,
    r#"<presentation:footer-decl presentation:name="ftr1">A deck footer.</presentation:footer-decl>"#,
    r#"<presentation:date-time-decl presentation:name="dtd1" presentation:source="fixed">2024-01-01</presentation:date-time-decl>"#,
    r#"<draw:page draw:name="Slide1" presentation:use-header-name="hdr1" presentation:use-footer-name="ftr1">"#,
    r#"<draw:frame presentation:class="title"><draw:text-box><text:p>A slide title.</text:p></draw:text-box></draw:frame>"#,
    r#"<draw:frame presentation:class="outline"><draw:text-box><text:list><text:list-item><text:p>A point.</text:p></text:list-item></text:list></draw:text-box></draw:frame>"#,
    r#"<draw:frame draw:name="Box"><draw:text-box><text:p>A free box.</text:p></draw:text-box></draw:frame>"#,
    r#"<draw:custom-shape draw:name="Shape"><text:p>Shape text.</text:p></draw:custom-shape>"#,
    "<draw:frame><table:table><table:table-row><table:table-cell><text:p>A slide cell.</text:p></table:table-cell></table:table-row></table:table></draw:frame>",
    r#"<presentation:notes><draw:page-thumbnail draw:page-number="1"/><draw:frame presentation:class="notes"><draw:text-box><text:p>Speaker notes.</text:p></draw:text-box></draw:frame></presentation:notes>"#,
    "</draw:page>",
);

#[test]
fn odp_slides_notes_and_declarations_are_read_with_their_roles() {
    let extraction = read(BinaryFormat::Odp, &Odf::presentation(SLIDE).build());
    assert_eq!(
        texts(&extraction),
        [
            ("A deck header.", "header"),
            ("A deck footer.", "footer"),
            ("A slide title.", "body"),
            ("A point.", "list-item"),
            ("A free box.", "text-box"),
            ("Shape text.", "text-box"),
            ("A slide cell.", "table-cell"),
            ("Speaker notes.", "notes"),
        ]
    );
    let locators: Vec<&str> = extraction
        .segments
        .iter()
        .map(|s| s.locator.as_str())
        .collect();
    assert_eq!(
        locators,
        [
            "content.xml#presentation:header-decl[1]",
            "content.xml#presentation:footer-decl[1]",
            "content.xml#text:p[1]",
            "content.xml#text:p[2]",
            "content.xml#text:p[3]",
            "content.xml#text:p[4]",
            "content.xml#text:p[5]",
            "content.xml#text:p[6]",
        ]
    );
}

#[test]
fn odp_master_styles_are_one_unsupported_entry() {
    let odp = Odf::presentation(SLIDE).master_styles(
        r#"<style:master-page style:name="M"><draw:frame presentation:class="title"><draw:text-box><text:p>Master title.</text:p></draw:text-box></draw:frame></style:master-page>"#,
    );
    let extraction = read(BinaryFormat::Odp, &odp.build());
    assert!(extraction.segments.iter().all(|s| s.part == "content.xml"));
    let entries: Vec<(&str, Option<&str>)> = extraction
        .unsupported
        .iter()
        .map(|u| (u.part.as_str(), u.media_type.as_deref()))
        .collect();
    assert_eq!(entries, [("styles.xml", Some("text/xml"))]);
}

#[test]
fn ods_text_cells_and_their_annotations_are_read() {
    let rows = [
        row(concat!(
            r#"<table:table-cell office:value-type="string"><text:p>A text cell.</text:p></table:table-cell>"#,
            r#"<table:table-cell office:value-type="string"><text:p>First line.</text:p><text:p>Second line.</text:p></table:table-cell>"#,
            r#"<table:table-cell table:number-columns-spanned="2" office:value-type="string"><text:p>Merged.</text:p></table:table-cell>"#,
            r#"<table:covered-table-cell office:value-type="string"><text:p>Covered.</text:p></table:covered-table-cell>"#,
        )),
        row(concat!(
            r#"<table:table-cell office:value-type="string"><office:annotation><dc:creator>Ann Author</dc:creator><dc:date>2024-01-02T03:04:05</dc:date><text:p>A cell note.</text:p><text:p>More note.</text:p></office:annotation><text:p>Noted.</text:p></table:table-cell>"#,
            "<table:table-cell><office:annotation><text:p>A note on an empty cell.</text:p></office:annotation></table:table-cell>",
        )),
    ]
    .concat();
    let extraction = read(
        BinaryFormat::Ods,
        &Odf::spreadsheet(&sheet(&format!(
            r#"<table:table-column table:number-columns-repeated="4"/>{rows}"#
        )))
        .build(),
    );
    assert_eq!(
        texts(&extraction),
        [
            ("A text cell.", "cell"),
            ("First line.\nSecond line.", "cell"),
            ("Merged.", "cell"),
            ("Noted.", "cell"),
            ("A cell note.\nMore note.", "comment"),
            ("A note on an empty cell.", "comment"),
        ]
    );
    assert_eq!(
        located(&extraction)
            .into_iter()
            .map(|(_, l)| l)
            .collect::<Vec<_>>(),
        [
            "content.xml#table[1]/A1",
            "content.xml#table[1]/B1",
            "content.xml#table[1]/C1",
            "content.xml#table[1]/A2",
            "content.xml#table[1]/A2/office:annotation",
            "content.xml#table[1]/B2/office:annotation",
        ]
    );
}

#[rstest]
#[case::string_formula(
    r#"<table:table-cell table:formula="of:=&quot;Formula text.&quot;" office:value-type="string" office:string-value="Formula text."><text:p>Formula text.</text:p></table:table-cell>"#
)]
#[case::float_formula(
    r#"<table:table-cell table:formula="of:=1+2" office:value-type="float" office:value="3"><text:p>3</text:p></table:table-cell>"#
)]
#[case::float(r#"<table:table-cell office:value-type="float" office:value="1.5"><text:p>1.5</text:p></table:table-cell>"#)]
#[case::percentage(r#"<table:table-cell office:value-type="percentage" office:value="0.5"><text:p>50%</text:p></table:table-cell>"#)]
#[case::currency(r#"<table:table-cell office:value-type="currency" office:currency="EUR" office:value="2"><text:p>2.00 EUR</text:p></table:table-cell>"#)]
#[case::date(r#"<table:table-cell office:value-type="date" office:date-value="2024-01-01"><text:p>Monday, January 1</text:p></table:table-cell>"#)]
#[case::time(r#"<table:table-cell office:value-type="time" office:time-value="PT01H00M00S"><text:p>01:00 AM</text:p></table:table-cell>"#)]
#[case::boolean(r#"<table:table-cell office:value-type="boolean" office:boolean-value="true"><text:p>TRUE</text:p></table:table-cell>"#)]
#[case::no_type("<table:table-cell><text:p>Untyped.</text:p></table:table-cell>")]
fn ods_cells_that_are_not_text_are_skipped(#[case] skipped_cell: &str) {
    let rows = row(&format!("{skipped_cell}{}", cell("Text.")));
    let extraction = read(BinaryFormat::Ods, &Odf::spreadsheet(&sheet(&rows)).build());
    assert_eq!(located(&extraction), [("Text.", "content.xml#table[1]/B1")]);
}

#[test]
fn ods_master_page_headers_and_footers_are_read() {
    let master = concat!(
        r#"<style:master-page style:name="Default" style:page-layout-name="pm1">"#,
        "<style:header><style:region-left><text:p>Left.</text:p></style:region-left><style:region-right><text:p>Right.</text:p></style:region-right></style:header>",
        "<style:footer><text:p>Page <text:page-number>1</text:page-number></text:p></style:footer>",
        "</style:master-page>",
    );
    let ods = Odf::spreadsheet(&sheet(&row(&cell("Cell.")))).master_styles(master);
    let extraction = read(BinaryFormat::Ods, &ods.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Cell.", "cell"),
            ("Left.", "header"),
            ("Right.", "header"),
            ("Page 1", "footer"),
        ]
    );
}

const HIDDEN_STYLES: &str = concat!(
    r#"<style:style style:name="ta1" style:family="table"><style:table-properties table:display="true"/></style:style>"#,
    r#"<style:style style:name="ta2" style:family="table"><style:table-properties table:display="false"/></style:style>"#,
    r#"<style:style style:name="ta2" style:family="paragraph"/>"#,
);

#[test]
fn hidden_sheets_are_skipped_with_one_notice() {
    let tables = [
        format!(
            r#"<table:table table:name="Hidden" table:style-name="ta2">{}</table:table>"#,
            row(&cell("Secret."))
        ),
        format!(
            r#"<table:table table:name="Shown" table:style-name="ta1">{}</table:table>"#,
            row(&cell("Shown."))
        ),
        format!(
            r#"<table:table table:name="Also hidden" table:style-name="ta2">{}</table:table>"#,
            row(&cell("Also secret."))
        ),
    ]
    .concat();
    let ods = Odf::spreadsheet(&tables).automatic_styles(HIDDEN_STYLES);
    let extraction = read(BinaryFormat::Ods, &ods.build());
    assert_eq!(
        located(&extraction),
        [("Shown.", "content.xml#table[2]/A1")]
    );
    assert_eq!(skipped(&extraction), ["content.xml"]);
    assert_eq!(extraction.unsupported[0].locator, None);
}

#[test]
fn a_repeated_text_cell_gives_one_segment_per_occurrence() {
    let rows = format!(
        r#"<table:table-row table:number-rows-repeated="2"><table:table-cell table:number-columns-repeated="2"/><table:table-cell table:number-columns-repeated="2" office:value-type="string"><text:p>Repeated.</text:p></table:table-cell><table:table-cell table:number-columns-repeated="3"/>{}</table:table-row>{}"#,
        cell("After."),
        row(&cell("Below.")),
    );
    let extraction = read(BinaryFormat::Ods, &Odf::spreadsheet(&sheet(&rows)).build());
    assert_eq!(
        located(&extraction),
        [
            ("Repeated.", "content.xml#table[1]/C1"),
            ("Repeated.", "content.xml#table[1]/D1"),
            ("After.", "content.xml#table[1]/H1"),
            ("Repeated.", "content.xml#table[1]/C2"),
            ("Repeated.", "content.xml#table[1]/D2"),
            ("After.", "content.xml#table[1]/H2"),
            ("Below.", "content.xml#table[1]/A3"),
        ]
    );
    let spans: HashSet<_> = extraction.segments[..2].iter().map(|s| s.span).collect();
    assert_eq!(spans.len(), 1, "occurrences of one cell share its span");
    // Only the first occurrence sits where the element is; the copies name grid places.
    let kinds: Vec<_> = extraction
        .segments
        .iter()
        .map(|s| (s.locator.as_str(), s.kind.as_deref()))
        .collect();
    let element = Some(OriginKind::Element.as_str());
    assert_eq!(
        kinds,
        [
            ("content.xml#table[1]/C1", element),
            ("content.xml#table[1]/D1", None),
            ("content.xml#table[1]/H1", element),
            ("content.xml#table[1]/C2", None),
            ("content.xml#table[1]/D2", None),
            ("content.xml#table[1]/H2", None),
            ("content.xml#table[1]/A3", element),
        ]
    );
}

#[test]
fn rows_in_groups_and_header_rows_count_in_order() {
    let rows = format!(
        "<table:table-header-rows>{}</table:table-header-rows><table:table-row-group>{}<table:table-rows>{}</table:table-rows></table:table-row-group>",
        row(&cell("One.")),
        row(&cell("Two.")),
        row(&cell("Three.")),
    );
    let extraction = read(BinaryFormat::Ods, &Odf::spreadsheet(&sheet(&rows)).build());
    assert_eq!(
        located(&extraction),
        [
            ("One.", "content.xml#table[1]/A1"),
            ("Two.", "content.xml#table[1]/A2"),
            ("Three.", "content.xml#table[1]/A3"),
        ]
    );
}

/// A 64 KiB text cell repeated over every column of every row passes the text budget long
/// before the repeat count ends, and the read fails on it.
#[test]
fn a_huge_repeat_count_fails_on_the_budget() {
    let text = "x".repeat(64 * 1024);
    let rows = format!(
        r#"<table:table-row table:number-rows-repeated="1048576"><table:table-cell table:number-columns-repeated="16384" office:value-type="string"><text:p>{text}</text:p></table:table-cell></table:table-row>"#
    );
    assert_eq!(
        failed(BinaryFormat::Ods, &Odf::spreadsheet(&sheet(&rows)).build()),
        Failure::Budget {
            budget: BudgetName::Text,
            limit: MAX_TEXT_BYTES,
        }
    );
}

#[test]
fn a_huge_run_of_repeated_empty_cells_gives_no_segment() {
    let rows = concat!(
        r#"<table:table-row table:number-rows-repeated="1048575"><table:table-cell table:number-columns-repeated="16384"/></table:table-row>"#,
        r#"<table:table-row><table:table-cell table:number-columns-repeated="16383"/><table:table-cell office:value-type="string"><text:p>Last.</text:p></table:table-cell></table:table-row>"#,
        r#"<table:table-row table:number-rows-repeated="1048576"><table:table-cell table:number-columns-repeated="1048576"/></table:table-row>"#,
    );
    let extraction = read(BinaryFormat::Ods, &Odf::spreadsheet(&sheet(rows)).build());
    assert_eq!(
        located(&extraction),
        [("Last.", "content.xml#table[1]/XFD1048576")]
    );
}

#[rstest]
#[case::column(
    r#"<table:table-row><table:table-cell table:number-columns-repeated="16384"/><table:table-cell office:value-type="string"><text:p>Too far.</text:p></table:table-cell></table:table-row>"#
)]
#[case::row(
    r#"<table:table-row table:number-rows-repeated="1048576"><table:table-cell/></table:table-row><table:table-row><table:table-cell office:value-type="string"><text:p>Too far.</text:p></table:table-cell></table:table-row>"#
)]
#[case::zero_repeat(
    r#"<table:table-row><table:table-cell table:number-columns-repeated="0" office:value-type="string"><text:p>Zero.</text:p></table:table-cell></table:table-row>"#
)]
#[case::bad_repeat(
    r#"<table:table-row table:number-rows-repeated="two"><table:table-cell/></table:table-row>"#
)]
fn a_cell_past_the_sheet_or_a_bad_repeat_is_malformed(#[case] rows: &str) {
    assert_eq!(
        failed(BinaryFormat::Ods, &Odf::spreadsheet(&sheet(rows)).build()),
        Failure::Malformed
    );
}

#[rstest]
#[case::odt(BinaryFormat::Odt, ODT, OTT)]
#[case::odp(BinaryFormat::Odp, ODP, OTP)]
#[case::ods(BinaryFormat::Ods, ODS, OTS)]
fn a_template_reads_like_its_document_form(
    #[case] format: BinaryFormat,
    #[case] document: &str,
    #[case] template: &str,
) {
    let package = |mimetype: &str| {
        match format {
            BinaryFormat::Odt => Odf::text(&p("Text.")),
            BinaryFormat::Odp => Odf::presentation(&format!(
                "<draw:page><draw:custom-shape>{}</draw:custom-shape></draw:page>",
                p("Text.")
            )),
            _ => Odf::spreadsheet(&sheet(&row(&cell("Text.")))),
        }
        .mimetype(mimetype)
        .stored()
        .build()
    };
    let doc = read(format, &package(document));
    let tmpl = read(format, &package(template));
    assert_eq!(texts(&doc), texts(&tmpl));
    assert_eq!(located(&doc), located(&tmpl));
    assert_eq!(texts(&doc).len(), 1);
}

#[rstest]
#[case::deflated(Odf::text(&p("Text.")).deflated_mimetype())]
#[case::missing(Odf::text(&p("Text.")).no_mimetype())]
#[case::not_first(Odf::text(&p("Text.")).mimetype_last())]
#[case::another_format(Odf::text(&p("Text.")).mimetype(ODS))]
#[case::trailing_newline(Odf::text(&p("Text.")).mimetype("application/vnd.oasis.opendocument.text\n"))]
#[case::no_manifest(Odf::text(&p("Text.")).manifest(None))]
#[case::manifest_root(Odf::text(&p("Text.")).manifest(Some(&format!(r#"<manifest:file-entry xmlns:manifest="{MANIFEST}"/>"#))))]
fn a_package_check_failure_is_malformed(#[case] odf: Odf) {
    assert_eq!(failed(BinaryFormat::Odt, &odf.build()), Failure::Malformed);
}

#[test]
fn a_body_of_another_format_is_malformed() {
    let presentation = Odf::presentation(&p("Text.")).mimetype(ODT);
    assert_eq!(
        failed(BinaryFormat::Odt, &presentation.build()),
        Failure::Malformed
    );
    let styles_root = Odf::text("").content(&format!(
        "<office:document-styles{}><office:body><office:text>{}</office:text></office:body></office:document-styles>",
        odf::NS,
        p("Text.")
    ));
    assert_eq!(
        failed(BinaryFormat::Odt, &styles_root.build()),
        Failure::Malformed
    );
}

/// An encrypted entry fails as `binary-encrypted` before any text part is parsed: the
/// encrypted bytes of `content.xml` are not XML.
#[test]
fn encryption_data_in_the_manifest_is_encrypted() {
    let odt = Odf::text("")
        .content("\u{1}\u{2} not xml")
        .manifest_entry(concat!(
            r#"<manifest:file-entry manifest:full-path="Object 1/content.xml" manifest:media-type="text/xml" manifest:size="10">"#,
            r#"<manifest:encryption-data manifest:checksum-type="SHA1/1K" manifest:checksum="AAAA">"#,
            r#"<manifest:algorithm manifest:algorithm-name="Blowfish CFB" manifest:initialisation-vector="AAAA"/>"#,
            r#"<manifest:key-derivation manifest:key-derivation-name="PBKDF2" manifest:iteration-count="1024" manifest:salt="AAAA"/>"#,
            "</manifest:encryption-data></manifest:file-entry>",
        ));
    assert_eq!(failed(BinaryFormat::Odt, &odt.build()), Failure::Encrypted);
}

/// TM-67 and TM-76 shapes: links stay inert text, an embedded object and each other entry
/// that may hold prose is named once, and the entries that hold none stay quiet.
#[test]
fn embedded_objects_are_not_followed_and_quiet_entries_give_no_notice() {
    let body = concat!(
        r#"<text:p><text:a xlink:type="simple" xlink:href="http://127.0.0.1:9/x">A link.</text:a></text:p>"#,
        r#"<text:p><draw:frame><draw:image xlink:href="file:///etc/passwd"/></draw:frame></text:p>"#,
        r#"<text:p><draw:frame><draw:object xlink:href="./Object 1"/></draw:frame></text:p>"#,
    );
    let odt = Odf::text(body)
        .manifest_entry(r#"<manifest:file-entry manifest:full-path="Object 1/" manifest:media-type="application/vnd.oasis.opendocument.chart"/>"#)
        .manifest_entry(r#"<manifest:file-entry manifest:full-path="Object 1/content.xml" manifest:media-type="text/xml"/>"#)
        .entry("Object 1/", b"")
        .entry("Object 1/content.xml", format!("<office:document-content{}/>", odf::NS).as_bytes())
        .entry("Object 1/styles.xml", b"<x/>")
        .entry("ObjectReplacements/Object 1", b"\x01\x02")
        .entry("Basic/Standard/Module1.xml", b"<script/>")
        .entry("meta.xml", b"<office:document-meta/>")
        .entry("settings.xml", b"<office:document-settings/>")
        .entry("manifest.rdf", b"<rdf:RDF/>")
        .entry("Thumbnails/thumbnail.png", b"\x89PNG")
        .entry("Pictures/1.png", b"\x89PNG")
        .entry("Configurations2/accelerator/current.xml", b"<a/>")
        .entry("META-INF/documentsignatures.xml", b"<s/>")
        .entry("META-INF/macrosignatures.xml", b"<s/>")
        .entry("META-INF/other.xml", b"<o/>");
    let extraction = read(BinaryFormat::Odt, &odt.build());
    assert_eq!(texts(&extraction), [("A link.", "body")]);
    let entries: Vec<(&str, Option<&str>)> = extraction
        .unsupported
        .iter()
        .map(|u| (u.part.as_str(), u.media_type.as_deref()))
        .collect();
    assert_eq!(
        entries,
        [
            ("Object 1/content.xml", Some("text/xml")),
            ("Object 1/styles.xml", None),
            ("ObjectReplacements/Object 1", None),
            ("Basic/Standard/Module1.xml", None),
            ("META-INF/other.xml", None),
        ]
    );
}

#[test]
fn locators_count_each_element_name_in_document_order() {
    let body = format!(
        r#"<text:h text:outline-level="1">Heading.</text:h><text:p>Outer{FOOTNOTE}.</text:p><text:p/><text:h text:outline-level="2">Second.</text:h><text:p>Last.</text:p>"#
    );
    let extraction = read(BinaryFormat::Odt, &Odf::text(&body).build());
    assert_eq!(
        located(&extraction),
        [
            ("Heading.", "content.xml#text:h[1]"),
            ("Outer.", "content.xml#text:p[1]"),
            ("A footnote.", "content.xml#text:p[2]"),
            ("Second.", "content.xml#text:h[2]"),
            ("Last.", "content.xml#text:p[4]"),
        ]
    );
}

#[test]
fn locators_are_stable_and_unique() {
    let body = format!(
        "<text:p>One{FOOTNOTE}{ANNOTATION}{TEXT_BOX}</text:p><text:p>One</text:p><text:h>One</text:h>"
    );
    let bytes = Odf::text(&body).master_styles(MASTER).build();
    let first = read(BinaryFormat::Odt, &bytes);
    let second = read(BinaryFormat::Odt, &bytes);
    assert_eq!(first, second);
    let locators: HashSet<&str> = first.segments.iter().map(|s| s.locator.as_str()).collect();
    assert_eq!(locators.len(), first.segments.len());
}

#[test]
fn a_span_covers_the_paragraph_text_in_a_stored_part() {
    let bytes = Odf::text(&p("Spanned<text:tab/>text.")).stored().build();
    let extraction = read(BinaryFormat::Odt, &bytes);
    let span = extraction.segments[0].span;
    let start = usize::try_from(span.start()).expect("fits");
    let end = usize::try_from(span.end()).expect("fits");
    assert_eq!(&bytes[start..end], b"Spanned<text:tab/>text.");
}

#[test]
fn an_internal_subset_is_refused() {
    let odt = Odf::text("").content(&format!(
        r#"<!DOCTYPE office:document-content [<!ENTITY a "x">]><office:document-content{}><office:body><office:text>{}</office:text></office:body></office:document-content>"#,
        odf::NS,
        p("&a;")
    ));
    assert_eq!(failed(BinaryFormat::Odt, &odt.build()), Failure::Malformed);
}

/// A DOCTYPE without an internal subset is skipped and its part is read.
#[test]
fn a_doctype_without_an_internal_subset_is_skipped() {
    let odt = Odf::text("").content(&format!(
        "<!DOCTYPE office:document-content><office:document-content{}><office:body><office:text>{}</office:text></office:body></office:document-content>",
        odf::NS,
        p("Text.")
    ));
    let extraction = read(BinaryFormat::Odt, &odt.build());
    assert_eq!(texts(&extraction), [("Text.", "body")]);
}

#[rstest]
#[case::odt(BinaryFormat::Odt, Odf::text("<text:p/><text:p>  </text:p><text:h/>"))]
#[case::odp(BinaryFormat::Odp, Odf::presentation("<draw:page/>"))]
#[case::ods(BinaryFormat::Ods, Odf::spreadsheet(&sheet(&row("<table:table-cell/>"))))]
fn a_document_without_text_is_empty(#[case] format: BinaryFormat, #[case] odf: Odf) {
    let extraction = read(format, &odf.build());
    assert_eq!(extraction.outcome, ReadOutcome::Empty);
}

/// The spaces of `text:s` are charged against the text budget before they are built.
#[rstest]
#[case::over_the_budget("33554432")]
#[case::past_any_size("18446744073709551615")]
fn spaces_past_the_text_budget_fail_on_it(#[case] count: &str) {
    let body = format!(r#"<text:p>x<text:s text:c="{count}"/></text:p>"#);
    assert_eq!(
        failed(BinaryFormat::Odt, &Odf::text(&body).build()),
        Failure::Budget {
            budget: BudgetName::Text,
            limit: MAX_TEXT_BYTES,
        }
    );
}

/// A shape anchored in a repeated cell is read once, after the cell's own occurrences, with
/// its paragraph locator.
#[test]
fn a_shape_in_a_repeated_cell_is_read_once_after_the_cell() {
    let rows = row(&format!(
        r#"<table:table-cell table:number-columns-repeated="2" office:value-type="string"><draw:frame><draw:text-box>{}</draw:text-box></draw:frame>{}</table:table-cell>"#,
        p("In a shape."),
        p("Cell text."),
    ));
    let extraction = read(BinaryFormat::Ods, &Odf::spreadsheet(&sheet(&rows)).build());
    assert_eq!(
        located(&extraction),
        [
            ("Cell text.", "content.xml#table[1]/A1"),
            ("Cell text.", "content.xml#table[1]/B1"),
            ("In a shape.", "content.xml#text:p[1]"),
        ]
    );
    assert_eq!(extraction.segments[2].role, "text-box");
}

/// The ods change history (`table:tracked-changes`, Part 3 section 9.9.1) holds earlier
/// cell values, so only the current value of a changed cell is read.
#[test]
fn ods_tracked_changes_give_only_the_current_value() {
    let history = concat!(
        r#"<table:tracked-changes><table:cell-content-change table:id="ct1">"#,
        r#"<table:cell-address table:column="0" table:row="0" table:table="0"/>"#,
        "<office:change-info><dc:creator>Ann Author</dc:creator><dc:date>2024-01-02T03:04:05</dc:date></office:change-info>",
        r#"<table:previous><table:change-track-table-cell office:value-type="string"><text:p>An old value.</text:p></table:change-track-table-cell></table:previous>"#,
        "</table:cell-content-change></table:tracked-changes>",
    );
    let body = format!("{history}{}", sheet(&row(&cell("The current value."))));
    let extraction = read(BinaryFormat::Ods, &Odf::spreadsheet(&body).build());
    assert_eq!(texts(&extraction), [("The current value.", "cell")]);
}

/// The stored entries of a minimal odt: the mimetype, the manifest and a content part.
fn odt_items() -> [fixture::Item; 3] {
    let manifest = format!(
        r#"<manifest:manifest xmlns:manifest="{MANIFEST}"><manifest:file-entry manifest:full-path="/" manifest:media-type="{ODT}"/></manifest:manifest>"#
    );
    let content = format!(
        "<office:document-content{}><office:body><office:text>{}</office:text></office:body></office:document-content>",
        odf::NS,
        p("Text.")
    );
    [
        fixture::Item::stored(b"mimetype", ODT.as_bytes()),
        fixture::Item::stored(b"META-INF/manifest.xml", manifest.as_bytes()),
        fixture::Item::stored(b"content.xml", content.as_bytes()),
    ]
}

/// The mimetype must be the first file physically (Part 2, section 3.3), whatever the order
/// of the central directory.
#[test]
fn the_mimetype_is_first_by_its_place_in_the_file_not_in_the_directory() {
    let [mimetype, manifest, content] = odt_items();
    let first_but_listed_second = fixture::build_listed(
        &[mimetype.clone(), manifest.clone(), content.clone()],
        &[1, 0, 2],
    );
    let extraction = read(BinaryFormat::Odt, &first_but_listed_second);
    assert_eq!(texts(&extraction), [("Text.", "body")]);
    assert!(
        extraction.unsupported.is_empty(),
        "{:?}",
        extraction.unsupported
    );
    let listed_first_but_second = fixture::build_listed(&[manifest, mimetype, content], &[1, 0, 2]);
    assert_eq!(
        failed(BinaryFormat::Odt, &listed_first_but_second),
        Failure::Malformed
    );
}

/// A mimetype that is not UTF-8 names no format, so the package is malformed.
#[test]
fn a_mimetype_that_is_not_utf8_is_malformed() {
    let [_, manifest, content] = odt_items();
    let mut value = ODT.as_bytes().to_vec();
    value.push(0xff);
    let mimetype = fixture::Item::stored(b"mimetype", &value);
    assert_eq!(
        failed(
            BinaryFormat::Odt,
            &fixture::build(&[mimetype, manifest, content])
        ),
        Failure::Malformed
    );
}

/// An object embedded inline in `content.xml` (`draw:object` holding a document or a
/// formula, Part 3 section 10.4.6) is not read: one `unsupported` entry names the part that
/// holds it. A linked object stays reported by its own package entries.
#[test]
fn an_inline_embedded_object_is_one_unsupported_entry_for_its_part() {
    let embedded = format!(
        "<draw:frame><draw:object><office:document{}><office:body><office:text>{}</office:text></office:body></office:document></draw:object></draw:frame>",
        odf::NS,
        p("Embedded prose.")
    );
    let math = r#"<draw:frame><draw:object><math:math xmlns:math="http://www.w3.org/1998/Math/MathML"><math:mi>x</math:mi></math:math></draw:object></draw:frame>"#;
    let body = format!(
        "<text:p>Before.{embedded}</text:p>{}<text:p>{math}</text:p>",
        p("After.")
    );
    let extraction = read(BinaryFormat::Odt, &Odf::text(&body).build());
    assert_eq!(
        texts(&extraction),
        [("Before.", "body"), ("After.", "body")]
    );
    assert_eq!(skipped(&extraction), ["content.xml"]);

    let linked = Odf::text(&format!(
        r#"{}<text:p><draw:frame><draw:object xlink:href="./Object 1"/></draw:frame></text:p>"#,
        p("Text.")
    ))
    .entry("Object 1/content.xml", b"<x/>");
    assert_eq!(
        skipped(&read(BinaryFormat::Odt, &linked.build())),
        ["Object 1/content.xml"]
    );
}

/// A shape anchored in a cell that is not a text cell keeps its prose: the value-type and
/// formula rules apply to the cell's own paragraphs only.
#[rstest]
#[case::float(r#"office:value-type="float" office:value="1""#)]
#[case::formula(r#"office:value-type="string" table:formula="of:=&quot;x&quot;""#)]
fn a_shape_in_a_cell_that_is_not_text_is_read(#[case] attributes: &str) {
    let rows = row(&format!(
        "<table:table-cell {attributes}><draw:frame><draw:text-box>{}</draw:text-box></draw:frame>{}</table:table-cell>",
        p("In a shape."),
        p("1"),
    ));
    let extraction = read(BinaryFormat::Ods, &Odf::spreadsheet(&sheet(&rows)).build());
    assert_eq!(texts(&extraction), [("In a shape.", "text-box")]);
}

/// A heading keeps the role `heading` inside a table cell or a text box.
#[test]
fn a_nested_heading_keeps_the_heading_role() {
    let body = concat!(
        "<table:table><table:table-row><table:table-cell>",
        r#"<text:h text:outline-level="2">In a cell.</text:h>"#,
        "</table:table-cell></table:table-row></table:table>",
        r#"<text:p><draw:frame><draw:text-box><text:h text:outline-level="1">In a box.</text:h></draw:text-box></draw:frame></text:p>"#,
    );
    let extraction = read(BinaryFormat::Odt, &Odf::text(body).build());
    assert_eq!(
        texts(&extraction),
        [("In a cell.", "heading"), ("In a box.", "heading")]
    );
}

/// A shape anchored in the value paragraph of a cell that is not a text cell is read, and
/// an object embedded in it is reported, while the cell's value text is not read.
#[rstest]
#[case::float(r#"office:value-type="float" office:value="1""#)]
#[case::formula(r#"office:value-type="string" table:formula="of:=&quot;x&quot;""#)]
fn a_shape_in_the_value_paragraph_of_a_cell_that_is_not_text_is_read(#[case] attributes: &str) {
    let math = r#"<draw:frame><draw:object><math:math xmlns:math="http://www.w3.org/1998/Math/MathML"><math:mi>x</math:mi></math:math></draw:object></draw:frame>"#;
    let rows = row(&format!(
        "<table:table-cell {attributes}><text:p>1<draw:frame><draw:text-box>{}</draw:text-box></draw:frame>{math}</text:p></table:table-cell>",
        p("In a shape."),
    ));
    let extraction = read(BinaryFormat::Ods, &Odf::spreadsheet(&sheet(&rows)).build());
    assert_eq!(texts(&extraction), [("In a shape.", "text-box")]);
    assert_eq!(skipped(&extraction), ["content.xml"]);
}

/// A frame anchored in a heading of the speaker notes keeps the role `notes`: the heading
/// role applies to the heading's own text, not to the content nested in it.
#[test]
fn a_frame_in_a_notes_heading_keeps_the_notes_role() {
    let slide = concat!(
        r#"<draw:page draw:name="Slide1"><presentation:notes><draw:frame presentation:class="notes"><draw:text-box>"#,
        "<text:h>A notes heading.<draw:frame><draw:text-box><text:p>In the heading.</text:p></draw:text-box></draw:frame></text:h>",
        "</draw:text-box></draw:frame></presentation:notes></draw:page>",
    );
    let extraction = read(BinaryFormat::Odp, &Odf::presentation(slide).build());
    assert_eq!(
        texts(&extraction),
        [
            ("A notes heading.", "heading"),
            ("In the heading.", "notes")
        ]
    );
}

/// C5: the parts of one container share one `xml-nodes` budget. Each part fits the
/// budget alone; the content and the styles together do not.
#[test]
fn the_parts_of_a_container_share_one_node_budget() {
    let bytes = Odf::text(&p("Body.").repeat(50))
        .master_styles(MASTER)
        .build();
    let (largest, total) = xml_nodes(&bytes);
    let at = |xml_nodes| {
        let limits = Limits {
            xml_nodes,
            ..Limits::default()
        };
        extract_with(BinaryFormat::Odt, &bytes, &limits)
    };
    assert!(matches!(at(total), Reply::Read(_)), "{:?}", at(total));
    let reply = at(largest);
    let Reply::Failed(Failure::Budget { budget, limit }) = reply.clone() else {
        panic!("expected a budget failure, got {reply:?}");
    };
    assert_eq!((budget.as_str(), limit), ("xml-nodes", u64::from(largest)));
    validate(bytes.len() as u64, reply, Extractor::BuiltIn).expect("valid output");
}
