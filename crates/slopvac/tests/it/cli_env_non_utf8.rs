//! A per-user directory variable that is not UTF-8 fails the command with an error that names
//! the variable, and never falls back to another directory (docs/engineering.md, the
//! `slopvac-fs` departure).
#![cfg(unix)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;
use std::path::Path;
use std::process::Command;

/// The variables that choose a per-user directory. A run clears each one it does not set.
const DIR_VARS: [&str; 5] = [
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "SLOPVAC_CACHE_DIR",
    "HOME",
];

/// Run `slopvac <args>` in `dir` with `var` set to bytes that are not UTF-8, the other directory
/// variables cleared and `HOME` at `dir/home` unless `var` is `HOME`. Returns the exit code and
/// standard error.
#[expect(
    clippy::expect_used,
    reason = "test helper: a failure to start the binary is a failed test"
)]
fn run(dir: &Path, args: &[&str], var: &str) -> (Option<i32>, String) {
    let mut cmd = Command::new(snapbox::cmd::cargo_bin!("slopvac"));
    cmd.args(args)
        .current_dir(dir)
        .env("SLOPVAC_NO_UPDATE_CHECK", "1");
    for name in DIR_VARS {
        cmd.env_remove(name);
    }
    if var != "HOME" {
        cmd.env("HOME", dir.join("home"));
    }
    cmd.env(var, OsString::from_vec(b"/tmp/\xff".to_vec()));
    let output = cmd.output_fenced().expect("run slopvac");
    let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    (output.status.code(), stderr)
}

#[expect(
    clippy::expect_used,
    reason = "test helper: a failed set-up is a failed test"
)]
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir(dir.path().join("home")).expect("home");
    dir
}

/// `plugins` resolves the data and the state directory.
#[rstest::rstest]
#[case::data("XDG_DATA_HOME")]
#[case::state("XDG_STATE_HOME")]
#[case::home("HOME")]
fn plugins_fails_and_names_the_variable(#[case] var: &str) {
    let dir = project();
    let (code, stderr) = run(dir.path(), &["plugins", "status"], var);
    assert_eq!(code, Some(2), "{stderr}");
    assert_eq!(
        stderr,
        format!("error[plugins-setup-failed]: environment variable {var} is not valid UTF-8\n")
    );
    assert!(
        !dir.path().join("home/.local").exists(),
        "no fallback directory made"
    );
}

/// `migrate` resolves the cache directory for its backup record.
#[rstest::rstest]
#[case::xdg_cache("XDG_CACHE_HOME")]
#[case::slopvac_cache("SLOPVAC_CACHE_DIR")]
fn migrate_fails_and_names_the_variable(#[case] var: &str) {
    let dir = project();
    let (code, stderr) = run(dir.path(), &["migrate"], var);
    assert_eq!(code, Some(2), "{stderr}");
    assert_eq!(
        stderr,
        format!(
            "error[migrate-io-failed]: cache directory: environment variable {var} is not valid UTF-8\n"
        )
    );
    assert!(
        !dir.path().join("home/.cache").exists(),
        "no fallback directory made"
    );
}

/// `report consent show` resolves the state directory.
#[test]
fn consent_show_fails_and_names_the_variable() {
    let dir = project();
    let (code, stderr) = run(dir.path(), &["report", "consent", "show"], "XDG_STATE_HOME");
    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.starts_with(
            "error[report-state-failed]: the issue reporting record cannot be used: environment variable XDG_STATE_HOME is not valid UTF-8."
        ),
        "{stderr}"
    );
}

/// An online installer-managed `self update` refuses a cache variable that is not UTF-8 before
/// any request, so the bytes must reach the update runtime intact.
#[expect(
    clippy::expect_used,
    reason = "test helper: a failed set-up is a failed test"
)]
fn self_update(var: &str) -> (Option<i32>, String) {
    let dir = project();
    let exe = std::fs::canonicalize(snapbox::cmd::cargo_bin!("slopvac")).expect("binary path");
    let receipts = dir.path().join("receipts");
    std::fs::create_dir(&receipts).expect("receipts");
    let receipt = serde_json::json!({
        "binaries": ["slopvac"],
        "install_layout": "flat",
        "install_prefix": exe.parent().expect("binary directory"),
        "source": {"app_name": "slopvac"},
    });
    std::fs::write(receipts.join("slopvac-receipt.json"), receipt.to_string()).expect("receipt");
    let mut cmd = Command::new(&exe);
    cmd.args(["self", "update"])
        .current_dir(dir.path())
        .env("AXOUPDATER_CONFIG_PATH", &receipts);
    for name in DIR_VARS.iter().chain(&[
        "CI",
        "NO_UPDATE_NOTIFIER",
        "SLOPVAC_NO_UPDATE_CHECK",
        "DO_NOT_TRACK",
        "SLOPVAC_OFFLINE",
    ]) {
        cmd.env_remove(name);
    }
    if var != "HOME" {
        cmd.env("HOME", dir.path().join("home"));
    }
    cmd.env(var, OsString::from_vec(b"/tmp/\xff".to_vec()));
    let output = cmd.output_fenced().expect("run slopvac");
    let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    (output.status.code(), stderr)
}

#[rstest::rstest]
#[case::slopvac_cache("SLOPVAC_CACHE_DIR")]
#[case::xdg_cache("XDG_CACHE_HOME")]
#[case::home("HOME")]
fn self_update_refuses_a_cache_variable_that_is_not_utf8(#[case] var: &str) {
    let (code, stderr) = self_update(var);
    assert_eq!(code, Some(2), "{stderr}");
    assert_eq!(
        stderr,
        format!("error[self-update-failed]: environment variable {var} is not valid UTF-8\n")
    );
}
