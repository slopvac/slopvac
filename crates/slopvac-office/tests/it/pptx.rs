//! The pptx extractor: one fixture per part, slide order, the locator scheme, the variants,
//! and the threat cases (threat model C2, C7, C11, TM-67 and TM-76). Every reply passes
//! through the contract validator.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use crate::budget;
use crate::fixture;

use budget::assert_tight_node_budget;
use fixture::pptx::{COMMENTS_TYPE, NS, PPTX_MAIN, Pptx, REL, part_type, slide_xml, sp};
use fixture::{Item, build};
use rstest::rstest;
use slopvac_extract::{
    BinaryFormat, DeclineReason, Extraction, Extractor, Failure, Outcome, ReadOutcome, Reply,
    validate,
};
use slopvac_office::{Limits, extract, extract_with};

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
    read_as(BinaryFormat::Pptx, bytes)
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
    failed_as(BinaryFormat::Pptx, bytes)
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

const TABLE: &str = concat!(
    r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="7" name="T"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr>"#,
    r#"<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl>"#,
    r#"<a:tr><a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:t>A1</a:t></a:r></a:p></a:txBody></a:tc>"#,
    r#"<a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:t>B1</a:t></a:r></a:p></a:txBody></a:tc></a:tr>"#,
    r#"<a:tr><a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:t>A2</a:t></a:r></a:p></a:txBody></a:tc>"#,
    r#"<a:tc><a:txBody><a:bodyPr/><a:p/></a:txBody></a:tc></a:tr>"#,
    r#"</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#,
);

fn group(inner: &str) -> String {
    format!(
        r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="20" name="G"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{inner}</p:grpSp>"#
    )
}

const LEGACY: &str = concat!(
    r#"<p:cm authorId="0" dt="2024-01-01T00:00:00Z" idx="3"><p:pos x="1" y="1"/>"#,
    r#"<p:text>Legacy remark.</p:text></p:cm>"#,
);
const MODERN: &str = concat!(
    r#"<p188:cm id="{6F1B0C52-0000-4000-8000-000000000001}" authorId="{A}">"#,
    r#"<p188:replyLst><p188:reply id="{6F1B0C52-0000-4000-8000-000000000002}" authorId="{A}">"#,
    r#"<p188:txBody><a:bodyPr/><a:p><a:r><a:t>A reply.</a:t></a:r></a:p></p188:txBody></p188:reply></p188:replyLst>"#,
    r#"<p188:txBody><a:bodyPr/><a:p><a:r><a:t>Modern remark.</a:t></a:r></a:p></p188:txBody></p188:cm>"#,
);

#[rstest]
#[case::shape(Pptx::with_slide(&sp("5", "", &["Hello."])), &[("Hello.", "body")])]
#[case::title(
    Pptx::with_slide(&format!("{}{}", sp("2", "ctrTitle", &["Big."]), sp("3", "title", &["Also."]))),
    &[("Big.", "heading"), ("Also.", "heading")],
)]
#[case::group(
    Pptx::with_slide(&group(&format!("{}{}", sp("21", "", &["In group."]), group(&sp("22", "", &["Deeper."]))))),
    &[("In group.", "body"), ("Deeper.", "body")],
)]
#[case::table(
    Pptx::with_slide(TABLE),
    &[("A1", "table-cell"), ("B1", "table-cell"), ("A2", "table-cell")],
)]
#[case::notes(
    Pptx::with_slide(&sp("5", "", &["Slide."])).notes(1, &format!("{}{}{}{}{}{}",
        sp("2", "sldImg", &["image"]), sp("3", "body", &["A note."]),
        sp("4", "sldNum", &["9"]), sp("5", "dt", &["date"]),
        sp("6", "hdr", &["head"]), sp("8", "ftr", &["foot"]))),
    &[("Slide.", "body"), ("A note.", "notes")],
)]
#[case::legacy_comment(
    Pptx::with_slide(&sp("5", "", &["Slide."])).comments(1, LEGACY),
    &[("Slide.", "body"), ("Legacy remark.", "comment")],
)]
#[case::modern_comment(
    Pptx::with_slide(&sp("5", "", &["Slide."])).modern_comments(1, MODERN),
    &[("Slide.", "body"), ("Modern remark.", "comment"), ("A reply.", "comment")],
)]
fn each_part_gives_its_text_in_reading_order(
    #[case] pptx: Pptx,
    #[case] expected: &[(&str, &str)],
) {
    let extraction = read(&pptx.build());
    assert_eq!(extraction.outcome, ReadOutcome::Extracted);
    assert_eq!(texts(&extraction), expected);
    assert!(
        extraction.unsupported.is_empty(),
        "{:?}",
        extraction.unsupported
    );
}

#[test]
fn slides_follow_the_slide_list_and_a_hidden_slide_is_read() {
    let pptx = Pptx::new()
        .slide(1, &sp("5", "", &["First file."]))
        .slide(2, &sp("5", "", &["Second file."]))
        .slide(3, &sp("5", "", &["Hidden."]))
        .order(&[2, 3, 1])
        .hidden(3);
    let extraction = read(&pptx.build());
    let order: Vec<&str> = extraction
        .segments
        .iter()
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(order, ["Second file.", "Hidden.", "First file."]);
}

