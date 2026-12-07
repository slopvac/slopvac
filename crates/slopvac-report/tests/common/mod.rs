//! A shared binary-host report and output helpers for the conformance, snapshot and layout
//! tests.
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

/// A stand-in score for a category from its counts, on the fixture's scale.
fn category_score(errors: u64, warnings: u64, suggestions: u64) -> f64 {
    let penalty = errors * 10 + warnings * 4 + suggestions * 2;
    100.0 - f64::from(u32::try_from(penalty).unwrap())
}

/// The densities of a count over `words`, rounded to three places.
fn density(count: u64, words: u64) -> f64 {
    let ratio = |n: u64| f64::from(u32::try_from(n).unwrap());
    (ratio(count) * 100.0 / ratio(words) * 1000.0).round() / 1000.0
}

/// The category counts of `findings`, by category name, as `[errors, warnings, suggestions]`.
fn tally(findings: &[Value]) -> std::collections::BTreeMap<String, [u64; 3]> {
    let mut counts = std::collections::BTreeMap::<String, [u64; 3]>::new();
    for f in findings {
        let slot = match f["severity"].as_str().unwrap() {
            "error" => 0,
            "warning" => 1,
            _ => 2,
        };
        counts
            .entry(f["category"].as_str().unwrap().to_owned())
            .or_default()[slot] += 1;
    }
    counts
}

/// The summary of the `findings` of one `signal` over `words`, as the scorer writes it.
/// `signal` is `None` for the prose axis, the findings that carry no AI signal.
fn axis_summary(findings: &[Value], words: u64, signal: Option<&str>) -> Value {
    let selected: Vec<&Value> = findings
        .iter()
        .filter(|f| f["ai_signal"].as_str().unwrap() == signal.unwrap_or("none"))
        .collect();
    let count = |n: usize| u64::try_from(n).unwrap();
    let severity = |name: &str| count(selected.iter().filter(|f| f["severity"] == name).count());
    json!({
        "findings": selected.len(),
        "errors": severity("error"),
        "warnings": severity("warning"),
        "per_100_words": density(count(selected.len()), words),
    })
}

/// Set the strong, weak and prose rollups of `target` from `findings` over `words`.
fn rollup_axes(target: &mut Value, findings: &[Value], words: u64) {
    target["ai_register"] = json!({
        "strong": axis_summary(findings, words, Some("strong")),
        "weak": axis_summary(findings, words, Some("weak")),
    });
    target["prose"] = axis_summary(findings, words, None);
}

/// Set `doc["categories"]` from the findings of `doc`.
fn categorize(doc: &mut Value) {
    let words = doc["words"].as_u64().unwrap();
    let categories: Vec<Value> = tally(doc["findings"].as_array().unwrap())
        .into_iter()
        .map(|(category, [e, w, s])| {
            json!({
                "category": category,
                "findings": e + w + s,
                "errors": e,
                "warnings": w,
                "suggestions": s,
                "per_100_words": density(e + w + s, words),
                "gating_per_100_words": density(e + w, words),
                "budget": null,
                "score": category_score(e, w, s),
                "over_budget": false,
            })
        })
        .collect();
    doc["categories"] = json!(categories);
    let findings = doc["findings"].as_array().unwrap().clone();
    rollup_axes(doc, &findings, words);
}

/// Set the run summary's categories to the rollup of the findings of `report["documents"]`.
fn rollup_categories(report: &mut Value) {
    let findings: Vec<Value> = report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|d| d["findings"].as_array().unwrap().iter().cloned())
        .collect();
    let words = report["summary"]["words"].as_u64().unwrap();
    let old = report["summary"]["categories"].clone();
    let categories: Vec<Value> = tally(&findings)
        .into_iter()
        .map(|(category, [e, w, s])| {
            // A category the added documents do not touch keeps the fixture's score.
            let kept = old.as_array().unwrap().iter().find(|c| {
                c["category"] == category && c["findings"].as_u64() == Some(e + w + s)
            });
            json!({
                "category": category,
                "findings": e + w + s,
                "errors": e,
                "warnings": w,
                "suggestions": s,
                "per_100_words": density(e + w + s, words),
                "score": kept.map_or_else(|| json!(category_score(e, w, s)), |c| c["score"].clone()),
            })
        })
        .collect();
    report["summary"]["categories"] = json!(categories);
}

/// Set the run summary's counts to the sums over `report["documents"]`, so the summary agrees
/// with the rows a renderer prints. The score and the gate verdict keep the fixture's values.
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
    rollup_categories(report);
    let findings: Vec<Value> = report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|d| d["findings"].as_array().unwrap().iter().cloned())
        .collect();
    rollup_axes(&mut report["summary"], &findings, words);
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
    categorize(&mut doc);
    base["documents"].as_array_mut().unwrap().push(doc);
    recount(&mut base);
    base["notices"]
        .as_array_mut()
        .unwrap()
        .extend(fixture["notices"].as_array().unwrap().iter().cloned());
    serde_json::from_value(base).unwrap()
}

/// `text` without its SGR sequences (`ESC [ digits and ; m`), or `None` when an `ESC` starts
/// anything else.
pub(crate) fn without_sgr(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        if chars.next() != Some('[') {
            return None;
        }
        loop {
            match chars.next() {
                Some('m') => break,
                Some(d) if d.is_ascii_digit() || d == ';' => {}
                _ => return None,
            }
        }
    }
    Some(out)
}

/// The columns `line` takes on a terminal, without its SGR sequences.
pub(crate) fn display_width(line: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(without_sgr(line).unwrap().as_str())
}
