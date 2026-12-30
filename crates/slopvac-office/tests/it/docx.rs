//! The docx extractor: one fixture per part, the accepted view of tracked changes, the
//! locator scheme, the variants, and the threat cases (threat model C2, C7, C11, TM-67 and
//! TM-76). Every reply passes through the contract validator.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use crate::budget;
use crate::fixture;

use std::fmt::Write as _;

use budget::assert_tight_node_budget;
use fixture::docx::{DOCX_MAIN, Docx, NS, REL, p, part_type};
use fixture::{Item, build};
use rstest::rstest;
use slopvac_extract::{
    BinaryFormat, BudgetName, DeclineReason, Extraction, Extractor, Failure, MAX_LOCATOR_CHARS,
    Outcome, ReadOutcome, Reply, validate,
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

/// The text of each segment, in order.
fn plain(bytes: &[u8]) -> Vec<String> {
    read(BinaryFormat::Docx, bytes)
        .segments
        .into_iter()
        .map(|s| s.text)
        .collect()
}

const FOOTNOTES: &str = concat!(
    r#"<w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>"#,
    r#"<w:footnote w:id="1"><w:p><w:r><w:t>A note.</w:t></w:r></w:p></w:footnote>"#,
);
const ENDNOTES: &str = concat!(
    r#"<w:endnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:endnote>"#,
    r#"<w:endnote w:id="1"><w:p><w:r><w:t>A note.</w:t></w:r></w:p></w:endnote>"#,
);
const TEXT_BOX: &str = concat!(
    r#"<w:p><w:r><w:t>Anchor.</w:t></w:r><w:r><mc:AlternateContent><mc:Choice Requires="wps">"#,
    r#"<w:drawing><wps:txbx><w:txbxContent><w:p><w:r><w:t>In the box.</w:t></w:r></w:p>"#,
    r#"</w:txbxContent></wps:txbx></w:drawing></mc:Choice><mc:Fallback><w:pict><v:textbox>"#,
    r#"<w:txbxContent><w:p><w:r><w:t>In the box.</w:t></w:r></w:p></w:txbxContent>"#,
    r#"</v:textbox></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p>"#,
);

#[rstest]
#[case::body(Docx::new(&p("Body.")), &[("Body.", "body")])]
#[case::comments(
    Docx::new(&p("Body.")).part("comments", "comments.xml", "comments",
        r#"<w:comment w:id="0" w:author="A"><w:p><w:r><w:t>A comment.</w:t></w:r></w:p></w:comment>"#),
    &[("Body.", "body"), ("A comment.", "comment")],
)]
#[case::footnotes(
    Docx::new(&p("Body.")).part("footnotes", "footnotes.xml", "footnotes", FOOTNOTES),
    &[("Body.", "body"), ("A note.", "footnote")],
)]
#[case::endnotes(
    Docx::new(&p("Body.")).part("endnotes", "endnotes.xml", "endnotes", ENDNOTES),
    &[("Body.", "body"), ("A note.", "endnote")],
)]
#[case::header(
    Docx::new(&p("Body.")).part("header", "header1.xml", "hdr", &p("A header.")),
    &[("Body.", "body"), ("A header.", "header")],
)]
#[case::footer(
    Docx::new(&p("Body.")).part("footer", "footer1.xml", "ftr", &p("A footer.")),
    &[("Body.", "body"), ("A footer.", "footer")],
)]
#[case::text_box(Docx::new(TEXT_BOX), &[("Anchor.", "body"), ("In the box.", "text-box")])]
fn each_part_gives_its_paragraphs_in_reading_order(
    #[case] docx: Docx,
    #[case] expected: &[(&str, &str)],
) {
    let extraction = read(BinaryFormat::Docx, &docx.build());
    assert_eq!(extraction.outcome, ReadOutcome::Extracted);
    assert_eq!(texts(&extraction), expected);
    assert!(
        extraction.unsupported.is_empty(),
        "{:?}",
        extraction.unsupported
    );
}

