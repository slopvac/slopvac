//! Threat-model rows C1 to C12 for binary inputs, proved through the built binary
//! (threat-model.md, TM-66 to TM-79).
//!
//! Each test builds its hostile container in a fresh directory, runs `slopvac lint`, and
//! reads the report. The Office builders are the ones `slopvac-office` tests with, so the
//! container shapes match the extractor-level cases and only the outcome at the command
//! line is new.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

#[path = "../../slopvac-office/tests/fixture/mod.rs"]
mod fixture;

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use fixture::docx::{DOCX_MAIN, Docx, NS, REL, p};
use fixture::odf::{self, Odf};
use fixture::{Item, build, local_record};
use rstest::rstest;
use serde_json::Value;
use slopvac_cli::env::MapEnv;
use slopvac_cli::main_with_io;
use slopvac_extract::Clock;
use snapbox::cmd::{Command, cargo_bin};

/// The result of one `slopvac lint` run.
struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Run {
    /// The stdout parsed as a `--format json` report, which must match the schema.
    fn report(&self) -> Value {
        let report: Value = serde_json::from_str(&self.stdout).expect("a JSON report");
        assert_valid(&report);
        report
    }

    /// The document at `path` of the JSON report.
    fn document(&self, path: &str) -> Value {
        let report = self.report();
        report["documents"]
            .as_array()
            .expect("documents")
            .iter()
            .find(|d| d["path"] == path)
            .cloned()
            .unwrap_or_else(|| panic!("no document {path}: {report}"))
    }

    /// The `unchecked` entries of the document at `path`.
    fn unchecked(&self, path: &str) -> Vec<Value> {
        self.document(path)["unchecked"]
            .as_array()
            .expect("unchecked")
            .clone()
    }

    /// The root notices of the JSON report.
    fn notices(&self) -> Vec<Value> {
        self.report()["notices"]
            .as_array()
            .expect("notices")
            .clone()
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
        .timeout(Duration::from_secs(120))
}

/// Run `slopvac lint --format <format> <args>` in `dir`.
fn run_in(dir: &Path, format: &str, args: &[&str]) -> Run {
    let output = command(dir)
        .args(["lint", "--format", format])
        .args(args)
        .output()
        .expect("slopvac runs");
    Run {
        code: output.status.code(),
        stdout: String::from_utf8(output.stdout).expect("UTF-8 stdout"),
        stderr: String::from_utf8(output.stderr).expect("UTF-8 stderr"),
    }
}

/// Write `files` into a fresh directory and run `slopvac lint --format json <name>` on
/// the first file.
fn lint_json(files: &[(&str, &[u8])]) -> Run {
    let dir = tempfile::tempdir().expect("temp dir");
    for (name, bytes) in files {
        fs::write(dir.path().join(name), bytes).expect("write fixture");
    }
    run_in(dir.path(), "json", &[files[0].0])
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

/// The `[Content_Types].xml` entry of a plain Word document.
fn types() -> Item {
    let xml = format!(
        "<?xml version=\"1.0\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Override PartName=\"/word/document.xml\" ContentType=\"{DOCX_MAIN}\"/></Types>"
    );
    Item::stored(b"[Content_Types].xml", xml.as_bytes())
}

/// The package relationships entry of a plain Word document.
fn rels() -> Item {
    let xml = format!(
        "<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{REL}officeDocument\" Target=\"word/document.xml\"/></Relationships>"
    );
    Item::stored(b"_rels/.rels", xml.as_bytes())
}

/// The main part of a plain Word document.
fn main_part(name: &[u8]) -> Item {
    let xml = format!(
        "<?xml version=\"1.0\"?><w:document{NS}><w:body>{}</w:body></w:document>",
        p("Plain words.")
    );
    Item::stored(name, xml.as_bytes())
}

/// The first entries of a plain Word document, with `rest` after them.
fn word(rest: Vec<Item>) -> Vec<u8> {
    let mut items = vec![types(), rels(), main_part(b"word/document.xml")];
    items.extend(rest);
    build(&items)
}

// --- C3 and C6: the package under an Office name (TM-68, TM-71) ---

/// The `unchecked` code, and its `data` object, of the only entry of `run` for `name`.
fn only_unchecked(run: &Run, name: &str) -> (String, Value) {
    let [entry] = run.unchecked(name).try_into().expect("one entry");
    (
        entry["code"].as_str().expect("code").to_owned(),
        entry["data"].clone(),
    )
}

/// TM-68: a package that two ZIP readers could read differently is refused as
/// `extract-malformed`, and the run exits 2. The check that failed is named only in the
/// reader's own tests (`data.check` is specified, not implemented).
#[rstest]
#[case::duplicate_name(word(vec![main_part(b"word/document.xml")]))]
#[case::duplicate_name_in_another_case(word(vec![main_part(b"Word/Document.XML")]))]
#[case::overlapping_entries(overlapping())]
#[case::local_central_mismatch(word(vec![Item {
    local_name: Some(b"word/other.xml".to_vec()),
    ..Item::stored(b"word/extra.xml", b"<a/>")
}]))]
fn a_docx_whose_zip_readers_could_disagree_is_malformed(#[case] bytes: Vec<u8>) {
    let run = lint_json(&[("report.docx", &bytes)]);
    assert_eq!(run.code, Some(2), "{}\n{}", run.stdout, run.stderr);
    assert_eq!(only_unchecked(&run, "report.docx").0, "extract-malformed");
}