#[test]
fn a_slide_the_list_does_not_name_is_unsupported() {
    let pptx = Pptx::new()
        .slide(1, &sp("5", "", &["Listed."]))
        .unlisted_slide(2, &sp("5", "", &["Unlisted."]));
    let extraction = read(&pptx.build());
    assert_eq!(texts(&extraction), [("Listed.", "body")]);
    let skipped: Vec<&str> = extraction
        .unsupported
        .iter()
        .map(|u| u.part.as_str())
        .collect();
    assert_eq!(skipped, ["ppt/slides/slide2.xml"]);
}

#[test]
fn each_slide_gives_shapes_then_notes_then_comments() {
    let pptx = Pptx::new()
        .slide(1, &sp("5", "", &["One."]))
        .slide(2, &sp("5", "", &["Two."]))
        .comments(1, LEGACY)
        .modern_comments(1, MODERN)
        .notes(1, &sp("3", "body", &["Note one."]))
        .notes(2, &sp("3", "body", &["Note two."]));
    let got: Vec<(String, String)> = read(&pptx.build())
        .segments
        .into_iter()
        .map(|s| (s.text, s.role))
        .collect();
    let got: Vec<(&str, &str)> = got.iter().map(|(t, r)| (t.as_str(), r.as_str())).collect();
    assert_eq!(
        got,
        [
            ("One.", "body"),
            ("Note one.", "notes"),
            ("Legacy remark.", "comment"),
            ("Modern remark.", "comment"),
            ("A reply.", "comment"),
            ("Two.", "body"),
            ("Note two.", "notes"),
        ]
    );
}

#[test]
fn alternate_content_reads_the_choice_and_drops_the_fallback() {
    let shapes = format!(
        r#"<mc:AlternateContent><mc:Choice Requires="p14">{}</mc:Choice><mc:Fallback>{}</mc:Fallback></mc:AlternateContent>"#,
        sp("5", "", &["New form."]),
        sp("6", "", &["Old form."]),
    );
    let extraction = read(&Pptx::with_slide(&shapes).build());
    assert_eq!(texts(&extraction), [("New form.", "body")]);
}

#[test]
fn fields_and_breaks_are_text() {
    let shapes = concat!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="5" name="S"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/>"#,
        r#"<a:p><a:pPr/><a:r><a:t>Page </a:t></a:r><a:fld id="{1}" type="slidenum"><a:t>7</a:t></a:fld>"#,
        r#"<a:br/><a:r><a:t>next</a:t></a:r><a:endParaRPr/></a:p></p:txBody></p:sp>"#,
    );
    let extraction = read(&Pptx::with_slide(shapes).build());
    assert_eq!(texts(&extraction), [("Page 7\nnext", "body")]);
}

#[test]
fn locators_name_the_shape_and_the_paragraph_with_the_part() {
    let pptx = Pptx::new()
        .slide(
            1,
            &format!("{}{TABLE}", sp("5", "", &["One.", "", "Three."])),
        )
        .notes(1, &sp("3", "body", &["Note."]))
        .comments(1, LEGACY)
        .modern_comments(1, MODERN);
    let extraction = read(&pptx.build());
    assert_eq!(
        locators(&extraction),
        [
            "ppt/slides/slide1.xml#p:sp[@id=5]/a:p[1]",
            "ppt/slides/slide1.xml#p:sp[@id=5]/a:p[3]",
            "ppt/slides/slide1.xml#p:graphicFrame[@id=7]/a:tbl/a:tr[1]/a:tc[1]/a:p[1]",
            "ppt/slides/slide1.xml#p:graphicFrame[@id=7]/a:tbl/a:tr[1]/a:tc[2]/a:p[1]",
            "ppt/slides/slide1.xml#p:graphicFrame[@id=7]/a:tbl/a:tr[2]/a:tc[1]/a:p[1]",
            "ppt/notesSlides/notesSlide1.xml#p:sp[@id=3]/a:p[1]",
            "ppt/comments/comment1.xml#p:cm[@idx=3]",
            "ppt/comments/modernComment_1.xml#p188:cm[1]/a:p[1]",
            "ppt/comments/modernComment_1.xml#p188:cm[1]/p188:reply[1]/a:p[1]",
        ]
    );
}

