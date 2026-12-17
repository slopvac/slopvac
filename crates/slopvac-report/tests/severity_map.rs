//! The finding-severity table in `docs/contract/lint-report.md` against what each format renders.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use serde_json::{Value, json};
use slopvac_model::Report;
use slopvac_report::{Format, render};
use std::collections::HashMap;

const SEVERITIES: [&str; 3] = ["error", "warning", "suggestion"];

/// A one-document report with one finding per severity, on lines 1 to 3.
fn report() -> Report {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/v3");
    let path = format!("{root}/conformance/lint-report/valid/multi-document.json");
    let mut base: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut doc = base["documents"][0].clone();
    doc["path"] = json!("t.txt");
    doc["findings"] = SEVERITIES
        .iter()
        .zip(1..)
        .map(|(severity, line)| {
            json!({
                "rule_id": "core:test.rule", "plugin": "core", "category": "orwell",
                "severity": severity, "message": "msg", "line": line, "column": 1,
                "contexts": ["prose"], "ai_signal": "none", "matched_text": "x",
                "provenance": {"plugin": "core", "version": "3.0.0"},
            })
        })
        .collect();
    doc["unchecked"] = json!([]);
    doc["gate"] = json!({"passed": true, "reasons": []});
    base["documents"] = json!([doc]);
    serde_json::from_value(base).unwrap()
}

fn rendered(format: Format) -> String {
    let sources = HashMap::from([("t.txt".to_owned(), "x\nx\nx\n".to_owned())]);
    render(format, &report(), &sources).unwrap()
}

fn lines_starting(out: &str, prefix: &str) -> Vec<String> {
    out.lines()
        .filter(|l| l.starts_with(prefix))
        .take(3)
        .map(str::to_owned)
        .collect()
}

fn field(line: &str, index: usize) -> String {
    line.split_whitespace().nth(index).unwrap().to_owned()
}

fn json_strings(values: &[Value], key: &str) -> Vec<String> {
    values
        .iter()
        .map(|v| v[key].as_str().unwrap().to_owned())
        .collect()
}

/// The three values the format's output carries for the three findings, in order.
fn observed(format: &str) -> Vec<String> {
    match format {
        "json" => {
            let v: Value = serde_json::from_str(&rendered(Format::Json)).unwrap();
            json_strings(
                v["documents"][0]["findings"].as_array().unwrap(),
                "severity",
            )
        }
        "text" => lines_starting(&rendered(Format::Text), "t.txt:")
            .iter()
            .map(|l| field(l, 1))
            .collect(),
        "sarif" => {
            let v: Value = serde_json::from_str(&rendered(Format::Sarif)).unwrap();
            json_strings(v["runs"][0]["results"].as_array().unwrap(), "level")
        }
        "rdjsonl" => rendered(Format::Rdjsonl)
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
            let v: Value = serde_json::from_str(&rendered(Format::CodeClimate)).unwrap();
            json_strings(&v.as_array().unwrap()[..3], "severity")
        }
        "junit" => {
            let xml = rendered(Format::Junit);
            let doc = roxmltree::Document::parse(&xml).unwrap();
            doc.descendants()
                .filter(|n| n.has_tag_name("system-out"))
                .take(3)
                .map(|n| field(n.text().unwrap(), 1))
                .collect()
        }
        "checkstyle" => {
            let xml = rendered(Format::Checkstyle);
            let doc = roxmltree::Document::parse(&xml).unwrap();
            doc.descendants()
                .filter(|n| n.has_tag_name("error"))
                .take(3)
                .map(|n| n.attribute("severity").unwrap().to_owned())
                .collect()
        }
        "github" => lines_starting(&rendered(Format::Github), "::")
            .iter()
            .map(|l| l[2..l.find(' ').unwrap()].to_owned())
            .collect(),
        _ => Vec::new(),
    }
}

/// The contract table's rows: the format, then the cells for error, warning and suggestion.
fn contract_rows() -> Vec<(String, Vec<String>)> {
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
    section
        .lines()
        .filter(|l| l.starts_with("| ") && !l.starts_with("| Format") && !l.starts_with("| ---"))
        .map(|l| {
            let cells: Vec<String> = l
                .trim_matches('|')
                .split('|')
                .map(|c| c.trim().trim_matches('`').to_owned())
                .collect();
            (cells[0].clone(), cells[1..4].to_vec())
        })
        .collect()
}

#[test]
fn every_format_renders_the_severities_the_contract_table_lists() {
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
    for (format, expected) in rows {
        assert_eq!(observed(&format), expected, "format {format}");
    }
}
