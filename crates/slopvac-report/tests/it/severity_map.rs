//! The finding-severity table in `docs/contract/lint-report.md` against what each format renders.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use rstest::rstest;
use serde_json::{Value, json};
use slopvac_model::Report;
use slopvac_report::{Format, render};
use std::collections::HashMap;

const SEVERITIES: [&str; 3] = ["error", "warning", "suggestion"];
/// A path with a space, so no reader can take a field by its position in the line.
const PATH: &str = "my doc.txt";

/// A one-document report with one finding per severity, on lines 1 to 3. With `binary`, each
/// finding carries an origin, so the text and `JUnit` forms are `path!locator:line:col`.
fn report(binary: bool) -> Report {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/v3");
    let path = format!("{root}/conformance/lint-report/valid/multi-document.json");
    let mut base: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut doc = base["documents"][0].clone();
    doc["path"] = json!(PATH);
    doc["findings"] = SEVERITIES
        .iter()
        .zip(1..)
        .map(|(severity, line)| {
            let mut finding = json!({
                "rule_id": "core:test.rule", "plugin": "core", "category": "orwell",
                "severity": severity, "message": "msg", "line": line, "column": 1,
                "contexts": ["prose"], "ai_signal": "none", "matched_text": "x",
                "provenance": {"plugin": "core", "version": "3.0.0"},
            });
            if binary {
                finding["origin"] = json!({
                    "locator": "word/document.xml", "label": "Body", "segment": "s1",
                    "range": {"start": 0, "end": 0},
                });
            }
            finding
        })
        .collect();
    doc["unchecked"] = json!([]);
    doc["gate"] = json!({"passed": true, "reasons": []});
    base["documents"] = json!([doc]);
    serde_json::from_value(base).unwrap()
}

fn rendered(format: Format, binary: bool) -> String {
    let sources = HashMap::from([(PATH.to_owned(), "x\nx\nx\n".to_owned())]);
    render(format, &report(binary), &sources).unwrap()
}

/// The exact location the finding on `line_no` renders with: `path:line:col` in text, the bare
/// `line:col` in `JUnit`, or `path!locator:line:col` for a binary host.
fn location(prefix: &str, binary: bool, line_no: usize) -> String {
    let host = if binary { "!word/document.xml" } else { "" };
    if prefix.is_empty() {
        format!("{line_no}:1")
    } else {
        format!("{prefix}{host}:{line_no}:1")
    }
}

/// The severity word right after the exact location prefix, which must open the line.
fn after_location(text: &str, location: &str) -> String {
    text.strip_prefix(&format!("{location} "))
        .unwrap_or_else(|| panic!("`{text}` does not start with `{location} `"))
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned()
}

fn json_strings(values: &[Value], key: &str) -> Vec<String> {
    values
        .iter()
        .map(|v| v[key].as_str().unwrap().to_owned())
        .collect()
}

fn located(texts: impl Iterator<Item = String>, prefix: &str, binary: bool) -> Vec<String> {
    texts
        .zip(1..)
        .map(|(text, line_no)| after_location(&text, &location(prefix, binary, line_no)))
        .collect()
}

