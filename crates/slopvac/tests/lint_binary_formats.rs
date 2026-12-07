//! `slopvac lint` on a real document of each binary format, through the built binary.
//!
//! Each case builds a small container, names it, and checks the report: the findings of
//! the rule that `leverage` trips, the `origin` locator of each (the part and the place in
//! it), the `unchecked` list and the exit code. The OOXML and ODF cases put the prose in the
//! body and in one part that is not the body, so a finding in the second shows that the
//! extractor reads that part. Ids that share a reader differ only in the name and in the
//! content type or `mimetype`, so one table covers them.
//!
//! Routing, rejections of unread formats and symlink names are in `lint_binary_routing.rs`.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

mod binary_run;

use std::fmt::Write as _;
use std::io::Write as _;

use binary_run::{RULE, Run, lint, png_chunk, zip};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use rstest::rstest;
use serde_json::Value;

/// The prose that trips `RULE`.
const TEXT: &str = "We leverage the data.";

/// The relationship type prefix of the officeDocument family.
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";

/// The OOXML family of a format id.
#[derive(Clone, Copy)]
enum Family {
    Word,
    Slides,
    Sheet,
}

/// One part of an OOXML package: its name, its content type and its XML.
struct PartDef<'a>(&'a str, &'a str, String);

/// One relationship: the source part, its id, the relationship type suffix and the target.
struct RelDef<'a>(&'a str, &'a str, &'a str, &'a str);

/// An OOXML package whose main part is the first of `parts`, with `rels` between parts.
fn ooxml(main_type: &str, parts: &[PartDef<'_>], rels: &[RelDef<'_>]) -> Vec<u8> {
    let mut types = String::from(
        "<?xml version=\"1.0\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>",
    );
    for (i, PartDef(name, content_type, _)) in parts.iter().enumerate() {
        let content_type = if i == 0 { main_type } else { content_type };
        if content_type.is_empty() {
            continue;
        }
        write!(
            types,
            "<Override PartName=\"/{name}\" ContentType=\"{content_type}\"/>"
        )
        .expect("write to a String");
    }
    types.push_str("</Types>");
    let rels_open = "<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">";
    let root = format!(
        "{rels_open}<Relationship Id=\"rId1\" Type=\"{REL}officeDocument\" Target=\"/{}\"/></Relationships>",
        parts[0].0
    );
    let mut entries: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), types.into_bytes()),
        ("_rels/.rels".to_owned(), root.into_bytes()),
    ];
    for PartDef(name, _, xml) in parts {
        entries.push(((*name).to_owned(), xml.clone().into_bytes()));
        let mut own = String::new();
        for RelDef(source, id, kind, target) in rels.iter().filter(|r| r.0 == *name) {
            let _ = source;
            write!(
                own,
                "<Relationship Id=\"{id}\" Type=\"{REL}{kind}\" Target=\"/{target}\"/>"
            )
            .expect("write to a String");
        }
        if !own.is_empty() {
            let (dir, file) = name.rsplit_once('/').expect("a part in a directory");
            entries.push((
                format!("{dir}/_rels/{file}.rels"),
                format!("{rels_open}{own}</Relationships>").into_bytes(),
            ));
        }
    }
    let borrowed: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    zip(&borrowed)
}

/// A Word package: `TEXT` in the body and in one comment.
fn word(main_type: &str) -> Vec<u8> {
    let w = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"";
    let document = format!(
        "<w:document {w}><w:body><w:p><w:r><w:t>{TEXT}</w:t></w:r></w:p></w:body></w:document>"
    );
    let comments = format!(
        "<w:comments {w}><w:comment w:id=\"0\" w:author=\"A\"><w:p><w:r><w:t>{TEXT}</w:t></w:r></w:p></w:comment></w:comments>"
    );
    let parts = [
        PartDef("word/document.xml", "", document),
        PartDef(
            "word/comments.xml",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml",
            comments,
        ),
    ];
    ooxml(
        main_type,
        &parts,
        &[RelDef(
            "word/document.xml",
            "c1",
            "comments",
            "word/comments.xml",
        )],
    )
}

