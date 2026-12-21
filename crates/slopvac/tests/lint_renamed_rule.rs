//! The old spelling rule id `core:ste-words.spelling` still works where a rule id is read.
//!
//! 3.0 renamed it to `core:spelling.locale-variant`. A config key, a front-matter
//! `rules` entry, an `slopvac-allow` directive, `--disable`, `--category` and `explain`
//! take the old id, qualified or bare, as the new one. The config key, the front matter and the
//! allow directive report the info notice `config-renamed-rule`; `explain` writes it to stderr.
//! Reports show the new id (`docs/contract/config.md`, section 1.3.1).
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::Path;

use rstest::rstest;
use serde_json::{Value, json};
use snapbox::cmd::{Command, cargo_bin};

const OLD: &str = "core:ste-words.spelling";
const OLD_BARE: &str = "ste-words.spelling";
const NEW: &str = "core:spelling.locale-variant";

/// The en-US default flags one British spelling on line 3 and another on line 5.
const BODY: &str =
    "# Notes\n\nThe behaviour of the parser is stable.\n\nThe colour of the logo is blue.\n";

fn slopvac(dir: &Path) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
}

fn project(config: &str, doc: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("write config");
    fs::write(dir.path().join("a.md"), doc).expect("write document");
    dir
}

fn lint(dir: &Path, extra: &[&str]) -> Value {
    let out = slopvac(dir)
        .args(["lint", "--format", "json"])
        .args(extra)
        .arg("a.md")
        .output()
        .expect("run");
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("a JSON report ({e}): {out:?}"))
}

/// The rule ids of the findings of the one document.
fn rule_ids(report: &Value) -> Vec<&str> {
    report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter_map(|f| f["rule_id"].as_str())
        .collect()
}

/// Every notice of `code`, on the run or on the document.
fn notices<'a>(report: &'a Value, code: &str) -> Vec<&'a Value> {
    let run = report["notices"].as_array().into_iter().flatten();
    let document = report["documents"][0]["unchecked"]
        .as_array()
        .into_iter()
        .flatten();
    run.chain(document).filter(|n| n["code"] == code).collect()
}

/// A config that turns the spelling category on, so a later `off` has something to turn off.
const SPELLING_ON: &str = "schema_version = 3\n\n[categories]\n\"core:spelling\" = \"warning\"\n";

fn config_with_rule(key: &str, level: &str) -> String {
    format!("schema_version = 3\n\n[rules]\n\"{key}\" = \"{level}\"\n")
}

#[rstest]
#[case::qualified(OLD)]
#[case::bare(OLD_BARE)]
fn a_config_key_with_the_old_id_turns_the_rule_off_and_reports_the_rename(#[case] key: &str) {
    let on = project(SPELLING_ON, BODY);
    assert_eq!(
        rule_ids(&lint(on.path(), &[])),
        [NEW, NEW],
        "spelling is on"
    );
    let config = format!("{SPELLING_ON}\n[rules]\n\"{key}\" = \"off\"\n");
    let dir = project(&config, BODY);
    let report = lint(dir.path(), &[]);
    assert!(rule_ids(&report).is_empty(), "{report}");
    assert!(
        notices(&report, "config-unknown-rule").is_empty(),
        "{report}"
    );
    let found = notices(&report, "config-renamed-rule");
    assert_eq!(found.len(), 1, "{report}");
    assert_eq!(found[0]["level"], "info");
    assert_eq!(found[0]["path"], "slopvac.toml");
    assert_eq!(
        found[0]["data"],
        json!({"rule": key, "renamed_to": NEW, "line": 7, "column": 1})
    );
}

/// The spelling rule ships off, so the off entry above silenced nothing by itself: a `rules`
/// entry is what turns the rule on.
#[test]
fn the_spelling_rule_ships_off_and_a_rules_entry_turns_it_on() {
    let off = project("schema_version = 3\n", BODY);
    let report = lint(off.path(), &[]);
    assert_eq!(rule_ids(&report), Vec::<&str>::new(), "{report}");
    let on = project(&config_with_rule(NEW, "warning"), BODY);
    assert_eq!(rule_ids(&lint(on.path(), &[])), [NEW, NEW]);
}