/// The three values the format's output carries for the three findings, in order.
fn observed(format: &str, binary: bool) -> Vec<String> {
    match format {
        "json" => {
            let v: Value = serde_json::from_str(&rendered(Format::Json, binary)).unwrap();
            json_strings(
                v["documents"][0]["findings"].as_array().unwrap(),
                "severity",
            )
        }
        "text" => located(
            rendered(Format::Text, binary)
                .lines()
                .filter(|l| l.starts_with(PATH) && !l.starts_with(&format!("{PATH}: ")))
                .take(3)
                .map(str::to_owned),
            PATH,
            binary,
        ),
        "sarif" => {
            let v: Value = serde_json::from_str(&rendered(Format::Sarif, binary)).unwrap();
            json_strings(v["runs"][0]["results"].as_array().unwrap(), "level")
        }
        "rdjsonl" => rendered(Format::Rdjsonl, binary)
            .lines()
            .take(3)
            .map(|l| {
                serde_json::from_str::<Value>(l).unwrap()["severity"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect(),
        "codeclimate" => {
            let v: Value = serde_json::from_str(&rendered(Format::CodeClimate, binary)).unwrap();
            json_strings(&v.as_array().unwrap()[..3], "severity")
        }
        "junit" => {
            let xml = rendered(Format::Junit, binary);
            let doc = roxmltree::Document::parse(&xml).unwrap();
            // Each finding is a testcase named `<rule-id> <location>`; its `system-out` text
            // starts with that location, then the severity word. A binary host's location is
            // the whole `path!locator:line:col`, whose path here has a space.
            let prefix = if binary { PATH } else { "" };
            let outs = (1..=3).map(|line_no| {
                let name = format!("core:test.rule {}", location(prefix, binary, line_no));
                let case = doc
                    .descendants()
                    .find(|n| n.has_tag_name("testcase") && n.attribute("name") == Some(&name))
                    .unwrap_or_else(|| panic!("no testcase named `{name}`"));
                let out = case
                    .children()
                    .find(|n| n.has_tag_name("system-out"))
                    .expect("the testcase carries system-out");
                out.text().unwrap().to_owned()
            });
            located(outs, prefix, binary)
        }
        "checkstyle" => {
            let xml = rendered(Format::Checkstyle, binary);
            let doc = roxmltree::Document::parse(&xml).unwrap();
            doc.descendants()
                .filter(|n| n.has_tag_name("error"))
                .take(3)
                .map(|n| n.attribute("severity").unwrap().to_owned())
                .collect()
        }
        "github" => rendered(Format::Github, binary)
            .lines()
            .filter(|l| l.starts_with("::"))
            .take(3)
            .map(|l| l[2..l.find(' ').unwrap()].to_owned())
            .collect(),
        other => panic!("no reader for format {other}"),
    }
}

/// The contract table's rows: the format, then its cells keyed by the severity heading.
fn contract_rows() -> Vec<(String, HashMap<String, String>)> {
    let doc = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/contract/lint-report.md"
    ))
    .unwrap();
    let section = doc
        .split("## Finding severity in other formats")
        .nth(1)
        .expect("the contract has a finding-severity section")
        .split("\n## ")
        .next()
        .unwrap();
    let cells = |l: &str| -> Vec<String> {
        l.trim_matches('|')
            .split('|')
            .map(|c| c.trim().trim_matches('`').to_owned())
            .collect()
    };
    let mut rows = section.lines().filter(|l| l.starts_with("| "));
    let headings = cells(rows.next().expect("the table has a heading row"));
    rows.filter(|l| !l.starts_with("| ---"))
        .map(|l| {
            let cells = cells(l);
            let by_severity = headings
                .iter()
                .zip(&cells)
                .filter(|(heading, _)| SEVERITIES.contains(&heading.as_str()))
                .map(|(heading, cell)| (heading.clone(), cell.clone()))
                .collect();
            (cells[0].clone(), by_severity)
        })
        .collect()
}

/// What the contract table says `format` renders for the three severities, in finding order.
fn expected(format: &str) -> Vec<String> {
    let rows = contract_rows();
    let (_, by_severity) = rows
        .iter()
        .find(|(f, _)| f == format)
        .unwrap_or_else(|| panic!("the contract table has no row for {format}"));
    SEVERITIES
        .iter()
        .map(|s| {
            by_severity
                .get(*s)
                .unwrap_or_else(|| panic!("the contract table has no `{s}` heading"))
                .clone()
        })
        .collect()
}

#[rstest]
#[case::json("json", false)]
#[case::text("text", false)]
#[case::text_binary_host("text", true)]
#[case::sarif("sarif", false)]
#[case::rdjsonl("rdjsonl", false)]
#[case::codeclimate("codeclimate", false)]
#[case::junit("junit", false)]
#[case::junit_binary_host("junit", true)]
#[case::checkstyle("checkstyle", false)]
#[case::github("github", false)]
fn format_renders_the_severities_the_contract_table_lists(
    #[case] format: &str,
    #[case] binary: bool,
) {
    assert_eq!(observed(format, binary), expected(format));
}

#[test]
fn the_contract_table_lists_the_eight_formats() {
    let rows = contract_rows();
    let formats: Vec<&str> = rows.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(
        formats,
        [
            "json",
            "text",
            "sarif",
            "rdjsonl",
            "codeclimate",
            "junit",
            "checkstyle",
            "github"
        ]
    );
}