#[test]
fn the_body_comes_first_then_notes_comments_headers_and_footers() {
    let docx = Docx::new(&p("Body."))
        .part("footer", "footer1.xml", "ftr", &p("Footer."))
        .part("header", "header1.xml", "hdr", &p("Header."))
        .part(
            "comments",
            "comments.xml",
            "comments",
            &format!(r#"<w:comment w:id="0">{}</w:comment>"#, p("Comment.")),
        )
        .part("endnotes", "endnotes.xml", "endnotes", ENDNOTES)
        .part("footnotes", "footnotes.xml", "footnotes", FOOTNOTES);
    let roles: Vec<String> = read(BinaryFormat::Docx, &docx.build())
        .segments
        .into_iter()
        .map(|s| s.role)
        .collect();
    assert_eq!(
        roles,
        ["body", "footnote", "endnote", "comment", "header", "footer"]
    );
}

#[test]
fn an_insertion_is_read_and_a_deletion_is_not() {
    let body = concat!(
        r#"<w:p><w:r><w:t xml:space="preserve">The </w:t></w:r>"#,
        r#"<w:del w:id="1" w:author="A"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del>"#,
        r#"<w:ins w:id="2" w:author="A"><w:r><w:t xml:space="preserve">new </w:t></w:r></w:ins>"#,
        r#"<w:r><w:t>text.</w:t></w:r></w:p>"#,
    );
    assert_eq!(plain(&Docx::new(body).build()), ["The new text."]);
}

#[test]
fn a_moved_sentence_appears_once() {
    let body = concat!(
        r#"<w:p><w:moveFrom w:id="1" w:author="A"><w:r><w:t>Moved sentence.</w:t></w:r></w:moveFrom>"#,
        r#"<w:r><w:t>Stays.</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:rPr><w:moveFrom w:id="2" w:author="A"/></w:rPr></w:pPr>"#,
        r#"<w:moveFrom w:id="3" w:author="A"><w:r><w:t>Moved paragraph.</w:t></w:r></w:moveFrom></w:p>"#,
        r#"<w:p><w:r><w:t xml:space="preserve">Second. </w:t></w:r>"#,
        r#"<w:moveTo w:id="4" w:author="A"><w:r><w:t>Moved sentence.</w:t></w:r></w:moveTo></w:p>"#,
        r#"<w:p><w:moveTo w:id="5" w:author="A"><w:r><w:t>Moved paragraph.</w:t></w:r></w:moveTo></w:p>"#,
    );
    let segments = plain(&Docx::new(body).build());
    assert_eq!(
        segments,
        ["Stays.", "Second. Moved sentence.", "Moved paragraph."]
    );
    let all = segments.concat();
    assert_eq!(all.matches("Moved sentence.").count(), 1);
    assert_eq!(all.matches("Moved paragraph.").count(), 1);
}

#[test]
fn a_field_gives_its_result_and_not_its_instruction() {
    let body = concat!(
        r#"<w:p><w:r><w:t xml:space="preserve">Page </w:t></w:r>"#,
        r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r>"#,
        r#"<w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>"#,
        r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>7</w:t></w:r>"#,
        r#"<w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t xml:space="preserve"> of </w:t></w:r>"#,
        r#"<w:fldSimple w:instr=" NUMPAGES "><w:r><w:t>9</w:t></w:r></w:fldSimple></w:p>"#,
    );
    assert_eq!(plain(&Docx::new(body).build()), ["Page 7 of 9"]);
}

#[test]
fn a_deleted_paragraph_mark_joins_the_paragraph_to_the_next() {
    let body = concat!(
        r#"<w:p><w:pPr><w:rPr><w:del w:id="1" w:author="A"/></w:rPr></w:pPr>"#,
        r#"<w:r><w:t xml:space="preserve">First half, </w:t></w:r></w:p>"#,
        r#"<w:p w14:paraId="0000000B"><w:r><w:t>second half.</w:t></w:r></w:p>"#,
    );
    let extraction = read(BinaryFormat::Docx, &Docx::new(body).build());
    assert_eq!(texts(&extraction), [("First half, second half.", "body")]);
    assert_eq!(
        extraction.segments[0].locator,
        "word/document.xml#w:p[@w14:paraId=0000000B]"
    );
}

#[test]
fn a_deleted_table_row_is_not_read() {
    let body = concat!(
        r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Kept cell.</w:t></w:r></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:trPr><w:del w:id="1" w:author="A"/></w:trPr>"#,
        r#"<w:tc><w:p><w:r><w:t>Deleted row.</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    );
    let extraction = read(BinaryFormat::Docx, &Docx::new(body).build());
    assert_eq!(texts(&extraction), [("Kept cell.", "table-cell")]);
}

#[test]
fn alternate_content_reads_the_choice_and_drops_the_fallback() {
    let body = concat!(
        r#"<w:p><mc:AlternateContent><mc:Choice Requires="w14"><w:r><w:t>New form.</w:t></w:r></mc:Choice>"#,
        r#"<mc:Fallback><w:r><w:t>Old form.</w:t></w:r></mc:Fallback></mc:AlternateContent></w:p>"#,
    );
    assert_eq!(plain(&Docx::new(body).build()), ["New form."]);
}

#[test]
fn a_stored_paragraph_id_names_the_paragraph_with_its_part() {
    let body = r#"<w:p w14:paraId="3F2A0B1C"><w:r><w:t>Hello.</w:t></w:r></w:p>"#;
    let extraction = read(BinaryFormat::Docx, &Docx::new(body).build());
    let segment = &extraction.segments[0];
    assert_eq!(segment.part, "word/document.xml");
    assert_eq!(
        segment.locator,
        "word/document.xml#w:p[@w14:paraId=3F2A0B1C]"
    );
}

#[test]
fn a_paragraph_id_repeated_in_two_parts_gives_two_locators() {
    let para = r#"<w:p w14:paraId="3F2A0B1C"><w:r><w:t>Same id.</w:t></w:r></w:p>"#;
    let docx = Docx::new(para).part("header", "header1.xml", "hdr", para);
    let locators: Vec<String> = read(BinaryFormat::Docx, &docx.build())
        .segments
        .into_iter()
        .map(|s| s.locator)
        .collect();
    assert_eq!(
        locators,
        [
            "word/document.xml#w:p[@w14:paraId=3F2A0B1C]",
            "word/header1.xml#w:p[@w14:paraId=3F2A0B1C]",
        ]
    );
}

#[test]
fn a_paragraph_without_a_usable_id_gets_its_position() {
    let body = concat!(
        r"<w:p/>",
        r#"<w:p w14:paraId="not-hex!"><w:r><w:t>Bad id.</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>No id.</w:t></w:r></w:p>"#,
        r#"<w:p w14:paraId="0000000A"><w:r><w:t>First.</w:t></w:r></w:p>"#,
        r#"<w:p w14:paraId="0000000A"><w:r><w:t>Repeat.</w:t></w:r></w:p>"#,
    );
    let locators: Vec<String> = read(BinaryFormat::Docx, &Docx::new(body).build())
        .segments
        .into_iter()
        .map(|s| s.locator)
        .collect();
    assert_eq!(
        locators,
        [
            "word/document.xml#w:p[2]",
            "word/document.xml#w:p[3]",
            "word/document.xml#w:p[@w14:paraId=0000000A]",
            "word/document.xml#w:p[5]",
        ]
    );
}

/// 2,000 paragraphs with distinct ids each get a locator from their own id. The unit test
/// `paragraph_id_work_grows_linearly` bounds the work of the id checks.
#[test]
fn nightly_many_distinct_paragraph_ids_each_name_their_paragraph() {
    let mut body = String::new();
    for n in 0..2_000_u32 {
        write!(
            body,
            r#"<w:p w14:paraId="{n:08X}"><w:r><w:t>x</w:t></w:r></w:p>"#
        )
        .expect("write to a String");
    }
    let bytes = Docx::new(&body).build();
    let reply = extract(BinaryFormat::Docx, &bytes);
    let Reply::Read(extraction) = reply else {
        panic!("expected a read result, got {reply:?}");
    };
    assert_eq!(extraction.segments.len(), 2_000);
    assert_eq!(
        extraction.segments[1_999].locator,
        "word/document.xml#w:p[@w14:paraId=000007CF]"
    );
}

#[test]
fn the_same_bytes_give_the_same_segments() {
    let bytes = Docx::new(&format!("{}{TEXT_BOX}", p("One.")))
        .part("header", "header1.xml", "hdr", &p("Two."))
        .build();
    assert_eq!(
        extract(BinaryFormat::Docx, &bytes),
        extract(BinaryFormat::Docx, &bytes)
    );
}

#[test]
fn a_stored_part_gives_the_span_of_its_text() {
    let bytes = Docx::new(&p("Spanned text.")).stored().build();
    let extraction = read(BinaryFormat::Docx, &bytes);
    let span = extraction.segments[0].span;
    let start = usize::try_from(span.start()).expect("small");
    let end = usize::try_from(span.end()).expect("small");
    assert_eq!(&bytes[start..end], b"Spanned text.");
}

#[test]
fn tabs_and_breaks_fall_inside_the_span_of_their_paragraph() {
    let run = "<w:tab/><w:t>Text</w:t><w:br/>";
    let bytes = Docx::new(&format!("<w:p><w:r>{run}</w:r></w:p>"))
        .stored()
        .build();
    let extraction = read(BinaryFormat::Docx, &bytes);
    assert_eq!(extraction.segments[0].text, "\tText\n");
    let span = extraction.segments[0].span;
    let start = usize::try_from(span.start()).expect("small");
    let end = usize::try_from(span.end()).expect("small");
    assert_eq!(&bytes[start..end], run.as_bytes());
}

#[test]
fn a_header_reference_names_its_header() {
    let body = format!(
        r#"{}<w:sectPr><w:headerReference w:type="default" r:id="rId1"/></w:sectPr>"#,
        p("Body.")
    );
    let docx = Docx::new(&body).part("header", "header1.xml", "hdr", &p("Header."));
    assert_eq!(plain(&docx.build()), ["Body.", "Header."]);
}

/// The main part with a body of one paragraph and a section whose properties hold `refs`,
/// relating a footer as `rId1` and an external header as `rId2`.
fn referencing(refs: &str) -> Docx {
    Docx::new(&format!("{}<w:sectPr>{refs}</w:sectPr>", p("Body.")))
        .part("footer", "footer1.xml", "ftr", &p("Footer."))
        .rel(&format!("{REL}header"), "http://127.0.0.1:9/h.xml", true)
}

#[rstest]
#[case::dangling(referencing(r#"<w:headerReference w:type="default" r:id="rId9"/>"#))]
#[case::wrong_type(referencing(r#"<w:headerReference w:type="default" r:id="rId1"/>"#))]
#[case::external(referencing(r#"<w:headerReference w:type="default" r:id="rId2"/>"#))]
#[case::no_id(referencing(r#"<w:footerReference w:type="default"/>"#))]
#[case::footer_to_header(referencing(r#"<w:footerReference w:type="default" r:id="rId2"/>"#))]
#[case::no_body(Docx::new("").document(&format!("<w:document{NS}/>")))]
#[case::two_bodies(Docx::new("").document(&format!(
    "<w:document{NS}><w:body>{}</w:body><w:body>{}</w:body></w:document>",
    p("One."),
    p("Two.")
)))]
fn a_broken_main_document_is_malformed(#[case] docx: Docx) {
    assert_eq!(
        failed(BinaryFormat::Docx, &docx.build()),
        Failure::Malformed
    );
}