/// A package whose `outer.xml` entry stores the whole local record of `inner.xml`, so both
/// central headers match their local headers and only the bytes overlap.
fn overlapping() -> Vec<u8> {
    let head = [types(), rels(), main_part(b"word/document.xml")];
    let before: usize = head.iter().map(|item| local_record(item).len()).sum();
    let mut inner = Item::stored(b"inner.xml", b"<i/>");
    let outer = Item::stored(b"outer.xml", &local_record(&inner));
    inner.central_only = true;
    inner.central_offset = Some(u32::try_from(before + 30 + b"outer.xml".len()).expect("small"));
    let mut items = head.to_vec();
    items.extend([outer, inner]);
    build(&items)
}

/// TM-71: a forged end record that claims a central directory over the entry cap is refused
/// from the claim alone, as `extract-budget` with the budget and its limit, and the run
/// exits 2.
#[test]
fn a_docx_with_a_huge_central_directory_is_a_budget_failure() {
    let mut bytes = local_record(&types());
    bytes.extend(fixture::eocd(u16::MAX - 1, 0, 0));
    let run = lint_json(&[("report.docx", &bytes)]);
    assert_eq!(run.code, Some(2), "{}\n{}", run.stdout, run.stderr);
    let (code, data) = only_unchecked(&run, "report.docx");
    assert_eq!(code, "extract-budget");
    assert_eq!(data["budget"], "zip-entries", "{data}");
    assert_eq!(data["limit"], 10_000, "{data}");
}

/// TM-71: an element with 1,000,000 attributes and one nested 10,000 levels deep, each in
/// the main part of a stored docx, are refused as `extract-budget` with exit 2.
#[rstest]
#[case::attributes(
    {
        let mut wide = String::from("<w:document");
        for i in 0..1_000_000 {
            write!(wide, " a{i}=\"\"").expect("write to a String");
        }
        wide.push_str("/>");
        wide
    },
    "xml-attributes"
)]
#[case::depth(
    format!("<w:document{NS}>{}{}</w:document>", "<w:a>".repeat(10_000), "</w:a>".repeat(10_000)),
    "xml-depth"
)]
fn a_docx_part_with_a_hostile_shape_is_a_budget_failure(
    #[case] document: String,
    #[case] budget: &str,
) {
    let bytes = Docx::new(&p("Plain words."))
        .document(&document)
        .stored()
        .build();
    let run = lint_json(&[("report.docx", &bytes)]);
    assert_eq!(run.code, Some(2), "{}", run.stderr);
    let (code, data) = only_unchecked(&run, "report.docx");
    assert_eq!(code, "extract-budget");
    assert_eq!(data["budget"], budget, "{data}");
}

// --- C11: prose where the extractor does not look (TM-76) ---

/// The content type of a glossary part, which the Word reader names and does not read.
fn glossary_type() -> String {
    fixture::docx::part_type("document.glossary")
}