#[test]
fn a_decimal_comment_id_names_the_comment() {
    let inner = concat!(
        r#"<p188:cm id="12"><p188:replyLst><p188:reply id="13"><p188:txBody><a:bodyPr/>"#,
        r#"<a:p><a:r><a:t>R.</a:t></a:r></a:p></p188:txBody></p188:reply></p188:replyLst>"#,
        r#"<p188:txBody><a:bodyPr/><a:p><a:r><a:t>C.</a:t></a:r></a:p></p188:txBody></p188:cm>"#,
    );
    let extraction = read(
        &Pptx::with_slide(&sp("5", "", &["S."]))
            .modern_comments(1, inner)
            .build(),
    );
    assert_eq!(
        &locators(&extraction)[1..],
        [
            "ppt/comments/modernComment_1.xml#p188:cm[@id=12]/a:p[1]",
            "ppt/comments/modernComment_1.xml#p188:cm[@id=12]/p188:reply[@id=13]/a:p[1]",
        ]
    );
}

#[test]
fn the_same_bytes_give_the_same_segments() {
    let bytes = Pptx::new()
        .slide(1, &format!("{}{TABLE}", sp("5", "", &["One."])))
        .notes(1, &sp("3", "body", &["Note."]))
        .comments(1, LEGACY)
        .modern_comments(1, MODERN)
        .build();
    assert_eq!(
        extract(BinaryFormat::Pptx, &bytes),
        extract(BinaryFormat::Pptx, &bytes)
    );
}

#[test]
fn two_slides_may_reuse_a_shape_id() {
    let pptx = Pptx::new()
        .slide(1, &sp("5", "", &["One."]))
        .slide(2, &sp("5", "", &["Two."]));
    let extraction = read(&pptx.build());
    assert_eq!(
        locators(&extraction),
        [
            "ppt/slides/slide1.xml#p:sp[@id=5]/a:p[1]",
            "ppt/slides/slide2.xml#p:sp[@id=5]/a:p[1]",
        ]
    );
}

#[test]
fn a_missing_or_repeated_shape_id_gets_its_position() {
    let shapes = format!(
        "{}{}{}{}{}",
        sp("", "", &["No id."]),
        sp("9", "", &["First."]),
        sp("9", "", &["Repeat."]),
        sp("x1", "", &["Not decimal."]),
        sp("-4", "", &["Signed."]),
    );
    let extraction = read(&Pptx::with_slide(&shapes).build());
    assert_eq!(
        locators(&extraction),
        [
            "ppt/slides/slide1.xml#p:sp[1]/a:p[1]",
            "ppt/slides/slide1.xml#p:sp[@id=9]/a:p[1]",
            "ppt/slides/slide1.xml#p:sp[3]/a:p[1]",
            "ppt/slides/slide1.xml#p:sp[4]/a:p[1]",
            "ppt/slides/slide1.xml#p:sp[5]/a:p[1]",
        ]
    );
}

#[test]
fn a_shape_without_text_leaves_its_id_to_a_later_shape() {
    let shapes = format!("{}{}", sp("9", "", &[]), sp("9", "", &["Text."]));
    let extraction = read(&Pptx::with_slide(&shapes).build());
    assert_eq!(
        locators(&extraction),
        ["ppt/slides/slide1.xml#p:sp[@id=9]/a:p[1]"]
    );
}

#[test]
fn a_direct_id_on_a_shape_is_ignored_for_its_non_visual_id() {
    let both = r#"<p:sp id="99"><p:nvSpPr><p:cNvPr id="5" name="S"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:p><a:r><a:t>X</a:t></a:r></a:p></p:txBody></p:sp>"#;
    let direct = r#"<p:sp id="99"><p:nvSpPr><p:cNvPr name="S"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:p><a:r><a:t>X</a:t></a:r></a:p></p:txBody></p:sp>"#;
    let at = |shapes: &str| locators(&read(&Pptx::with_slide(shapes).build())).join(",");
    assert_eq!(at(both), "ppt/slides/slide1.xml#p:sp[@id=5]/a:p[1]");
    assert_eq!(at(direct), "ppt/slides/slide1.xml#p:sp[1]/a:p[1]");
}