#[rstest]
#[case::docm(
    BinaryFormat::Docm,
    "application/vnd.ms-word.document.macroEnabled.main+xml"
)]
#[case::dotx(
    BinaryFormat::Dotx,
    "application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml"
)]
#[case::dotm(
    BinaryFormat::Dotm,
    "application/vnd.ms-word.template.macroEnabledTemplate.main+xml"
)]
fn each_variant_reads_like_docx(#[case] format: BinaryFormat, #[case] main_type: &str) {
    let bytes = Docx::new(&p("Variant.")).main_type(main_type).build();
    assert_eq!(texts(&read(format, &bytes)), [("Variant.", "body")]);
    assert_eq!(failed(BinaryFormat::Docx, &bytes), Failure::Malformed);
}

#[test]
fn external_links_and_embedded_objects_are_not_followed() {
    let inner = Docx::new(&p("Hidden inside.")).build();
    let ole = "application/vnd.openxmlformats-officedocument.oleObject";
    let package = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
    let docx = Docx::new(&p("Body."))
        .rel(&format!("{REL}hyperlink"), "http://127.0.0.1:9/x", true)
        .rel(
            &format!("{REL}attachedTemplate"),
            "file:///etc/passwd",
            true,
        )
        .rel(&format!("{REL}header"), "file:///etc/hosts", true)
        .related(
            "oleObject",
            "embeddings/oleObject1.bin",
            Some(ole),
            b"\xD0\xCF\x11\xE0",
        )
        .related("package", "embeddings/Doc1.docx", Some(package), &inner);
    let extraction = read(BinaryFormat::Docx, &docx.build());
    assert_eq!(texts(&extraction), [("Body.", "body")]);
    let skipped: Vec<(&str, Option<&str>)> = extraction
        .unsupported
        .iter()
        .map(|u| (u.part.as_str(), u.media_type.as_deref()))
        .collect();
    assert_eq!(
        skipped,
        [
            ("word/embeddings/oleObject1.bin", Some(ole)),
            ("word/embeddings/Doc1.docx", Some(package)),
        ]
    );
}