#[test]
fn a_finding_carries_the_new_id_when_the_config_names_the_old_one() {
    let dir = project(&config_with_rule(OLD, "error"), BODY);
    let report = lint(dir.path(), &[]);
    assert_eq!(rule_ids(&report), [NEW, NEW], "{report}");
    assert_eq!(report["documents"][0]["findings"][0]["severity"], "error");
    for finding in report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
    {
        assert_eq!(finding["rule_id"], NEW);
    }
}

#[rstest]
#[case::new_qualified(NEW)]
#[case::new_bare("spelling.locale-variant")]
fn when_both_ids_are_set_the_new_one_wins_and_the_notice_says_so(#[case] new: &str) {
    let config =
        format!("schema_version = 3\n\n[rules]\n\"{OLD}\" = \"off\"\n\"{new}\" = \"error\"\n");
    let dir = project(&config, BODY);
    let report = lint(dir.path(), &[]);
    assert_eq!(rule_ids(&report), [NEW, NEW], "{report}");
    assert_eq!(report["documents"][0]["findings"][0]["severity"], "error");
    let found = notices(&report, "config-renamed-rule");
    assert_eq!(found.len(), 1, "{report}");
    let message = found[0]["message"].as_str().expect("message");
    assert!(
        message.ends_with(&format!(
            "the entry was not applied because \"{new}\" is also set"
        )),
        "{message}"
    );
    assert_eq!(found[0]["data"]["rule"], OLD);
}

/// The qualified old id beats the bare one when the new id is absent, and the loser says so.
#[test]
fn the_qualified_old_id_beats_the_bare_one_and_the_loser_is_not_applied() {
    let config =
        format!("schema_version = 3\n\n[rules]\n\"{OLD_BARE}\" = \"off\"\n\"{OLD}\" = \"error\"\n");
    let dir = project(&config, BODY);
    let report = lint(dir.path(), &[]);
    assert_eq!(rule_ids(&report), [NEW, NEW], "{report}");
    assert_eq!(report["documents"][0]["findings"][0]["severity"], "error");
    let found = notices(&report, "config-renamed-rule");
    assert_eq!(found.len(), 2, "{report}");
    let loser = found
        .iter()
        .find(|n| n["data"]["rule"] == OLD_BARE)
        .expect("loser");
    assert!(
        loser["message"]
            .as_str()
            .expect("message")
            .ends_with(&format!(
                "the entry was not applied because \"{OLD}\" is also set"
            )),
        "{loser}"
    );
}

/// The effective rows of `--explain-config` hold the winner once and never the loser.
#[rstest]
#[case::old_spellings_only(
    format!("\"{OLD_BARE}\" = \"off\"\n\"{OLD}\" = \"error\"\n"),
    "error"
)]
#[case::old_spellings_and_new_id(
    format!("\"{OLD}\" = \"off\"\n\"{OLD_BARE}\" = \"off\"\n\"{NEW}\" = \"warning\"\n"),
    "warning"
)]
fn explain_config_shows_only_the_winning_rule_entry(#[case] rules: String, #[case] level: &str) {
    let dir = project(&format!("schema_version = 3\n\n[rules]\n{rules}"), BODY);
    let out = slopvac(dir.path())
        .args(["lint", "--explain-config", "--format", "json", "a.md"])
        .output()
        .expect("run");
    let text = String::from_utf8_lossy(&out.stdout);
    let explained: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
    let rows: Vec<&Value> = explained["inputs"][0]["settings"]
        .as_array()
        .expect("settings")
        .iter()
        .filter(|row| row["key"].as_str().is_some_and(|p| p.contains("spelling")))
        .collect();
    assert_eq!(rows.len(), 1, "{explained}");
    assert!(
        rows[0]["key"]
            .as_str()
            .expect("key")
            .contains("spelling.locale-variant")
    );
    assert_eq!(rows[0]["value"], level);
    assert!(!text.contains("ste-words.spelling"), "{text}");
}

