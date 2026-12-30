//! How `slopvac lint` routes binary containers, through the built binary
//! (plugin-protocol.md section 5.5.1, lint-report.md).
//!
//! A walk discovers `.drawio.png`, `.excalidraw.png` and the Office Open XML and
//! `OpenDocument` names by their suffix, compared ASCII case-insensitively. A bare `.png` is
//! read only when the user names it. A named file in a format no extractor reads, such as
//! EPUB or PDF, is a document with the `unchecked` entry `input-unsupported` and
//! `data.format`, and the run exits 2. A walk passes over such a file and the run stays
//! complete. Standard input stays text, and a name outside the format table, such as
//! `book.zip`, is not a binary input.
//!
//! The built-in `Office` extractor reads the Office Open XML and `OpenDocument` formats, so
//! the cases for those names assert only that a named one is a document of the report, not a
//! text-path `input-not-utf8` refusal, and that a walked one reaches binary detection.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use crate::binary_run;

use std::fs;

use binary_run::{RULE, command, lint, lint_in, png, zip};
use rstest::rstest;
use serde_json::Value;

/// A clean Markdown file, so a directory walk always has one text document.
const README: (&str, &[u8]) = ("readme.md", b"Plain words.\n");

/// An Excalidraw PNG with one embedded text element.
const EXCALIDRAW: &[u8] = include_bytes!(
    "../../../slopvac-diagrams/tests/fixtures/png/excalidraw-smiley_embedded_v2.png"
);

/// The Word document main part content type.
const DOCX_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";

/// A Word document whose one paragraph says `text`.
fn docx(text: &str) -> Vec<u8> {
    let types = format!(
        "<?xml version=\"1.0\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Override PartName=\"/word/document.xml\" ContentType=\"{DOCX_MAIN}\"/></Types>"
    );
    let document = format!(
        "<?xml version=\"1.0\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"
    );
    let rels = "<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/></Relationships>";
    zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", rels.as_bytes()),
        ("word/document.xml", document.as_bytes()),
    ])
}

/// An `OpenDocument` text template: the stored `mimetype` names the template form.
fn ott() -> Vec<u8> {
    zip(&[
        (
            "mimetype",
            b"application/vnd.oasis.opendocument.text-template",
        ),
        ("content.xml", b"<?xml version=\"1.0\"?><office:document-content xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\"/>"),
    ])
}

/// An EPUB package: a stored `mimetype` of `application/epub+zip`.
fn epub() -> Vec<u8> {
    zip(&[("mimetype", b"application/epub+zip")])
}

/// A PNG whose `mxfile` text chunk holds a draw.io page with one cell labelled `label`.
fn drawio_png(label: &str) -> Vec<u8> {
    let source = format!(
        "<mxfile><diagram name=\"Page-1\"><mxGraphModel><root><mxCell id=\"c1\" value=\"{label}\" vertex=\"1\"/></root></mxGraphModel></diagram></mxfile>"
    );
    png(Some(("tEXt", "mxfile", source.as_bytes())))
}

/// Whether `document` has a finding of `RULE`, and every finding carries an `origin`.
fn assert_rule_with_origin(document: &Value) {
    let findings = document["findings"].as_array().expect("findings");
    assert!(
        findings.iter().all(|f| f["origin"].is_object()),
        "{document}"
    );
    assert!(findings.iter().any(|f| f["rule_id"] == RULE), "{document}");
}

// --- Routes ---

#[test]
fn a_discovered_drawio_png_is_linted_with_the_origin_of_its_label() {
    let png = drawio_png("We leverage the data.");
    let run = lint(&[README, ("flow.drawio.png", &png)], &["."]);
    assert_rule_with_origin(run.document("flow.drawio.png"));
}

#[test]
fn a_named_bare_png_is_read_for_its_embedded_source() {
    let png = drawio_png("We leverage the data.");
    let run = lint(&[("figure.png", &png)], &["figure.png"]);
    assert_rule_with_origin(run.document("figure.png"));
}

