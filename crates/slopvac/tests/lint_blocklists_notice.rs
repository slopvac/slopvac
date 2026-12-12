//! `config-blocklists-unused`: `terms.blocklists` is set and no rule that reads it is on.
//!
//! The blocklist is read only by the vocabulary rules and `ste-verbs.verb-form-not-listed`,
//! and each ships off (`docs/contract/policies.md`, section 3.5). A config can turn one on
//! through the `rules` table or through the `ste` style.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

const CODE: &str = "config-blocklists-unused";
const BLOCKLIST: &str =
    "schema_version = 3\n[[entries]]\nword = \"deploy\"\npos = \"noun\"\nreason = \"r\"\n";

/// A config with the `terms.blocklists` table and then `extra`.
fn config(blocklists: bool, head: &str, extra: &str) -> String {
    let terms = if blocklists {
        "[terms]\nblocklists = [\"block.toml\"]\n\n"
    } else {
        ""
    };
    format!("schema_version = 3\n{head}\n{terms}{extra}")
}

/// The notices that `slopvac lint` reports for a project with `config`.
fn notices(config: &str) -> Vec<Value> {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("config");
    fs::write(dir.path().join("block.toml"), BLOCKLIST).expect("blocklist");
    fs::write(
        dir.path().join("doc.md"),
        "# Notes\n\nThe parser is stable.\n",
    )
    .expect("doc");
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args(["lint", "--format", "json", "doc.md"])
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("a JSON report ({e}): {out:?}"));
    report["notices"]
        .as_array()
        .map(|all| all.iter().filter(|n| n["code"] == CODE).cloned().collect())
        .unwrap_or_default()
}

#[test]
fn a_blocklist_with_every_rule_off_gives_one_info_notice() {
    let found = notices(&config(true, "", ""));
    assert_eq!(found.len(), 1, "{found:?}");
    let notice = &found[0];
    assert_eq!(notice["level"], "info", "{notice}");
    assert_eq!(notice["path"], "slopvac.toml", "{notice}");
    let message = notice["message"].as_str().expect("message");
    assert!(message.contains("terms.blocklists"), "{message}");
    assert!(
        message.contains("ste-verbs.verb-form-not-listed"),
        "{message}"
    );
}

#[rstest]
#[case::rules_table(
    "",
    "[rules]\n\"core:ste-words.word-outside-controlled-vocabulary\" = \"warning\"\n"
)]
#[case::ste_style("styles = [\"ste\"]\n", "")]
fn a_blocklist_with_a_rule_on_gives_no_notice(#[case] head: &str, #[case] extra: &str) {
    assert_eq!(notices(&config(true, head, extra)), Vec::<Value>::new());
}

#[test]
fn no_blocklist_gives_no_notice() {
    assert_eq!(notices(&config(false, "", "")), Vec::<Value>::new());
}

#[test]
fn an_override_that_turns_a_rule_on_does_not_hide_the_notice() {
    // `/**` matches every path, the empty one included. The notice reads the base settings
    // only, so a rule that only a scoped block enables still leaves the blocklist unused.
    let extra = "[[overrides]]\nfiles = [\"/**\"]\n\n[overrides.rules]\n\"core:ste-words.word-outside-controlled-vocabulary\" = \"warning\"\n";
    assert_eq!(notices(&config(true, "", extra)).len(), 1);
}
