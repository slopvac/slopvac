//! The score and gate of a `lint` run when `--disable` or `--category` turns a category off.
//! Such a category weighs 0, so it counts for nothing in the score, as in 2.x
//! (`docs/contract/config.md`, section 4, and `docs/contract/profiles.md`, M7). A rule that
//! `--category` selects keeps its category's weight.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::path::Path;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// `prose-craft` scores 0 under a budget of 0.01 and weighs as much as `orwell`. The budget
/// of the whole document is high, so the weighted category score decides the document score.
/// The file ends in the `orwell` table.
const WEIGHTED: &str = "schema_version = 3\n\n[thresholds]\nmax_total_per_100_words = 1000\n\n[categories.prose-craft]\nweight = 50.0\nmax_per_100_words = 0.01\n\n[categories.orwell]\nweight = 50.0\n";

/// 70 words, enough to score by density. Line 3 has findings in `orwell`
/// (`compound-preposition`), `prose-craft` and `ste-words`. The other lines are clean.
const DOC: &str = "# Retries\n\nThe client utilizes exponential backoff prior to the third retry.\n\nThe client sends one request to the server. The server reads the request and returns a result. The client then sends the next request. When a request fails, the client waits for ten seconds and sends it again. After three failures, the client writes the error to the log and stops. This keeps the load on the server low.\n";

/// A gate that fails on one warning.
/// No warning passes the gate. `ste-words` ships off, so the config turns it on.
const ZERO_WARNINGS: &str = "schema_version = 3\n\n[thresholds]\nmax_warnings = 0\n\n\
[categories.ste-words]\nseverity = \"warning\"\n";

/// One `ste-words.approved-word-substitution` warning ("Ensure") and no other finding of the
/// categories that the gate test selects.
const ENSURE_DOC: &str =
    "# Restart\n\nEnsure that the migration completed before you restart the worker.\n";

const SELECTED_RULE: &str = "core:ste-words.approved-word-substitution";

/// A project in a temporary directory: `slopvac.toml`, `doc.md`, and the home, state, data
/// and cache directories of the run.
struct Project {
    dir: tempfile::TempDir,
}

impl Project {
    fn new(config: &str, doc: &str) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(dir.path().join("slopvac.toml"), config).expect("config");
        fs::write(dir.path().join("doc.md"), doc).expect("doc");
        for sub in ["home", "state", "data", "cache"] {
            fs::create_dir(dir.path().join(sub)).expect("run directory");
        }
        Self { dir }
    }

    /// The exit code of `lint --format json <flags> doc.md` and the report of its document.
    fn lint(&self, flags: &[&str]) -> (Option<i32>, Value) {
        let root: &Path = self.dir.path();
        let out = Command::new(cargo_bin!("slopvac"))
            .current_dir(root)
            .env("HOME", root.join("home"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_CACHE_HOME", root.join("cache"))
            .env("SLOPVAC_CACHE_DIR", root.join("cache"))
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("NO_COLOR", "1")
            .env_remove("SLOPVAC_OFFLINE")
            .env_remove("SLOPVAC_LOG")
            .args(["lint", "--format", "json"])
            .args(flags)
            .arg("doc.md")
            .assert()
            .get_output()
            .clone();
        let report: Value = serde_json::from_slice(&out.stdout).expect("json report");
        (out.status.code(), report["documents"][0].clone())
    }
}

fn score(doc: &Value) -> f64 {
    doc["score"].as_f64().expect("a score")
}

/// The report entry of `category`.
fn category<'a>(doc: &'a Value, name: &str) -> &'a Value {
    doc["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .find(|c| c["category"] == name)
        .expect("the category is in the report")
}