#[test]
fn a_direct_id_on_a_frame_is_ignored_for_its_non_visual_id() {
    let both = TABLE.replacen("<p:graphicFrame>", r#"<p:graphicFrame id="99">"#, 1);
    let direct = both.replacen(r#"<p:cNvPr id="7""#, "<p:cNvPr", 1);
    let first = |shapes: &str| locators(&read(&Pptx::with_slide(shapes).build()))[0].to_owned();
    assert_eq!(
        first(&both),
        "ppt/slides/slide1.xml#p:graphicFrame[@id=7]/a:tbl/a:tr[1]/a:tc[1]/a:p[1]"
    );
    assert_eq!(
        first(&direct),
        "ppt/slides/slide1.xml#p:graphicFrame[1]/a:tbl/a:tr[1]/a:tc[1]/a:p[1]"
    );
}

#[test]
fn a_repeated_comment_idx_gets_its_position() {
    let inner = concat!(
        r#"<p:cm idx="1"><p:text>A.</p:text></p:cm><p:cm idx="1"><p:text>B.</p:text></p:cm>"#,
        r#"<p:cm><p:text>C.</p:text></p:cm>"#,
    );
    let extraction = read(
        &Pptx::with_slide(&sp("5", "", &["S."]))
            .comments(1, inner)
            .build(),
    );
    assert_eq!(
        &locators(&extraction)[1..],
        [
            "ppt/comments/comment1.xml#p:cm[@idx=1]",
            "ppt/comments/comment1.xml#p:cm[2]",
            "ppt/comments/comment1.xml#p:cm[3]",
        ]
    );
}

#[test]
fn many_repeated_ids_are_all_positional_and_unique() {
    let mut shapes = String::new();
    for _ in 0..3_000 {
        shapes.push_str(&sp("4", "", &["x"]));
    }
    let extraction = read(&Pptx::with_slide(&shapes).stored().build());
    let all = locators(&extraction);
    assert_eq!(all.len(), 3_000);
    assert_eq!(all[0], "ppt/slides/slide1.xml#p:sp[@id=4]/a:p[1]");
    assert_eq!(all[2_999], "ppt/slides/slide1.xml#p:sp[3000]/a:p[1]");
    let unique: std::collections::HashSet<&&str> = all.iter().collect();
    assert_eq!(unique.len(), 3_000);
}

#[test]
fn a_stored_part_gives_the_span_of_its_text() {
    let bytes = Pptx::with_slide(&sp("5", "", &["Spanned text."]))
        .stored()
        .build();
    let span = read(&bytes).segments[0].span;
    let start = usize::try_from(span.start()).expect("small");
    let end = usize::try_from(span.end()).expect("small");
    assert_eq!(&bytes[start..end], b"Spanned text.");
}

#[rstest]
#[case::pptm(
    BinaryFormat::Pptm,
    "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml"
)]
#[case::ppsx(
    BinaryFormat::Ppsx,
    "application/vnd.openxmlformats-officedocument.presentationml.slideshow.main+xml"
)]
#[case::ppsm(
    BinaryFormat::Ppsm,
    "application/vnd.ms-powerpoint.slideshow.macroEnabled.main+xml"
)]
#[case::potx(
    BinaryFormat::Potx,
    "application/vnd.openxmlformats-officedocument.presentationml.template.main+xml"
)]
#[case::potm(
    BinaryFormat::Potm,
    "application/vnd.ms-powerpoint.template.macroEnabled.main+xml"
)]
fn each_variant_reads_like_pptx(#[case] format: BinaryFormat, #[case] main_type: &str) {
    let bytes = Pptx::with_slide(&sp("5", "", &["Variant."]))
        .main_type(main_type)
        .build();
    assert_eq!(texts(&read_as(format, &bytes)), [("Variant.", "body")]);
    assert_eq!(failed(&bytes), Failure::Malformed);
}

#[test]
fn a_strict_presentation_is_declined_as_a_variant() {
    let pptx = Pptx::with_slide(&sp("5", "", &["S."]))
        .office_document("http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument");
    assert_eq!(
        failed(&pptx.build()),
        Failure::Declined(DeclineReason::VariantUnsupported)
    );
}

#[test]
fn external_links_and_embedded_objects_are_not_followed() {
    let ole = "application/vnd.openxmlformats-officedocument.oleObject";
    let pptx = Pptx::with_slide(&sp("5", "", &["Slide."]))
        .slide_rel(1, &format!("{REL}hyperlink"), "http://127.0.0.1:9/x", true)
        .slide_rel(1, &format!("{REL}oleObject"), "file:///etc/passwd", true)
        .slide_rel(
            1,
            &format!("{REL}notesSlide"),
            "http://127.0.0.1:9/n.xml",
            true,
        )
        .slide_rel(
            1,
            &format!("{REL}slideLayout"),
            "http://127.0.0.1:9/l.xml",
            true,
        )
        .raw_rel(&format!(
            r#"<Relationship Id="x9" Type="{REL}slideMaster" Target="http://127.0.0.1:9/m.xml" TargetMode="External"/>"#
        ))
        .slide_part(
            1,
            &format!("{REL}oleObject"),
            "ppt/embeddings/oleObject1.bin",
            Some(ole),
            b"\xD0\xCF\x11\xE0",
        );
    let extraction = read(&pptx.build());
    assert_eq!(texts(&extraction), [("Slide.", "body")]);
    let skipped: Vec<(&str, Option<&str>)> = extraction
        .unsupported
        .iter()
        .map(|u| (u.part.as_str(), u.media_type.as_deref()))
        .collect();
    assert_eq!(skipped, [("ppt/embeddings/oleObject1.bin", Some(ole))]);
}

