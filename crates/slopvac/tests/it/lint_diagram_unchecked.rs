//! `slopvac lint` over diagrams that no diagram rule reads: a diagram fence in Markdown, MDX
//! or stdin is one `diagram-unchecked` warning and the run exits 2, a `drawio` fence is a code
//! block, a named diagram file is `input-unsupported`, and a directory walk skips diagram
//! files without a report entry (docs/contract/policies.md, section 3.5;
//! docs/contract/lint-report.md).
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use crate::support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use rstest::rstest;
use serde_json::{Value, json};
use snapbox::cmd::{Command, cargo_bin};

const DIAGRAM_UNCHECKED: &str = "diagram-unchecked";

/// A 3.x config that turns off the four core vocabulary rules and the diagram rules. With no
/// word blocklist set the vocabulary rules would add a `vocabulary-no-blocklist` entry to every
/// document, so with them off a document whose prose is clean has no `unchecked` entry unless
/// a diagram adds one. The diagram rules ship on, so the config turns their category off for
/// no rule to read a fence.
const CONFIG: &str = "schema_version = 3\n\n[rules]\n\
\"ste-verbs.verb-form-not-listed\" = \"off\"\n\
\"ste-words.word-outside-controlled-vocabulary\" = \"off\"\n\
\"ste-words.word-used-in-wrong-part-of-speech\" = \"off\"\n\
\"ste-words.verb-or-adjective-form-not-permitted\" = \"off\"\n\n\
[categories]\ndiagram = \"off\"\n";

/// What one `slopvac` run returned.
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Run {
    fn json(&self) -> Value {
        serde_json::from_str(&self.stdout)
            .unwrap_or_else(|e| panic!("{e}: not JSON: {}", self.stdout))
    }
}

/// A canonical project directory holding `CONFIG` as its `slopvac.toml`, and `files`.
fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().canonicalize().expect("canonical temp dir");
    std::fs::write(root.join("slopvac.toml"), CONFIG).expect("config");
    for (name, text) in files {
        std::fs::write(root.join(name), text).expect("file");
    }
    (dir, root)
}