/// A presentation package: `TEXT` in one slide shape and in its notes.
fn slides(main_type: &str) -> Vec<u8> {
    let ns = "xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";
    let tree = |root: &str, id: u32, ph: &str| {
        format!(
            "<p:{root} {ns}><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/><p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"S\"/><p:cNvSpPr/><p:nvPr>{ph}</p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:p><a:r><a:t>{TEXT}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:{root}>"
        )
    };
    let presentation = format!(
        "<p:presentation {ns}><p:sldIdLst><p:sldId id=\"256\" r:id=\"s1\"/></p:sldIdLst></p:presentation>"
    );
    ooxml(
        main_type,
        &[
            PartDef("ppt/presentation.xml", "", presentation),
            PartDef(
                "ppt/slides/slide1.xml",
                "application/vnd.openxmlformats-officedocument.presentationml.slide+xml",
                tree("sld", 2, ""),
            ),
            PartDef(
                "ppt/notesSlides/notesSlide1.xml",
                "application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml",
                tree("notes", 3, "<p:ph type=\"body\"/>"),
            ),
        ],
        &[
            RelDef(
                "ppt/presentation.xml",
                "s1",
                "slide",
                "ppt/slides/slide1.xml",
            ),
            RelDef(
                "ppt/slides/slide1.xml",
                "n1",
                "notesSlide",
                "ppt/notesSlides/notesSlide1.xml",
            ),
        ],
    )
}

/// A workbook package: `TEXT` in cell `B4`, in the header of the sheet and in a comment on
/// `A1`.
fn sheet(main_type: &str) -> Vec<u8> {
    let ns = "xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";
    let workbook = format!(
        "<workbook {ns}><sheets><sheet name=\"Sheet1\" sheetId=\"1\" r:id=\"s1\"/></sheets></workbook>"
    );
    let worksheet = format!(
        "<worksheet {ns}><sheetData><row r=\"4\"><c r=\"B4\" t=\"inlineStr\"><is><t>{TEXT}</t></is></c></row></sheetData><headerFooter><oddHeader>&amp;C{TEXT}</oddHeader></headerFooter></worksheet>"
    );
    let comments = format!(
        "<comments {ns}><authors><author>A</author></authors><commentList><comment ref=\"A1\" authorId=\"0\"><text><r><t>{TEXT}</t></r></text></comment></commentList></comments>"
    );
    ooxml(
        main_type,
        &[
            PartDef("xl/workbook.xml", "", workbook),
            PartDef(
                "xl/worksheets/sheet1.xml",
                "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml",
                worksheet,
            ),
            PartDef(
                "xl/comments1.xml",
                "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml",
                comments,
            ),
        ],
        &[
            RelDef(
                "xl/workbook.xml",
                "s1",
                "worksheet",
                "xl/worksheets/sheet1.xml",
            ),
            RelDef(
                "xl/worksheets/sheet1.xml",
                "c1",
                "comments",
                "xl/comments1.xml",
            ),
        ],
    )
}

/// An `OpenDocument` package of `mimetype`, whose `content.xml` body kind is `kind` and
/// holds `body`, with an optional `styles.xml`.
fn odf(mimetype: &str, kind: &str, body: &str, styles: Option<&str>) -> Vec<u8> {
    let ns = "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\" xmlns:presentation=\"urn:oasis:names:tc:opendocument:xmlns:presentation:1.0\" xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\"";
    let content = format!(
        "<office:document-content {ns}><office:body><office:{kind}>{body}</office:{kind}></office:body></office:document-content>"
    );
    let manifest = format!(
        "<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\"><manifest:file-entry manifest:full-path=\"/\" manifest:media-type=\"{mimetype}\"/></manifest:manifest>"
    );
    let styles = styles.map(|master| {
        format!(
            "<office:document-styles {ns}><office:master-styles>{master}</office:master-styles></office:document-styles>"
        )
    });
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("mimetype", mimetype.as_bytes()),
        ("META-INF/manifest.xml", manifest.as_bytes()),
        ("content.xml", content.as_bytes()),
    ];
    if let Some(styles) = &styles {
        entries.push(("styles.xml", styles.as_bytes()));
    }
    zip(&entries)
}