#[test]
fn a_layout_no_slide_or_master_relates_is_unsupported_and_metadata_parts_are_quiet() {
    let layout = part_type("slideLayout");
    let pptx = Pptx::with_slide(&sp("5", "", &["Slide."]))
        .related(
            "slideLayout",
            "ppt/slideLayouts/slideLayout1.xml",
            Some(&layout),
            b"<p:sldLayout/>",
        )
        .related(
            "presProps",
            "ppt/presProps.xml",
            Some(&part_type("presProps")),
            b"<p:presentationPr/>",
        )
        .related(
            "viewProps",
            "ppt/viewProps.xml",
            Some(&part_type("viewProps")),
            b"<p:viewPr/>",
        )
        .related(
            "tableStyles",
            "ppt/tableStyles.xml",
            Some(&part_type("tableStyles")),
            b"<a:tblStyleLst/>",
        )
        .related(
            "commentAuthors",
            "ppt/commentAuthors.xml",
            Some(&part_type("commentAuthors")),
            b"<p:cmAuthorLst/>",
        )
        .related(
            "authors",
            "ppt/authors.xml",
            Some("application/vnd.ms-powerpoint.authors+xml"),
            b"<p188:authorLst/>",
        )
        .related(
            "printerSettings",
            "ppt/printerSettings/printerSettings1.bin",
            Some("application/vnd.openxmlformats-officedocument.presentationml.printerSettings"),
            b"\x00",
        )
        .related(
            "theme",
            "ppt/theme/theme1.xml",
            Some("application/vnd.openxmlformats-officedocument.theme+xml"),
            b"<a:theme/>",
        )
        .related(
            "image",
            "ppt/media/image1.png",
            Some("image/png"),
            b"\x89PNG",
        );
    let extraction = read(&pptx.build());
    let skipped: Vec<&str> = extraction
        .unsupported
        .iter()
        .map(|u| u.part.as_str())
        .collect();
    assert_eq!(skipped, ["ppt/slideLayouts/slideLayout1.xml"]);
}

const MASTER: &str = "ppt/slideMasters/slideMaster1.xml";

/// The part name of slide layout `n`.
fn layout_name(n: u32) -> String {
    format!("ppt/slideLayouts/slideLayout{n}.xml")
}

/// A body placeholder as a master writes it: `p:ph` with an index and no type.
fn body_placeholder(id: &str, text: &str) -> String {
    sp(id, "", &[text]).replacen("<p:nvPr>", r#"<p:nvPr><p:ph idx="1"/>"#, 1)
}

/// Slide 1 with the text "Slide." on layout 1, and the slide master `MASTER` holding
/// `master`. Layout `n` holds `layouts[n - 1]`. The presentation relates the master, the
/// master relates every layout, and every layout relates the master.
fn layered(master: &str, layouts: &[&str]) -> Pptx {
    let layout_kind = format!("{REL}slideLayout");
    let master_kind = format!("{REL}slideMaster");
    let mut pptx = Pptx::with_slide(&sp("5", "", &["Slide."]))
        .slide_rel(1, &layout_kind, &format!("/{}", layout_name(1)), false)
        .related(
            "slideMaster",
            MASTER,
            Some(&part_type("slideMaster")),
            slide_xml("sldMaster", master).as_bytes(),
        );
    for (n, shapes) in (1..).zip(layouts) {
        let name = layout_name(n);
        pptx = pptx
            .entry(
                &name,
                Some(&part_type("slideLayout")),
                slide_xml("sldLayout", shapes).as_bytes(),
            )
            .part_rel(&name, &master_kind, &format!("/{MASTER}"))
            .part_rel(MASTER, &layout_kind, &format!("/{name}"));
    }
    pptx
}

/// The notes master or handout master `kind`, the part `name`, holding `shapes`.
fn presentation_master(pptx: Pptx, kind: &str, name: &str, shapes: &str) -> Pptx {
    pptx.related(
        kind,
        name,
        Some(&part_type(kind)),
        slide_xml(kind, shapes).as_bytes(),
    )
}

#[test]
fn the_shapes_of_masters_and_layouts_are_read_without_their_placeholders() {
    let master = format!(
        "{}{}{}{}{TABLE}",
        sp("2", "title", &["Click to edit Master title style"]),
        body_placeholder("3", "Click to edit Master text styles"),
        sp("4", "", &["Master note."]),
        group(&format!(
            "{}{}",
            sp("21", "", &["Grouped."]),
            sp("22", "ftr", &["Footer prompt"])
        )),
    );
    let layout = format!(
        "{}{}",
        sp("2", "title", &["Click to edit"]),
        sp("6", "", &["Layout note."])
    );
    let pptx = layered(&master, &[&layout]);
    let pptx = presentation_master(
        pptx,
        "notesMaster",
        "ppt/notesMasters/notesMaster1.xml",
        &format!(
            "{}{}",
            sp("2", "body", &["Notes prompt"]),
            sp("7", "", &["Notes master note."])
        ),
    );
    let pptx = presentation_master(
        pptx,
        "handoutMaster",
        "ppt/handoutMasters/handoutMaster1.xml",
        &sp("3", "", &["Handout note."]),
    );
    let extraction = read(&pptx.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Slide.", "body"),
            ("Handout note.", "body"),
            ("Notes master note.", "body"),
            ("Layout note.", "body"),
            ("Master note.", "body"),
            ("Grouped.", "body"),
            ("A1", "table-cell"),
            ("B1", "table-cell"),
            ("A2", "table-cell"),
        ]
    );
    assert_eq!(
        locators(&extraction),
        [
            "ppt/slides/slide1.xml#p:sp[@id=5]/a:p[1]",
            "ppt/handoutMasters/handoutMaster1.xml#p:sp[@id=3]/a:p[1]",
            "ppt/notesMasters/notesMaster1.xml#p:sp[@id=7]/a:p[1]",
            "ppt/slideLayouts/slideLayout1.xml#p:sp[@id=6]/a:p[1]",
            "ppt/slideMasters/slideMaster1.xml#p:sp[@id=4]/a:p[1]",
            "ppt/slideMasters/slideMaster1.xml#p:sp[@id=21]/a:p[1]",
            "ppt/slideMasters/slideMaster1.xml#p:graphicFrame[@id=7]/a:tbl/a:tr[1]/a:tc[1]/a:p[1]",
            "ppt/slideMasters/slideMaster1.xml#p:graphicFrame[@id=7]/a:tbl/a:tr[1]/a:tc[2]/a:p[1]",
            "ppt/slideMasters/slideMaster1.xml#p:graphicFrame[@id=7]/a:tbl/a:tr[2]/a:tc[1]/a:p[1]",
        ]
    );
    assert!(
        extraction.unsupported.is_empty(),
        "{:?}",
        extraction.unsupported
    );
}

