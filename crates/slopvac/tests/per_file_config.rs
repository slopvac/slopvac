//! Each file takes its config from its own directory, never from the working directory
//! (config.md, section 2, rules 3 and 4). Every case runs from two working directories and
//! expects the same report from both.
#![cfg(unix)]
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::path::Path;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// Two findings under the core defaults: `orwell.unsupported-evaluative` and
/// `prose-inflation.slop-lexicon`. It also miscases the terms `HPE Synergy` and `Acme`.
const DOC: &str = "# Title\n\nIt is robust. We run hpe synergy from ACME here.\n";
const BROKEN: &str = "schema_version = 3\nbogus = 1\n";
const CASING: &str = "core:terms.casing";
const SLOP: &str = "core:prose-inflation.slop-lexicon";

fn write(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn terms(term: &str) -> String {
    format!("schema_version = 3\n[[terms]]\nterm = \"{term}\"\n")
}

struct Run {
    code: Option<i32>,
    report: Value,
}

/// `slopvac lint --format json <operand>` from `cwd`, with `home` as `HOME`.
fn lint(cwd: &Path, home: &Path, operand: &str) -> Run {
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("HOME", home)
        .current_dir(cwd)
        .args(["lint", "--format", "json", operand])
        .output()
        .unwrap();
    let report = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    assert_ne!(report, Value::Null, "a JSON report: {out:?}");
    Run {
        code: out.status.code(),
        report,
    }
}

/// The run of `operand` from `first` and from `second`, which must give the same report.
fn from_both(first: &Path, second: &Path, home: &Path, operand: &str) -> Run {
    let one = lint(first, home, operand);
    let two = lint(second, home, operand);
    assert_eq!(
        one.report, two.report,
        "the working directory changed the report"
    );
    assert_eq!(one.code, two.code);
    one
}

fn rules(report: &Value) -> Vec<&str> {
    report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|d| d["findings"].as_array().unwrap())
        .map(|f| f["rule_id"].as_str().unwrap())
        .collect()
}

fn notice_codes(report: &Value) -> Vec<&str> {
    report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["code"].as_str().unwrap())
        .collect()
}

/// A configless file takes the core defaults: neither working directory's
/// `.slopvac/terms.toml` applies to it.
#[test]
fn a_configless_file_reads_no_terms_file_from_either_working_directory() {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(t, "a/.slopvac/terms.toml", &terms("HPE Synergy"));
    write(t, "b/.slopvac/terms.toml", &terms("Acme"));
    write(t, "doc/x.md", DOC);
    fs::create_dir(t.join("doc/.git")).unwrap();
    let run = from_both(&t.join("a"), &t.join("b"), &t.join("home"), "../doc/x.md");
    assert_eq!(run.code, Some(1), "{}", run.report);
    assert!(!rules(&run.report).contains(&CASING), "{}", run.report);
}

/// Standard input without `--stdin-filename` walks from the working directory. When that walk
/// finds no config, the input takes the core defaults, and the working directory's
/// `.slopvac/terms.toml` does not apply to it.
#[test]
fn configless_standard_input_reads_no_terms_file_from_the_working_directory() {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(t, "a/.slopvac/terms.toml", &terms("HPE Synergy"));
    fs::create_dir(t.join("a/.git")).unwrap();
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("HOME", t.join("home"))
        .current_dir(t.join("a"))
        .args(["lint", "--format", "json", "--stdin"])
        .stdin(DOC)
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{report}");
    assert!(rules(&report).contains(&SLOP), "{report}");
    assert!(!rules(&report).contains(&CASING), "{report}");
}

/// A file outside a repository, linted from inside it, gets neither the repository's settings
/// nor its terms file.
#[test]
fn an_outside_repo_file_linted_from_inside_a_repo_gets_no_repo_settings_or_terms() {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(
        t,
        "repo/slopvac.toml",
        "schema_version = 3\n[rules]\n\"prose-inflation.slop-lexicon\" = \"off\"\n",
    );
    write(t, "repo/.slopvac/terms.toml", &terms("HPE Synergy"));
    fs::create_dir(t.join("repo/.git")).unwrap();
    write(t, "out/x.md", DOC);
    fs::create_dir(t.join("out/.git")).unwrap();
    fs::create_dir(t.join("side")).unwrap();
    let run = from_both(
        &t.join("repo"),
        &t.join("side"),
        &t.join("home"),
        "../out/x.md",
    );
    let found = rules(&run.report);
    assert!(found.contains(&SLOP), "{}", run.report);
    assert!(!found.contains(&CASING), "{}", run.report);
}

/// A config above the home directory does not apply below it.
#[test]
fn a_config_above_home_does_not_apply_below_it() {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(
        t,
        "slopvac.toml",
        "schema_version = 3\n[rules]\n\"prose-inflation.slop-lexicon\" = \"off\"\n",
    );
    write(t, "home/proj/x.md", DOC);
    fs::create_dir_all(t.join("home/c1")).unwrap();
    fs::create_dir_all(t.join("home/c2")).unwrap();
    let home = t.join("home");
    let run = from_both(&home.join("c1"), &home.join("c2"), &home, "../proj/x.md");
    assert!(rules(&run.report).contains(&SLOP), "{}", run.report);
}

/// A broken config at a ceiling (the root of a repository, or the home directory) is reported,
/// even when a config above that ceiling excludes the file: the check of the enclosing
/// `exclude` stops at the ceiling as the walk does.
#[rstest]
#[case::repository(".git")]
#[case::home("")]
fn a_broken_config_at_a_ceiling_is_reported_despite_an_excluding_config_above_it(
    #[case] marker: &str,
) {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(
        t,
        "p/slopvac.toml",
        "schema_version = 3\nexclude = [\"r/**\"]\n",
    );
    write(t, "p/r/slopvac.toml", BROKEN);
    write(t, "p/r/x.md", DOC);
    let home = if marker.is_empty() {
        t.join("p/r")
    } else {
        fs::create_dir(t.join("p/r").join(marker)).unwrap();
        t.join("home")
    };
    fs::create_dir(t.join("c1")).unwrap();
    fs::create_dir(t.join("c2")).unwrap();
    let run = from_both(&t.join("c1"), &t.join("c2"), &home, "../p/r/x.md");
    assert_eq!(run.code, Some(2), "{}", run.report);
    assert_eq!(
        notice_codes(&run.report),
        ["config-unknown-key"],
        "{}",
        run.report
    );
}

/// Below the ceiling, the enclosing config's `exclude` still drops a file whose own config
/// fails to load: a compatibility assertion, as at main.
#[test]
fn a_broken_config_below_the_ceiling_stays_hidden_by_an_excluding_config_above_it() {
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path();
    write(
        t,
        "p/slopvac.toml",
        "schema_version = 3\nexclude = [\"r/**\"]\n",
    );
    fs::create_dir(t.join("p/.git")).unwrap();
    write(t, "p/r/slopvac.toml", BROKEN);
    write(t, "p/r/x.md", DOC);
    fs::create_dir(t.join("c1")).unwrap();
    fs::create_dir(t.join("c2")).unwrap();
    let run = from_both(&t.join("c1"), &t.join("c2"), &t.join("home"), "../p/r/x.md");
    assert!(
        !notice_codes(&run.report).contains(&"config-unknown-key"),
        "{}",
        run.report
    );
    assert_ne!(run.code, Some(2), "{}", run.report);
}
