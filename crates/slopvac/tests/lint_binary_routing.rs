//! How `slopvac lint` routes binary containers, through the built binary
//! (plugin-protocol.md section 5.5.1, lint-report.md).
//!
//! A walk discovers `.drawio.png`, `.excalidraw.png` and the Office Open XML and
//! `OpenDocument` names by their suffix, compared ASCII case-insensitively. A bare `.png` is
//! read only when the user names it. A named file in a format no extractor reads, such as
//! EPUB, PDF or `OpenDocument`, is a document with the `unchecked` entry `input-unsupported`
//! and `data.format`, and the run exits 2. A walk passes over such a file and the run stays
//! complete. Standard input stays text, and a name outside the format table, such as
//! `book.zip`, is not a binary input.
//!
//! Whether an Office file gets findings depends on the extractors the build registers, so
//! those cases assert only what holds either way: a named one is a document of the report,
//! not a text-path `input-not-utf8` refusal, and a walked one reaches binary detection.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::io::{Cursor, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};
use zip::CompressionMethod;
use zip::write::{SimpleFileOptions, ZipWriter};

/// The rule that fires on `leverage` with the default config.
const RULE: &str = "core:prose-inflation.slop-lexicon";

/// A clean Markdown file, so a directory walk always has one text document.
const README: (&str, &[u8]) = ("readme.md", b"Plain words.\n");

/// An Excalidraw PNG with one embedded text element.
const EXCALIDRAW: &[u8] =
    include_bytes!("../../slopvac-diagrams/tests/fixtures/png/excalidraw-smiley_embedded_v2.png");

/// The Word document main part content type.
const DOCX_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";

/// The result of one `slopvac lint --format json` run.
struct Run {
    code: Option<i32>,
    report: Value,
    stderr: String,
}

impl Run {
    /// The report paths of the documents, in report order.
    fn paths(&self) -> Vec<&str> {
        self.report["documents"]
            .as_array()
            .expect("documents")
            .iter()
            .map(|d| d["path"].as_str().expect("document path"))
            .collect()
    }

    /// The document at `path`.
    fn document(&self, path: &str) -> &Value {
        self.report["documents"]
            .as_array()
            .expect("documents")
            .iter()
            .find(|d| d["path"] == path)
            .unwrap_or_else(|| panic!("no document {path}: {}", self.report))
    }

    /// The codes of the root notices.
    fn notice_codes(&self) -> Vec<&str> {
        self.report["notices"]
            .as_array()
            .expect("notices")
            .iter()
            .map(|n| n["code"].as_str().expect("notice code"))
            .collect()
    }
}

fn command(dir: &Path) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
        "GITHUB_ACTIONS",
    ] {
        cmd = cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("HOME", dir)
        .env("XDG_CACHE_HOME", dir.join(".cache"))
        .env("XDG_DATA_HOME", dir.join(".data"))
        .env("XDG_STATE_HOME", dir.join(".state"))
        .env("XDG_CONFIG_HOME", dir.join(".config"))
        .current_dir(dir)
        .timeout(Duration::from_secs(60))
}

/// Write `files` into a fresh directory and run `slopvac lint --format json <args>` there.
/// The report must match the published schema.
fn lint(files: &[(&str, &[u8])], args: &[&str]) -> Run {
    let dir = tempfile::tempdir().expect("temp dir");
    for (name, bytes) in files {
        fs::write(dir.path().join(name), bytes).expect("write fixture");
    }
    lint_in(dir.path(), args)
}

/// Run `slopvac lint --format json <args>` in `dir`. The report must match the published
/// schema.
fn lint_in(dir: &Path, args: &[&str]) -> Run {
    let output = command(dir)
        .args(["lint", "--format", "json"])
        .args(args)
        .output()
        .expect("slopvac runs");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 stdout");
    let report: Value = serde_json::from_str(&stdout).expect("a JSON report");
    assert_valid(&report);
    Run {
        code: output.status.code(),
        report,
        stderr: String::from_utf8(output.stderr).expect("UTF-8 stderr"),
    }
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).expect("schema file")).expect("schema JSON")
}

/// The report validates against `lint-report.schema.json`.
fn assert_valid(report: &Value) {
    let schemas = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v3");
    let common = read_json(&schemas.join("common.schema.json"));
    let id = common["$id"].as_str().expect("schema id").to_owned();
    let registry = jsonschema::Registry::new()
        .add(id, common)
        .expect("register common")
        .prepare()
        .expect("prepare registry");
    let validator = jsonschema::options()
        .with_registry(&registry)
        .build(&read_json(&schemas.join("lint-report.schema.json")))
        .expect("schema compiles");
    let errors: Vec<String> = validator
        .iter_errors(report)
        .map(|e| format!("{e} at {}", e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "{errors:?}\n{report}");
}

/// A ZIP package of stored entries.
fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        writer.start_file(*name, options).expect("start entry");
        writer.write_all(data).expect("write entry");
    }
    writer.finish().expect("finish zip").into_inner()
}

