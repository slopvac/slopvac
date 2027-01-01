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

#[path = "../../../slopvac-office/tests/it/fixture/mod.rs"]
mod fixture;

#[cfg(unix)]
use slopvac_fs::fork_fence::FencedCommand as _;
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

/// A named pipe that records whether anything read from it. The test holds the pipe open for
/// reading and writing and fills it with [`MARK`] before the run, so a reader in the run
/// never blocks in its open, and its first read takes marker bytes. The bytes stay in the
/// pipe until a read takes them, so the check after the run cannot race with a reader. A
/// reader that reads past the marker blocks until the lint timeout of [`command`] ends the
/// run. An open with no read is not seen.
#[cfg(unix)]
struct Canary {
    path: PathBuf,
    pipe: fs::File,
}

/// The bytes that a [`Canary`] holds until something reads them.
#[cfg(unix)]
const MARK: &[u8] = b"canary-marker";

#[cfg(unix)]
impl Canary {
    fn new(path: &Path) -> Self {
        use std::io::Write as _;
        let made = std::process::Command::new("mkfifo")
            .arg(path)
            .status_fenced()
            .expect("mkfifo runs");
        assert!(made.success(), "mkfifo {}", path.display());
        let mut pipe = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .expect("open the canary");
        pipe.write_all(MARK).expect("fill the canary");
        Self {
            path: path.to_owned(),
            pipe,
        }
    }

    /// Whether anything read from the pipe since [`Canary::new`]. The byte `#` written
    /// first is always there to read, so no read here blocks.
    fn was_read(mut self) -> bool {
        use std::io::{Read as _, Write as _};
        self.pipe.write_all(b"#").expect("write the end byte");
        let mut left = Vec::new();
        let mut buf = [0_u8; 64];
        while left.last() != Some(&b'#') {
            let n = self.pipe.read(&mut buf).expect("read the canary");
            left.extend_from_slice(&buf[..n]);
        }
        left != [MARK, b"#"].concat()
    }
}