#[test]
fn masters_and_layouts_of_placeholders_only_give_no_notice() {
    let master = format!(
        "{}{}",
        sp("2", "title", &["Click to edit Master title style"]),
        body_placeholder("3", "Click to edit Master text styles"),
    );
    let title = sp("2", "ctrTitle", &["Click to edit Master title style"]);
    let unused = body_placeholder("3", "Click to edit Master text styles");
    let pptx = presentation_master(
        layered(&master, &[&title, &unused]),
        "notesMaster",
        "ppt/notesMasters/notesMaster1.xml",
        &format!("{}{}", sp("2", "sldImg", &[]), sp("3", "body", &["Prompt"])),
    );
    let extraction = read(&pptx.build());
    assert_eq!(extraction.outcome, ReadOutcome::Extracted);
    assert_eq!(texts(&extraction), [("Slide.", "body")]);
    assert!(
        extraction.unsupported.is_empty(),
        "{:?}",
        extraction.unsupported
    );
}

#[test]
fn a_master_or_layout_that_many_parts_relate_is_read_once() {
    let layout_kind = format!("{REL}slideLayout");
    let pptx = layered(
        &sp("4", "", &["Master note."]),
        &[
            &sp("6", "", &["First layout."]),
            &sp("6", "", &["Second layout."]),
        ],
    )
    .slide(2, &sp("5", "", &["Slide two."]))
    .slide_rel(2, &layout_kind, &format!("/{}", layout_name(1)), false)
    .slide_rel(2, &layout_kind, &format!("/{}", layout_name(2)), false);
    let extraction = read(&pptx.build());
    assert_eq!(
        texts(&extraction),
        [
            ("Slide.", "body"),
            ("Slide two.", "body"),
            ("First layout.", "body"),
            ("Second layout.", "body"),
            ("Master note.", "body"),
        ]
    );
}

/// A deck whose second slide holds more XML nodes than the limit that
/// [`a_missing_master_fails_before_a_later_part_is_read`] sets, so reading it is a budget
/// failure.
fn deck_with_a_large_second_slide() -> Pptx {
    let many: String = (10..40)
        .map(|id| sp(&id.to_string(), "", &["Big."]))
        .collect();
    Pptx::with_slide(&sp("5", "", &["S."])).slide(2, &many)
}

/// A `Default` that gives the extension `lay` the content type of a part `kind`, so a
/// target with that extension passes the type check whether or not it exists.
fn default_type(kind: &str) -> String {
    format!(
        r#"<Default Extension="lay" ContentType="{}"/>"#,
        part_type(kind)
    )
}

#[rstest]
#[case::presentation_master(deck_with_a_large_second_slide()
    .raw_type(&default_type("notesMaster"))
    .raw_rel(&format!(
        r#"<Relationship Id="x9" Type="{REL}notesMaster" Target="notesMasters/none.lay"/>"#)))]
#[case::slide_layout(deck_with_a_large_second_slide()
    .raw_type(&default_type("slideLayout"))
    .slide_rel(1, &format!("{REL}slideLayout"), "/ppt/slideLayouts/none.lay", false))]
fn a_missing_master_fails_before_a_later_part_is_read(#[case] pptx: Pptx) {
    let bytes = pptx.build();
    // The parts of a container share the node budget: 100 nodes admit every part before
    // the missing master, and the second slide alone takes more than 400.
    let limits = Limits {
        xml_nodes: 100,
        ..Limits::default()
    };
    let complete = Pptx::with_slide(&sp("5", "", &["S."])).build();
    assert!(
        matches!(
            extract_with(BinaryFormat::Pptx, &complete, &limits),
            Reply::Read(_)
        ),
        "the limit admits the first slide"
    );
    let reply = extract_with(BinaryFormat::Pptx, &bytes, &limits);
    assert_eq!(reply, Reply::Failed(Failure::Malformed));
    validate(bytes.len() as u64, reply, Extractor::BuiltIn).expect("valid output");
}