#[test]
fn each_unread_part_that_may_hold_prose_is_named_and_the_rest_are_quiet() {
    let glossary = part_type("document.glossary");
    let chart = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
    let docx = Docx::new(&p("Body."))
        .related(
            "styles",
            "styles.xml",
            Some(&part_type("styles")),
            b"<w:styles/>",
        )
        .related(
            "theme",
            "theme/theme1.xml",
            Some("application/vnd.openxmlformats-officedocument.theme+xml"),
            b"<a:theme/>",
        )
        .related("image", "media/image1.png", Some("image/png"), b"\x89PNG")
        .entry(
            "docProps/core.xml",
            Some("application/vnd.openxmlformats-package.core-properties+xml"),
            b"<cp:coreProperties/>",
        )
        .related(
            "glossaryDocument",
            "glossary/document.xml",
            Some(&glossary),
            b"<w:glossaryDocument/>",
        )
        .related(
            "chart",
            "charts/chart1.xml",
            Some(chart),
            b"<c:chartSpace/>",
        );
    let extraction = read(BinaryFormat::Docx, &docx.build());
    let skipped: Vec<&str> = extraction
        .unsupported
        .iter()
        .map(|u| u.part.as_str())
        .collect();
    assert_eq!(
        skipped,
        ["word/glossary/document.xml", "word/charts/chart1.xml"]
    );
}

