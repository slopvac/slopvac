//! A path with a bidirectional override reaches every JSON output as a `\u202e` escape, and a
//! JSON parser reads back the exact path (`docs/contract/lint-report.md`, bead slopvac-8l4.21.42).
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// A file name with a right-to-left override inside it.
const NAME: &str = "a\u{202e}b.md";
const TEXT: &str =
    "We delve into a rich tapestry. It is important to note that we leverage synergy.\n";

/// Run `slopvac <args> a<U+202E>b.md` in a project that holds that file; return stdout.
fn run(args: &[&str]) -> String {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join(NAME), TEXT).expect("write document");
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    let out = cmd
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args(args)
        .arg(NAME)
        .output()
        .expect("run slopvac");
    String::from_utf8(out.stdout).expect("utf8 stdout")
}

/// Whether some string in `value` is exactly [`NAME`].
fn holds_name(value: &Value) -> bool {
    match value {
        Value::String(s) => s == NAME,
        Value::Array(items) => items.iter().any(holds_name),
        Value::Object(map) => map.values().any(holds_name),
        _ => false,
    }
}

fn check(args: &[&str]) {
    let out = run(args);
    assert!(out.contains("\\u202e"), "no escape in {out}");
    assert!(!out.contains('\u{202e}'), "raw override in {out}");
    let parsed: Value = serde_json::from_str(&out).expect("json");
    assert!(holds_name(&parsed), "path not read back exactly in {out}");
}

#[test]
fn lint_json_escapes_the_path() {
    check(&["lint", "--format", "json"]);
}

#[test]
fn code_climate_escapes_the_path() {
    check(&["lint", "--format", "codeclimate"]);
}

#[test]
fn explain_config_json_escapes_the_path() {
    check(&["lint", "--explain-config", "--format", "json"]);
}
