//! `core:prose-craft.versions` under `--fix`, run from the shipped rule data (slopvac-sc49.36):
//! a plural stays plural, and `older or newer than X`, a comparison, is not rewritten as a
//! range. Each row is one document: the exact text the fix writes, and the matched texts.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common::{engine, matched, read_json, root};
use slopvac_engine::{Engine, Input, fix_document};

/// The shipped `versions` rule, whole, in a one-rule engine.
fn versions() -> Engine {
    let doc =
        read_json(&root().join("crates/slopvac-plugin-loader/core/categories/prose-craft.json"));
    let rule = doc["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "versions")
        .expect("prose-craft.json has the versions rule")
        .clone();
    engine(&[rule])
}

/// `(input, fixed text, matched texts)`. A row with no match is left as written.
const ROWS: &[(&str, &str, &[&str])] = &[
    // Changed: a plural stays plural, a singular stays singular.
    (
        "Older versions may use the flag.",
        "Earlier versions may use the flag.",
        &["Older versions"],
    ),
    (
        "The newer versions of the toolchain appear in the list.",
        "The later versions of the toolchain appear in the list.",
        &["newer versions"],
    ),
    (
        "Newer versions drop the flag.",
        "Later versions drop the flag.",
        &["Newer versions"],
    ),
    (
        "Support for older versions ends.",
        "Support for earlier versions ends.",
        &["older versions"],
    ),
    (
        "Use a newer version of the loader.",
        "Use a later version of the loader.",
        &["newer version"],
    ),
    (
        "An older version fails.",
        "An earlier version fails.",
        &["older version"],
    ),
    (
        "Older version 2 fails.",
        "Earlier version 2 fails.",
        &["Older version"],
    ),
    (
        "Install older Versions first.",
        "Install earlier versions first.",
        &["older Versions"],
    ),
    // Changed: the owner-approved ranges (rule 188).
    (
        "Node 18 or newer is required.",
        "Node 18 and later is required.",
        &["or newer"],
    ),
    (
        "Python 3.2 and newer works.",
        "Python 3.2 and later works.",
        &["and newer"],
    ),
    (
        "Use version 1.4 or older.",
        "Use version 1.4 and earlier.",
        &["or older"],
    ),
    (
        "Go 1.21 and older lack it.",
        "Go 1.21 and earlier lack it.",
        &["and older"],
    ),
    (
        "It runs on 2.0 or newer and on newer versions of Linux.",
        "It runs on 2.0 and later and on later versions of Linux.",
        &["or newer", "newer versions"],
    ),
    // Unchanged: a comparison, then shapes the rule leaves alone.
    (
        "This works whether older or newer than go1.22.",
        "This works whether older or newer than go1.22.",
        &[],
    ),
    (
        "Is it newer or older than 1.4?",
        "Is it newer or older than 1.4?",
        &[],
    ),
    (
        "Builds newer or older\nthan 1.0 differ.",
        "Builds newer or older\nthan 1.0 differ.",
        &[],
    ),
    (
        "Files older and newer than the cut-off stay.",
        "Files older and newer than the cut-off stay.",
        &[],
    ),
    (
        "Python 3.2 and higher works.",
        "Python 3.2 and higher works.",
        &[],
    ),
    ("Use the newer linker.", "Use the newer linker.", &[]),
    (
        "Version 2 or lower is fine.",
        "Version 2 or lower is fine.",
        &[],
    ),
    ("The newer one is faster.", "The newer one is faster.", &[]),
    ("An older release fails.", "An older release fails.", &[]),
    (
        "The newer-versions flag stays.",
        "The newer-versions flag stays.",
        &[],
    ),
    (
        "A renewer version is a person.",
        "A renewer version is a person.",
        &[],
    ),
    (
        "OLDER VERSIONS may use the flag.",
        "OLDER VERSIONS may use the flag.",
        &[],
    ),
    (
        "Versioned files are newer.",
        "Versioned files are newer.",
        &[],
    ),
];

#[test]
fn versions_fix_keeps_plurals_and_leaves_comparisons_alone() {
    let engine = versions();
    let changed = ROWS
        .iter()
        .filter(|(input, fixed, _)| input != fixed)
        .count();
    assert!(
        ROWS.len() >= 24 && changed * 2 == ROWS.len(),
        "half the rows change"
    );
    let mut problems = Vec::new();
    for (text, want, want_matched) in ROWS {
        let input = Input::markdown("a.md", text);
        let doc = engine.lint(&input).unwrap();
        let got_matched = matched(&doc);
        if got_matched != *want_matched {
            problems.push(format!(
                "{text:?}: matched {got_matched:?}, want {want_matched:?}"
            ));
        }
        let report = fix_document(&engine, &input, &doc, None).unwrap();
        if report.text != *want {
            problems.push(format!("{text:?}: fixed {:?}, want {want:?}", report.text));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
