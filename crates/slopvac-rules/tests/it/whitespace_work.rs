//! The work of each core pattern rule on a run of white space grows linearly with its length,
//! so a large document of white space finishes under the match limit instead of failing the
//! run (bead slopvac-8l4.23.177.133). The work is counted with a match limit, not a clock.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::path::PathBuf;

use slopvac_text::Pattern;

/// The `(id, pattern, ignore_case)` of every `pattern` rule of the core categories that reads
/// the raw text, the one scope that reads a document of white space.
fn core_patterns() -> Vec<(String, String, bool)> {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../slopvac-plugin-loader/core/categories");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("read the core categories") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("read a category file");
        let category: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        for rule in category["rules"].as_array().expect("rules") {
            let found = &rule["match"];
            if found["kind"] != "pattern" || rule["scope"] != "raw" {
                continue;
            }
            out.push((
                rule["id"].as_str().expect("id").to_owned(),
                found["pattern"].as_str().expect("pattern").to_owned(),
                found["ignore_case"].as_bool().unwrap_or(false),
            ));
        }
    }
    assert!(!out.is_empty(), "the core files have pattern rules");
    out
}

#[test]
fn a_run_of_white_space_takes_linear_work() {
    const LEN: usize = 20_000;
    // One step per byte: a pattern that takes several over the run, as a backtracking
    // quantifier does, reaches the run's limit on a run of a few megabytes.
    let limit = u32::try_from(LEN).expect("fits");
    let texts = [" ".repeat(LEN), "\t".repeat(LEN)];
    let mut failed = Vec::new();
    for (id, source, caseless) in core_patterns() {
        let pattern = Pattern::with_match_limit(&source, caseless, limit).expect("compiles");
        if texts.iter().any(|text| pattern.find_all(text).is_err()) {
            failed.push(id);
        }
    }
    assert_eq!(failed, Vec::<String>::new());
}