/// An `OpenDocument` package of `mimetype` for the body `kind`, with the sorted locators of
/// its findings: the text one adds a master-page header.
fn odf_package(kind: &str, mimetype: &str) -> (Vec<u8>, &'static [&'static str]) {
    match kind {
        "text" => (
            odf(
                mimetype,
                "text",
                &format!(
                    "<text:p>{TEXT}<office:annotation><text:p>{TEXT}</text:p></office:annotation></text:p>"
                ),
                Some(&format!(
                    "<style:master-page style:name=\"Standard\"><style:header><text:p>{TEXT}</text:p></style:header></style:master-page>"
                )),
            ),
            &[
                "content.xml#text:p[1]",
                "content.xml#text:p[2]",
                "styles.xml#text:p[1]",
            ],
        ),
        "presentation" => (
            odf(
                mimetype,
                "presentation",
                &format!(
                    "<draw:page><draw:frame><draw:text-box><text:p>{TEXT}</text:p></draw:text-box></draw:frame><presentation:notes><draw:frame presentation:class=\"notes\"><draw:text-box><text:p>{TEXT}</text:p></draw:text-box></draw:frame></presentation:notes></draw:page>"
                ),
                None,
            ),
            &["content.xml#text:p[1]", "content.xml#text:p[2]"],
        ),
        _ => (
            odf(
                mimetype,
                "spreadsheet",
                &format!(
                    "<table:table table:name=\"Sheet1\"><table:table-row><table:table-cell office:value-type=\"string\"><text:p>{TEXT}</text:p><office:annotation><text:p>{TEXT}</text:p></office:annotation></table:table-cell></table:table-row></table:table>"
                ),
                None,
            ),
            &[
                "content.xml#table[1]/A1",
                "content.xml#table[1]/A1/office:annotation",
            ],
        ),
    }
}

/// The locators of the findings of `RULE` in the document `name`, sorted. Every finding
/// carries an origin, and no `unchecked` entry says the read was partial: the one entry
/// that remains is the `info` notice that no word blocklist is set.
fn rule_locators(run: &Run, name: &str) -> Vec<String> {
    let document = run.document(name);
    let unchecked: Vec<&Value> = document["unchecked"]
        .as_array()
        .expect("unchecked")
        .iter()
        .map(|n| &n["code"])
        .filter(|code| **code != "vocabulary-no-blocklist")
        .collect();
    assert_eq!(unchecked, Vec::<&Value>::new(), "{}", run.report);
    let findings = document["findings"].as_array().expect("findings");
    assert!(
        findings.iter().all(|f| f["origin"].is_object()),
        "{}",
        run.report
    );
    let mut locators: Vec<String> = findings
        .iter()
        .filter(|f| f["rule_id"] == RULE)
        .map(|f| {
            f["origin"]["locator"]
                .as_str()
                .expect("a locator")
                .to_owned()
        })
        .collect();
    locators.sort();
    locators
}

/// Check a named container with findings: exit 1, no root notice, and the sorted
/// `expected` locators.
fn assert_findings(name: &str, bytes: &[u8], expected: &[&str]) {
    let run = lint(&[(name, bytes)], &[name]);
    assert_eq!(run.code, Some(1), "{}\n{}", run.stderr, run.report);
    assert_eq!(run.notice_codes(), Vec::<&str>::new(), "{}", run.report);
    let mut want: Vec<&str> = expected.to_vec();
    want.sort_unstable();
    assert_eq!(rule_locators(&run, name), want, "{}", run.report);
}

// --- Office Open XML ---

