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

mod support;

use std::path::Path;
use std::time::Duration;

use rstest::rstest;
use serde_json::{Value, json};
use snapbox::cmd::{Command, cargo_bin};

const DIAGRAM_UNCHECKED: &str = "diagram-unchecked";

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

/// A project directory with a minimal 3.x `slopvac.toml`, so no config above it applies.
fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("config");
    for (name, text) in files {
        std::fs::write(dir.path().join(name), text).expect("file");
    }
    dir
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

/// The `diagram-unchecked` entries of the first document of a JSON report.
fn entries(report: &Value) -> Vec<Value> {
    report["documents"][0]["unchecked"]
        .as_array()
        .expect("unchecked")
        .iter()
        .filter(|n| n["code"] == DIAGRAM_UNCHECKED)
        .cloned()
        .collect()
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
    let dir = project(&[("a.md", &with_fence(lang, body))]);
    let run = slopvac(dir.path(), &["lint", "--format", "json", "a.md"], None);
    let report = run.json();
    assert_valid(&report);
    let found = entries(&report);
    assert_eq!(found.len(), 1, "{report}");
    let entry = &found[0];
    assert_eq!(entry["level"], "warning");
    assert_eq!(entry["path"], report["documents"][0]["path"]);
    assert_eq!(entry["data"], json!({"kind": kind, "line": 5}));
    assert_eq!(run.code, 2, "{}", run.stderr);
}

/// D3: each fence adds its own entry, at its own line.
#[test]
fn two_diagram_fences_are_two_entries_each_at_its_own_line() {
    let text = format!(
        "{}\nThe dog sat on the rug.\n\n```mermaid\nflowchart LR\n  C[One] --> D[Two]\n```\n",
        with_fence("mermaid", FLOWCHART)
    );
    let dir = project(&[("a.md", &text)]);
    let run = slopvac(dir.path(), &["lint", "--format", "json", "a.md"], None);
    let report = run.json();
    let mut lines: Vec<u64> = entries(&report)
        .iter()
        .map(|e| e["data"]["line"].as_u64().expect("line"))
        .collect();
    lines.sort_unstable();
    assert_eq!(lines, [5, 12], "{report}");
    assert_eq!(run.code, 2, "{}", run.stderr);
}

/// D4: a diagram type the extractor does not support is still unchecked text, because no
/// rule reads it, so it is `diagram-unchecked` and never `extract-unsupported`.
#[test]
fn an_unsupported_mermaid_type_with_no_rule_is_diagram_unchecked_not_extract_unsupported() {
    let dir = project(&[("a.md", &with_fence("mermaid", "gitGraph\n  commit\n"))]);
    let run = slopvac(dir.path(), &["lint", "--format", "json", "a.md"], None);
    let report = run.json();
    let codes = all_codes(&report);
    assert!(
        !codes.iter().any(|c| c == "extract-unsupported"),
        "{codes:?}"
    );
    let found = entries(&report);
    assert_eq!(found.len(), 1, "{report}");
    assert_eq!(found[0]["data"], json!({"kind": "mermaid", "line": 5}));
    assert_eq!(run.code, 2, "{}", run.stderr);
}