/// The part named by each `extract-unsupported` notice of `run`, after checking its level.
fn skipped_parts(run: &Run) -> Vec<String> {
    run.notices()
        .iter()
        .filter(|n| n["code"] == "extract-unsupported")
        .map(|n| {
            assert_eq!(n["level"], "info", "{n}");
            n["data"]["kind"].as_str().expect("kind").to_owned()
        })
        .collect()
}

/// TM-76: one unread part gives one `info` notice that names it, and two give two, one for
/// each entry. The run exits 0 both times.
#[rstest]
#[case::one(&["glossary/document.xml"])]
#[case::two(&["glossary/document.xml", "glossary/second.xml"])]
fn each_unread_part_gives_one_info_notice_and_exit_0(#[case] parts: &[&str]) {
    let mut docx = Docx::new(&p("Plain words."));
    for part in parts {
        docx = docx.related(
            "glossaryDocument",
            part,
            Some(&glossary_type()),
            b"<w:glossaryDocument/>",
        );
    }
    let run = lint_json(&[("report.docx", &docx.build())]);
    assert_eq!(run.code, Some(0), "{}\n{}", run.stdout, run.stderr);
    let want: Vec<String> = parts.iter().map(|part| format!("word/{part}")).collect();
    assert_eq!(skipped_parts(&run), want, "{}", run.stdout);
}

/// TM-76: a header part with the wrong content type looks skipped but is not. It is
/// `extract-malformed`, and the run exits 2.
#[test]
fn a_body_part_with_the_wrong_content_type_is_malformed() {
    let docx = Docx::new(&p("Plain words.")).related(
        "header",
        "header1.xml",
        Some("application/xml"),
        format!("<w:hdr{NS}>{}</w:hdr>", p("Hidden.")).as_bytes(),
    );
    let run = lint_json(&[("report.docx", &docx.build())]);
    assert_eq!(run.code, Some(2), "{}\n{}", run.stdout, run.stderr);
    assert_eq!(only_unchecked(&run, "report.docx").0, "extract-malformed");
    assert_eq!(skipped_parts(&run), Vec::<String>::new());
}

// --- C7 and C8: entities and PNG chunks (TM-72, TM-73) ---

/// A PNG chunk with its length and checksum.
fn chunk(kind: [u8; 4], data: &[u8]) -> Vec<u8> {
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

/// The signature and header of a PNG.
fn png_head() -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend(chunk(*b"IHDR", &[0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0]));
    out
}

/// A `tEXt` chunk of `keyword` and `value`.
fn text_chunk(keyword: &str, value: &[u8]) -> Vec<u8> {
    let mut data = keyword.as_bytes().to_vec();
    data.push(0);
    data.extend_from_slice(value);
    chunk(*b"tEXt", &data)
}

/// A PNG that carries `source` as its `mxfile` text chunk.
fn png_with(source: &str) -> Vec<u8> {
    let mut out = png_head();
    out.extend(text_chunk("mxfile", source.as_bytes()));
    out.extend(chunk(*b"IDAT", b"pixels"));
    out.extend(chunk(*b"IEND", &[]));
    out
}

/// A PNG without any source.
fn png_plain() -> Vec<u8> {
    let mut out = png_head();
    out.extend(chunk(*b"IDAT", b"pixels"));
    out.extend(chunk(*b"IEND", &[]));
    out
}

/// A draw.io page with one cell labelled `label`.
fn mxfile(label: &str) -> String {
    format!(
        "<mxfile><diagram name=\"Page-1\"><mxGraphModel><root><mxCell id=\"c1\" value=\"{label}\" vertex=\"1\"/></root></mxGraphModel></diagram></mxfile>"
    )
}

/// TM-72: a part with an internal entity bomb is refused as `extract-malformed`, nothing is
/// expanded, and the run exits 2.
#[test]
fn an_entity_bomb_in_a_docx_part_is_refused() {
    let bomb = format!(
        "<?xml version=\"1.0\"?><!DOCTYPE w:document [<!ENTITY a \"aaaaaaaaaa\"><!ENTITY b \"&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;\"><!ENTITY c \"&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;\">]><w:document{NS}><w:body><w:p><w:r><w:t>&c;</w:t></w:r></w:p></w:body></w:document>"
    );
    let bytes = Docx::new(&p("Plain words.")).document(&bomb).build();
    let run = lint_json(&[("report.docx", &bytes)]);
    assert_eq!(run.code, Some(2), "{}\n{}", run.stdout, run.stderr);
    assert_eq!(only_unchecked(&run, "report.docx").0, "extract-malformed");
    assert!(!run.stdout.contains("aaaaaaaaaa"), "{}", run.stdout);
}

