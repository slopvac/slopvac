//! A path with a bidirectional override reaches every JSON output as a `\u202e` escape, and a
//! JSON parser reads back the exact path (`docs/contract/lint-report.md`, bead slopvac-8l4.21.42).

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// A file name with a right-to-left override inside it.
const NAME: &str = "a\u{202e}b.md";
const TEXT: &str =
    "We delve into a rich tapestry. It is important to note that we leverage synergy.\n";

/// Run `slopvac <args>` in a project that holds [`NAME`] and a config of that name; return stdout.
#[expect(
    clippy::expect_used,
    reason = "a helper of a test: a failed step is a failed test"
)]
fn run_in(args: &[&str], file_last: bool) -> String {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join(NAME), TEXT).expect("write document");
    std::fs::write(dir.path().join("a\u{202e}b.toml"), "schema_version = 3\n")
        .expect("write config");
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    cmd = cmd
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args(args);
    if file_last {
        cmd = cmd.arg(NAME);
    }
    let out = cmd.output().expect("run slopvac");
    String::from_utf8(out.stdout).expect("utf8 stdout")
}

/// Raw bytes must hold the escape and never the override itself.
fn assert_escaped(out: &str) {
    assert!(out.contains("\\u202e"), "no escape in {out}");
    assert!(!out.contains('\u{202e}'), "raw override in {out}");
}

/// The parsed document, after the raw-byte check.
#[expect(
    clippy::expect_used,
    reason = "a helper of a test: a failed step is a failed test"
)]
fn parse(args: &[&str]) -> Value {
    let out = run_in(args, true);
    assert_escaped(&out);
    serde_json::from_str(&out).expect("json")
}

#[test]
fn lint_json_escapes_the_path() {
    let doc = parse(&["lint", "--format", "json"]);
    assert_eq!(doc["documents"][0]["path"], NAME);
}

#[test]
fn code_climate_escapes_the_path() {
    let doc = parse(&["lint", "--format", "codeclimate"]);
    assert_eq!(doc[0]["location"]["path"], NAME);
}

#[test]
fn explain_config_json_escapes_the_path() {
    let doc = parse(&["lint", "--explain-config", "--format", "json"]);
    assert_eq!(doc["inputs"][0]["path"], NAME);
}

#[test]
fn rdjsonl_escapes_the_finding_path_on_every_line() {
    let out = run_in(&["lint", "--format", "rdjsonl"], true);
    assert_escaped(&out);
    let lines: Vec<Value> = out
        .lines()
        .map(|l| serde_json::from_str(l).expect("one json per line"))
        .collect();
    assert!(!lines.is_empty(), "no diagnostics in {out}");
    for line in &lines {
        assert_eq!(line["location"]["path"], NAME);
    }
}

#[test]
fn doctor_json_escapes_the_config_path() {
    let out = run_in(
        &[
            "doctor",
            "--offline",
            "--format",
            "json",
            "--config",
            "a\u{202e}b.toml",
        ],
        false,
    );
    assert_escaped(&out);
    let doc: Value = serde_json::from_str(&out).expect("json");
    assert_eq!(doc["config"]["sources"][0]["file"], "a\u{202e}b.toml");
}
