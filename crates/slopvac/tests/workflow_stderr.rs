//! Under GitHub Actions the binary escapes its own stderr for the job log (TM-13,
//! docs/contract/threat-model.md). A usage error echoes the rejected value, so a value with
//! `%`, a CR, a LF and `::error::` reaches stderr. With `GITHUB_ACTIONS` set, it must come
//! out escaped once by `slopvac_sanitize::workflow_data` and never start a workflow command.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::time::Duration;

use snapbox::cmd::{Command, cargo_bin};

/// A `--format` value that clap rejects and echoes on stderr.
const HOSTILE: &str = "a%b\rc\n::error::d";

fn usage_stderr(github_actions: bool) -> String {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut cmd = Command::new(cargo_bin!("slopvac"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", dir.path())
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .args(["lint", "--format", HOSTILE, "a.md"])
        .timeout(Duration::from_secs(60));
    if github_actions {
        cmd = cmd.env("GITHUB_ACTIONS", "true");
    }
    let assert = cmd.assert().code(2);
    String::from_utf8(assert.get_output().stderr.clone()).expect("UTF-8 stderr")
}

#[test]
fn a_usage_error_is_escaped_once_for_the_job_log() {
    let err = usage_stderr(true);
    assert!(
        err.starts_with(
            "error[usage]: invalid value 'a%25b%0Dc\n%3A%3Aerror%3A%3Ad' for '--format <FORMAT>'\n"
        ),
        "{err:?}"
    );
    assert!(!err.contains("%2525"), "escaped twice: {err:?}");
    assert!(!err.contains('\r'), "{err:?}");
    assert!(
        !err.lines().any(|l| l.trim_start().starts_with("::")),
        "{err:?}"
    );
}

#[test]
fn without_github_actions_stderr_is_left_as_it_was() {
    let err = usage_stderr(false);
    assert!(err.contains("'a%b\rc\n::error::d'"), "{err:?}");
}
