//! Format detection: the signature, the name table and their resolution
//! (plugin-protocol.md section 5.5.1, subsection Format ids).

#![allow(
    clippy::panic,
    clippy::expect_used,
    reason = "test code: a panic is a failed test"
)]

use rstest::rstest;
use slopvac_extract::{
    BinaryFormat, Detection, Disposition, Evidence, MainContentType, NameClass, PngProbe,
    Signature, UnsupportedFormat, ZipProbe, classify_name, is_binary_name, name_promises_source,
    resolve,
};

const DOCX_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";

#[rstest]
#[case::docx(".docx", BinaryFormat::Docx)]
#[case::docm(".docm", BinaryFormat::Docm)]
#[case::dotx(".dotx", BinaryFormat::Dotx)]
#[case::dotm(".dotm", BinaryFormat::Dotm)]
#[case::pptx(".pptx", BinaryFormat::Pptx)]
#[case::pptm(".pptm", BinaryFormat::Pptm)]
#[case::ppsx(".ppsx", BinaryFormat::Ppsx)]
#[case::ppsm(".ppsm", BinaryFormat::Ppsm)]
#[case::potx(".potx", BinaryFormat::Potx)]
#[case::potm(".potm", BinaryFormat::Potm)]
#[case::xlsx(".xlsx", BinaryFormat::Xlsx)]
#[case::xlsm(".xlsm", BinaryFormat::Xlsm)]
#[case::xltx(".xltx", BinaryFormat::Xltx)]
#[case::xltm(".xltm", BinaryFormat::Xltm)]
#[case::odt(".odt", BinaryFormat::Odt)]
#[case::ott(".ott", BinaryFormat::Odt)]
#[case::odp(".odp", BinaryFormat::Odp)]
#[case::otp(".otp", BinaryFormat::Odp)]
#[case::ods(".ods", BinaryFormat::Ods)]
#[case::ots(".ots", BinaryFormat::Ods)]
#[case::drawio_png(".drawio.png", BinaryFormat::DrawioPng)]
#[case::excalidraw_png(".excalidraw.png", BinaryFormat::ExcalidrawPng)]
fn each_listed_suffix_names_its_format(#[case] suffix: &str, #[case] format: BinaryFormat) {
    let name = format!("docs/file{suffix}");
    assert_eq!(classify_name(&name), NameClass::Format(format));
    assert_eq!(
        classify_name(&name.to_ascii_uppercase()),
        NameClass::Format(format)
    );
    assert!(is_binary_name(&name));
}

#[rstest]
#[case::plain_png("figure.png", NameClass::Png)]
#[case::plain_png_upper("FIGURE.PNG", NameClass::Png)]
#[case::epub("book.ePub", NameClass::Unsupported(UnsupportedFormat::Epub))]
#[case::pdf("spec.PDF", NameClass::Unsupported(UnsupportedFormat::Pdf))]
#[case::markdown("notes.md", NameClass::Other)]
#[case::legacy_word("old.doc", NameClass::Other)]
#[case::suffix_inside_name("a.docx.md", NameClass::Other)]
#[case::no_dot("docx", NameClass::Other)]
#[case::drawio_svg("flow.drawio.svg", NameClass::Other)]
fn names_outside_the_listed_formats_classify_apart(
    #[case] name: &str,
    #[case] expected: NameClass,
) {
    assert_eq!(classify_name(name), expected);
    assert!(!is_binary_name(name));
}

#[rstest]
#[case::drawio_png("a.drawio.png", true)]
#[case::excalidraw_png("a.Excalidraw.PNG", true)]
#[case::drawio_svg("a.drawio.svg", true)]
#[case::plain_png("a.png", false)]
#[case::plain_svg("a.svg", false)]
fn only_diagram_suffixes_promise_a_source(#[case] name: &str, #[case] promises: bool) {
    assert_eq!(name_promises_source(name), promises);
}