#[test]
fn an_unrecognised_part_of_generic_xml_is_named() {
    let docx = Docx::new(&p("Body.")).entry("extra/data.xml", None, b"<x>Prose?</x>");
    let extraction = read(BinaryFormat::Docx, &docx.build());
    let skipped: Vec<(&str, Option<&str>)> = extraction
        .unsupported
        .iter()
        .map(|u| (u.part.as_str(), u.media_type.as_deref()))
        .collect();
    assert_eq!(skipped, [("extra/data.xml", Some("application/xml"))]);
}

#[test]
fn custom_xml_data_that_the_main_part_relates_is_named() {
    let docx = Docx::new(&p("Body."))
        .rel(&format!("{REL}customXml"), "../customXml/item1.xml", false)
        .entry("customXml/item1.xml", None, b"<b:Sources/>");
    let extraction = read(BinaryFormat::Docx, &docx.build());
    let skipped: Vec<(&str, Option<&str>)> = extraction
        .unsupported
        .iter()
        .map(|u| (u.part.as_str(), u.media_type.as_deref()))
        .collect();
    assert_eq!(skipped, [("customXml/item1.xml", Some("application/xml"))]);
}

#[rstest]
#[case::body(Docx::new(&p("Body.")).main_type(&part_type("styles")))]
#[case::header(
    Docx::new(&p("Body.")).related("header", "header1.xml", Some("application/xml"),
        format!("<w:hdr{NS}>{}</w:hdr>", p("Hidden.")).as_bytes())
)]
#[case::header_root(
    Docx::new(&p("Body.")).related("header", "header1.xml", Some(&part_type("header")),
        format!("<w:body{NS}>{}</w:body>", p("Hidden.")).as_bytes())
)]
#[case::missing_header(Docx::new(&p("Body.")).rel(&format!("{REL}header"), "header9.xml", false))]
#[case::header_outside(Docx::new(&p("Body.")).rel(&format!("{REL}header"), "../../header1.xml", false))]
#[case::header_with_lrm(
    Docx::new(&p("Body.")).related("header", "head\u{200E}er1.xml", Some(&part_type("header")),
        format!("<w:hdr{NS}>{}</w:hdr>", p("Hidden.")).as_bytes())
)]
#[case::header_with_rlm(
    Docx::new(&p("Body.")).related("header", "head\u{200F}er1.xml", Some(&part_type("header")),
        format!("<w:hdr{NS}>{}</w:hdr>", p("Hidden.")).as_bytes())
)]
#[case::header_with_alm(
    Docx::new(&p("Body.")).related("header", "head\u{61C}er1.xml", Some(&part_type("header")),
        format!("<w:hdr{NS}>{}</w:hdr>", p("Hidden.")).as_bytes())
)]
#[case::header_on_main_part(Docx::new(&p("Body.")).rel(&format!("{REL}header"), "document.xml", false))]
#[case::header_on_footnotes(
    Docx::new(&p("Body.")).part("footnotes", "footnotes.xml", "footnotes", FOOTNOTES)
        .rel(&format!("{REL}header"), "footnotes.xml", false)
)]
#[case::no_main_part(Docx::new(&p("Body.")).office_document(&format!("{REL}other")))]
fn a_text_part_that_fails_its_type_or_relationship_check_is_malformed(#[case] docx: Docx) {
    assert_eq!(
        failed(BinaryFormat::Docx, &docx.build()),
        Failure::Malformed
    );
}

