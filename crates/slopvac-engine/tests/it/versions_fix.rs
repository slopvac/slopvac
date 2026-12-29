//! `core:prose-craft.versions` under `--fix`, run from the shipped rule data (slopvac-sc49.36):
//! a plural stays plural, and `older or newer than X`, a comparison, is not rewritten as a
//! range. `or newer` and `or older` report and are never rewritten: a noun after them can make
//! `newer` an adjective (`Node 18 or newer supported builds`), and the pattern cannot tell.
//! Each case is one document: the exact text the fix writes, and the matched texts.

use crate::common::{engine, matched, read_json, root};
use rstest::rstest;
use serde_json::Value;
use slopvac_engine::{Engine, Input, fix_document};

/// The shipped `versions` rule, whole, as JSON.
#[expect(
    clippy::expect_used,
    reason = "test helper: a missing rule is a failed test"
)]
fn versions_rule() -> Value {
    let doc =
        read_json(&root().join("crates/slopvac-plugin-loader/core/categories/prose-craft.json"));
    doc["rules"]
        .as_array()
        .expect("prose-craft.json lists rules")
        .iter()
        .find(|r| r["id"] == "versions")
        .expect("prose-craft.json has the versions rule")
        .clone()
}

/// The shipped `versions` rule in a one-rule engine.
fn versions() -> Engine {
    engine(&[versions_rule()])
}

/// Lints `text` as Markdown, then fixes it: the fixed text and the matched texts.
#[expect(
    clippy::unwrap_used,
    reason = "test helper: an engine error is a failed test"
)]
fn fix(engine: &Engine, text: &str) -> (String, Vec<String>) {
    let input = Input::markdown("a.md", text);
    let doc = engine.lint(&input).unwrap();
    let found = matched(&doc).into_iter().map(str::to_owned).collect();
    let report = fix_document(engine, &input, &doc, None).unwrap();
    (report.text, found)
}

