//! Every `slopvac lint --format` value, pinned through the binary.
//!
//! One run per format lints a standalone HTML page with `--fix`. The page has an error
//! finding, and its fix is withheld, so the report has a finding and the root notice
//! `fix-html-unavailable` at level `info` for `page.html`. Each case checks the exit code,
//! that the output parses in its format, and that the finding is there. The JSON formats
//! (json, sarif, rdjsonl, codeclimate) also validate against their pinned schemas. junit and
//! checkstyle are parsed as XML and not validated against a schema. Every format except
//! `github` must carry the notice, as docs/contract/lint-report.md maps it. `github` prints
//! findings only, so its check covers the finding alone.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// A page whose `leverage` is an error with a fix in Markdown. `<p>We ` is 6 bytes, so the
/// word starts at column 7 of line 2.
const PAGE: &str = "<html><body>\n<p>We leverage the data.</p>\n</body></html>\n";
const RULE: &str = "core:prose-inflation.slop-lexicon";
const NOTICE: &str = "fix-html-unavailable";
const MESSAGE: &str = "page.html: fixes are not applied in HTML files";
const PATH: &str = "page.html";

/// Checks the output of one format.
type Check = fn(&str);

/// The output of `slopvac lint --fix --format <format> page.html`, after checking that it
/// exits 1 (the error finding fails the gate) and leaves the page as it was.
fn lint(format: &str) -> String {
    let dir = tempfile::tempdir().expect("temp dir");
    let page = dir.path().join(PATH);
    fs::write(&page, PAGE).expect("write");
    // STE ships off: turn on the rule that gives "leverage" its fix.
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[rules]\n\"ste-words.approved-word-substitution\" = \"warning\"\n",
    )
    .expect("write config");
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
    let assert = cmd
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args(["lint", "--fix", "--format", format, PATH])
        .timeout(Duration::from_secs(60))
        .assert()
        .code(1);
    assert_eq!(fs::read(&page).expect("read"), PAGE.as_bytes());
    String::from_utf8(assert.get_output().stdout.clone()).expect("UTF-8 output")
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).expect("schema file")).expect("schema JSON")
}

/// A pinned third-party schema from `slopvac-report`'s test fixtures.
fn fixture(name: &str) -> Value {
    read_json(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../slopvac-report/tests/fixtures")
            .join(name),
    )
}

fn assert_valid(validator: &jsonschema::Validator, instance: &Value, what: &str) {
    let errors: Vec<String> = validator
        .iter_errors(instance)
        .map(|e| format!("{e} at {}", e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "{what}: {errors:?}\n{instance}");
}

fn text(out: &str) {
    assert!(out.contains(&format!("{PATH}:2:7 error {RULE} ")), "{out}");
    assert!(
        out.contains(&format!("notice[{NOTICE}]: {MESSAGE}\n")),
        "{out}"
    );
}

/// Standard output is a pipe and colour is off, so the rows are single-space cells.
fn pretty(out: &str) {
    assert!(out.contains(&format!("  {PATH}: ")), "{out}");
    assert!(
        out.lines()
            .any(|l| l.starts_with("2:7 error ") && l.ends_with(&format!(" {RULE}"))),
        "{out}"
    );
    assert!(
        out.contains(&format!("notice[{NOTICE}]: {MESSAGE}\n")),
        "{out}"
    );
    assert!(!out.contains('\u{1b}'), "{out:?}");
}

/// Standard output is a pipe and colour is off: the finding is quoted under a caret, and the
/// notice prints as in `pretty`.
fn full(out: &str) {
    assert!(out.contains(&format!("--> {PATH}:2:7\n")), "{out}");
    assert!(
        out.lines()
            .any(|l| l.trim_start().starts_with('|') && l.contains("^^^^^^^^")),
        "{out}"
    );
    assert!(
        out.contains(&format!("notice[{NOTICE}]: {MESSAGE}\n")),
        "{out}"
    );
    assert!(!out.contains('\u{1b}'), "{out:?}");
}

fn json(out: &str) {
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
    let report: Value = serde_json::from_str(out).expect("JSON");
    assert_valid(&validator, &report, "json");
    let rules: Vec<&Value> = report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| &f["rule_id"])
        .collect();
    assert!(rules.contains(&&Value::from(RULE)), "{out}");
    let notices: Vec<(&Value, &Value, &Value)> = report["notices"]
        .as_array()
        .expect("notices")
        .iter()
        .filter(|n| n["code"] == NOTICE)
        .map(|n| (&n["level"], &n["path"], &n["message"]))
        .collect();
    assert_eq!(
        notices,
        [(
            &Value::from("info"),
            &Value::from(PATH),
            &Value::from(MESSAGE)
        )],
        "{out}"
    );
}