fn rule_ids(doc: &Value) -> Vec<&str> {
    doc["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| f["rule_id"].as_str().expect("a rule id"))
        .collect()
}

// `--disable orwell` scores as a config that sets `orwell` off, which weighs 0. Turning off
// only the rule that fires keeps the weight, so the clean `orwell` score of 100 raises the
// document score: the first comparison would fail if the flag kept the weight.
#[rstest]
#[case::bare("orwell")]
fn heavy_disabling_a_category_gives_it_no_share_of_the_score(#[case] name: &str) {
    let (_, flagged) = Project::new(WEIGHTED, DOC).lint(&["--disable", name]);
    let off_in_config = format!("{WEIGHTED}severity = \"off\"\n");
    let (_, config_off) = Project::new(&off_in_config, DOC).lint(&[]);
    let (_, rule_off) =
        Project::new(WEIGHTED, DOC).lint(&["--disable", "core:orwell.compound-preposition"]);
    assert_eq!(category(&flagged, "orwell")["findings"], 0, "{flagged}");
    assert_eq!(score(&flagged), score(&config_off), "{flagged}");
    assert!(
        score(&flagged) < score(&rule_off),
        "{} < {}",
        score(&flagged),
        score(&rule_off)
    );
}

// The cases of `heavy_disabling_a_category_gives_it_no_share_of_the_score` that run in the nightly tier.
#[rstest]
#[case::qualified("core:orwell")]
fn nightly_disabling_a_category_gives_it_no_share_of_the_score(#[case] name: &str) {
    heavy_disabling_a_category_gives_it_no_share_of_the_score(name);
}

// With `--category orwell --category prose-craft`, every other category is off and has no
// finding, so it scores 100 with a positive weight in the rule data. It weighs 0, so the
// score is the mean of the two selected categories, which weigh the same.
#[test]
fn selecting_categories_leaves_every_other_category_out_of_the_score() {
    let (_, doc) =
        Project::new(WEIGHTED, DOC).lint(&["--category", "orwell", "--category", "prose-craft"]);
    let unselected = category(&doc, "ste-words");
    assert_eq!(
        (&unselected["findings"], &unselected["score"]),
        (&Value::from(0), &Value::from(100.0)),
        "{doc}"
    );
    let orwell = category(&doc, "orwell")["score"].as_f64().expect("a score");
    let prose_craft = category(&doc, "prose-craft")["score"]
        .as_f64()
        .expect("a score");
    assert!(orwell < 100.0, "{doc}");
    // The report rounds each score to one decimal place.
    let mean = f64::midpoint(orwell, prose_craft);
    assert!(
        (score(&doc) - mean).abs() <= 0.1,
        "{} vs {mean}",
        score(&doc)
    );
}

// The spelling rule set, which the run adds after the core rules, carries its own `spelling`
// category, so `ste-words` has one copy. A rule that `--category` selects there keeps
// `ste-words` weighted, so its warning still counts against the gate when another selected
// category weighs more than 0.
#[rstest]
#[case::alone(&["--category", SELECTED_RULE])]
#[case::before_a_category(&["--category", SELECTED_RULE, "--category", "orwell"])]
#[case::after_a_category(&["--category", "orwell", "--category", SELECTED_RULE])]
fn a_rule_selected_in_a_category_that_two_rule_sets_carry_fails_the_gate(#[case] flags: &[&str]) {
    let (code, doc) = Project::new(ZERO_WARNINGS, ENSURE_DOC).lint(flags);
    assert_eq!(rule_ids(&doc), [SELECTED_RULE], "{doc}");
    assert_eq!(doc["gate"]["passed"], false, "{doc}");
    assert_eq!(code, Some(1), "{doc}");
}

// A `rules` entry turns off each rule of `diagram`, and no entry names the category, so no rule
// of it is on. It weighs 0, as an off category does, and must not lift the document score
// through the denominator (slopvac-gjb9, maintainer ruling). A zero weight in the config is the
// reference score. The weighted config makes the category average, not the density of the
// document, the score.
#[test]
fn a_category_with_no_rule_on_weighs_nothing_in_the_score() {
    let rules_off = [
        "label-run-on",
        "label-title-plus-gloss",
        "meta-reference",
        "note-long",
        "note-needed",
        "over-explained",
        "prose-restates",
        "prose-restates-labels",
    ]
    .iter()
    .map(|rule| format!("\"core:diagram.{rule}\" = \"off\"\n"))
    .collect::<Vec<_>>()
    .concat();
    let config = format!("{WEIGHTED}\n[rules]\n{rules_off}");
    let inactive = Project::new(&config, DOC).lint(&[]).1;
    let zero = Project::new(
        &format!("{config}\n[categories.diagram]\nweight = 0.0\n"),
        DOC,
    )
    .lint(&[])
    .1;
    assert!(score(&inactive) < 100.0, "{inactive}");
    assert!(
        (score(&inactive) - score(&zero)).abs() < 1e-9,
        "{} vs {}",
        score(&inactive),
        score(&zero)
    );
}