/// Every OOXML id is read by the family reader, with a finding in the body and one in a part
/// that is not the body.
#[rstest]
#[case::docx(
    Family::Word,
    "a.docx",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"
)]
#[case::docm(
    Family::Word,
    "a.docm",
    "application/vnd.ms-word.document.macroEnabled.main+xml"
)]
#[case::dotx(
    Family::Word,
    "a.dotx",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml"
)]
#[case::dotm(
    Family::Word,
    "a.dotm",
    "application/vnd.ms-word.template.macroEnabledTemplate.main+xml"
)]
#[case::pptx(
    Family::Slides,
    "a.pptx",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"
)]
#[case::pptm(
    Family::Slides,
    "a.pptm",
    "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml"
)]
#[case::ppsx(
    Family::Slides,
    "a.ppsx",
    "application/vnd.openxmlformats-officedocument.presentationml.slideshow.main+xml"
)]
#[case::ppsm(
    Family::Slides,
    "a.ppsm",
    "application/vnd.ms-powerpoint.slideshow.macroEnabled.main+xml"
)]
#[case::potx(
    Family::Slides,
    "a.potx",
    "application/vnd.openxmlformats-officedocument.presentationml.template.main+xml"
)]
#[case::potm(
    Family::Slides,
    "a.potm",
    "application/vnd.ms-powerpoint.template.macroEnabled.main+xml"
)]
#[case::xlsx(
    Family::Sheet,
    "a.xlsx",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"
)]
#[case::xlsm(
    Family::Sheet,
    "a.xlsm",
    "application/vnd.ms-excel.sheet.macroEnabled.main+xml"
)]
#[case::xltx(
    Family::Sheet,
    "a.xltx",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml"
)]
#[case::xltm(
    Family::Sheet,
    "a.xltm",
    "application/vnd.ms-excel.template.macroEnabled.main+xml"
)]
fn an_ooxml_id_is_linted_in_its_body_and_in_another_part(
    #[case] family: Family,
    #[case] name: &str,
    #[case] main_type: &str,
) {
    let (bytes, expected): (Vec<u8>, &[&str]) = match family {
        Family::Word => (
            word(main_type),
            &["word/document.xml#w:p[1]", "word/comments.xml#w:p[1]"],
        ),
        Family::Slides => (
            slides(main_type),
            &[
                "ppt/slides/slide1.xml#p:sp[@id=2]/a:p[1]",
                "ppt/notesSlides/notesSlide1.xml#p:sp[@id=3]/a:p[1]",
            ],
        ),
        Family::Sheet => (
            sheet(main_type),
            &[
                "xl/worksheets/sheet1.xml#B4",
                "xl/worksheets/sheet1.xml#headerFooter/oddHeader",
                "xl/comments1.xml#A1",
            ],
        ),
    };
    assert_findings(name, &bytes, expected);
}

// --- OpenDocument ---

/// Every ODF id is read, the template forms under their `-template` mimetype too.
#[rstest]
#[case::odt("a.odt", "text", "application/vnd.oasis.opendocument.text")]
#[case::ott("a.ott", "text", "application/vnd.oasis.opendocument.text-template")]
#[case::odp(
    "a.odp",
    "presentation",
    "application/vnd.oasis.opendocument.presentation"
)]
#[case::otp(
    "a.otp",
    "presentation",
    "application/vnd.oasis.opendocument.presentation-template"
)]
#[case::ods(
    "a.ods",
    "spreadsheet",
    "application/vnd.oasis.opendocument.spreadsheet"
)]
#[case::ots(
    "a.ots",
    "spreadsheet",
    "application/vnd.oasis.opendocument.spreadsheet-template"
)]
fn an_odf_id_is_linted_in_its_body_and_in_an_annotation_or_note(
    #[case] name: &str,
    #[case] kind: &str,
    #[case] mimetype: &str,
) {
    let (bytes, expected) = odf_package(kind, mimetype);
    assert_findings(name, &bytes, expected);
}

// --- PNG diagrams ---

fn zlib(bytes: &[u8]) -> Vec<u8> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(bytes).expect("compress");
    enc.finish().expect("finish")
}

/// A PNG with one text chunk of `kind` (`tEXt`, `zTXt` or `iTXt`) that holds `value` under
/// `keyword`.
fn png_with(kind: &str, keyword: &str, value: &[u8]) -> Vec<u8> {
    let mut data = keyword.as_bytes().to_vec();
    let chunk_kind = match kind {
        "tEXt" => {
            data.push(0);
            data.extend_from_slice(value);
            *b"tEXt"
        }
        "zTXt" => {
            data.extend_from_slice(&[0, 0]);
            data.extend_from_slice(&zlib(value));
            *b"zTXt"
        }
        _ => {
            // Compressed flag 1, method 0, empty language tag and translated keyword.
            data.extend_from_slice(&[0, 1, 0, 0, 0]);
            data.extend_from_slice(&zlib(value));
            *b"iTXt"
        }
    };
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend(png_chunk(
        *b"IHDR",
        &[0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0],
    ));
    out.extend(png_chunk(chunk_kind, &data));
    out.extend(png_chunk(*b"IDAT", b"pixels"));
    out.extend(png_chunk(*b"IEND", &[]));
    out
}

/// The legacy Excalidraw export: a bare scene with one text element.
fn excalidraw_scene() -> Vec<u8> {
    format!(
        "{{\"type\":\"excalidraw\",\"version\":2,\"elements\":[{{\"type\":\"text\",\"id\":\"t1\",\"text\":\"{TEXT}\"}}]}}"
    )
    .into_bytes()
}