#[rstest]
#[case::notes_master("notesMaster", "ppt/notesMasters/notesMaster1.xml")]
#[case::handout_master("handoutMaster", "ppt/handoutMasters/handoutMaster1.xml")]
fn a_master_that_relates_no_master_ignores_its_relationships(
    #[case] kind: &str,
    #[case] name: &str,
) {
    let (dir, file) = name.rsplit_once('/').expect("a directory");
    let pptx = presentation_master(
        Pptx::with_slide(&sp("5", "", &["Slide."])),
        kind,
        name,
        &sp("7", "", &["Master note."]),
    )
    .entry(&format!("{dir}/_rels/{file}.rels"), None, b"<Relationships");
    let extraction = read(&pptx.build());
    assert_eq!(
        texts(&extraction),
        [("Slide.", "body"), ("Master note.", "body")]
    );
}

#[rstest]
#[case::slide_type(Pptx::new().slide(1, &sp("5", "", &["S."])).raw_type(
    r#"<Override PartName="/ppt/slides/slide1.xml" ContentType="application/xml"/>"#))]
#[case::slide_root(Pptx::new().slide_xml(1, &slide_xml("notes", &sp("5", "", &["S."]))))]
#[case::no_tree(Pptx::new().slide_xml(1, &format!("<p:sld{NS}/>")))]
#[case::notes_type(Pptx::with_slide(&sp("5", "", &["S."])).slide_part(
    1, &format!("{REL}notesSlide"), "ppt/notesSlides/notesSlide1.xml", Some("application/xml"),
    slide_xml("notes", &sp("3", "", &["Hidden."])).as_bytes()))]
#[case::notes_root(Pptx::with_slide(&sp("5", "", &["S."])).slide_part(
    1, &format!("{REL}notesSlide"), "ppt/notesSlides/notesSlide1.xml", Some(&part_type("notesSlide")),
    slide_xml("sld", &sp("3", "", &["Hidden."])).as_bytes()))]
#[case::comments_type(Pptx::with_slide(&sp("5", "", &["S."])).slide_part(
    1, &format!("{REL}comments"), "ppt/comments/comment1.xml", Some("application/xml"),
    format!("<p:cmLst{NS}/>").as_bytes()))]
#[case::missing_notes(Pptx::with_slide(&sp("5", "", &["S."]))
    .slide_rel(1, &format!("{REL}notesSlide"), "/ppt/notesSlides/none.xml", false))]
#[case::outside(Pptx::with_slide(&sp("5", "", &["S."]))
    .slide_rel(1, &format!("{REL}notesSlide"), "../../../x.xml", false))]
#[case::dangling_slide_id(Pptx::new().presentation(&format!(
    r#"<p:presentation{NS}><p:sldIdLst><p:sldId id="256" r:id="nope"/></p:sldIdLst></p:presentation>"#)))]
#[case::slide_id_wrong_type(Pptx::with_slide(&sp("5", "", &["S."])).presentation(&format!(
    r#"<p:presentation{NS}><p:sldIdLst><p:sldId id="256" r:id="x1"/></p:sldIdLst></p:presentation>"#))
    .related("notesMaster", "ppt/nm.xml", Some(&part_type("notesMaster")), b"<p:notesMaster/>"))]
#[case::presentation_root(Pptx::new().presentation(&format!("<p:sld{NS}/>")))]
#[case::unlisted_external_slide(Pptx::with_slide(&sp("5", "", &["S."])).raw_rel(&format!(
    r#"<Relationship Id="x9" Type="{REL}slide" Target="http://example.com/s.xml" TargetMode="External"/>"#)))]
#[case::unlisted_missing_slide(Pptx::with_slide(&sp("5", "", &["S."])).raw_rel(&format!(
    r#"<Relationship Id="x9" Type="{REL}slide" Target="slides/slide9.xml"/>"#)).raw_type(&format!(
    r#"<Override PartName="/ppt/slides/slide9.xml" ContentType="{}"/>"#, part_type("slide"))))]
#[case::no_main(Pptx::with_slide(&sp("5", "", &["S."])).office_document(&format!("{REL}other")))]
#[case::missing_layout(Pptx::with_slide(&sp("5", "", &["S."]))
    .slide_rel(1, &format!("{REL}slideLayout"), "/ppt/slideLayouts/none.xml", false))]
#[case::layout_type(Pptx::with_slide(&sp("5", "", &["S."])).slide_part(
    1, &format!("{REL}slideLayout"), "ppt/slideLayouts/slideLayout1.xml", Some("application/xml"),
    slide_xml("sldLayout", &sp("3", "", &["L."])).as_bytes()))]