#[rstest]
#[case::png(b"\x89PNG\r\n\x1a\nIHDR".as_slice(), Signature::Png)]
#[case::zip(b"PK\x03\x04\x14\x00".as_slice(), Signature::Zip)]
#[case::compound(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1".as_slice(), Signature::CompoundFile)]
#[case::pdf(b"%PDF-1.7".as_slice(), Signature::Pdf)]
#[case::empty_zip(b"PK\x05\x06".as_slice(), Signature::Other)]
#[case::short_png(b"\x89PNG".as_slice(), Signature::Other)]
#[case::empty(b"".as_slice(), Signature::Other)]
#[case::text(b"# Title".as_slice(), Signature::Other)]
fn sniff_reads_the_signature(#[case] head: &[u8], #[case] expected: Signature) {
    assert_eq!(Signature::sniff(head), expected);
}

/// A ZIP package with `[Content_Types].xml`, read to the end: `Some` main type, or none.
fn ooxml(main: Option<&str>) -> Evidence {
    let main = main.map_or(MainContentType::NotFound, |m| {
        MainContentType::Found(m.to_owned())
    });
    Evidence::Zip(ZipProbe::new().with_content_types(main))
}

fn odf(mimetype: &str) -> Evidence {
    Evidence::Zip(ZipProbe::new().with_mimetype(mimetype))
}

/// A package with both markers: a stored EPUB mimetype and a `[Content_Types].xml` whose
/// main part content type is the `.docx` one.
fn epub_with_content_types() -> Evidence {
    Evidence::Zip(
        ZipProbe::new()
            .with_mimetype("application/epub+zip")
            .with_content_types(MainContentType::Found(DOCX_MAIN.to_owned())),
    )
}

fn png(keywords: &[&str]) -> Evidence {
    Evidence::Png(PngProbe::from_keywords(keywords))
}

#[test]
fn every_office_open_xml_name_with_its_own_content_type_resolves_to_it() {
    for format in BinaryFormat::ALL {
        let Some(main) = format.main_content_type() else {
            continue;
        };
        let name = format!("a.{format}");
        assert_eq!(
            resolve(&name, &ooxml(Some(main))),
            Detection::Format(*format)
        );
    }
}

#[rstest]
#[case::docx(
    "a.docx",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"
)]
#[case::dotm(
    "a.dotm",
    "application/vnd.ms-word.template.macroEnabledTemplate.main+xml"
)]
#[case::ppsm(
    "a.ppsm",
    "application/vnd.ms-powerpoint.slideshow.macroEnabled.main+xml"
)]
#[case::xltm("a.xltm", "application/vnd.ms-excel.template.macroEnabled.main+xml")]
fn the_main_content_type_is_the_published_string(#[case] name: &str, #[case] main: &str) {
    let NameClass::Format(format) = classify_name(name) else {
        panic!("a listed name");
    };
    assert_eq!(format.main_content_type(), Some(main));
}

#[test]
fn a_content_type_matches_without_regard_to_ascii_case() {
    let main = "APPLICATION/VND.MS-WORD.DOCUMENT.MACROENABLED.MAIN+XML";
    assert_eq!(
        resolve("a.docm", &ooxml(Some(main))),
        Detection::Format(BinaryFormat::Docm)
    );
}

#[rstest]
#[case::odt("a.odt", "application/vnd.oasis.opendocument.text", BinaryFormat::Odt)]
#[case::ott(
    "a.ott",
    "application/vnd.oasis.opendocument.text-template",
    BinaryFormat::Odt
)]
#[case::odt_named_template("a.ott", "application/vnd.oasis.opendocument.text", BinaryFormat::Odt)]
#[case::odp(
    "a.odp",
    "application/vnd.oasis.opendocument.presentation",
    BinaryFormat::Odp
)]
#[case::otp(
    "a.otp",
    "application/vnd.oasis.opendocument.presentation-template",
    BinaryFormat::Odp
)]
#[case::ods(
    "a.ods",
    "application/vnd.oasis.opendocument.spreadsheet",
    BinaryFormat::Ods
)]
#[case::ots(
    "a.ots",
    "application/vnd.oasis.opendocument.spreadsheet-template",
    BinaryFormat::Ods
)]
fn an_opendocument_name_with_its_mimetype_resolves_to_it(
    #[case] name: &str,
    #[case] mimetype: &str,
    #[case] format: BinaryFormat,
) {
    assert_eq!(resolve(name, &odf(mimetype)), Detection::Format(format));
}