/// A `PlantUML` source with one message label.
fn plantuml_source() -> Vec<u8> {
    format!("@startuml\nAlice -> Bob : {TEXT}\n@enduml\n").into_bytes()
}

/// An Excalidraw source in a `tEXt` chunk, which is the only chunk type the Excalidraw reader
/// reads, or a `PlantUML` source in each kind of text chunk, gives a finding with an origin. The `PlantUML` PNG has no name suffix, so it is named as a bare `.png`, which
/// the keyword of the chunk decides.
#[rstest]
#[case::excalidraw_text(
    "board.excalidraw.png",
    "tEXt",
    "application/vnd.excalidraw+json",
    excalidraw_scene()
)]
#[case::excalidraw_bare_name(
    "board.png",
    "tEXt",
    "application/vnd.excalidraw+json",
    excalidraw_scene()
)]
#[case::plantuml_text("uml.png", "tEXt", "plantuml", plantuml_source())]
#[case::plantuml_ztxt("uml.png", "zTXt", "plantuml", plantuml_source())]
#[case::plantuml_itxt("uml.png", "iTXt", "plantuml", plantuml_source())]
fn a_diagram_png_source_is_linted_with_an_origin(
    #[case] name: &str,
    #[case] chunk: &str,
    #[case] keyword: &str,
    #[case] source: Vec<u8>,
) {
    let png = png_with(chunk, keyword, &source);
    let run = lint(&[(name, &png)], &[name]);
    assert_eq!(run.code, Some(1), "{}\n{}", run.stderr, run.report);
    let document = run.document(name);
    let locators: Vec<&str> = document["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["rule_id"] == RULE)
        .map(|f| f["origin"]["locator"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(locators.len(), 1, "{}", run.report);
    assert!(!locators[0].is_empty(), "{}", run.report);
}

/// A bare `.png` that the user names and that holds no source is a notice, not a failure.
#[test]
fn a_named_png_without_a_source_is_an_info_notice_and_exit_0() {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend(png_chunk(
        *b"IHDR",
        &[0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0],
    ));
    png.extend(png_chunk(*b"IDAT", b"pixels"));
    png.extend(png_chunk(*b"IEND", &[]));
    let run = lint(&[("photo.png", &png)], &["photo.png"]);
    assert_eq!(run.code, Some(0), "{}\n{}", run.stderr, run.report);
    let notices: Vec<(&Value, &Value)> = run.report["notices"]
        .as_array()
        .expect("notices")
        .iter()
        .map(|n| (&n["code"], &n["level"]))
        .collect();
    assert_eq!(
        notices,
        [(&Value::from("binary-no-source"), &Value::from("info"))],
        "{}",
        run.report
    );
}

// --- Failures ---

/// A file with an Office name that is an OLE compound file is an encrypted package.
#[test]
fn an_encrypted_docx_is_unchecked_and_exits_2() {
    let mut bytes = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1".to_vec();
    bytes.extend_from_slice(&[0; 504]);
    let run = lint(&[("secret.docx", &bytes)], &["secret.docx"]);
    assert_eq!(run.code, Some(2), "{}\n{}", run.stderr, run.report);
    let codes: Vec<&Value> = run.document("secret.docx")["unchecked"]
        .as_array()
        .expect("unchecked")
        .iter()
        .map(|n| &n["code"])
        .filter(|code| **code != "vocabulary-no-blocklist")
        .collect();
    assert_eq!(codes, [&Value::from("binary-encrypted")], "{}", run.report);
}

/// A package whose main part is not well-formed XML is corrupt: `extract-malformed`, exit 2.
/// A package that the ZIP reader refuses at open, such as one with a duplicate entry name, is
/// `binary-format-mismatch` instead, because detection never reads its markers.
#[test]
fn a_docx_with_a_broken_main_part_is_malformed_and_exits_2() {
    let bytes = ooxml(
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
        &[PartDef("word/document.xml", "", "<w:document".to_owned())],
        &[],
    );
    let run = lint(&[("broken.docx", &bytes)], &["broken.docx"]);
    assert_eq!(run.code, Some(2), "{}\n{}", run.stderr, run.report);
    let codes: Vec<&Value> = run.document("broken.docx")["unchecked"]
        .as_array()
        .expect("unchecked")
        .iter()
        .map(|n| &n["code"])
        .filter(|code| **code != "vocabulary-no-blocklist")
        .collect();
    assert_eq!(codes, [&Value::from("extract-malformed")], "{}", run.report);
}
