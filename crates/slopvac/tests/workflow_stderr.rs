//! Under GitHub Actions the binary escapes its own stderr for the job log (TM-13,
//! docs/contract/threat-model.md). A usage error echoes the rejected value, so a value with
//! `%`, a CR, a LF and `::error::` reaches stderr. With `GITHUB_ACTIONS` set, it must come
//! out escaped once by `slopvac_sanitize::workflow_data` and never start a workflow command.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::io::Write as _;
use std::time::Duration;

use serde_json::Value;
use slopvac_cli::workflow_stderr::LineEscaper;
use snapbox::cmd::{Command, cargo_bin};

const VECTORS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/workflow-escape-vectors.json"
));

/// What the Action's relay (`_relay_stderr` in `scripts/action_v3.py`) prints for `raw`:
/// split at LF, drop the empty record after a final LF, strip one CR at the end of each
/// record, escape it and end it with LF.
fn relay(raw: &str) -> String {
    let mut records: Vec<&str> = raw.split('\n').collect();
    if records.last() == Some(&"") {
        records.pop();
    }
    records
        .iter()
        .map(|r| slopvac_sanitize::workflow_data(r.strip_suffix('\r').unwrap_or(r)) + "\n")
        .collect()
}

fn escaped(raw: &str) -> String {
    let mut out = Vec::new();
    {
        let mut w = LineEscaper::new(&mut out);
        w.write_all(raw.as_bytes()).expect("write");
    }
    String::from_utf8(out).expect("UTF-8")
}

/// The escaped stderr of the binary equals the output of the relay for every shared vector,
/// so a run of the binary straight in GitHub Actions shows what the Action showed. A vector
/// that is one record also checks the bytes against its `expected` text.
#[test]
fn the_binary_escapes_each_shared_vector_as_the_relay_does() {
    let file: Value = serde_json::from_str(VECTORS).expect("the vector file is JSON");
    let vectors = file["workflow_data"].as_array().expect("an array");
    assert!(vectors.len() >= 50, "the vector file lost its cases");
    for vector in vectors {
        let name = vector["name"].as_str().expect("a name");
        let input = vector["input"].as_str().expect("an input");
        let expected = vector["expected"].as_str().expect("an expected");
        let got = escaped(input);
        assert_eq!(got, relay(input), "{name}");
        if !input.is_empty() && !input.contains('\n') && !input.ends_with('\r') {
            assert_eq!(got, format!("{expected}\n"), "{name}");
        }
    }
}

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