/// TM-72: a draw.io PNG whose source declares an external entity is refused, the file the
/// entity names is not read, and the run exits 2.
#[test]
fn an_external_entity_in_a_drawio_png_is_refused_unread() {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(dir.path().join("canary.txt"), "CANARY-TEXT").expect("write canary");
    let source = "<!DOCTYPE mxfile [<!ENTITY x SYSTEM \"canary.txt\">]><mxfile><diagram name=\"P\"><mxGraphModel><root><mxCell id=\"c1\" value=\"&x;\" vertex=\"1\"/></root></mxGraphModel></diagram></mxfile>";
    fs::write(dir.path().join("flow.drawio.png"), png_with(source)).expect("write");
    let run = run_in(dir.path(), "json", &["flow.drawio.png"]);
    assert_eq!(run.code, Some(2), "{}\n{}", run.stdout, run.stderr);
    assert!(!run.stdout.contains("CANARY-TEXT"), "{}", run.stdout);
    let (code, _) = only_unchecked(&run, "flow.drawio.png");
    assert!(code.starts_with("extract-"), "{code}");
}

/// TM-73: a damaged PNG is incomplete, and the run exits 2.
#[rstest]
#[case::bad_crc("extract-malformed", {
    let mut png = png_with(&mxfile("We leverage the data."));
    // The last byte of the `tEXt` checksum: the XML stays valid, so only the CRC check fails.
    let at = png.len() - 12 - 12 - 6 - 1;
    png[at] ^= 0xFF;
    png
})]
#[case::truncated("extract-malformed", {
    let mut png = png_head();
    png.extend(text_chunk("mxfile", mxfile("x").as_bytes()));
    png.truncate(png.len() - 9);
    png
})]
#[case::chunk_flood("extract-budget", {
    let mut png = png_head();
    for _ in 0..100_000 {
        png.extend(text_chunk("k", b"v"));
    }
    png.extend(chunk(*b"IDAT", b"pixels"));
    png.extend(chunk(*b"IEND", &[]));
    png
})]
fn a_damaged_diagram_png_exits_2(#[case] expected: &str, #[case] png: Vec<u8>) {
    let run = lint_json(&[("flow.drawio.png", &png)]);
    assert_eq!(run.code, Some(2), "{}\n{}", run.stdout, run.stderr);
    assert_eq!(only_unchecked(&run, "flow.drawio.png").0, expected);
}

/// TM-73: a text chunk that inflates to 1 GiB is refused, and the run exits 2.
#[test]
fn a_png_text_bomb_exits_2() {
    use std::io::Write as _;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    let zeros = vec![0_u8; 1 << 20];
    for _ in 0..1024 {
        encoder.write_all(&zeros).expect("deflate");
    }
    let mut data = b"mxfile\0\0".to_vec();
    data.extend(encoder.finish().expect("finish"));
    let mut png = png_head();
    png.extend(chunk(*b"zTXt", &data));
    png.extend(chunk(*b"IDAT", b"pixels"));
    png.extend(chunk(*b"IEND", &[]));
    let run = lint_json(&[("flow.drawio.png", &png)]);
    assert_eq!(run.code, Some(2), "{}\n{}", run.stdout, run.stderr);
    assert_eq!(
        only_unchecked(&run, "flow.drawio.png").0,
        "extract-budget",
        "{}",
        run.stdout
    );
}

/// TM-73: a plain PNG that the user names, with no source, gives an `info` notice
/// `binary-no-source` and exit 0. The same bytes under a `.drawio.png` name exit 2.
#[test]
fn a_plain_png_without_source_is_info_and_a_named_diagram_is_not() {
    let plain = lint_json(&[("figure.png", &png_plain())]);
    assert_eq!(plain.code, Some(0), "{}\n{}", plain.stdout, plain.stderr);
    let notice = &plain.notices()[0];
    assert_eq!(notice["code"], "binary-no-source", "{notice}");
    assert_eq!(notice["level"], "info", "{notice}");
    let named = lint_json(&[("empty.drawio.png", &png_plain())]);
    assert_eq!(named.code, Some(2), "{}\n{}", named.stdout, named.stderr);
    assert_eq!(
        only_unchecked(&named, "empty.drawio.png").0,
        "binary-no-source"
    );
}