#[rstest]
#[case::drawio_suffix_wins_over_keyword(
    "a.drawio.png",
    &["application/vnd.excalidraw+json"],
    Detection::Format(BinaryFormat::DrawioPng)
)]
#[case::drawio_suffix_without_keyword("a.drawio.png", &[], Detection::Format(BinaryFormat::DrawioPng))]
#[case::excalidraw_suffix(
    "a.excalidraw.png",
    &[],
    Detection::Format(BinaryFormat::ExcalidrawPng)
)]
#[case::plain_mxfile("a.png", &["mxfile"], Detection::Format(BinaryFormat::DrawioPng))]
#[case::plain_excalidraw(
    "a.png",
    &["application/vnd.excalidraw+json"],
    Detection::Format(BinaryFormat::ExcalidrawPng)
)]
#[case::plain_plantuml("a.png", &["plantuml"], Detection::Format(BinaryFormat::PlantumlPng))]
#[case::first_known_keyword_wins(
    "a.png",
    &["Software", "plantuml", "mxfile"],
    Detection::Format(BinaryFormat::PlantumlPng)
)]
#[case::plain_without_keyword("a.png", &["Software", "Comment"], Detection::NoSource)]
#[case::keyword_is_case_sensitive("a.png", &["MXFILE"], Detection::NoSource)]
fn a_png_name_resolves_by_suffix_then_keyword(
    #[case] name: &str,
    #[case] keywords: &[&str],
    #[case] expected: Detection,
) {
    assert_eq!(resolve(name, &png(keywords)), expected);
}

#[rstest]
#[case::ooxml_compound("a.docx", Evidence::CompoundFile, Detection::Encrypted)]
#[case::ooxml_macro_compound("a.XLSM", Evidence::CompoundFile, Detection::Encrypted)]
#[case::odf_compound("a.odt", Evidence::CompoundFile, Detection::Mismatch)]
#[case::png_compound("a.drawio.png", Evidence::CompoundFile, Detection::Mismatch)]
#[case::ooxml_png("a.docx", png(&[]), Detection::Mismatch)]
#[case::ooxml_other("a.pptx", Evidence::Other, Detection::Mismatch)]
#[case::ooxml_pdf("a.pptx", Evidence::Pdf, Detection::Mismatch)]
#[case::ooxml_no_marker("a.docx", Evidence::Zip(ZipProbe::new()), Detection::Mismatch)]
#[case::ooxml_mimetype(
    "a.docx",
    odf("application/vnd.oasis.opendocument.text"),
    Detection::Mismatch
)]
#[case::ooxml_both_markers(
    "a.docx",
    Evidence::Zip(
        ZipProbe::new()
            .with_mimetype("x")
            .with_content_types(MainContentType::Found(DOCX_MAIN.to_owned()))
    ),
    Detection::Mismatch
)]
#[case::ooxml_no_main_type("a.docx", ooxml(None), Detection::Mismatch)]
#[case::ooxml_main_type_unread(
    "a.docx",
    Evidence::Zip(ZipProbe::new().with_content_types(MainContentType::Unread)),
    Detection::Mismatch
)]
#[case::ooxml_other_variant(
    "a.dotx",
    ooxml(Some(
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"
    )),
    Detection::Mismatch
)]
#[case::ooxml_other_application(
    "a.docx",
    ooxml(Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml")),
    Detection::Mismatch
)]
#[case::ooxml_unknown_type("a.xlsx", ooxml(Some("text/plain")), Detection::Mismatch)]
#[case::odf_no_marker("a.ods", Evidence::Zip(ZipProbe::new()), Detection::Mismatch)]
#[case::odf_content_types("a.odt", ooxml(None), Detection::Mismatch)]
#[case::odf_other_variant(
    "a.odt",
    odf("application/vnd.oasis.opendocument.spreadsheet"),
    Detection::Mismatch
)]
#[case::odf_unlisted(
    "a.odt",
    odf("application/vnd.oasis.opendocument.graphics"),
    Detection::Mismatch
)]
#[case::odf_mimetype_case(
    "a.odt",
    odf("APPLICATION/VND.OASIS.OPENDOCUMENT.TEXT"),
    Detection::Mismatch
)]
#[case::odf_png("a.odp", png(&[]), Detection::Mismatch)]
#[case::drawio_zip("a.drawio.png", ooxml(None), Detection::Mismatch)]
#[case::plain_png_zip("a.png", ooxml(None), Detection::Mismatch)]
#[case::plain_png_other("a.png", Evidence::Other, Detection::Mismatch)]
fn a_signature_or_marker_that_disagrees_with_the_name_is_refused(
    #[case] name: &str,
    #[case] evidence: Evidence,
    #[case] expected: Detection,
) {
    assert_eq!(resolve(name, &evidence), expected);
}

