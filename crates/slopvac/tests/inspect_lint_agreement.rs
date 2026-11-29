//! `slopvac rules` and `slopvac explain` show the level that `slopvac lint` applies, and they
//! accept the same `styles` names as lint.
//!
//! The expected levels come from `docs/contract/config.md`, section 1.2: `severity_shift`
//! moves the levels that come from rule definitions, styles and the genre chain.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use rstest::rstest;
use serde_json::Value;

const RULE: &str = "core:ste-practices.latin-abbreviation";
const DOC: &str = "# Setup\n\nPick a short name, e.g. the file stem. We read one config file.\n";

fn slopvac(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1");
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1");
    cmd.current_dir(dir);
    cmd
}

/// A project with `config` as its `slopvac.toml` and the document `doc.md`.
fn project(config: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("config");
    fs::write(dir.path().join("doc.md"), DOC).expect("doc");
    dir
}

fn json_stdout(dir: &Path, args: &[&str]) -> Value {
    let out = slopvac(dir).args(args).output().expect("run");
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{args:?}: not JSON ({e}); stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

/// The levels of the findings of `rule` in `doc.md`.
fn lint_levels(dir: &Path, rule: &str) -> Vec<String> {
    let report = json_stdout(dir, &["lint", "--format", "json", "doc.md"]);
    report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["rule_id"] == rule)
        .map(|f| f["severity"].as_str().expect("severity").to_owned())
        .collect()
}

/// The category of a qualified rule id: `core:<category>.<rule>`.
fn category_of(rule: &str) -> &str {
    let local = rule.split_once(':').expect("a qualified id").1;
    local.split_once('.').expect("a category").0
}

fn rules_level(dir: &Path, rule: &str) -> String {
    let v = json_stdout(
        dir,
        &["rules", "--category", category_of(rule), "--format", "json"],
    );
    let entry = v["rules"]
        .as_array()
        .expect("rules")
        .iter()
        .find(|r| r["id"] == rule)
        .unwrap_or_else(|| panic!("rules lacks {rule}: {v}"));
    entry["effective_severity"]
        .as_str()
        .expect("effective_severity")
        .to_owned()
}

fn explain_level(dir: &Path, rule: &str) -> String {
    let v = json_stdout(dir, &["explain", rule, "--format", "json"]);
    v["effective_severity"]
        .as_str()
        .expect("effective_severity")
        .to_owned()
}

/// A project that lists `style` under `shift`.
fn shifted(style: &str, shift: i64) -> tempfile::TempDir {
    project(&format!(
        "schema_version = 3\nstyles = [\"{style}\"]\n\n[profile]\nname = \"normal\"\nseverity_shift = {shift}\n"
    ))
}

/// The google style sets `RULE` to `warning`, and `core:legacy-normal` sets
/// `prose-craft.first-person-plural` to `suggestion` (its `[rules]` table).
const LEGACY_RULE: &str = "core:prose-craft.first-person-plural";

// config.md 1.2: the shift moves a level that a style sets.
#[rstest]
#[case::up("google", RULE, 1, "error")]
#[case::down("google", RULE, -1, "suggestion")]
#[case::legacy_up("core:legacy-normal", LEGACY_RULE, 1, "warning")]
fn lint_applies_the_shifted_style_level(
    #[case] style: &str,
    #[case] rule: &str,
    #[case] shift: i64,
    #[case] expected: &str,
) {
    let dir = shifted(style, shift);
    assert_eq!(lint_levels(dir.path(), rule), [expected], "lint");
}

#[rstest]
#[case::up("google", RULE, 1, "error")]
#[case::down("google", RULE, -1, "suggestion")]
#[case::legacy_up("core:legacy-normal", LEGACY_RULE, 1, "warning")]
fn rules_shows_the_shifted_style_level(
    #[case] style: &str,
    #[case] rule: &str,
    #[case] shift: i64,
    #[case] expected: &str,
) {
    let dir = shifted(style, shift);
    assert_eq!(
        rules_level(dir.path(), rule),
        expected,
        "rules --format json"
    );
}