#[case::master_root(Pptx::with_slide(&sp("5", "", &["S."])).related(
    "slideMaster", "ppt/slideMasters/slideMaster1.xml", Some(&part_type("slideMaster")),
    slide_xml("sldLayout", &sp("3", "", &["M."])).as_bytes()))]
#[case::outside_master(Pptx::with_slide(&sp("5", "", &["S."])).raw_rel(&format!(
    r#"<Relationship Id="x9" Type="{REL}handoutMaster" Target="../../x.xml"/>"#)))]
fn a_part_that_fails_its_type_or_relationship_check_is_malformed(#[case] pptx: Pptx) {
    assert_eq!(failed(&pptx.build()), Failure::Malformed);
}

#[rstest]
#[case::slide(Pptx::new().slide_xml(1, &format!(
    r#"<!DOCTYPE p:sld [<!ENTITY a "x">]><p:sld{NS}><p:cSld><p:spTree/></p:cSld></p:sld>"#)))]
#[case::notes(Pptx::with_slide(&sp("5", "", &["S."])).slide_part(
    1, &format!("{REL}notesSlide"), "ppt/notesSlides/notesSlide1.xml", Some(&part_type("notesSlide")),
    format!(r#"<!DOCTYPE p:notes [<!ENTITY a "x">]><p:notes{NS}/>"#).as_bytes()))]
#[case::comments(Pptx::with_slide(&sp("5", "", &["S."])).slide_part(
    1, &format!("{REL}comments"), "ppt/comments/comment1.xml", Some(COMMENTS_TYPE),
    format!(r#"<!DOCTYPE p:cmLst [<!ENTITY a "x">]><p:cmLst{NS}/>"#).as_bytes()))]
#[case::master(Pptx::with_slide(&sp("5", "", &["S."])).related(
    "notesMaster", "ppt/notesMasters/notesMaster1.xml", Some(&part_type("notesMaster")),
    format!(r#"<!DOCTYPE p:notesMaster [<!ENTITY a "x">]><p:notesMaster{NS}/>"#).as_bytes()))]
fn an_internal_subset_in_any_part_is_refused(#[case] pptx: Pptx) {
    assert_eq!(failed(&pptx.build()), Failure::Malformed);
}

/// A DOCTYPE without an internal subset is skipped and its part is read.
#[test]
fn a_doctype_without_an_internal_subset_is_skipped() {
    let slide = format!(
        "<!DOCTYPE p:sld>{}",
        slide_xml("sld", &sp("5", "", &["S."]))
    );
    let extraction = read(&Pptx::new().slide_xml(1, &slide).build());
    assert_eq!(texts(&extraction), [("S.", "body")]);
}

#[test]
fn an_encrypted_entry_gives_encrypted() {
    let mut item = Item::stored(b"ppt/presentation.xml", b"<p:presentation/>");
    item.flags = 1;
    assert_eq!(failed(&build(&[item])), Failure::Encrypted);
}

#[test]
fn a_deck_with_no_text_is_empty() {
    let shapes = format!("{}{}", sp("5", "", &[" "]), sp("6", "", &[]));
    let extraction = read(
        &Pptx::with_slide(&shapes)
            .notes(1, &sp("3", "sldNum", &["4"]))
            .build(),
    );
    assert_eq!(extraction.outcome, ReadOutcome::Empty);
    assert_eq!(extraction.segments, []);
}

#[test]
fn a_deck_with_no_slides_is_empty() {
    let extraction = read(&Pptx::new().build());
    assert_eq!(extraction.outcome, ReadOutcome::Empty);
}

#[test]
fn a_reader_limit_is_a_budget_failure_with_its_name() {
    let bytes = Pptx::with_slide(&sp("5", "", &["S."])).build();
    let limits = Limits {
        xml_nodes: 3,
        ..Limits::default()
    };
    let reply = extract_with(BinaryFormat::Pptx, &bytes, &limits);
    let Reply::Failed(Failure::Budget { budget, limit }) = reply.clone() else {
        panic!("expected a budget failure, got {reply:?}");
    };
    assert_eq!((budget.as_str(), limit), ("xml-nodes", 3));
    validate(bytes.len() as u64, reply, Extractor::BuiltIn).expect("valid output");
}

#[rstest]
#[case::drawio_png(BinaryFormat::DrawioPng)]
fn a_format_this_crate_does_not_read_yet_is_declined(#[case] format: BinaryFormat) {
    let bytes = Pptx::with_slide(&sp("5", "", &["S."]))
        .main_type(PPTX_MAIN)
        .build();
    assert_eq!(
        failed_as(format, &bytes),
        Failure::Declined(DeclineReason::UnknownFormat)
    );
}

/// C5: the parts of one container share one `xml-nodes` budget, and a part that the read
/// does not charge would let the total pass one node short.
#[test]
fn the_parts_of_a_container_share_one_node_budget() {
    let bytes = Pptx::with_slide(&sp("5", "", &["S."]))
        .notes(1, &sp("3", "", &["N."]))
        .build();
    assert_tight_node_budget(BinaryFormat::Pptx, &bytes);
}