/// TM-73: chunks after `IEND` are not read, so source that sits behind them is not found
/// and a bad chunk there is not a failure.
#[test]
fn chunks_after_iend_are_ignored() {
    let mut png = png_plain();
    png.extend(text_chunk(
        "mxfile",
        mxfile("We leverage the data.").as_bytes(),
    ));
    png.extend(b"\xFF\xFF\xFF\xFFjunk");
    let run = lint_json(&[("figure.png", &png)]);
    assert_eq!(run.code, Some(0), "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.notices()[0]["code"], "binary-no-source");
    assert_eq!(
        run.document("figure.png")["findings"],
        Value::Array(Vec::new())
    );
}

// --- C4: hostile locators (TM-69) ---

/// Whether `text` holds a control character other than a line feed, or a bidi override.
fn has_raw_control(text: &str) -> bool {
    text.chars().any(|c| {
        (c.is_control() && c != '\n')
            || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{2028}' | '\u{2029}')
    })
}

/// Hostile names that XML 1.0 can carry: a C1 control, bidi overrides, CR LF, and a name
/// of 4,000 characters.
fn hostile_names() -> [String; 3] {
    [
        "a\u{9b}31m\u{202e}evil\r\nrow".to_owned(),
        "b\u{9b}31m\u{202e}evil\r\nrow".to_owned(),
        "c".repeat(4000),
    ]
}

/// A workbook with one sheet per name of `names`, each with one cell of leveraged prose.
fn hostile_xlsx(names: &[String]) -> Vec<u8> {
    use fixture::xlsx::{Xlsx, inline, row, sheet_xml};
    let mut book = Xlsx::new();
    for (n, name) in (1_u32..).zip(names) {
        let cell = inline("A1", "We leverage the data.");
        let xml = sheet_xml(&row(1, &cell), "");
        let name = name.replace('\r', "&#13;").replace('\n', "&#10;");
        book = book.sheet(n, &name, &xml);
    }
    book.build()
}

/// The distinct `origin.locator` values of the findings of `document`, and how many findings it has.
fn origins(document: &Value) -> (Vec<String>, usize) {
    let findings = document["findings"].as_array().expect("findings");
    let mut origins: Vec<String> = findings
        .iter()
        .map(|f| f["origin"]["locator"].to_string())
        .collect();
    origins.sort();
    origins.dedup();
    (origins, findings.len())
}

/// Run `name` in `dir` in the text, JSON and SARIF formats, and check each output for a raw
/// control character. Returns the exit code, which every format shares.
fn assert_clean_in_each_format(dir: &Path, name: &str) -> Option<i32> {
    let codes: Vec<Option<i32>> = ["text", "json", "sarif"]
        .iter()
        .map(|format| {
            let run = run_in(dir, format, &[name]);
            assert!(!has_raw_control(&run.stdout), "{format}: {:?}", run.stdout);
            assert!(!has_raw_control(&run.stderr), "{format}: {:?}", run.stderr);
            run.code
        })
        .collect();
    assert!(codes.iter().all(|c| *c == codes[0]), "{codes:?}");
    codes[0]
}

/// TM-69: an xlsx sheet name with a C1 control, bidi overrides, CR LF and over-long text
/// never reaches the output, because the locator names a sheet by its part. Each sheet still
/// has its own locator.
#[test]
fn a_hostile_sheet_name_leaves_no_raw_control_character() {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(dir.path().join("book.xlsx"), hostile_xlsx(&hostile_names())).expect("write");
    assert_eq!(
        assert_clean_in_each_format(dir.path(), "book.xlsx"),
        Some(1)
    );
    let run = run_in(dir.path(), "json", &["book.xlsx"]);
    let (origins, _) = origins(&run.document("book.xlsx"));
    assert_eq!(origins.len(), 3, "{origins:?}");
    // Each locator parses as a part path and an element path, with no sheet name in it.
    for origin in &origins {
        let locator: String = serde_json::from_str(origin).expect("a JSON string");
        assert!(
            locator.starts_with("xl/worksheets/sheet") && locator.contains('#'),
            "{locator}"
        );
    }
}

/// TM-69: a draw.io page name with a control character or a bidi override is a locator the
/// contract refuses (plugin-protocol.md section 5.5.4), so the document is
/// `extract-output-invalid` with exit 2, and no raw control character reaches the output.
#[test]
fn a_draw_io_page_name_with_a_control_character_refuses_the_document() {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(
        dir.path().join("flow.drawio.png"),
        png_with(&pages(&hostile_names())),
    )
    .expect("write");
    assert_eq!(
        assert_clean_in_each_format(dir.path(), "flow.drawio.png"),
        Some(2)
    );
    let run = run_in(dir.path(), "json", &["flow.drawio.png"]);
    assert_eq!(
        only_unchecked(&run, "flow.drawio.png").0,
        "extract-output-invalid"
    );
}

/// TM-69: page names that hold a percent sign, which the contract escapes instead of
/// refusing, keep one locator for each name, even when one name looks like the escaped form
/// of the other.
#[test]
fn escaped_draw_io_page_names_stay_distinct() {
    let names = ["a%41".to_owned(), "a%2541".to_owned()];
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(dir.path().join("flow.drawio.png"), png_with(&pages(&names))).expect("write");
    assert_eq!(
        assert_clean_in_each_format(dir.path(), "flow.drawio.png"),
        Some(1)
    );
    let run = run_in(dir.path(), "json", &["flow.drawio.png"]);
    let (origins, findings) = origins(&run.document("flow.drawio.png"));
    assert!(
        findings > 0 && findings % names.len() == 0,
        "{findings} findings over {origins:?}"
    );
    assert_eq!(origins.len(), names.len(), "{origins:?}");
}

/// TM-69: a part name with an escape sequence, an OSC 8 hyperlink and a bidi override, as an
/// entry name, is refused as an unsafe name (`extract-malformed`, exit 2) and leaves no raw
/// control character in the output.
#[test]
fn a_hostile_part_name_in_a_notice_leaves_no_raw_control_character() {
    let name = "extra/\u{1b}]8;;http://x\u{7}link\u{202e}.xml";
    let bytes = Docx::new(&p("Plain words."))
        .entry(name, None, b"<x>Prose?</x>")
        .build();
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(dir.path().join("report.docx"), bytes).expect("write");
    let code = assert_clean_in_each_format(dir.path(), "report.docx");
    assert_eq!(code, Some(2));
    let run = run_in(dir.path(), "json", &["report.docx"]);
    assert_eq!(only_unchecked(&run, "report.docx").0, "extract-malformed");
}

/// The pages of a draw.io file, one cell of leveraged prose on each page named `names`.
fn pages(names: &[String]) -> String {
    let mut out = String::from("<mxfile>");
    for name in names {
        let name = name.replace('\r', "&#13;").replace('\n', "&#10;");
        write!(
            out,
            "<diagram name=\"{name}\"><mxGraphModel><root><mxCell id=\"c1\" value=\"We leverage the data.\" vertex=\"1\"/></root></mxGraphModel></diagram>"
        )
        .expect("write to a String");
    }
    out.push_str("</mxfile>");
    out
}

// --- C5: expansion (TM-70) ---

/// TM-70: 40 cells that refer to one shared string of 1 MiB would extract 40 MiB from a file
/// a little over 1 MiB, so the extraction stops at the text cap of 32 MiB with
/// `extract-budget`, and the run exits 2.
#[test]
fn shared_string_references_stop_at_the_text_cap() {
    use fixture::xlsx::{Xlsx, row, shared};
    let big = "a".repeat(1 << 20);
    let cells: String = (1..=40)
        .map(|n| row(n, &shared(&format!("A{n}"), 0)))
        .collect();
    let bytes = Xlsx::with_rows(&cells).strings(&[&big]).stored().build();
    assert!(bytes.len() < (1 << 20) + 16 * 1024, "{}", bytes.len());
    let run = lint_json(&[("book.xlsx", &bytes)]);
    assert_eq!(run.code, Some(2), "{}", run.stderr);
    let (code, data) = only_unchecked(&run, "book.xlsx");
    assert_eq!(code, "extract-budget");
    assert_eq!(data["budget"], "text", "{data}");
    assert_eq!(data["limit"], 33_554_432, "{data}");
}

// --- C2: external relationships and embedded objects (TM-67) ---

/// TM-67: external relationships to a loopback listener and a canary file, an `oleObject`
/// and an embedded package do not open anything. The listener sees no connection, the
/// canary text appears nowhere in the output, the embedded parts are named as unread, and
/// the body still lints.
#[test]
fn external_relationships_and_embedded_objects_are_inert() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    listener.set_nonblocking(true).expect("non-blocking");
    let port = listener.local_addr().expect("address").port();
    let dir = tempfile::tempdir().expect("temp dir");
    let canary = dir.path().join("canary.txt");
    fs::write(&canary, "CANARY-TEXT We leverage the canary.").expect("write canary");
    let ole = "application/vnd.openxmlformats-officedocument.oleObject";
    let package = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
    let inner = Docx::new(&p("Hidden inside.")).build();
    let docx = Docx::new(&p("We leverage the data."))
        .rel(
            &format!("{REL}hyperlink"),
            &format!("http://127.0.0.1:{port}/x"),
            true,
        )
        .rel(
            &format!("{REL}attachedTemplate"),
            &format!("file://{}", canary.display()),
            true,
        )
        .rel(
            &format!("{REL}image"),
            &format!("file://{}", canary.display()),
            true,
        )
        .related(
            "oleObject",
            "embeddings/oleObject1.bin",
            Some(ole),
            b"\xD0\xCF\x11\xE0",
        )
        .related("package", "embeddings/Doc1.docx", Some(package), &inner);
    fs::write(dir.path().join("report.docx"), docx.build()).expect("write");
    let run = run_in(dir.path(), "json", &["report.docx"]);
    assert_eq!(run.code, Some(1), "{}\n{}", run.stdout, run.stderr);
    assert!(
        matches!(listener.accept(), Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "the extractor connected to the listener"
    );
    assert!(!run.stdout.contains("CANARY-TEXT"), "{}", run.stdout);
    assert!(!run.stdout.contains("Hidden inside"), "{}", run.stdout);
    assert!(
        run.document("report.docx")["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .any(|f| f["rule_id"] == "core:prose-inflation.slop-lexicon"),
        "the body still lints: {}",
        run.stdout
    );
    assert_eq!(
        skipped_parts(&run),
        [
            "word/embeddings/oleObject1.bin",
            "word/embeddings/Doc1.docx"
        ]
    );
}

// --- C11: the notice in every machine format (TM-78) ---

/// TM-78, the formats half: one docx with an unread part carries `extract-unsupported` and
/// the part name in the JSON, SARIF, rdjsonl, `CodeClimate`, `JUnit`, Checkstyle, Markdown and
/// HTML output, and the run exits 0 in each. The language-server half is not implemented:
/// the server publishes `lsp-binary-unchecked` for a container and reads none.
#[rstest]
#[case::json("json")]
#[case::sarif("sarif")]
#[case::rdjsonl("rdjsonl")]
#[case::codeclimate("codeclimate")]
#[case::junit("junit")]
#[case::checkstyle("checkstyle")]
#[case::markdown("markdown")]
#[case::html("html")]
fn an_unread_part_is_named_in_each_machine_format(#[case] format: &str) {
    let docx = Docx::new(&p("Plain words.")).related(
        "glossaryDocument",
        "glossary/document.xml",
        Some(&glossary_type()),
        b"<w:glossaryDocument/>",
    );
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(dir.path().join("report.docx"), docx.build()).expect("write");
    let run = run_in(dir.path(), format, &["report.docx"]);
    assert_eq!(
        run.code,
        Some(0),
        "{format}: {}\n{}",
        run.stdout,
        run.stderr
    );
    assert!(
        run.stdout.contains("extract-unsupported"),
        "{format}: {}",
        run.stdout
    );
    assert!(
        run.stdout.contains("word/glossary/document.xml"),
        "{format}: {}",
        run.stdout
    );
}

// --- C9: the cooperative deadline of a first-party extractor (TM-74) ---

/// A clock that stands still for its first `still` readings, then jumps one hour ahead.
#[derive(Debug)]
struct Jumping {
    still: u32,
    reads: AtomicU32,
    base: OnceLock<Instant>,
}

impl Jumping {
    /// A clock for one run. It is leaked, because the extraction deadline holds a
    /// `'static` clock.
    fn leak(still: u32) -> &'static Self {
        Box::leak(Box::new(Self {
            still,
            reads: AtomicU32::new(0),
            base: OnceLock::new(),
        }))
    }
}

impl Clock for Jumping {
    fn now(&self) -> Instant {
        let base = *self.base.get_or_init(Instant::now);
        if self.reads.fetch_add(1, Ordering::Relaxed) < self.still {
            base
        } else {
            base + Duration::from_secs(3600)
        }
    }
}

/// Run `slopvac lint --format json` in process on `bytes` written to a file named `name`,
/// with `clock` as the clock of the extraction deadline, and return the exit code, the
/// report and stderr.
fn lint_in_process(name: &str, bytes: &[u8], clock: &'static Jumping) -> (ExitCode, Value, String) {
    let dir = tempfile::tempdir().expect("temp dir");
    let config = dir.path().join("slopvac.toml");
    fs::write(&config, "schema_version = 3\n").expect("write config");
    let target = dir.path().join(name);
    fs::write(&target, bytes).expect("write fixture");
    let home = dir.path().to_str().expect("UTF-8 temp dir");
    let env = MapEnv::new(
        &[
            ("NO_COLOR", "1"),
            ("SLOPVAC_NO_UPDATE_CHECK", "1"),
            ("HOME", home),
        ],
        false,
    )
    .with_clock(clock);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let args = [
        "slopvac".as_ref(),
        "lint".as_ref(),
        "--format".as_ref(),
        "json".as_ref(),
        "--config".as_ref(),
        config.as_os_str(),
        target.as_os_str(),
    ];
    let code = main_with_io(args, &env, &mut out, &mut err);
    let report: Value = serde_json::from_slice(&out).expect("a JSON report");
    assert_valid(&report);
    (code, report, String::from_utf8(err).expect("UTF-8 stderr"))
}

/// A docx with eight header parts besides its body.
fn many_part_docx() -> Vec<u8> {
    (1..=8)
        .fold(Docx::new(&p("Body.")), |docx, n| {
            docx.part(
                "header",
                &format!("header{n}.xml"),
                "hdr",
                &p(&format!("Header {n}.")),
            )
        })
        .build()
}

/// An odt with a body and a styles part.
fn odt() -> Vec<u8> {
    Odf::text(&odf::p("Body.")).build()
}

/// TM-74, the first-party half: an Office file and a test clock that passes the deadline
/// stops while detection reads its markers or between two parts, with `extract-budget` for
/// the `deadline` budget of 30 s and exit 2. The clock is read once to start the deadline,
/// once before each part that detection or extraction reads, and not again after the check
/// that failed. The
/// plugin half, a hanging `binary-extractor/extract` killed at the hook timeout, is
/// `a_plugin_that_does_not_answer_in_time_is_a_timeout` in
/// `crates/slopvac-plugins/tests/binary_extract.rs`.
#[rstest]
#[case::docx_during_detection("report.docx", many_part_docx(), 1)]
#[case::docx_between_parts("report.docx", many_part_docx(), 6)]
#[case::odt_during_detection("report.odt", odt(), 1)]
#[case::odt_between_parts("report.odt", odt(), 3)]
fn an_office_file_past_its_deadline_stops_between_parts_and_exits_2(
    #[case] name: &str,
    #[case] bytes: Vec<u8>,
    #[case] still: u32,
) {
    let clock = Jumping::leak(still);
    let (code, report, stderr) = lint_in_process(name, &bytes, clock);
    assert_eq!(code, ExitCode::from(2), "{report}\n{stderr}");
    let [document] = report["documents"]
        .as_array()
        .cloned()
        .expect("documents")
        .try_into()
        .expect("one document");
    let [entry] = document["unchecked"]
        .as_array()
        .cloned()
        .expect("unchecked")
        .try_into()
        .expect("one entry");
    assert_eq!(entry["code"], "extract-budget", "{entry}");
    assert_eq!(
        entry["data"],
        serde_json::json!({"budget": "deadline", "limit": 30_000})
    );
    assert!(stderr.contains("deadline"), "{stderr}");
    assert_eq!(clock.reads.load(Ordering::Relaxed), still + 1);
}