fn github(out: &str) {
    assert_ne!(out, "");
    for line in out.lines() {
        assert!(
            ["::error ", "::warning ", "::notice "]
                .iter()
                .any(|kind| line.starts_with(kind)),
            "{line}"
        );
    }
    assert!(
        out.lines()
            .any(|l| l.starts_with(&format!("::error file={PATH},line=2,col=7,"))),
        "{out}"
    );
}

fn sarif(out: &str) {
    let validator =
        jsonschema::draft4::new(&fixture("sarif-schema-2.1.0.json")).expect("schema compiles");
    let log: Value = serde_json::from_str(out).expect("JSON");
    assert_valid(&validator, &log, "sarif");
    let run = &log["runs"][0];
    let rules: Vec<&Value> = run["results"]
        .as_array()
        .expect("results")
        .iter()
        .map(|r| &r["ruleId"])
        .collect();
    assert!(rules.contains(&&Value::from(RULE)), "{out}");
    let notes: Vec<(&Value, &Value)> = run["invocations"][0]["toolExecutionNotifications"]
        .as_array()
        .expect("notifications")
        .iter()
        .filter(|n| n["descriptor"]["id"] == NOTICE)
        .map(|n| (&n["level"], &n["message"]["text"]))
        .collect();
    assert_eq!(
        notes,
        [(&Value::from("note"), &Value::from(MESSAGE))],
        "{out}"
    );
}

fn rdjsonl(out: &str) {
    let validator = jsonschema::draft7::new(&fixture("reviewdog-diagnostic.schema.json"))
        .expect("schema compiles");
    let lines: Vec<Value> = out
        .lines()
        .map(|l| serde_json::from_str(l).expect("one JSON object per line"))
        .collect();
    for (i, line) in lines.iter().enumerate() {
        assert_valid(&validator, line, &format!("rdjsonl line {i}"));
    }
    assert!(
        lines
            .iter()
            .any(|l| l["code"]["value"] == RULE && l["severity"] == "ERROR"),
        "{out}"
    );
    let notices: Vec<(&Value, &Value, &Value)> = lines
        .iter()
        .filter(|l| l["code"]["value"] == NOTICE)
        .map(|l| (&l["severity"], &l["location"], &l["message"]))
        .collect();
    assert_eq!(
        notices,
        [(
            &Value::from("INFO"),
            &serde_json::json!({"path": PATH, "range": {"start": {"column": 1, "line": 1}}}),
            &Value::from(MESSAGE)
        )],
        "{out}"
    );
}

fn codeclimate(out: &str) {
    let validator = jsonschema::draft7::new(&fixture("codeclimate-issue.schema.json"))
        .expect("schema compiles");
    let issues: Vec<Value> = serde_json::from_str(out).expect("a JSON array");
    for (i, issue) in issues.iter().enumerate() {
        assert_valid(&validator, issue, &format!("codeclimate issue {i}"));
    }
    assert!(
        issues
            .iter()
            .any(|i| i["check_name"] == RULE && i["severity"] == "major"),
        "{out}"
    );
    let notices: Vec<(&Value, &Value, &Value)> = issues
        .iter()
        .filter(|i| i["check_name"] == NOTICE)
        .map(|i| (&i["severity"], &i["location"]["path"], &i["description"]))
        .collect();
    assert_eq!(
        notices,
        [(
            &Value::from("info"),
            &Value::from(PATH),
            &Value::from(MESSAGE)
        )],
        "{out}"
    );
}