/// D5: a `drawio` fence is a code block, so the run stays complete.
#[test]
fn a_drawio_fence_is_a_code_block_and_the_run_passes() {
    let xml = "<mxfile><diagram name=\"A\"><mxGraphModel><root>\
        <mxCell id=\"a\" value=\"Start\" vertex=\"1\"/></root></mxGraphModel></diagram></mxfile>\n";
    let dir = project(&[("a.md", &with_fence("drawio", xml))]);
    let run = slopvac(dir.path(), &["lint", "--format", "json", "a.md"], None);
    let report = run.json();
    let codes = all_codes(&report);
    assert!(
        !codes
            .iter()
            .any(|c| c == DIAGRAM_UNCHECKED || c.starts_with("extract-")),
        "{codes:?}"
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
}

/// D6: an MDX file and Markdown on stdin get the same entry; stdin shows as `<stdin>`.
#[rstest]
#[case::mdx_file(&["lint", "--format", "json", "a.mdx"], false, "a.mdx")]
#[case::markdown_on_stdin(
    &["lint", "--format", "json", "--stdin", "--language", "markdown"],
    true,
    "<stdin>"
)]
fn mdx_and_stdin_fences_are_diagram_unchecked(
    #[case] args: &[&str],
    #[case] stdin: bool,
    #[case] path: &str,
) {
    let text = with_fence("mermaid", FLOWCHART);
    let dir = project(&[("a.mdx", &text)]);
    let run = slopvac(dir.path(), args, stdin.then_some(text.as_str()));
    let report = run.json();
    assert_eq!(report["documents"][0]["path"], path);
    let found = entries(&report);
    assert_eq!(found.len(), 1, "{report}");
    assert_eq!(found[0]["path"], path);
    assert_eq!(found[0]["data"], json!({"kind": "mermaid", "line": 5}));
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
fn a_named_diagram_file_is_input_unsupported_and_exit_2(#[case] name: &str) {
    let dir = project(&[(name, "diagram\n")]);
    let run = slopvac(dir.path(), &["lint", name], None);
    assert!(
        run.stderr.contains("error[input-unsupported]"),
        "{}",
        run.stderr
    );
    assert_eq!(run.code, 2, "{}", run.stderr);
}

/// D8: a directory walk skips diagram files and reports nothing about them.
#[test]
fn a_directory_walk_skips_diagram_files_without_a_report_entry() {
    let dir = project(&[
        ("ok.md", "# Title\n\nThe cat sat on the mat.\n"),
        ("a.drawio", "<mxfile/>\n"),
        ("a.dio", "<mxfile/>\n"),
        ("a.mmd", FLOWCHART),
    ]);
    let run = slopvac(dir.path(), &["lint", "--format", "json", "."], None);
    let report = run.json();
    let paths: Vec<&str> = report["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .map(|d| d["path"].as_str().expect("path"))
        .collect();
    assert_eq!(paths, ["ok.md"], "{report}");
    for name in ["a.drawio", "a.dio", "a.mmd"] {
        assert!(!run.stdout.contains(name), "{name} in {report}");
        assert!(!run.stderr.contains(name), "{name} in {}", run.stderr);
    }
    assert_eq!(run.code, 0, "{}", run.stderr);
}

/// D11: the text report shows the entry as it shows any other unchecked entry.
#[test]
fn the_text_report_shows_the_entry_as_unchecked() {
    let dir = project(&[("a.md", &with_fence("mermaid", FLOWCHART))]);
    let run = slopvac(dir.path(), &["lint", "a.md"], None);
    assert!(
        run.stdout
            .lines()
            .any(|l| l.starts_with("a.md: UNCHECKED [diagram-unchecked] ")),
        "{}",
        run.stdout
    );
    assert_eq!(run.code, 2, "{}", run.stderr);
}

/// D11: SARIF carries the entry as a warning notification of an unsuccessful run.
#[test]
fn sarif_carries_the_entry_as_a_warning_of_an_unsuccessful_run() {
    let dir = project(&[("a.md", &with_fence("mermaid", FLOWCHART))]);
    let run = slopvac(dir.path(), &["lint", "--format", "sarif", "a.md"], None);
    let log = run.json();
    let invocation = &log["runs"][0]["invocations"][0];
    let found: Vec<&Value> = invocation["toolExecutionNotifications"]
        .as_array()
        .expect("notifications")
        .iter()
        .filter(|n| n["descriptor"]["id"] == DIAGRAM_UNCHECKED)
        .collect();
    assert_eq!(found.len(), 1, "{log}");
    assert_eq!(found[0]["level"], "warning");
    assert_eq!(invocation["executionSuccessful"], false);
    assert_eq!(run.code, 2, "{}", run.stderr);
}

/// The JSON bodies of the LSP frames in `output`.
fn lsp_bodies(output: &str) -> Vec<Value> {
    let mut bodies = Vec::new();
    let mut rest = output;
    while let Some(at) = rest.find("Content-Length: ") {
        let after = &rest[at + "Content-Length: ".len()..];
        let (length, tail) = after.split_once("\r\n\r\n").expect("a frame header");
        let length: usize = length.trim().parse().expect("a length");
        bodies.push(serde_json::from_str(&tail[..length]).expect("a JSON body"));
        rest = &tail[length..];
    }
    bodies
}

/// D12: the language server shows the entry as a Warning diagnostic, not as Information.
#[test]
fn the_language_server_shows_the_entry_as_a_warning() {
    fn frame(body: &str) -> String {
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    }
    let dir = project(&[]);
    let open = json!({
        "jsonrpc": "2.0", "method": "textDocument/didOpen",
        "params": {"textDocument": {
            "uri": "file:///work/doc.md", "languageId": "markdown", "version": 1,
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
    let run = slopvac(dir.path(), &["lsp"], Some(&input));
    assert_eq!(run.code, 0, "{}", run.stderr);
    let found: Vec<Value> = lsp_bodies(&run.stdout)
        .into_iter()
        .filter(|b| b["method"] == "textDocument/publishDiagnostics")
        .flat_map(|b| {
            b["params"]["diagnostics"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .filter(|d| d["code"] == DIAGRAM_UNCHECKED)
        .collect();
    assert!(!found.is_empty(), "{}", run.stdout);
    // LSP DiagnosticSeverity 2 is Warning, 3 is Information.
    assert!(found.iter().all(|d| d["severity"] == 2), "{found:?}");
}