/// Run `slopvac` in `dir` with `args`, and `stdin` on standard input when given.
fn slopvac(dir: &Path, args: &[&str], stdin: Option<&str>) -> Run {
    let mut cmd = Command::new(cargo_bin!("slopvac"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", dir.join("home"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(args)
        .timeout(Duration::from_secs(60));
    if let Some(text) = stdin {
        cmd = cmd.stdin(text.to_owned());
    }
    let out = cmd.output().expect("slopvac runs");
    Run {
        code: out.status.code().expect("exit code"),
        stdout: String::from_utf8(out.stdout).expect("utf8 stdout"),
        stderr: String::from_utf8(out.stderr).expect("utf8 stderr"),
    }
}

/// Prose, then a fence with the info string `lang` on line 5.
fn with_fence(lang: &str, body: &str) -> String {
    format!("# Title\n\nThe cat sat on the mat.\n\n```{lang}\n{body}```\n")
}

const FLOWCHART: &str = "flowchart TD\n  A[Start] --> B[End]\n";
const SEQUENCE: &str = "@startuml\nAlice -> Bob : hello\n@enduml\n";

/// An `unchecked` entry as `(code, level, path, data)`.
type Entry = (String, String, String, Value);

/// The `unchecked` entries of every document of a JSON report.
fn unchecked(report: &Value) -> Vec<Entry> {
    let text = |v: &Value| v.as_str().expect("a string").to_owned();
    report["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .flat_map(|d| d["unchecked"].as_array().expect("unchecked"))
        .map(|n| {
            (
                text(&n["code"]),
                text(&n["level"]),
                text(&n["path"]),
                n["data"].clone(),
            )
        })
        .collect()
}

/// The one `diagram-unchecked` warning expected for a fence of `kind` at `line` in `path`.
fn entry(path: &str, kind: &str, line: u64) -> Entry {
    (
        DIAGRAM_UNCHECKED.to_owned(),
        "warning".to_owned(),
        path.to_owned(),
        json!({"kind": kind, "line": line}),
    )
}

/// Every notice code in a JSON report, at the root and on each document.
fn all_codes(report: &Value) -> Vec<String> {
    let documents = report["documents"].as_array().expect("documents");
    documents
        .iter()
        .flat_map(|d| d["unchecked"].as_array().into_iter().flatten())
        .chain(report["notices"].as_array().into_iter().flatten())
        .map(|n| n["code"].as_str().expect("code").to_owned())
        .collect()
}

fn assert_valid(report: &Value) {
    let errors: Vec<String> = support::report_validator()
        .iter_errors(report)
        .map(|e| format!("{e} at {}", e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
}

/// D1, D2: one diagram fence and no diagram rule is one `diagram-unchecked` warning with the
/// diagram's kind and its opening fence line, and the run is incomplete.
#[rstest]
#[case::mermaid("mermaid", FLOWCHART, "mermaid")]
#[case::plantuml("plantuml", SEQUENCE, "plantuml")]
#[case::puml("puml", SEQUENCE, "plantuml")]
#[case::plantuml_in_another_case("PlantUML", SEQUENCE, "plantuml")]
fn a_diagram_fence_no_rule_reads_is_one_warning_and_exit_2(
    #[case] lang: &str,
    #[case] body: &str,
    #[case] kind: &str,
) {
    let (_dir, root) = project(&[("a.md", &with_fence(lang, body))]);
    let run = slopvac(&root, &["lint", "--format", "json", "a.md"], None);
    let report = run.json();
    assert_valid(&report);
    assert_eq!(unchecked(&report), [entry("a.md", kind, 5)], "{report}");
    assert_eq!(run.code, 2, "{}", run.stderr);
}

/// D3: each fence adds its own entry, at its own line.
#[test]
fn two_diagram_fences_are_two_entries_each_at_its_own_line() {
    let text = format!(
        "{}\nThe dog sat on the rug.\n\n```mermaid\nflowchart LR\n  C[One] --> D[Two]\n```\n",
        with_fence("mermaid", FLOWCHART)
    );
    let (_dir, root) = project(&[("a.md", &text)]);
    let run = slopvac(&root, &["lint", "--format", "json", "a.md"], None);
    let report = run.json();
    let mut found = unchecked(&report);
    found.sort_by_key(|e| e.3["line"].as_u64());
    assert_eq!(
        found,
        [entry("a.md", "mermaid", 5), entry("a.md", "mermaid", 12)],
        "{report}"
    );
    assert_eq!(run.code, 2, "{}", run.stderr);
}

/// D4: a diagram type the extractor does not support is still unchecked text, because no
/// rule reads it, so it is `diagram-unchecked` and never `extract-unsupported`.
#[test]
fn an_unsupported_mermaid_type_with_no_rule_is_diagram_unchecked_not_extract_unsupported() {
    let (_dir, root) = project(&[("a.md", &with_fence("mermaid", "gitGraph\n  commit\n"))]);
    let run = slopvac(&root, &["lint", "--format", "json", "a.md"], None);
    let report = run.json();
    let codes = all_codes(&report);
    assert!(
        !codes.iter().any(|c| c == "extract-unsupported"),
        "{codes:?}"
    );
    assert_eq!(
        unchecked(&report),
        [entry("a.md", "mermaid", 5)],
        "{report}"
    );
    assert_eq!(run.code, 2, "{}", run.stderr);
}

/// D5: a `drawio` fence is a code block, so the run stays complete.
#[test]
fn a_drawio_fence_is_a_code_block_and_the_run_passes() {
    let xml = "<mxfile><diagram name=\"A\"><mxGraphModel><root>\
        <mxCell id=\"a\" value=\"Start\" vertex=\"1\"/></root></mxGraphModel></diagram></mxfile>\n";
    let (_dir, root) = project(&[("a.md", &with_fence("drawio", xml))]);
    let run = slopvac(&root, &["lint", "--format", "json", "a.md"], None);
    let report = run.json();
    assert_eq!(unchecked(&report), Vec::<Entry>::new(), "{report}");
    let codes = all_codes(&report);
    assert!(
        !codes
            .iter()
            .any(|c| c == DIAGRAM_UNCHECKED || c.starts_with("extract-")),
        "{codes:?}"
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
}

/// D6: an MDX file and Markdown on stdin get the same entry; stdin shows as `<stdin>`. The
/// stdin run starts in a directory that has no `slopvac.toml` on its path and names the
/// project config, so only that config applies.
#[rstest]
#[case::mdx_file(false, "a.mdx")]
#[case::markdown_on_stdin(true, "<stdin>")]
fn mdx_and_stdin_fences_are_diagram_unchecked(#[case] stdin: bool, #[case] path: &str) {
    let text = with_fence("mermaid", FLOWCHART);
    let (_dir, root) = project(&[("a.mdx", &text)]);
    let run = if stdin {
        let config = root.join("slopvac.toml");
        let config = config.to_str().expect("utf8 path");
        let args = [
            "lint",
            "--format",
            "json",
            "--config",
            config,
            "--stdin",
            "--language",
            "markdown",
        ];
        slopvac(support::neutral_dir(), &args, Some(&text))
    } else {
        slopvac(&root, &["lint", "--format", "json", "a.mdx"], None)
    };
    let report = run.json();
    assert_eq!(report["documents"][0]["path"], path);
    assert_eq!(unchecked(&report), [entry(path, "mermaid", 5)], "{report}");
    assert_eq!(run.code, 2, "{}", run.stderr);
}

/// D7: lint does not read a standalone diagram file, so a named one is `input-unsupported`.
#[rstest]
#[case::drawio("a.drawio")]
#[case::dio("a.dio")]
#[case::mermaid("a.mmd")]
#[case::plantuml("a.puml")]
#[case::excalidraw("a.excalidraw")]
#[case::drawio_svg("a.drawio.svg")]
#[case::plain_svg("a.svg")]
fn a_named_diagram_file_is_input_unsupported_and_exit_2(#[case] name: &str) {
    let (_dir, root) = project(&[(name, "diagram\n")]);
    let run = slopvac(&root, &["lint", name], None);
    assert!(
        run.stderr.contains("error[input-unsupported]"),
        "{}",
        run.stderr
    );
    assert_eq!(run.code, 2, "{}", run.stderr);
}

/// D7 as JSON, against the SVG host cases of `binary-outcomes.json`: lint reads no SVG file, so
/// a named plain or `.drawio.svg` file gets no document. The run reports one root
/// `input-unsupported` warning at the file's path, with no `data.format`, and exits 2.
#[rstest]
#[case::plain("named-plain-svg")]
#[case::drawio("named-drawio-svg")]
fn a_named_svg_file_is_one_root_input_unsupported_warning(#[case] id: &str) {
    let vectors: Value = serde_json::from_str(include_str!(
        "../../../../schemas/v3/conformance/plugin-protocol/binary-outcomes.json"
    ))
    .expect("vectors");
    let case = vectors["host_cases"]
        .as_array()
        .expect("host cases")
        .iter()
        .find(|c| c["id"] == id)
        .expect("case");
    let path = case["path"].as_str().expect("path");
    let (_dir, root) = project(&[]);
    let file = root.join(path);
    std::fs::create_dir_all(file.parent().expect("parent")).expect("dir");
    std::fs::write(&file, "<svg xmlns=\"http://www.w3.org/2000/svg\"/>\n").expect("svg");

    let run = slopvac(&root, &["lint", "--format", "json", path], None);

    let report = run.json();
    let notices: Vec<Value> = report["notices"]
        .as_array()
        .expect("notices")
        .iter()
        .map(|n| json!({ "code": n["code"], "level": n["level"], "path": n["path"] }))
        .collect();
    assert_eq!(json!(notices), case["notices"], "{report}");
    assert_eq!(case["unchecked"], json!([]), "{case}");
    assert_eq!(case["document"], false, "{case}");
    assert_eq!(report["documents"], json!([]), "{report}");
    assert!(case.get("format").is_none(), "{case}");
    assert!(report["notices"][0].get("data").is_none(), "{report}");
    assert_eq!(json!(run.code), case["exit"], "{}", run.stderr);
}

/// D8: a directory walk skips diagram files and reports nothing about them.
#[test]
fn a_directory_walk_skips_diagram_files_without_a_report_entry() {
    let (_dir, root) = project(&[
        ("ok.md", "# Title\n\nThe cat sat on the mat.\n"),
        ("a.drawio", "<mxfile/>\n"),
        ("a.dio", "<mxfile/>\n"),
        ("a.mmd", FLOWCHART),
    ]);
    let run = slopvac(&root, &["lint", "--format", "json", "."], None);
    let report = run.json();
    let paths: Vec<&str> = report["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .map(|d| d["path"].as_str().expect("path"))
        .collect();
    assert_eq!(paths, ["ok.md"], "{report}");
    assert_eq!(unchecked(&report), Vec::<Entry>::new(), "{report}");
    for name in ["a.drawio", "a.dio", "a.mmd"] {
        assert!(!run.stdout.contains(name), "{name} in {report}");
        assert!(!run.stderr.contains(name), "{name} in {}", run.stderr);
    }
    assert_eq!(run.code, 0, "{}", run.stderr);
}

/// D11: the text report shows the entry as it shows any other unchecked entry.
#[test]
fn the_text_report_shows_the_entry_as_unchecked() {
    let (_dir, root) = project(&[("a.md", &with_fence("mermaid", FLOWCHART))]);
    let run = slopvac(&root, &["lint", "a.md"], None);
    let marked: Vec<&str> = run
        .stdout
        .lines()
        .filter(|l| l.contains(" UNCHECKED "))
        .collect();
    assert_eq!(marked.len(), 1, "{}", run.stdout);
    assert!(
        marked[0].starts_with("a.md: UNCHECKED [diagram-unchecked] "),
        "{}",
        run.stdout
    );
    assert_eq!(run.code, 2, "{}", run.stderr);
}

/// D11: SARIF carries the entry as a warning notification of an unsuccessful run.
#[test]
fn sarif_carries_the_entry_as_a_warning_of_an_unsuccessful_run() {
    let (_dir, root) = project(&[("a.md", &with_fence("mermaid", FLOWCHART))]);
    let run = slopvac(&root, &["lint", "--format", "sarif", "a.md"], None);
    let log = run.json();
    let invocation = &log["runs"][0]["invocations"][0];
    let found: Vec<(&Value, &Value)> = invocation["toolExecutionNotifications"]
        .as_array()
        .expect("notifications")
        .iter()
        .map(|n| (&n["descriptor"]["id"], &n["level"]))
        .collect();
    assert_eq!(
        found,
        [(&json!(DIAGRAM_UNCHECKED), &json!("warning"))],
        "{log}"
    );
    assert_eq!(invocation["executionSuccessful"], false);
    assert_eq!(run.code, 2, "{}", run.stderr);
}

/// D12: the language server shows the entry as a Warning diagnostic, not as Information. The
/// buffer sits in the project, so the project config applies to it.
#[test]
fn the_language_server_shows_the_entry_as_a_warning() {
    fn frame(body: &str) -> String {
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    }
    let (_dir, root) = project(&[]);
    let uri = format!("file://{}", root.join("doc.md").display());
    let open = json!({
        "jsonrpc": "2.0", "method": "textDocument/didOpen",
        "params": {"textDocument": {
            "uri": uri, "languageId": "markdown", "version": 1,
            "text": with_fence("mermaid", FLOWCHART)}}
    });
    let input: String = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#.to_owned(),
        r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#.to_owned(),
        open.to_string(),
        r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#.to_owned(),
        r#"{"jsonrpc":"2.0","method":"exit"}"#.to_owned(),
    ]
    .iter()
    .map(|m| frame(m))
    .collect();
    let run = slopvac(&root, &["lsp"], Some(&input));
    assert_eq!(run.code, 0, "{}", run.stderr);
    // The last diagnostics the server published for the buffer are what the editor shows.
    let published = support::lsp_bodies(&run.stdout)
        .into_iter()
        .rfind(|b| b["method"] == "textDocument/publishDiagnostics" && b["params"]["uri"] == uri)
        .unwrap_or_else(|| panic!("no diagnostics for {uri}: {}", run.stdout));
    let found: Vec<(Value, Value)> = published["params"]["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .map(|d| (d["code"].clone(), d["severity"].clone()))
        .collect();
    // LSP DiagnosticSeverity 2 is Warning, 3 is Information.
    assert_eq!(
        found,
        [(json!(DIAGRAM_UNCHECKED), json!(2))],
        "{}",
        run.stdout
    );
}