fn junit(out: &str) {
    let doc = roxmltree::Document::parse(out).expect("XML");
    let root = doc.root_element();
    assert_eq!(root.tag_name().name(), "testsuites");
    // The gate failed, and the notice is a passing case that adds no failure.
    assert_eq!(root.attribute("failures"), Some("1"), "{out}");
    let cases: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name("testcase"))
        .collect();
    assert!(
        cases.iter().any(|c| c
            .attribute("name")
            .is_some_and(|n| n.starts_with(&format!("{RULE} 2:7")))),
        "{out}"
    );
    let notices: Vec<(Option<&str>, String, usize)> = cases
        .iter()
        .filter(|c| c.attribute("name") == Some(&format!("{NOTICE} 1")))
        .map(|c| {
            (
                c.attribute("classname"),
                c.descendants()
                    .filter(roxmltree::Node::is_text)
                    .filter_map(|n| n.text())
                    .collect(),
                c.children().filter(|n| n.has_tag_name("failure")).count(),
            )
        })
        .collect();
    assert_eq!(
        notices,
        [(Some(PATH), format!("info {NOTICE}: {MESSAGE}"), 0)],
        "{out}"
    );
}

fn checkstyle(out: &str) {
    let doc = roxmltree::Document::parse(out).expect("XML");
    assert_eq!(doc.root_element().tag_name().name(), "checkstyle");
    let errors: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name("error"))
        .map(|e| {
            (
                e.parent_element().and_then(|f| f.attribute("name")),
                e.attribute("source"),
                e.attribute("severity"),
                e.attribute("line"),
                e.attribute("message"),
            )
        })
        .collect();
    assert!(
        errors
            .iter()
            .any(|e| (e.0, e.1, e.2, e.3) == (Some(PATH), Some(RULE), Some("error"), Some("2"))),
        "{out}"
    );
    let notices: Vec<_> = errors.iter().filter(|e| e.1 == Some(NOTICE)).collect();
    assert_eq!(
        notices,
        [&(Some(PATH), Some(NOTICE), Some("info"), None, Some(MESSAGE))],
        "{out}"
    );
}

fn markdown(out: &str) {
    assert!(out.starts_with("# slopvac report\n"), "{out}");
    assert!(out.contains(RULE), "{out}");
    assert!(
        out.contains(&format!("\n- info `{NOTICE}`: {MESSAGE}\n")),
        "{out}"
    );
}

fn html(out: &str) {
    assert!(
        out.to_ascii_lowercase().starts_with("<!doctype html>"),
        "{out}"
    );
    assert!(out.contains(RULE), "{out}");
    assert!(
        out.contains(&format!("<li>info <code>{NOTICE}</code>: {MESSAGE}</li>")),
        "{out}"
    );
}

/// Every `--format` value with the check of its output, in help order. Both tests below read
/// this one table.
const CASES: [(&str, Check); 12] = [
    ("text", text),
    ("pretty", pretty),
    ("full", full),
    ("json", json),
    ("github", github),
    ("sarif", sarif),
    ("rdjsonl", rdjsonl),
    ("codeclimate", codeclimate),
    ("junit", junit),
    ("checkstyle", checkstyle),
    ("markdown", markdown),
    ("html", html),
];

#[test]
fn the_cases_cover_every_lint_format() {
    let names: Vec<&str> = CASES.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, slopvac_cli::cli::LINT_FORMATS);
}

#[test]
fn nightly_every_format_carries_the_finding_and_the_root_notice() {
    let failed: Vec<&str> = CASES
        .iter()
        .filter(|(format, check)| {
            let out = lint(format);
            std::panic::catch_unwind(|| check(&out)).is_err()
        })
        .map(|(format, _)| *format)
        .collect();
    assert!(failed.is_empty(), "the checks failed for {failed:?}");
}