/// The labels of a diagram PNG are prose segments: with the `diagram` category on or off, the
/// prose rules still read them, the diagram rules do not run, and no `diagram-unchecked` entry
/// is added for the source itself (docs/contract/policies.md, section 3.5). The label has seven
/// words, the `diagram.label-run-on` threshold, so a diagram rule that read it would fire.
#[rstest]
#[case::category_on("schema_version = 3\n\n[categories]\ndiagram = \"warning\"\n")]
#[case::category_off("schema_version = 3\n\n[categories]\ndiagram = \"off\"\n")]
fn nightly_a_diagram_png_is_read_by_the_prose_rules_and_not_the_diagram_rules(
    #[case] config: &str,
) {
    let png = drawio_png("We leverage the service that handles requests");
    let run = lint(
        &[
            ("slopvac.toml", config.as_bytes()),
            ("flow.drawio.png", &png),
        ],
        &["flow.drawio.png"],
    );
    let document = run.document("flow.drawio.png");
    let rules: Vec<&str> = document["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| f["rule_id"].as_str().expect("rule_id"))
        .collect();
    assert!(rules.contains(&RULE), "{document}");
    assert!(
        rules.iter().all(|r| !r.starts_with("core:diagram.")),
        "{document}"
    );
    assert!(
        document["unchecked"].as_array().is_none_or(Vec::is_empty),
        "{document}"
    );
}

/// A fence inside a label is Markdown in a prose segment, so it is handled as it is in a
/// Markdown file: diagram findings while the diagram rules are on, as they ship, and
/// `diagram-unchecked` once a config turns them off.
#[test]
fn heavy_a_diagram_fence_inside_a_png_label_is_handled_as_prose_markdown() {
    let png = drawio_png(
        "```mermaid&#10;graph TD&#10;  A[Receives the incoming request from the user and then parses it carefully] --> B&#10;```",
    );
    let off = lint(
        &[
            (
                "slopvac.toml",
                b"schema_version = 3\n\n[categories]\ndiagram = \"off\"\n",
            ),
            ("flow.drawio.png", &png),
        ],
        &["flow.drawio.png"],
    );
    let document = off.document("flow.drawio.png");
    let unchecked = document["unchecked"].as_array().expect("unchecked");
    assert!(
        unchecked.iter().any(|u| u["code"] == "diagram-unchecked"),
        "{document}"
    );
    let on = lint(
        &[
            ("slopvac.toml", b"schema_version = 3\n"),
            ("flow.drawio.png", &png),
        ],
        &["flow.drawio.png"],
    );
    let document = on.document("flow.drawio.png");
    let findings = document["findings"].as_array().expect("findings");
    assert!(
        findings
            .iter()
            .any(|f| f["rule_id"] == "core:diagram.label-run-on"),
        "{document}"
    );
    assert!(
        document["unchecked"].as_array().is_none_or(Vec::is_empty),
        "{document}"
    );
}

/// A walk sends each diagram PNG name to the built-in extractor, whatever the case of its
/// suffix.
#[rstest]
#[case::excalidraw_png("board.excalidraw.png", EXCALIDRAW.to_vec())]
#[case::mixed_case_drawio_suffix("flow.Drawio.PNG", drawio_png("We leverage the data."))]
fn a_walk_routes_a_binary_name_to_the_binary_path(#[case] name: &str, #[case] bytes: Vec<u8>) {
    let run = lint(&[README, (name, &bytes)], &["."]);
    assert!(run.paths().contains(&name), "{}", run.report);
    assert!(
        !run.notice_codes().contains(&"input-not-utf8"),
        "{}",
        run.report
    );
    assert!(!run.stderr.contains("input-not-utf8"), "{}", run.stderr);
}

/// A walk sends an Office or `OpenDocument` name to binary detection: bytes that are no
/// package of that kind are `binary-format-mismatch`, never a text document or a discovery
/// skip.
#[rstest]
#[case::docx("report.docx")]
#[case::odf_template("letter.ott")]
#[case::upper_case_office_suffix("REPORT.DOCX")]
fn a_walk_sends_an_office_name_to_binary_detection(#[case] name: &str) {
    let run = lint(&[README, (name, b"Plain words.\n")], &["."]);
    let codes: Vec<&Value> = run.document(name)["unchecked"]
        .as_array()
        .expect("unchecked")
        .iter()
        .map(|n| &n["code"])
        .collect();
    assert_eq!(
        codes,
        [&Value::from("binary-format-mismatch")],
        "{}",
        run.report
    );
}

/// A named Office or `OpenDocument` file is a document of the report, never a text-path
/// refusal.
#[rstest]
#[case::docx("report.docx", docx("We leverage the data."))]
#[case::odf_template("letter.ott", ott())]
#[case::upper_case_office_suffix("REPORT.DOCX", docx("We leverage the data."))]
fn a_named_office_file_reaches_the_binary_path(#[case] name: &str, #[case] bytes: Vec<u8>) {
    let run = lint(&[(name, &bytes)], &[name]);
    assert_eq!(run.paths(), [name], "{}", run.report);
    assert!(!run.stderr.contains("input-not-utf8"), "{}", run.stderr);
}

/// A walked clean Word document is read by the `Office` extractor and checks, so the run
/// stays complete.
#[test]
fn a_walked_clean_office_document_leaves_the_run_complete() {
    let run = lint(&[README, ("report.docx", &docx("Plain words."))], &["."]);
    assert_eq!(run.code, Some(0), "{}\n{}", run.stderr, run.report);
    assert!(run.paths().contains(&"report.docx"), "{}", run.report);
}

/// A named symlink is detected by its own name, so a link `flow.drawio.png` to an
/// extensionless file of draw.io PNG bytes is read as a draw.io PNG.
#[cfg(unix)]
#[test]
fn a_named_symlink_is_detected_by_its_link_name() {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(dir.path().join("blob"), drawio_png("We leverage the data.")).expect("write");
    std::os::unix::fs::symlink("blob", dir.path().join("flow.drawio.png")).expect("symlink");
    let run = lint_in(dir.path(), &["flow.drawio.png"]);
    let paths = run.paths();
    assert_eq!(paths.len(), 1, "{}", run.report);
    assert_rule_with_origin(run.document(paths[0]));
}

// --- Settings by genre ---

/// A binary container gets the settings of the genre the engine picks for it, as a text file
/// at the same place does: `reference` sets the `strict` profile, and the default genre
/// `consumer` sets `normal`.
#[rstest]
#[case::drawio_under_reference(
    "reference/flow.drawio.png",
    drawio_png("We leverage the data."),
    "reference",
    "strict"
)]
#[case::docx_under_reference(
    "reference/report.docx",
    docx("We leverage the data."),
    "reference",
    "strict"
)]
#[case::drawio_at_the_root(
    "flow.drawio.png",
    drawio_png("We leverage the data."),
    "consumer",
    "normal"
)]
fn a_binary_gets_the_profile_of_its_genre(
    #[case] name: &str,
    #[case] bytes: Vec<u8>,
    #[case] genre: &str,
    #[case] profile: &str,
) {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("write config");
    fs::create_dir(dir.path().join("reference")).expect("reference dir");
    fs::write(dir.path().join(name), bytes).expect("write fixture");
    let run = lint_in(dir.path(), &[name]);
    let document = run.document(name);
    assert_eq!(document["genre"]["id"], genre, "{}", run.report);
    assert_eq!(document["profile"], profile, "{}", run.report);
}