/// A marked ZIP member that no relationship names reaches the output guard alone: the
/// relationship check in `opc.rs` never sees it.
#[rstest]
#[case::lrm("word/note\u{200E}.xml")]
#[case::rlm("word/note\u{200F}.xml")]
#[case::alm("word/note\u{61C}.xml")]
fn an_unreferenced_member_with_a_bidirectional_mark_is_malformed(#[case] name: &str) {
    let docx = Docx::new(&p("Body.")).entry(
        name,
        Some("application/xml"),
        format!("<w:hdr{NS}>{}</w:hdr>", p("Hidden prose.")).as_bytes(),
    );
    assert_eq!(
        failed(BinaryFormat::Docx, &docx.build()),
        Failure::Malformed
    );
}

/// A mark in a path component that `..` normalisation drops leaves an unmarked part name.
/// Only the relationship-target check in `opc.rs` sees the mark: the member name is clean.
fn header_via(target: &str) -> Docx {
    Docx::new(&p("Body."))
        .rel(&format!("{REL}header"), target, false)
        .entry(
            "word/header1.xml",
            Some(&part_type("header")),
            format!("<w:hdr{NS}>{}</w:hdr>", p("Header.")).as_bytes(),
        )
}

#[rstest]
#[case::lrm("\u{200E}x/../header1.xml")]
#[case::rlm("\u{200F}x/../header1.xml")]
#[case::alm("\u{61C}x/../header1.xml")]
fn a_marked_target_component_that_normalisation_drops_is_malformed(#[case] target: &str) {
    assert_eq!(
        failed(BinaryFormat::Docx, &header_via(target).build()),
        Failure::Malformed
    );
}