/// The canary sees a read from another process, and no read when nothing reads.
#[cfg(unix)]
#[rstest]
#[case::nothing_reads(None, false)]
#[case::one_byte(Some(1), true)]
#[case::the_whole_marker(Some(MARK.len()), true)]
fn the_canary_sees_a_read_from_another_process(#[case] bytes: Option<usize>, #[case] read: bool) {
    let dir = tempfile::tempdir().expect("temp dir");
    let canary = Canary::new(&dir.path().join("canary"));
    if let Some(bytes) = bytes {
        let mut head = std::process::Command::new("head")
            .args(["-c", &bytes.to_string()])
            .arg(&canary.path)
            .stdout(std::process::Stdio::null())
            .spawn_fenced()
            .expect("head runs");
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let status = loop {
            if let Some(status) = head.try_wait().expect("wait for head") {
                break status;
            }
            if std::time::Instant::now() >= end {
                head.kill().expect("stop head");
                panic!("head read past the marker and blocked");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert!(status.success(), "{status:?}");
    }
    assert_eq!(canary.was_read(), read);
}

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
/// reader's own tests: `data.check` is specified, not implemented, so the entry carries no
/// `data` (threat-model.md, section 5.6).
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
    let [entry] = run.unchecked("report.docx").try_into().expect("one entry");
    assert_eq!(entry["code"], "extract-malformed");
    assert!(
        entry.get("data").is_none(),
        "no `data.check` ships: {entry}"
    );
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

/// TM-71: the reader refuses a forged end record that claims a central directory over the
/// entry cap or the directory byte cap from the claim alone, as `extract-budget` with the
/// budget and its limit, and the run exits 2. The claimed directory lies outside the file,
/// so the reader refuses before it reads any central header.
#[rstest]
#[case::entries(fixture::eocd(u16::MAX - 1, 0, 0), "zip-entries", 10_000)]
#[case::directory_bytes(fixture::eocd(1, 0xFFFF_FF00, 0), "zip-directory", 16_777_216)]
fn a_docx_with_a_huge_central_directory_is_a_budget_failure(
    #[case] end_record: Vec<u8>,
    #[case] budget: &str,
    #[case] limit: u64,
) {
    let mut bytes = local_record(&types());
    bytes.extend(end_record);
    let run = lint_json(&[("report.docx", &bytes)]);
    assert_eq!(run.code, Some(2), "{}\n{}", run.stdout, run.stderr);
    let (code, data) = only_unchecked(&run, "report.docx");
    assert_eq!(code, "extract-budget");
    assert_eq!(data["budget"], budget, "{data}");
    assert_eq!(data["limit"], limit, "{data}");
}

/// TM-71: an element with 1,000,000 attributes and one nested 10,000 levels deep, each in
/// the main part of a stored docx, are refused as `extract-budget` with exit 2.
#[rstest]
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

// The cases of `a_docx_part_with_a_hostile_shape_is_a_budget_failure` that run in the nightly tier.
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
fn nightly_a_docx_part_with_a_hostile_shape_is_a_budget_failure(
    #[case] document: String,
    #[case] budget: &str,
) {
    a_docx_part_with_a_hostile_shape_is_a_budget_failure(document, budget);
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

/// A container for the XML reader `reader` whose one part holds `doctype` before its root and
/// `after` behind it, with `text` as its one paragraph or label. `canary` replaces each
/// `{canary}` in them.
fn with_doctype(reader: &str, doctype: &str, text: &str, after: &str, canary: &Path) -> Vec<u8> {
    let fill = |s: &str| s.replace("{canary}", &canary.display().to_string());
    let (doctype, text, after) = (fill(doctype), fill(text), fill(after));
    if reader == "docx" {
        let part = format!(
            "<?xml version=\"1.0\"?>{doctype}<w:document{NS}><w:body>{}</w:body></w:document>{after}",
            p(&text)
        );
        Docx::new(&p("Plain words.")).document(&part).build()
    } else {
        png_with(&format!("{doctype}{}{after}", mxfile(&text)))
    }
}

/// TM-72 in both XML readers: each reader skips a DOCTYPE with no internal subset and does
/// not fetch its DTD, so the part lints (exit 1). Each refuses an internal subset that
/// declares an external entity, a second DOCTYPE and one behind the root, with exit 2. The
/// DOCTYPE and the entity name a canary pipe, which nothing opens.
#[cfg(unix)]
#[rstest]
#[case::docx_skipped(
    "report.docx",
    "<!DOCTYPE w:document SYSTEM \"{canary}\">",
    "We leverage the data.",
    "",
    Some(1),
    None
)]
#[case::docx_external_entity(
    "report.docx",
    "<!DOCTYPE w:document [<!ENTITY x SYSTEM \"file://{canary}\">]>",
    "We leverage &x;",
    "",
    Some(2),
    Some("extract-malformed")
)]
#[case::docx_second_doctype(
    "report.docx",
    "<!DOCTYPE w:document><!DOCTYPE w:document SYSTEM \"{canary}\">",
    "We leverage the data.",
    "",
    Some(2),
    Some("extract-malformed")
)]
#[case::docx_behind_the_root(
    "report.docx",
    "",
    "We leverage the data.",
    "<!DOCTYPE w:document SYSTEM \"{canary}\">",
    Some(2),
    Some("extract-malformed")
)]
#[case::drawio_skipped(
    "flow.drawio.png",
    "<!DOCTYPE mxfile SYSTEM \"{canary}\">",
    "We leverage the data.",
    "",
    Some(1),
    None
)]
#[case::drawio_external_entity(
    "flow.drawio.png",
    "<!DOCTYPE mxfile [<!ENTITY x SYSTEM \"file://{canary}\">]>",
    "We leverage &x;",
    "",
    Some(2),
    Some("extract-malformed")
)]
#[case::drawio_second_doctype(
    "flow.drawio.png",
    "<!DOCTYPE mxfile><!DOCTYPE mxfile SYSTEM \"{canary}\">",
    "We leverage the data.",
    "",
    Some(2),
    Some("extract-malformed")
)]
#[case::drawio_behind_the_root(
    "flow.drawio.png",
    "",
    "We leverage the data.",
    "<!DOCTYPE mxfile SYSTEM \"{canary}\">",
    Some(2),
    Some("extract-malformed")
)]
fn a_doctype_is_skipped_or_refused_and_never_fetched(
    #[case] name: &str,
    #[case] doctype: &str,
    #[case] text: &str,
    #[case] after: &str,
    #[case] exit: Option<i32>,
    #[case] refusal: Option<&str>,
) {
    let dir = tempfile::tempdir().expect("temp dir");
    let canary = Canary::new(&dir.path().join("canary.dtd"));
    let reader = if Path::new(name).extension().is_some_and(|e| e == "docx") {
        "docx"
    } else {
        "drawio"
    };
    let bytes = with_doctype(reader, doctype, text, after, &canary.path);
    fs::write(dir.path().join(name), bytes).expect("write");
    let run = run_in(dir.path(), "json", &[name]);
    assert!(!canary.was_read(), "the reader read the canary");
    assert_eq!(run.code, exit, "{}\n{}", run.stdout, run.stderr);
    let codes: Vec<String> = run
        .unchecked(name)
        .iter()
        .map(|u| u["code"].as_str().expect("code").to_owned())
        .collect();
    assert_eq!(
        codes,
        Vec::from_iter(refusal.map(str::to_owned)),
        "{}",
        run.stdout
    );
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
fn nightly_a_png_text_bomb_exits_2() {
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

/// TM-73: the walker refuses a raw text chunk one past the per-chunk cap before any
/// inflation or parse, as `extract-budget` with the budget and its limit, and the run exits 2.
#[test]
fn a_raw_text_chunk_over_the_chunk_cap_exits_2() {
    let mut png = png_head();
    png.extend(text_chunk("mxfile", &vec![b'a'; 16 << 20]));
    png.extend(chunk(*b"IDAT", b"pixels"));
    png.extend(chunk(*b"IEND", &[]));
    let run = lint_json(&[("flow.drawio.png", &png)]);
    assert_eq!(run.code, Some(2), "{}", run.stderr);
    let (code, data) = only_unchecked(&run, "flow.drawio.png");
    assert_eq!(code, "extract-budget");
    assert_eq!(data["budget"], "png-chunk", "{data}");
    assert_eq!(data["limit"], 16_777_216, "{data}");
}

/// TM-73: a valid PNG whose source holds no label is valid-empty, not no-source: no notice,
/// no finding, nothing unchecked, and exit 0.
#[test]
fn a_png_with_source_and_no_labels_is_valid_empty() {
    let source = "<mxfile><diagram name=\"Page-1\"><mxGraphModel><root><mxCell id=\"0\"/><mxCell id=\"1\" parent=\"0\"/></root></mxGraphModel></diagram></mxfile>";
    let run = lint_json(&[("flow.drawio.png", &png_with(source))]);
    assert_eq!(run.code, Some(0), "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.notices(), Vec::<Value>::new(), "{}", run.stdout);
    assert_eq!(run.unchecked("flow.drawio.png"), Vec::<Value>::new());
    assert_eq!(
        run.document("flow.drawio.png")["findings"],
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
        .map(|f| f["origin"]["locator"].as_str().expect("locator").to_owned())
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
fn nightly_a_hostile_sheet_name_leaves_no_raw_control_character() {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(dir.path().join("book.xlsx"), hostile_xlsx(&hostile_names())).expect("write");
    assert_eq!(
        assert_clean_in_each_format(dir.path(), "book.xlsx"),
        Some(1)
    );
    let run = run_in(dir.path(), "json", &["book.xlsx"]);
    let (origins, _) = origins(&run.document("book.xlsx"));
    assert_eq!(
        origins,
        [
            "xl/worksheets/sheet1.xml#A1",
            "xl/worksheets/sheet2.xml#A1",
            "xl/worksheets/sheet3.xml#A1"
        ]
    );
}

/// TM-69: a draw.io page name with a control character or a bidi override is a locator the
/// contract refuses (plugin-protocol.md section 5.5.4), so the document is
/// `extract-output-invalid` with exit 2, and no raw control character reaches the output.
#[test]
fn nightly_a_draw_io_page_name_with_a_control_character_refuses_the_document() {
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
/// refusing, keep one locator for each name, even when one name is the escaped form of the
/// other. The reader percent-decodes the `mxfile` chunk before the parse, so the fixture
/// encodes each `%` as `%25` for the reader to see the names as written.
#[test]
fn nightly_escaped_draw_io_page_names_stay_distinct() {
    let names = ["a%41".to_owned(), "a%2541".to_owned()];
    let dir = tempfile::tempdir().expect("temp dir");
    let source = pages(&names).replace('%', "%25");
    fs::write(dir.path().join("flow.drawio.png"), png_with(&source)).expect("write");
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
    assert_eq!(
        origins,
        ["drawio/a%252541/node[c1]", "drawio/a%2541/node[c1]"]
    );
}

/// TM-69: a part name with an escape sequence, an OSC 8 hyperlink and a bidi override, as an
/// entry name, is refused as an unsafe name (`extract-malformed`, exit 2) and leaves no raw
/// control character in the output.
#[test]
fn nightly_a_hostile_part_name_in_a_notice_leaves_no_raw_control_character() {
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
fn nightly_shared_string_references_stop_at_the_text_cap() {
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

/// TM-70, the segment cap: a draw.io page of 100,001 cells with a label each, a few MiB of source,
/// stops at the fragment cap of 100,000 with `extract-budget`, and the run exits 2. An
/// Office container cannot reach its segment cap of 1,000,000 here, because every segment
/// costs at least one XML node and the node cap of one container is also 1,000,000.
#[test]
fn nightly_many_small_labels_stop_at_the_fragment_cap() {
    let mut source = String::from("<mxfile><diagram name=\"P\"><mxGraphModel><root>");
    for i in 0..=100_000 {
        write!(source, "<mxCell id=\"c{i}\" value=\"w\" vertex=\"1\"/>")
            .expect("write to a String");
    }
    source.push_str("</root></mxGraphModel></diagram></mxfile>");
    let run = lint_json(&[("flow.drawio.png", &png_with(&source))]);
    assert_eq!(run.code, Some(2), "{}", run.stderr);
    let (code, data) = only_unchecked(&run, "flow.drawio.png");
    assert_eq!(code, "extract-budget");
    assert_eq!(data["budget"], "fragments", "{data}");
    assert_eq!(data["limit"], 100_000, "{data}");
}

/// TM-70: two sheets that each refer 20 times to one shared string of 1 MiB each extract
/// 20 MiB, under the text cap of 32 MiB, and together extract 40 MiB. The text cap counts
/// across the sheets of one workbook, so the CLI rejects the workbook with `extract-budget`
/// and the run exits 2. The test shows the outcome, not where the extraction stops.
#[test]
fn nightly_the_text_cap_counts_across_the_sheets_of_one_workbook() {
    use fixture::xlsx::{Xlsx, row, shared, sheet_xml};
    let big = "a".repeat(1 << 20);
    let cells: String = (1..=20)
        .map(|n| row(n, &shared(&format!("A{n}"), 0)))
        .collect();
    let sheet = sheet_xml(&cells, "");
    let bytes = Xlsx::new()
        .sheet(1, "One", &sheet)
        .sheet(2, "Two", &sheet)
        .strings(&[&big])
        .stored()
        .build();
    let run = lint_json(&[("book.xlsx", &bytes)]);
    assert_eq!(run.code, Some(2), "{}", run.stderr);
    let (code, data) = only_unchecked(&run, "book.xlsx");
    assert_eq!(code, "extract-budget");
    assert_eq!(data["budget"], "text", "{data}");
    assert_eq!(data["limit"], 33_554_432, "{data}");
}

// --- C2: external relationships and embedded objects (TM-67) ---

/// TM-67: external relationships to a loopback listener and a canary pipe, an `oleObject`
/// and an embedded package do not open anything. The listener sees no connection, nothing
/// opens the canary, the notices name the embedded parts as unread, and the body still lints.
#[cfg(unix)]
#[test]
fn external_relationships_and_embedded_objects_are_inert() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    listener.set_nonblocking(true).expect("non-blocking");
    let port = listener.local_addr().expect("address").port();
    let dir = tempfile::tempdir().expect("temp dir");
    let canary = Canary::new(&dir.path().join("canary.txt"));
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
            &format!("file://{}", canary.path.display()),
            true,
        )
        .rel(
            &format!("{REL}image"),
            &format!("file://{}", canary.path.display()),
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
    assert!(!canary.was_read(), "the extractor read the canary");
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

/// The macro part content type of the three macro-enabled OOXML families.
const VBA_TYPE: &str = "application/vnd.ms-office.vbaProject";

/// The relationship type that links the macro part from the main part.
const VBA_REL: &str = "http://schemas.microsoft.com/office/2006/relationships/vbaProject";

/// A macro-enabled container of the family of `name`, with one paragraph or cell that the
/// slop lexicon flags and external links to `link` and to the file `canary`. The main part
/// links its `vbaProject.bin` macro part through a `vbaProject` relationship, and that
/// part holds a text part of the family with flagged prose, so a reader that parsed it as
/// text would give a finding located in it.
fn macro_container(name: &str, link: &str, canary: &Path) -> Vec<u8> {
    let file = format!("file://{}", canary.display());
    let vba_rel =
        |target: &str| format!(r#"<Relationship Id="vba1" Type="{VBA_REL}" Target="{target}"/>"#);
    match name.rsplit('.').next() {
        Some("docm") => {
            let vba = format!(
                "<w:document{NS}><w:body>{}</w:body></w:document>",
                p("We leverage the macro.")
            );
            Docx::new(&p("We leverage the data."))
                .main_type("application/vnd.ms-word.document.macroEnabled.main+xml")
                .rel(&format!("{REL}hyperlink"), link, true)
                .rel(&format!("{REL}attachedTemplate"), &file, true)
                .raw_rel(&vba_rel("vbaProject.bin"))
                .entry("word/vbaProject.bin", Some(VBA_TYPE), vba.as_bytes())
                .build()
        }
        Some("xlsm") => {
            use fixture::xlsx::{Xlsx, inline, row, sheet_xml};
            let vba = sheet_xml(&row(1, &inline("A1", "We leverage the macro.")), "");
            Xlsx::with_rows(&row(1, &inline("A1", "We leverage the data.")))
                .main_type("application/vnd.ms-excel.sheet.macroEnabled.main+xml")
                .sheet_rel(1, &format!("{REL}hyperlink"), link, true)
                .sheet_rel(1, &format!("{REL}image"), &file, true)
                .raw_rel(&vba_rel("vbaProject.bin"))
                .entry("xl/vbaProject.bin", Some(VBA_TYPE), vba.as_bytes())
                .build()
        }
        Some("pptm") => {
            use fixture::pptx::{Pptx, slide_xml, sp};
            let vba = slide_xml("sld", &sp("2", "", &["We leverage the macro."]));
            Pptx::with_slide(&sp("2", "", &["We leverage the data."]))
                .main_type("application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml")
                .slide_rel(1, &format!("{REL}hyperlink"), link, true)
                .slide_rel(1, &format!("{REL}image"), &file, true)
                .raw_rel(&vba_rel("vbaProject.bin"))
                .entry("ppt/vbaProject.bin", Some(VBA_TYPE), vba.as_bytes())
                .build()
        }
        other => panic!("no macro family for {other:?}"),
    }
}

/// TM-67 over the macro variants: the reader reads a docm, an xlsm and a pptm as plain
/// parts. Their external links read nothing, and the prose still lints. The reader neither
/// parses nor names the macro part that the main part links: its content type is one the
/// reader knows holds no prose, so the flagged prose in it gives no finding and no notice.
#[cfg(unix)]
#[rstest]
#[case::docm("report.docm", "word/vbaProject.bin")]
#[case::xlsm("book.xlsm", "xl/vbaProject.bin")]
#[case::pptm("deck.pptm", "ppt/vbaProject.bin")]
fn a_macro_variant_is_read_as_plain_parts(#[case] name: &str, #[case] macro_part: &str) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    listener.set_nonblocking(true).expect("non-blocking");
    let link = format!("http://{}/x", listener.local_addr().expect("address"));
    let dir = tempfile::tempdir().expect("temp dir");
    let canary = Canary::new(&dir.path().join("canary.txt"));
    fs::write(
        dir.path().join(name),
        macro_container(name, &link, &canary.path),
    )
    .expect("write");
    let run = run_in(dir.path(), "json", &[name]);
    assert_eq!(run.code, Some(1), "{}\n{}", run.stdout, run.stderr);
    assert!(
        matches!(listener.accept(), Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "the extractor connected to the listener"
    );
    assert!(!canary.was_read(), "the extractor read the canary");
    assert_eq!(skipped_parts(&run), Vec::<String>::new());
    let (origins, _) = origins(&run.document(name));
    assert!(!origins.is_empty(), "the prose still lints: {}", run.stdout);
    assert!(
        origins.iter().all(|o| !o.starts_with(macro_part)),
        "{origins:?}"
    );
}

// --- C11: the notice in every machine format (TM-78) ---

/// TM-78, the formats half, replays `binary-render-surfaces.json` (host row H46): a docx at the
/// vector's path with the vector's skipped embedded object, linted into each of its
/// `output_formats`. Each output carries `extract-unsupported` and the part name, and the run
/// exits as the vector says. Each format in `path_formats` anchors the notice at the docx, and
/// every other format gives it no path. The language-server half is
/// `opening_a_binary_container_publishes_one_diagnostic_and_offers_no_action` in
/// `crates/slopvac-lsp/tests/server.rs`.
#[test]
fn an_unread_part_is_named_in_each_machine_format() {
    let vector = read_json(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../schemas/v3/conformance/plugin-protocol/binary-render-surfaces.json"),
    );
    let path = vector["document"]["path"].as_str().expect("path");
    let part = vector["notice"]["part"].as_str().expect("part");
    let code = vector["notice"]["code"].as_str().expect("code");
    let embedded = part.strip_prefix("word/").expect("a Word part");
    let ole = "application/vnd.openxmlformats-officedocument.oleObject";
    let docx = Docx::new(&p("Plain words.")).related(
        "oleObject",
        embedded,
        Some(ole),
        b"\xD0\xCF\x11\xE0",
    );
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join(path);
    fs::create_dir_all(file.parent().expect("parent")).expect("dir");
    fs::write(&file, docx.build()).expect("write");
    let listed = |key: &str| -> Vec<&str> {
        vector[key]
            .as_array()
            .expect(key)
            .iter()
            .map(|f| f.as_str().expect("format"))
            .collect()
    };
    let path_formats = listed("path_formats");

    for format in listed("output_formats") {
        let run = run_in(dir.path(), format, &[path]);

        let out = &run.stdout;
        assert_eq!(
            run.code.map(i64::from),
            vector["exit"].as_i64(),
            "{format}: {out}\n{}",
            run.stderr
        );
        assert!(out.contains(code), "{format}: {out}");
        assert!(out.contains(part), "{format}: {out}");
        let anchored = path_formats.contains(&format).then_some(path);
        assert_eq!(
            notice_path(format, code, out).as_deref(),
            anchored,
            "{format}: {out}"
        );
        if format == "json" {
            assert_eq!(
                run.unchecked(path),
                vector["unchecked"].as_array().expect("unchecked").clone()
            );
            let notice = run
                .notices()
                .into_iter()
                .find(|n| n["code"] == code)
                .expect("notice");
            assert_eq!(notice["level"], vector["notice"]["level"], "{notice}");
        }
        if format == "github" {
            let annotation = out.lines().find(|l| l.contains(code)).expect("annotation");
            assert_eq!(
                annotation,
                format!(
                    "::notice file={path},line=1,title={code}::the part {part} holds content \
                     that no extractor reads, so it was skipped"
                ),
                "{out}"
            );
        }
    }
}

/// The path at which `format` anchors the notice with `code` in `out`, or `None` when the
/// format gives the notice no path: SARIF writes a tool notification with no location, and
/// `markdown` and `html` write a line in the notices list.
fn notice_path(format: &str, code: &str, out: &str) -> Option<String> {
    let text = |v: &Value| v.as_str().map(str::to_owned);
    match format {
        "json" => {
            let report: Value = serde_json::from_str(out).expect("JSON");
            let notices = report["notices"].as_array().expect("notices");
            text(&notices.iter().find(|n| n["code"] == code).expect("notice")["path"])
        }
        "rdjsonl" => {
            let line = out
                .lines()
                .map(|l| serde_json::from_str::<Value>(l).expect("a JSON line"))
                .find(|l| l["code"]["value"] == code)
                .expect("a diagnostic");
            text(&line["location"]["path"])
        }
        "codeclimate" => {
            let issues: Vec<Value> = serde_json::from_str(out).expect("JSON");
            text(
                &issues
                    .iter()
                    .find(|i| i["check_name"] == code)
                    .expect("an issue")["location"]["path"],
            )
        }
        "junit" => {
            let doc = roxmltree::Document::parse(out).expect("XML");
            let case = doc
                .descendants()
                .find(|n| {
                    n.has_tag_name("testcase")
                        && n.attribute("name").is_some_and(|a| a.starts_with(code))
                })
                .expect("a test case");
            case.attribute("classname").map(str::to_owned)
        }
        "checkstyle" => {
            let doc = roxmltree::Document::parse(out).expect("XML");
            let error = doc
                .descendants()
                .find(|n| n.has_tag_name("error") && n.attribute("source") == Some(code))
                .expect("an error");
            error
                .parent()
                .and_then(|f| f.attribute("name"))
                .map(str::to_owned)
        }
        "github" => {
            let line = out
                .lines()
                .find(|l| l.contains(code))
                .expect("an annotation");
            let rest = line
                .strip_prefix("::notice file=")
                .expect("a notice annotation");
            rest.split_once(",line=").map(|(file, _)| file.to_owned())
        }
        "sarif" => {
            let log: Value = serde_json::from_str(out).expect("JSON");
            let notifications = log["runs"][0]["invocations"][0]["toolExecutionNotifications"]
                .as_array()
                .expect("notifications");
            let notice = notifications
                .iter()
                .find(|n| n["descriptor"]["id"] == code)
                .expect("a notification");
            assert!(notice.get("locations").is_none(), "{notice}");
            None
        }
        "markdown" | "html" => None,
        other => panic!("no placement check for {other}"),
    }
}

// --- C9: the cooperative deadline of a first-party extractor (TM-74) ---

/// A clock that stands still for its first `still` readings, then jumps one hour ahead on
/// each reading after them.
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
        let read = self.reads.fetch_add(1, Ordering::Relaxed);
        // Each read past `still` jumps one more hour, so a deadline that starts after the
        // jump passes too.
        let hours = if read < self.still {
            0
        } else {
            read - self.still + 1
        };
        base + Duration::from_secs(3600) * hours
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
/// the `deadline` budget of 30 s and exit 2. The probe read reads the clock once to start
/// its deadline and once before each part that detection or extraction reads, and not again
/// after the check that failed; the lint reports that read and does not read the file again. The
/// plugin half, a hanging `binary-extractor/extract` killed at the hook timeout, is
/// `nightly_a_plugin_that_does_not_answer_in_time_is_a_timeout` in
/// `crates/slopvac-plugins/tests/it/binary_extract.rs`.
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
    // The probe reads the clock `still + 1` times. Its read ended the file, so the lint keeps
    // that read and starts no deadline of its own.
    assert_eq!(clock.reads.load(Ordering::Relaxed), still + 1);
}

/// A binary extractor that receives environment variables names each part it does not read,
/// and a part name can quote a granted value (config.md, section 1.3.1).
#[cfg(unix)]
mod granted_extractor {
    use crate::review_plugin::{World, stderr};
    use serde_json::{Value, json};

    /// The value of `TOKEN` that the granted extractor receives, a synthetic secret.
    const SECRET: &str = "synthetic-granted-b1a7e5d3";

    /// The config that lists the extractor, granted `TOKEN` when `granted`, for docx.
    fn config(granted: bool) -> String {
        let env = if granted { "env = [\"TOKEN\"]\n" } else { "" };
        format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"provider\"\nsource = \"plugins/provider\"\n\
             {env}\n[formats]\ndocx = \"provider:office\"\n"
        )
    }

    /// A Word document whose one paragraph reads `text`.
    fn docx(text: &str) -> Vec<u8> {
        let main =
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
        let rel =
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
        let types = format!(
            "<?xml version=\"1.0\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Override PartName=\"/word/document.xml\" ContentType=\"{main}\"/></Types>"
        );
        let rels = format!(
            "<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{rel}\" Target=\"word/document.xml\"/></Relationships>"
        );
        let body = format!(
            "<?xml version=\"1.0\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"
        );
        crate::binary_run::zip(&[
            ("[Content_Types].xml", types.as_bytes()),
            ("_rels/.rels", rels.as_bytes()),
            ("word/document.xml", body.as_bytes()),
        ])
    }

    /// TM-8a: the `extract-unsupported` notice of a granted extractor survives, and its text and
    /// its typed data show the redaction marker in place of the value; the extraction result is
    /// unchanged. The ungranted control, whose script writes the same value out, names the part.
    #[test]
    fn nightly_a_granted_extractor_part_is_redacted_from_the_unsupported_notice() {
        const HOOKS: &str =
            "[{ kind = \"binary-extractor\", id = \"office\", formats = [\"docx\"] }]";
        for granted in [true, false] {
            let env: &[&str] = if granted { &["TOKEN"] } else { &[] };
            let world = World::with_hooks_env(("", ""), &config(granted), HOOKS, env);
            for step in [
                &["plugins", "sync"][..],
                &["plugins", "trust", "provider"][..],
            ] {
                world
                    .slopvac()
                    .env("TOKEN", SECRET)
                    .arg("--offline")
                    .args(step)
                    .assert()
                    .success();
            }
            let part = if granted {
                json!({"unsupported_part_env": "TOKEN"})
            } else {
                json!({"unsupported_part": SECRET})
            };
            let mut script = json!({
                "offer_hooks": [{"kind": "binary-extractor", "id": "office", "formats": ["docx"]}],
            });
            script
                .as_object_mut()
                .expect("object")
                .extend(part.as_object().expect("object").clone());
            world.script(&script);
            std::fs::write(
                world.project().join("report.docx"),
                docx("We leverage synergy."),
            )
            .expect("write");
            let out = world
                .slopvac()
                .env("TOKEN", SECRET)
                .args(["lint", "--format", "json", "report.docx"])
                .output()
                .expect("run");
            let report: Value = serde_json::from_slice(&out.stdout)
                .unwrap_or_else(|e| panic!("{e}: {}", stderr(&out)));
            let notices: Vec<&Value> = report["notices"]
                .as_array()
                .expect("notices")
                .iter()
                .filter(|n| n["code"] == "extract-unsupported")
                .collect();
            let [notice] = notices[..] else {
                panic!("one extract-unsupported notice: {report}");
            };
            let shown = if granted {
                "word/[redacted:TOKEN].bin".to_owned()
            } else {
                format!("word/{SECRET}.bin")
            };
            assert_eq!(notice["data"]["kind"], shown.as_str(), "{notice}");
            assert!(
                notice["message"]
                    .as_str()
                    .is_some_and(|m| m.contains(&shown)),
                "{notice}"
            );
            let [ref document] = report["documents"].as_array().expect("documents")[..] else {
                panic!("one document: {report}");
            };
            assert!(
                document["findings"]
                    .as_array()
                    .is_some_and(|f| !f.is_empty()),
                "the extracted segment is still linted: {document}"
            );
            if granted {
                assert!(
                    !format!("{}{}", String::from_utf8_lossy(&out.stdout), stderr(&out))
                        .contains(SECRET),
                    "the granted value is shown: {report}"
                );
            }
        }
    }
}