/// A named `flow.drawio.png` link to an extensionless file of PNG bytes without draw.io
/// source is a diagram without its source: the link name decides the `unchecked` warning
/// `binary-no-source` and the run exits 2, not an info notice and exit 0.
#[cfg(unix)]
#[test]
fn a_named_diagram_link_without_source_is_unchecked() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bytes = png(None);
    fs::write(dir.path().join("blob"), bytes).expect("write");
    std::os::unix::fs::symlink("blob", dir.path().join("flow.drawio.png")).expect("symlink");
    let run = lint_in(dir.path(), &["flow.drawio.png"]);
    assert_eq!(run.code, Some(2), "{}\n{}", run.report, run.stderr);
    let entry = &run.document("blob")["unchecked"][0];
    assert_eq!(entry["code"], "binary-no-source", "{}", run.report);
    assert_eq!(entry["level"], "warning", "{}", run.report);
}

/// A named `flow.drawio.png` link to a file that a walk finds as `blob.md` is read as the
/// named diagram under the file's own path, whichever target comes first.
#[cfg(unix)]
#[rstest]
#[case::walk_first(&["docs", "flow.drawio.png"])]
#[case::link_first(&["flow.drawio.png", "docs"])]
fn a_named_binary_link_to_a_walked_file_is_read_as_the_link(#[case] targets: &[&str]) {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::create_dir(dir.path().join("docs")).expect("mkdir");
    fs::write(
        dir.path().join("docs/blob.md"),
        drawio_png("We leverage the data."),
    )
    .expect("write");
    std::os::unix::fs::symlink("docs/blob.md", dir.path().join("flow.drawio.png"))
        .expect("symlink");
    let run = lint_in(dir.path(), targets);
    assert_eq!(run.paths(), ["docs/blob.md"], "{}", run.report);
    assert_eq!(run.notice_codes(), Vec::<&str>::new(), "{}", run.report);
    assert_rule_with_origin(run.document("docs/blob.md"));
    assert_eq!(run.code, Some(1), "{}", run.stderr);
}