#[rstest]
// A plural stays plural, a singular stays singular.
#[case::older_versions("Older versions may use the flag.", "Earlier versions may use the flag.", &["Older versions"])]
#[case::the_newer_versions(
    "The newer versions of the toolchain appear in the list.",
    "The later versions of the toolchain appear in the list.",
    &["newer versions"]
)]
#[case::newer_versions("Newer versions drop the flag.", "Later versions drop the flag.", &["Newer versions"])]
#[case::lower_older_versions("Support for older versions ends.", "Support for earlier versions ends.", &["older versions"])]
#[case::loader_plural(
    "Use newer versions of the loader.",
    "Use later versions of the loader.",
    &["newer versions"]
)]
#[case::loader_singular("Use a newer version of the loader.", "Use a later version of the loader.", &["newer version"])]
#[case::older_version("An older version fails.", "An earlier version fails.", &["older version"])]
#[case::older_version_number("Older version 2 fails.", "Earlier version 2 fails.", &["Older version"])]
#[case::mixed_case("Install older Versions first.", "Install earlier versions first.", &["older Versions"])]
// The `and` ranges are still written (rule 188).
#[case::and_newer("Python 3.2 and newer works.", "Python 3.2 and later works.", &["and newer"])]
#[case::and_older("Go 1.21 and older lack it.", "Go 1.21 and earlier lack it.", &["and older"])]
// `or newer` and `or older` after a token with a digit report, and nothing is written.
#[case::or_newer("Node 18 or newer is required.", "Node 18 or newer is required.", &["or newer"])]
#[case::or_older("Use version 1.4 or older.", "Use version 1.4 or older.", &["or older"])]
#[case::windows_8("Windows 8 or newer is required.", "Windows 8 or newer is required.", &["or newer"])]
#[case::power8("POWER8 or older.", "POWER8 or older.", &["or older"])]
#[case::release_2017a("Use 2017a or newer.", "Use 2017a or newer.", &["or newer"])]
#[case::gnu_ld("GNU ld 2.35 or older, fails.", "GNU ld 2.35 or older, fails.", &["or older"])]
#[case::go_toolchain("Build with go1.22 or newer.", "Build with go1.22 or newer.", &["or newer"])]
#[case::shard_older_backups("Delete shard 2 or older backups.", "Delete shard 2 or older backups.", &["or older"])]
#[case::node_newer_builds("Node 18 or newer builds.", "Node 18 or newer builds.", &["or newer"])]
#[case::newer_supported_builds("Use Node 18 or newer supported builds.", "Use Node 18 or newer supported builds.", &["or newer"])]
#[case::phrase_end_semicolon("Node 18 or newer; older fails.", "Node 18 or newer; older fails.", &["or newer"])]
#[case::soft_wrap_then_is("Node 18 or newer\nis fine.", "Node 18 or newer\nis fine.", &["or newer"])]
// No digit in the token before `or`: no finding, so nothing to write.
#[case::same_age_or_newer_in("Keep files of the same age or newer in the cache.", "Keep files of the same age or newer in the cache.", &[])]
#[case::same_age_or_newer_end("Keep files of the same age or newer.", "Keep files of the same age or newer.", &[])]
#[case::the_same_or_newer("Use the same or newer.", "Use the same or newer.", &[])]
#[case::old_or_newer_files("It reads old or newer files.", "It reads old or newer files.", &[])]
#[case::go_or_newer("Use Go or newer.", "Use Go or newer.", &[])]
#[case::go_or_newer_is("Go or newer is required.", "Go or newer is required.", &[])]
#[case::stable_or_newer("It compiles with Rust 1.34.0 (stable) or newer.", "It compiles with Rust 1.34.0 (stable) or newer.", &[])]
#[case::stable_or_older("It compiles with Rust 1.34.0 (stable) or older.", "It compiles with Rust 1.34.0 (stable) or older.", &[])]
#[case::paren_without_version("Use the compiler (stable) or newer.", "Use the compiler (stable) or newer.", &[])]
#[case::same_age_paren("Keep files of the same age (to the day) or newer.", "Keep files of the same age (to the day) or newer.", &[])]
#[case::same_age_paren_older("Keep files of the same age (to the day) or older.", "Keep files of the same age (to the day) or older.", &[])]
#[case::specimen_minimum_or_older("Select a specimen aged 2 (minimum) or older.", "Select a specimen aged 2 (minimum) or older.", &[])]
#[case::sonoma("It needs macOS Sonoma or newer.", "It needs macOS Sonoma or newer.", &[])]
#[case::sonoma_older("It needs macOS Sonoma or older.", "It needs macOS Sonoma or older.", &[])]
#[case::capital_same_ends("Same or newer.", "Same or newer.", &[])]
#[case::name_then_noun("Go or newer files stay.", "Go or newer files stay.", &[])]
// Known recall gap: the version guard is a fixed-length lookbehind, so it takes one space
// between the version and `or`, and two spaces read as no range.
#[case::two_spaces_before_or("Node 18  or newer is fine.", "Node 18  or newer is fine.", &[])]
#[case::range_and_plural(
    "It runs on 2.0 or newer and on newer versions of Linux.",
    "It runs on 2.0 or newer and on later versions of Linux.",
    &["or newer", "newer versions"]
)]
// A comparison is left as written.
#[case::older_or_newer_than("This works whether older or newer than go1.22.", "This works whether older or newer than go1.22.", &[])]
#[case::digit_or_newer_than("Is 1.5 or newer than 1.4?", "Is 1.5 or newer than 1.4?", &[])]
#[case::newer_or_older_than("Is it newer or older than 1.4?", "Is it newer or older than 1.4?", &[])]
#[case::than_on_next_line("Builds newer or older\nthan 1.0 differ.", "Builds newer or older\nthan 1.0 differ.", &[])]
#[case::sixteen_spaces_before_than(
    "Is 1.5 or newer                than 1.4?",
    "Is 1.5 or newer                than 1.4?",
    &[]
)]
#[case::and_newer_than("Files older and newer than the cut-off stay.", "Files older and newer than the cut-off stay.", &[])]
// Shapes the rule leaves alone.
#[case::and_higher("Python 3.2 and higher works.", "Python 3.2 and higher works.", &[])]
#[case::newer_linker("Use the newer linker.", "Use the newer linker.", &[])]
#[case::or_lower("Version 2 or lower is fine.", "Version 2 or lower is fine.", &[])]
#[case::newer_one("The newer one is faster.", "The newer one is faster.", &[])]
#[case::older_release("An older release fails.", "An older release fails.", &[])]
#[case::hyphenated("The newer-versions flag stays.", "The newer-versions flag stays.", &[])]
#[case::inside_a_word("A renewer version is a person.", "A renewer version is a person.", &[])]
#[case::all_caps("OLDER VERSIONS may use the flag.", "OLDER VERSIONS may use the flag.", &[])]
#[case::versioned("Versioned files are newer.", "Versioned files are newer.", &[])]
fn versions_fix_writes(#[case] text: &str, #[case] want: &str, #[case] want_matched: &[&str]) {
    let (fixed, found) = fix(&versions(), text);
    assert_eq!(
        (fixed.as_str(), found),
        (want, want_matched.iter().map(|s| (*s).to_owned()).collect())
    );
}

/// Known limit: the comparison lookahead allows at most 16 whitespace characters before
/// `than`, so 17 spaces leave `or newer` reported as a range. Nothing is written.
#[test]
fn versions_fix_known_limit_seventeen_spaces_before_than() {
    let text = "Is 1.5 or newer                 than 1.4?";
    let (fixed, found) = fix(&versions(), text);
    assert_eq!((fixed.as_str(), found), (text, vec!["or newer".to_owned()]));
}

/// `slopvac explain` prints each stored example verbatim: every one fixes to its `good` text.
#[test]
fn versions_fix_writes_every_stored_example() {
    let rule = versions_rule();
    let examples = rule["examples"].as_array().cloned().unwrap_or_default();
    assert!(!examples.is_empty(), "the versions rule stores examples");
    let engine = versions();
    let pairs = |e: &Value| {
        (
            e["bad"].as_str().map(str::to_owned),
            e["good"].as_str().map(str::to_owned),
        )
    };
    let want: Vec<_> = examples.iter().map(pairs).collect();
    let got: Vec<_> = examples
        .iter()
        .map(|e| {
            let bad = e["bad"].as_str().map(str::to_owned);
            let fixed = bad.as_deref().map(|b| fix(&engine, b).0);
            (bad, fixed)
        })
        .collect();
    assert_eq!(got, want);
}