#[test]
fn a_clean_target_that_normalises_to_the_same_member_is_accepted() {
    let extraction = read(BinaryFormat::Docx, &header_via("x/../header1.xml").build());
    assert!(
        texts(&extraction).iter().any(|(t, _)| *t == "Header."),
        "{:?}",
        texts(&extraction)
    );
}

#[rstest]
#[case::default_twice(Docx::new(&p("Body.")).raw_type(r#"<Default Extension="XML" ContentType="text/plain"/>"#))]
#[case::override_twice(Docx::new(&p("Body.")).raw_type(&format!(
    r#"<Override PartName="/WORD/Document.xml" ContentType="{DOCX_MAIN}"/>"#
)))]
#[case::no_id(Docx::new(&p("Body.")).raw_rel(r#"<Relationship Type="urn:x" Target="a.xml"/>"#))]
#[case::id_twice(Docx::new(&p("Body.")).raw_rel(concat!(
    r#"<Relationship Id="dup" Type="urn:x" Target="a.xml"/>"#,
    r#"<Relationship Id="dup" Type="urn:y" Target="b.xml"/>"#,
)))]
#[case::mode_lower_case(Docx::new(&p("Body.")).raw_rel(
    r#"<Relationship Id="x1" Type="urn:x" Target="http://127.0.0.1:9/" TargetMode="external"/>"#
))]
#[case::mode_unknown(Docx::new(&p("Body.")).raw_rel(
    r#"<Relationship Id="x1" Type="urn:x" Target="a.xml" TargetMode="Bogus"/>"#
))]
fn an_ambiguous_content_type_or_relationship_is_malformed(#[case] docx: Docx) {
    assert_eq!(
        failed(BinaryFormat::Docx, &docx.build()),
        Failure::Malformed
    );
}

#[test]
fn an_explicit_internal_target_mode_is_read() {
    let docx = Docx::new(&p("Body."))
        .raw_rel(&format!(
            r#"<Relationship Id="h1" Type="{REL}header" Target="header1.xml" TargetMode="Internal"/>"#
        ))
        .entry(
            "word/header1.xml",
            Some(&part_type("header")),
            format!("<w:hdr{NS}>{}</w:hdr>", p("Header.")).as_bytes(),
        );
    assert_eq!(plain(&docx.build()), ["Body.", "Header."]);
}

#[test]
fn a_target_outside_the_package_on_a_part_that_is_not_read_is_skipped() {
    let docx = Docx::new(&p("Body.")).rel(&format!("{REL}image"), "../../outside.png", false);
    assert_eq!(plain(&docx.build()), ["Body."]);
}

#[rstest]
#[case::body(Docx::new("").document(&format!(
    r#"<!DOCTYPE w:document [<!ENTITY a "x">]><w:document{NS}><w:body>{}</w:body></w:document>"#,
    p("&a;")
)))]
#[case::comments(Docx::new(&p("Body.")).related(
    "comments",
    "comments.xml",
    Some(&part_type("comments")),
    format!(r#"<!DOCTYPE w:comments [<!ENTITY a "x">]><w:comments{NS}/>"#).as_bytes(),
))]
fn an_internal_subset_in_any_part_is_refused(#[case] docx: Docx) {
    assert_eq!(
        failed(BinaryFormat::Docx, &docx.build()),
        Failure::Malformed
    );
}