/// A walk passes over a bare `.png` and the formats slopvac does not read, without a notice.
/// TM-77: a directory run over a tree that holds an EPUB does not select it.
#[rstest]
#[case::bare_png("figure.png", drawio_png("We leverage the data."))]
#[case::epub("book.epub", epub())]
#[case::pdf("paper.pdf", b"%PDF-1.7\n".to_vec())]
fn a_walk_skips_a_name_it_does_not_discover(#[case] name: &str, #[case] bytes: Vec<u8>) {
    let run = lint(&[README, (name, &bytes)], &["."]);
    assert_eq!(run.paths(), ["readme.md"], "{}", run.report);
    assert_eq!(run.notice_codes(), Vec::<&str>::new(), "{}", run.report);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
}

// --- Rejections ---

/// Standard input stays on the text path, so a binary document there is refused as any
/// other input that is not UTF-8 is: the run stops and writes no report.
#[test]
fn a_binary_document_on_stdin_is_refused_as_not_utf8() {
    let dir = tempfile::tempdir().expect("temp dir");
    let output = command(dir.path())
        .args(["lint", "--format", "json", "--stdin"])
        .stdin(docx("We leverage the data."))
        .output()
        .expect("slopvac runs");
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 stderr");
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.starts_with("error[input-not-utf8]: <stdin>: "),
        "{stderr}"
    );
    assert_eq!(output.stdout, b"");
}

/// A named file in a format slopvac does not read is a document whose one `unchecked` entry
/// is `input-unsupported` with the detected format, and the run exits 2.
/// TM-77: a named EPUB and a named PDF exit 2.
#[rstest]
#[case::epub("book.epub", epub(), "epub")]
#[case::pdf("paper.pdf", b"%PDF-1.7\n".to_vec(), "pdf")]
fn a_named_unread_format_is_unchecked_with_its_format(
    #[case] name: &str,
    #[case] bytes: Vec<u8>,
    #[case] format: &str,
) {
    let run = lint(&[(name, &bytes)], &[name]);
    assert_eq!(run.code, Some(2), "{}", run.stderr);
    let unchecked: Vec<(&Value, &Value, &Value)> = run.document(name)["unchecked"]
        .as_array()
        .expect("unchecked")
        .iter()
        .map(|n| (&n["code"], &n["level"], &n["data"]["format"]))
        .collect();
    assert_eq!(
        unchecked,
        [(
            &Value::from("input-unsupported"),
            &Value::from("warning"),
            &Value::from(format)
        )],
        "{}",
        run.report
    );
}

/// A file that a walk finds and a later target names counts as named.
#[test]
fn a_walked_file_that_is_also_named_is_unchecked_as_named() {
    let run = lint(&[README, ("book.epub", &epub())], &[".", "book.epub"]);
    assert_eq!(run.code, Some(2), "{}", run.stderr);
    assert_eq!(
        run.document("book.epub")["unchecked"][0]["code"],
        "input-unsupported",
        "{}",
        run.report
    );
}

#[test]
fn a_named_file_outside_the_format_table_is_not_a_binary_input() {
    let run = lint(&[("book.zip", &epub())], &["book.zip"]);
    assert_eq!(run.code, Some(2), "{}", run.stderr);
    assert_eq!(run.paths(), Vec::<&str>::new(), "{}", run.report);
    let notice = &run.report["notices"][0];
    assert_eq!(notice["code"], "input-unsupported", "{}", run.report);
    assert_eq!(notice["path"], "book.zip", "{}", run.report);
    assert!(notice["data"]["format"].is_null(), "{}", run.report);
}