/// A Word document whose one paragraph says `text`.
fn docx(text: &str) -> Vec<u8> {
    let types = format!(
        "<?xml version=\"1.0\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Override PartName=\"/word/document.xml\" ContentType=\"{DOCX_MAIN}\"/></Types>"
    );
    let document = format!(
        "<?xml version=\"1.0\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"
    );
    zip(&[
        ("[Content_Types].xml", types.as_bytes()),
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

fn png_chunk(kind: [u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(data.len())
        .expect("a small chunk")
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let mut checked = kind.to_vec();
    checked.extend_from_slice(data);
    out.extend_from_slice(&crc32fast::hash(&checked).to_be_bytes());
    out
}

/// A PNG whose `mxfile` text chunk holds a draw.io page with one cell labelled `label`.
fn drawio_png(label: &str) -> Vec<u8> {
    let source = format!(
        "<mxfile><diagram name=\"Page-1\"><mxGraphModel><root><mxCell id=\"c1\" value=\"{label}\" vertex=\"1\"/></root></mxGraphModel></diagram></mxfile>"
    );
    let mut text = b"mxfile".to_vec();
    text.push(0);
    text.extend_from_slice(source.as_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend(png_chunk(
        *b"IHDR",
        &[0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0],
    ));
    out.extend(png_chunk(*b"tEXt", &text));
    out.extend(png_chunk(*b"IDAT", b"pixels"));
    out.extend(png_chunk(*b"IEND", &[]));
    out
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

/// A walk sends an Office or `OpenDocument` name to binary detection, whether or not an
/// extractor reads the format: bytes that are no package of that kind are
/// `binary-format-mismatch`, never a text document or a discovery skip.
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

/// A named Office or `OpenDocument` file is a document of the report, with findings or with
/// `input-unsupported` as the build's extractors decide, never a text-path refusal.
#[rstest]
#[case::docx("report.docx", docx("We leverage the data."))]
#[case::odf_template("letter.ott", ott())]
#[case::upper_case_office_suffix("REPORT.DOCX", docx("We leverage the data."))]
fn a_named_office_file_reaches_the_binary_path(#[case] name: &str, #[case] bytes: Vec<u8>) {
    let run = lint(&[(name, &bytes)], &[name]);
    assert_eq!(run.paths(), [name], "{}", run.report);
    assert!(!run.stderr.contains("input-not-utf8"), "{}", run.stderr);
}

/// A walked file whose format no extractor reads is passed over as a walked EPUB is, so the
/// run stays complete. `OpenDocument` has no extractor in any build, and a clean Word
/// document passes whether or not the build reads Office files.
#[rstest]
#[case::odf_template("letter.ott", ott())]
#[case::docx("report.docx", docx("Plain words."))]
fn a_walked_file_that_no_extractor_reads_leaves_the_run_complete(
    #[case] name: &str,
    #[case] bytes: Vec<u8>,
) {
    let run = lint(&[README, (name, &bytes)], &["."]);
    assert_eq!(run.code, Some(0), "{}\n{}", run.stderr, run.report);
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

/// A named `flow.drawio.png` link to an extensionless file of PNG bytes without draw.io
/// source is a diagram without its source: the link name decides the `unchecked` warning
/// `binary-no-source` and the run exits 2, not an info notice and exit 0.
#[cfg(unix)]
#[test]
fn a_named_diagram_link_without_source_is_unchecked() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend(png_chunk(
        *b"IHDR",
        &[0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0],
    ));
    png.extend(png_chunk(*b"IDAT", b"pixels"));
    png.extend(png_chunk(*b"IEND", &[]));
    fs::write(dir.path().join("blob"), png).expect("write");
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
#[rstest]
#[case::epub("book.epub", epub(), "epub")]
#[case::pdf("paper.pdf", b"%PDF-1.7\n".to_vec(), "pdf")]
#[case::odf_template("letter.ott", ott(), "odt")]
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
    let run = lint(&[README, ("letter.ott", &ott())], &[".", "letter.ott"]);
    assert_eq!(run.code, Some(2), "{}", run.stderr);
    assert_eq!(
        run.document("letter.ott")["unchecked"][0]["code"],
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