#[rstest]
#[case::epub_mimetype(
    "book.epub",
    odf("application/epub+zip"),
    Detection::Unsupported(UnsupportedFormat::Epub)
)]
#[case::epub_no_mimetype(
    "book.epub",
    Evidence::Zip(ZipProbe::new()),
    Detection::Unsupported(UnsupportedFormat::Epub)
)]
#[case::epub_odf_mimetype(
    "book.epub",
    odf("application/vnd.oasis.opendocument.text"),
    Detection::Mismatch
)]
#[case::opendocument_name_epub_mimetype(
    "a.odt",
    odf("application/epub+zip"),
    Detection::Unsupported(UnsupportedFormat::Epub)
)]
#[case::office_open_xml_name_epub_mimetype(
    "a.docx",
    odf("application/epub+zip"),
    Detection::Unsupported(UnsupportedFormat::Epub)
)]
#[case::png_name_epub_mimetype(
    "a.drawio.png",
    odf("application/epub+zip"),
    Detection::Unsupported(UnsupportedFormat::Epub)
)]
#[case::epub_mimetype_with_content_types(
    "a.docx",
    epub_with_content_types(),
    Detection::Unsupported(UnsupportedFormat::Epub)
)]
#[case::epub_mimetype_with_content_types_opendocument_name(
    "a.odt",
    epub_with_content_types(),
    Detection::Unsupported(UnsupportedFormat::Epub)
)]
#[case::epub_mimetype_with_content_types_epub_name(
    "book.epub",
    epub_with_content_types(),
    Detection::Unsupported(UnsupportedFormat::Epub)
)]
#[case::epub_content_types("book.epub", ooxml(None), Detection::Mismatch)]
#[case::epub_not_zip("book.epub", Evidence::Other, Detection::Mismatch)]
#[case::pdf(
    "spec.pdf",
    Evidence::Pdf,
    Detection::Unsupported(UnsupportedFormat::Pdf)
)]
#[case::pdf_not_pdf("spec.pdf", ooxml(None), Detection::Mismatch)]
fn epub_and_pdf_names_are_unsupported_formats(
    #[case] name: &str,
    #[case] evidence: Evidence,
    #[case] expected: Detection,
) {
    assert_eq!(resolve(name, &evidence), expected);
}

#[rstest]
#[case::markdown("notes.md", Evidence::Other)]
#[case::zip_without_listed_name("archive.zip", ooxml(None))]
#[case::epub_bytes_under_another_name("book.zip", odf("application/epub+zip"))]
#[case::pdf_bytes_under_another_name("spec.txt", Evidence::Pdf)]
#[case::png_bytes_under_another_name("image.bin", png(&["mxfile"]))]
fn a_name_outside_the_table_is_not_a_binary_input(#[case] name: &str, #[case] evidence: Evidence) {
    assert_eq!(resolve(name, &evidence), Detection::NotBinary);
}

#[rstest]
#[case::format(Detection::Format(BinaryFormat::Docx), None)]
#[case::not_binary(Detection::NotBinary, None)]
#[case::no_source(Detection::NoSource, Some(Disposition::InfoNotice("binary-no-source")))]
#[case::encrypted(
    Detection::Encrypted,
    Some(Disposition::Incomplete("binary-encrypted"))
)]
#[case::mismatch(
    Detection::Mismatch,
    Some(Disposition::Incomplete("binary-format-mismatch"))
)]
#[case::unsupported(
    Detection::Unsupported(UnsupportedFormat::Pdf),
    Some(Disposition::Incomplete("input-unsupported"))
)]
fn each_detection_gives_its_disposition(
    #[case] detection: Detection,
    #[case] expected: Option<Disposition>,
) {
    assert_eq!(detection.disposition(), expected);
}

#[test]
fn evidence_reports_its_signature() {
    assert_eq!(png(&[]).signature(), Signature::Png);
    assert_eq!(ooxml(None).signature(), Signature::Zip);
    assert_eq!(Evidence::CompoundFile.signature(), Signature::CompoundFile);
}