#[rstest]
#[case::up("google", RULE, 1, "error")]
#[case::down("google", RULE, -1, "suggestion")]
#[case::legacy_up("core:legacy-normal", LEGACY_RULE, 1, "warning")]
fn explain_shows_the_shifted_style_level(
    #[case] style: &str,
    #[case] rule: &str,
    #[case] shift: i64,
    #[case] expected: &str,
) {
    let dir = shifted(style, shift);
    assert_eq!(
        explain_level(dir.path(), rule),
        expected,
        "explain --format json"
    );
}

/// The exit code and the `error[<code>]` code of a run, if it printed one.
fn outcome(dir: &Path, args: &[&str]) -> (Option<i32>, Option<String>) {
    let out = slopvac(dir).args(args).output().expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let code = stderr
        .lines()
        .find_map(|l| l.strip_prefix("error["))
        .and_then(|rest| rest.split_once(']'))
        .map(|(code, _)| code.to_owned());
    // A clean lint run exits 0 or 1; only a refusal counts as a different outcome.
    let exit = out.status.code().map(|c| if c == 1 { 0 } else { c });
    (exit, code)
}

/// The arguments of a command that reads the `styles` list, run in the project.
fn command(name: &str) -> Vec<&'static str> {
    match name {
        "lint" => vec!["lint", "--format", "json", "doc.md"],
        "rules" => vec!["rules", "--format", "json"],
        "explain" => vec!["explain", RULE, "--format", "json"],
        other => panic!("no command {other}"),
    }
}

const ACCEPTED: (Option<i32>, Option<&str>) = (Some(0), None);
const UNKNOWN: (Option<i32>, Option<&str>) = (Some(2), Some("unknown-style"));

// A style name is qualified by its plugin id (plugins.md, section 1), and the 2.x levels
// ship as `core:legacy-<profile>` (hooks.md).
#[rstest]
#[case::bare_google("google", ACCEPTED)]
#[case::qualified_google("core:google", ACCEPTED)]
#[case::qualified_ste("core:ste", ACCEPTED)]
#[case::legacy_normal("core:legacy-normal", ACCEPTED)]
#[case::unknown("no-such-style", UNKNOWN)]
fn every_command_accepts_and_refuses_the_same_style_names(
    #[case] name: &str,
    #[case] expected: (Option<i32>, Option<&str>),
    #[values("lint", "rules", "explain")] cmd: &str,
) {
    let dir = project(&format!("schema_version = 3\nstyles = [\"{name}\"]\n"));
    let (exit, code) = outcome(dir.path(), &command(cmd));
    assert_eq!(
        (exit, code.as_deref()),
        expected,
        "{cmd} with styles = [{name:?}]"
    );
}

/// The `unknown-style` refusal of every command names the `core:legacy-<profile>` styles among
/// the styles that ship (docs/hooks.md lists `core:legacy-strict`).
#[rstest]
fn every_refusal_lists_the_legacy_styles(#[values("lint", "rules", "explain")] cmd: &str) {
    let dir = project("schema_version = 3\nstyles = [\"no-such-style\"]\n");
    let out = slopvac(dir.path())
        .args(command(cmd))
        .output()
        .expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let shipped = stderr
        .split_once("the styles that ship are: ")
        .and_then(|(_, rest)| rest.lines().next())
        .unwrap_or_else(|| panic!("{cmd}: no list of shipped styles: {stderr}"))
        .trim_end()
        .trim_end_matches('.');
    let names: Vec<&str> = shipped.split(", ").collect();
    for legacy in [
        "core:legacy-strict",
        "core:legacy-normal",
        "core:legacy-relaxed",
    ] {
        assert!(
            names.contains(&legacy),
            "{cmd} lists {names:?}, without {legacy}"
        );
    }
}
