//! The bytes of the refusal that `slopvac lint` prints for a `--category` or `--disable` name that
//! selects nothing: each case pins the whole of the exit code, stdout and stderr, with values
//! written out by hand, so a move of the text into the message registry cannot change what a user
//! reads. No contract document states this text, so the values are the ones the binary on main
//! printed.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::path::Path;
use std::time::Duration;

use rstest::rstest;
use snapbox::cmd::{Command, cargo_bin};

mod stderr_mode;

fn slopvac(dir: &Path) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in stderr_mode::TERMINAL_STDERR {
        cmd = cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1")
        .env_remove("SLOPVAC_LOG")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .timeout(Duration::from_secs(60))
}

/// Run `cmd` and return (exit code, stdout, stderr).
fn run(cmd: Command) -> (Option<i32>, String, String) {
    let assert = cmd.assert();
    let out = assert.get_output();
    (
        out.status.code(),
        String::from_utf8(out.stdout.clone()).expect("utf8 stdout"),
        String::from_utf8(out.stderr.clone()).expect("utf8 stderr"),
    )
}

/// The summary line that a run with no findings prints after its notice.
const SUMMARY: &str =
    "0 documents, 0 findings (0 errors, 0 warnings, 0 suggestions), score 100.0: FAIL\n";

/// The refusal is also a report notice, which goes to stdout with the name escaped for the
/// terminal, so a backslash in the quoted name doubles there.
#[rstest]
#[case::category(&["lint", "--category", "nope", "doc.md"], "nope", "nope")]
#[case::disable(&["lint", "--disable", "nope", "doc.md"], "nope", "nope")]
#[case::qualified(&["lint", "--category", "core:nope", "doc.md"], "core:nope", "core:nope")]
#[case::quote(&["lint", "--disable", "a\"b", "doc.md"], "a\\\"b", "a\\\\\"b")]
fn an_unknown_selection_is_a_usage_error_that_names_the_value(
    #[case] args: &[&str],
    #[case] shown: &str,
    #[case] notice: &str,
) {
    let dir = tempfile::tempdir().expect("temp dir");
    // A config in the project root stops discovery there, as in `engine_owners_messages.rs`, so
    // a config in a parent of the temporary directory cannot change the result.
    std::fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("config");
    std::fs::write(dir.path().join("doc.md"), "x\n").expect("document");
    let got = run(slopvac(dir.path()).args(args));
    assert_eq!(
        got,
        (
            Some(2),
            format!(
                "notice[usage]: unknown category or rule \"{notice}\"; see `slopvac rules`\n{SUMMARY}"
            ),
            format!("error[usage]: unknown category or rule \"{shown}\"; see `slopvac rules`\n"),
        )
    );
}
