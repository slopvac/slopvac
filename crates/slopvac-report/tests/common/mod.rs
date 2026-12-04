//! A shared binary-host report for the conformance and snapshot tests.
#![allow(
    dead_code,
    clippy::unwrap_used,
    reason = "test code: each test binary uses part of it, and a panic is a failed test"
)]

use serde_json::{Value, json};
use slopvac_model::Report;

const MANIFEST: &str = env!("CARGO_MANIFEST_DIR");

/// The container path of the binary-host fixture.
pub(crate) const CONTAINER: &str = "decks/q!1 %.docx";
/// The container path in the text form: `%` is `%25` and `!` is `%21`.
pub(crate) const CONTAINER_FORM: &str = "decks/q%211 %25.docx";
/// The locator of segment `s1`.
pub(crate) const S1: &str = "word/document.xml#w:p[@w14:paraId=1A2B3C4D]";
/// The locator of segment `s2`.
pub(crate) const S2: &str = "word/comments.xml#w:comment[@w:id=7]!x%25";
/// The locator of segment `s2` in the text form.
pub(crate) const S2_FORM: &str = "word/comments.xml#w:comment[@w:id=7]%21x%2525";

fn read(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// Set the run summary's counts to the sums over `report["documents"]`, so the summary agrees
/// with the rows a renderer prints. The score, the categories and the gate verdict keep the
/// fixture's values.
fn recount(report: &mut Value) {
    let sum = |key: &str| -> u64 {
        report["documents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d[key].as_u64().unwrap())
            .sum()
    };
    let documents = report["documents"].as_array().unwrap().len();
    let words = sum("words");
    let findings = sum("total_findings");
    let (errors, warnings, suggestions) = (sum("errors"), sum("warnings"), sum("suggestions"));
    let ratio = |n: u64| f64::from(u32::try_from(n).unwrap());
    let per_100 = ratio(findings) * 100.0 / ratio(words);
    let summary = &mut report["summary"];
    summary["documents"] = json!(documents);
    summary["words"] = json!(words);
    summary["findings"] = json!(findings);
    summary["errors"] = json!(errors);
    summary["warnings"] = json!(warnings);
    summary["suggestions"] = json!(suggestions);
    summary["per_100_words"] = json!((per_100 * 1000.0).round() / 1000.0);
}

/// The multi-document conformance report with the binary-host document after its plain
/// documents, and the fixture's root `extract-unsupported` notice after its root notice.
pub(crate) fn binary_host_report() -> Report {
    let mut base = read(&format!(
        "{MANIFEST}/../../schemas/v3/conformance/lint-report/valid/multi-document.json"
    ));
    let fixture = read(&format!("{MANIFEST}/tests/fixtures/binary-host.json"));
    let mut doc = base["documents"][1].clone();
    for (key, value) in fixture["document"].as_object().unwrap() {
        doc[key] = value.clone();
    }
    doc["gate"] = json!({"passed": true, "reasons": []});
    base["documents"].as_array_mut().unwrap().push(doc);
    recount(&mut base);
    base["notices"]
        .as_array_mut()
        .unwrap()
        .extend(fixture["notices"].as_array().unwrap().iter().cloned());
    serde_json::from_value(base).unwrap()
}