#[test]
fn a_front_matter_rules_entry_with_the_old_id_applies_and_reports_the_rename() {
    let config = format!("{SPELLING_ON}\n[frontmatter]\nallow = [\"rules\"]\n");
    let doc = format!("---\nslopvac:\n  v: 3\n  rules:\n    {OLD}: off\n---\n{BODY}");
    let dir = project(&config, &doc);
    let report = lint(dir.path(), &[]);
    assert!(rule_ids(&report).is_empty(), "{report}");
    let found = notices(&report, "config-renamed-rule");
    assert_eq!(found.len(), 1, "{report}");
    assert_eq!(found[0]["data"]["rule"], OLD);
    assert_eq!(found[0]["data"]["renamed_to"], NEW);
}

#[test]
fn an_allow_directive_with_the_old_id_suppresses_the_finding_and_reports_the_rename() {
    let doc = format!(
        "# Notes\n\n<!-- slopvac-allow: rule={OLD} reason=identifier-fidelity -->\nThe behaviour of the parser is stable.\n\nThe colour of the logo is blue.\n"
    );
    let dir = project(&config_with_rule(NEW, "warning"), &doc);
    let report = lint(dir.path(), &[]);
    let findings = report["documents"][0]["findings"]
        .as_array()
        .expect("findings");
    assert_eq!(findings.len(), 1, "only `colour` is left: {report}");
    assert_eq!(findings[0]["rule_id"], NEW);
    assert_eq!(findings[0]["line"], 6);
    let found = notices(&report, "config-renamed-rule");
    assert_eq!(found.len(), 1, "{report}");
    assert_eq!(
        found[0]["data"],
        json!({"rule": OLD, "renamed_to": NEW, "line": 3, "column": 26})
    );
}

/// One `config-renamed-rule` notice for the one use of the flag, and no data position.
fn assert_one_flag_notice(report: &Value, old: &str) {
    let found = notices(report, "config-renamed-rule");
    assert_eq!(found.len(), 1, "{report}");
    assert_eq!(found[0]["level"], "info");
    assert_eq!(
        found[0]["data"],
        json!({"rule": old, "renamed_to": NEW}),
        "{report}"
    );
}

#[rstest]
#[case::qualified(OLD)]
#[case::bare(OLD_BARE)]
fn the_disable_option_takes_the_old_id_and_reports_the_rename(#[case] old: &str) {
    let dir = project(SPELLING_ON, BODY);
    assert_eq!(
        rule_ids(&lint(dir.path(), &[])),
        [NEW, NEW],
        "spelling is on"
    );
    let report = lint(dir.path(), &["--disable", old]);
    assert!(rule_ids(&report).is_empty(), "{report}");
    assert_one_flag_notice(&report, old);
}

#[rstest]
#[case::qualified(OLD)]
#[case::bare(OLD_BARE)]
fn the_category_option_takes_the_old_id_and_reports_the_rename(#[case] old: &str) {
    let dir = project(&config_with_rule(NEW, "warning"), BODY);
    let report = lint(dir.path(), &["--category", old]);
    assert_eq!(rule_ids(&report), [NEW, NEW], "{report}");
    assert_one_flag_notice(&report, old);
}

#[rstest]
#[case::qualified(OLD)]
#[case::bare(OLD_BARE)]
fn explain_resolves_the_old_id_to_the_new_rule_and_reports_the_rename_on_stderr(
    #[case] asked: &str,
) {
    let dir = project("schema_version = 3\n", BODY);
    let out = slopvac(dir.path())
        .args(["explain", asked, "--format", "json"])
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let explained: Value = serde_json::from_slice(&out.stdout).expect("JSON");
    assert_eq!(explained["id"], NEW, "{explained}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("notice[config-renamed-rule]") && stderr.contains(NEW),
        "{stderr}"
    );
}