/// A DOCTYPE without an internal subset is skipped and its part is read.
#[rstest]
#[case::bare("<!DOCTYPE w:document>")]
#[case::system(r#"<!DOCTYPE w:document SYSTEM "http://example.com/w.dtd">"#)]
fn a_doctype_without_an_internal_subset_is_skipped(#[case] doctype: &str) {
    let docx = Docx::new("").document(&format!(
        "{doctype}<w:document{NS}><w:body>{}</w:body></w:document>",
        p("Body.")
    ));
    assert_eq!(plain(&docx.build()), ["Body."]);
}

#[test]
fn an_encrypted_entry_gives_encrypted() {
    let mut item = Item::stored(b"word/document.xml", b"<w:document/>");
    item.flags = 1;
    assert_eq!(
        failed(BinaryFormat::Docx, &build(&[item])),
        Failure::Encrypted
    );
}

#[test]
fn a_document_with_no_text_is_empty() {
    let extraction = read(
        BinaryFormat::Docx,
        &Docx::new("<w:p/><w:p><w:r><w:t> </w:t></w:r></w:p>").build(),
    );
    assert_eq!(extraction.outcome, ReadOutcome::Empty);
    assert_eq!(extraction.segments, []);
}

#[test]
fn a_reader_limit_is_a_budget_failure_with_its_name() {
    let bytes = Docx::new(&p("Body.")).build();
    let limits = Limits {
        xml_nodes: 3,
        ..Limits::default()
    };
    let reply = extract_with(BinaryFormat::Docx, &bytes, &limits);
    let Reply::Failed(Failure::Budget { budget, limit }) = reply.clone() else {
        panic!("expected a budget failure, got {reply:?}");
    };
    assert_eq!((budget.as_str(), limit), ("xml-nodes", 3));
    validate(bytes.len() as u64, reply, Extractor::BuiltIn).expect("valid output");
}

#[test]
fn a_locator_over_its_limit_is_a_budget_failure() {
    // The part takes 1,020 characters, within its limit; the locator adds `#w:p[1]`.
    let target = format!("{}.xml", "h".repeat(1011));
    let docx = Docx::new(&p("Body.")).part("header", &target, "hdr", &p("Header."));
    assert_eq!(
        failed(BinaryFormat::Docx, &docx.build()),
        Failure::Budget {
            budget: BudgetName::Locator,
            limit: MAX_LOCATOR_CHARS,
        }
    );
}

#[test]
fn a_strict_document_is_declined_as_a_variant() {
    let docx = Docx::new(&p("Body."))
        .office_document("http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument");
    assert_eq!(
        failed(BinaryFormat::Docx, &docx.build()),
        Failure::Declined(DeclineReason::VariantUnsupported)
    );
}

#[rstest]
#[case::drawio_png(BinaryFormat::DrawioPng)]
fn a_format_this_crate_does_not_read_yet_is_declined(#[case] format: BinaryFormat) {
    let bytes = Docx::new(&p("Body.")).main_type(DOCX_MAIN).build();
    assert_eq!(
        failed(format, &bytes),
        Failure::Declined(DeclineReason::UnknownFormat)
    );
}

/// C5: the parts of one container share one `xml-nodes` budget. Each part fits the
/// budget alone; the parts together do not.
#[test]
fn the_parts_of_a_container_share_one_node_budget() {
    let body = p("Body.").repeat(50);
    let bytes = Docx::new(&body)
        .part("header", "header1.xml", "hdr", &body)
        .build();
    assert_tight_node_budget(BinaryFormat::Docx, &bytes);
}
