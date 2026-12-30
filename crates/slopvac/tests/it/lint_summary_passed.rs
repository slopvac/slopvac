//! `summary.passed` in the `slopvac lint --format json` report, through the installed binary:
//! it is true exactly when `lint` exits 0 (docs/contract/lint-report.md). An incomplete run,
//! which exits 2, reports `false`, also when it linted no document.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::Path;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// One line of prose with seven slop-lexicon errors, which fails the `normal` gate.
const SLOPPY: &str = "# Title\n\nWe leverage a robust, seamless solution to delve into the data. It is important to note that this is a game-changer.\n";
const CLEAN: &str = "# Title\n\nThe cat sat on the mat.\n";

/// `slopvac` in `project`, with per-user directories under `home` and no ambient settings.
fn slopvac(project: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "SLOPVAC_CACHE_DIR",
        "SLOPVAC_TRUST",
        "CI",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    cmd.current_dir(project)
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .env("HOME", home)
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_STATE_HOME", home.join("state"))
}

/// A sandbox with an empty `project` directory and a `home` for the per-user directories.
fn sandbox() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let sandbox = tempfile::tempdir().unwrap();
    let project = sandbox.path().join("project");
    let home = sandbox.path().join("home");
    fs::create_dir_all(&project).unwrap();
    (sandbox, project, home)
}

/// Run `lint --format json doc.md` in `project`: the exit code, the report and the output
/// for a failure message.
fn lint_json(project: &Path, home: &Path) -> (Option<i32>, Value, String) {
    let output = slopvac(project, home)
        .args(["lint", "--format", "json", "doc.md"])
        .assert()
        .get_output()
        .clone();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let report: Value = serde_json::from_str(&stdout).expect("a JSON report");
    (output.status.code(), report, format!("{stderr}\n{stdout}"))
}

/// Put data plugin `acme` in `project`, with one rule whose pattern `^(a|aa)+$` exhausts the
/// PCRE2 match limit on a long run of `a`s followed by another character. Lock it by its tree
/// hash, list it in the config and sync it, which uses it in place.
fn install_backtracking_plugin(project: &Path, home: &Path) {
    let dir = project.join("plugins/acme");
    fs::create_dir_all(dir.join("categories")).unwrap();
    fs::write(
        dir.join("slopvac-plugin.toml"),
        "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         kind = \"data\"\n\n[provides]\ncategories = [\"categories/limits.json\"]\n",
    )
    .unwrap();
    fs::write(
        dir.join("categories/limits.json"),
        r#"{"schema_version":3,"id":"limits","title":"T","description":"D","rules":[{"id":"backtrack","name":"N","message":"Found {match}.","severity":"warning","match":{"kind":"pattern","pattern":"^(a|aa)+$"},"citation":{"source":"s"}}]}"#,
    )
    .unwrap();
    let digest =
        slopvac_plugins::extract::tree_hash_as(&dir, slopvac_plugins::extract::ExecSource::Modes)
            .unwrap();
    fs::write(
        project.join("slopvac.toml"),
        "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n",
    )
    .unwrap();
    fs::create_dir_all(project.join(".slopvac")).unwrap();
    fs::write(
        project.join(".slopvac/plugins.lock"),
        format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\n\
             version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n\
             digest = \"{digest}\"\n"
        ),
    )
    .unwrap();
    slopvac(project, home)
        .args(["--offline", "plugins", "sync"])
        .assert()
        .success();
}

#[test]
fn nightly_a_run_stopped_by_the_match_limit_does_not_pass() {
    let (_sandbox, project, home) = sandbox();
    install_backtracking_plugin(&project, &home);
    fs::write(project.join("doc.md"), format!("{}b\n", "a".repeat(64))).unwrap();

    let (code, report, output) = lint_json(&project, &home);

    assert_eq!(code, Some(2), "{output}");
    assert_eq!(report["summary"]["passed"], Value::Bool(false), "{output}");
}

#[test]
fn a_run_whose_only_input_is_refused_does_not_pass() {
    let (_sandbox, project, home) = sandbox();
    // Bytes that are not UTF-8: the run refuses the file and lints nothing.
    fs::write(project.join("doc.md"), [0xff, 0xfe, b'\n']).unwrap();

    let (code, report, output) = lint_json(&project, &home);

    assert_eq!(code, Some(2), "{output}");
    assert_eq!(report["summary"]["passed"], Value::Bool(false), "{output}");
}

#[test]
fn a_run_with_a_failed_gate_does_not_pass() {
    let (_sandbox, project, home) = sandbox();
    fs::write(project.join("doc.md"), SLOPPY).unwrap();

    let (code, report, output) = lint_json(&project, &home);

    assert_eq!(code, Some(1), "{output}");
    assert_eq!(report["summary"]["passed"], Value::Bool(false), "{output}");
}

#[test]
fn a_clean_run_passes() {
    let (_sandbox, project, home) = sandbox();
    fs::write(project.join("doc.md"), CLEAN).unwrap();

    let (code, report, output) = lint_json(&project, &home);

    assert_eq!(code, Some(0), "{output}");
    assert_eq!(report["summary"]["passed"], Value::Bool(true), "{output}");
}
