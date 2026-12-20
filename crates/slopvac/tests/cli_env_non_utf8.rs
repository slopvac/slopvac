//! A per-user directory variable that is not UTF-8 fails the command with an error that names
//! the variable, and never falls back to another directory (docs/engineering.md, the
//! `slopvac-fs` departure).
#![cfg(unix)]
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;
use std::process::Command;

#[rstest::rstest]
#[case::data("XDG_DATA_HOME")]
#[case::state("XDG_STATE_HOME")]
fn a_non_utf8_directory_variable_fails_and_names_the_variable(#[case] var: &str) {
    let dir = tempfile::tempdir().expect("tempdir");
    let home = dir.path().join("home");
    std::fs::create_dir(&home).expect("home");
    let output = Command::new(snapbox::cmd::cargo_bin!("slopvac"))
        .args(["plugins", "status"])
        .current_dir(dir.path())
        .env("HOME", &home)
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env(var, OsString::from_vec(b"/tmp/\xff".to_vec()))
        .output()
        .expect("run slopvac");
    let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert_eq!(
        stderr,
        format!("error[plugins-setup-failed]: environment variable {var} is not valid UTF-8\n")
    );
    assert!(!home.join(".local").exists(), "no fallback directory made");
}
