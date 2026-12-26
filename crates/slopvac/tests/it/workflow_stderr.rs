//! Under GitHub Actions the binary escapes its own stderr for the job log (TM-13,
//! docs/contract/threat-model.md). A usage error echoes the rejected value, so a value with
//! `%`, a CR, a LF and `::error::` reaches stderr. With `GITHUB_ACTIONS` set, it must come
//! out escaped once by `slopvac_sanitize::workflow_data` and never start a workflow command.
//! With `SLOPVAC_STDERR_RELAYED` also set, the Action escapes the stderr itself, so the
//! binary writes it raw.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use slopvac_cli::env::MapEnv;
use slopvac_cli::main_with_io;
use slopvac_cli::workflow_stderr::{LineEscaper, install_binary_panic_hooks, install_panic_hook};
use slopvac_plugins::EnvValue;
use slopvac_plugins::granted::register;
use snapbox::cmd::{Command, cargo_bin};

const VECTORS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/workflow-escape-vectors.json"
));

/// Runs the Action's real relay, `_relay_stderr` in `scripts/action_v3.py`, on each input
/// of a JSON array of byte arrays read from stdin, and prints a JSON array of what it wrote.
/// `sys.argv[1]` is the path of `action_v3.py`.
const RELAY: &str = "import contextlib, io, json, os, sys
sys.path.insert(0, os.path.dirname(sys.argv[1]))
import action_v3
out = []
for raw in json.load(sys.stdin):
    buf = io.StringIO()
    with contextlib.redirect_stderr(buf):
        action_v3._relay_stderr(bytes(raw))
    out.append(buf.getvalue())
json.dump(out, sys.stdout)
";

/// What the relay prints for each input, or `None` when `python3` cannot run.
fn python_relay(inputs: &[Vec<u8>]) -> Option<Vec<String>> {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let relay = manifest.join("../../scripts/action_v3.py");
    // The relay imports its escaper from this file, so CI routes a change to it here too.
    assert!(manifest.join("../../scripts/workflow_escape.py").is_file());
    let mut child = std::process::Command::new("python3")
        .args(["-I", "-X", "utf8", "-c", RELAY])
        .arg(&relay)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn_fenced()
        .ok()?;
    let input = serde_json::to_vec(inputs).expect("inputs as JSON");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(&input)
        .expect("write the inputs");
    let out = child.wait_with_output().expect("python3 ends");
    assert!(out.status.success(), "the relay failed: {:?}", out.status);
    Some(serde_json::from_slice(&out.stdout).expect("the relay prints JSON"))
}

fn escaped(raw: &[u8]) -> String {
    let mut out = Vec::new();
    {
        let mut w = LineEscaper::new(&mut out);
        w.write_all(raw).expect("write");
    }
    String::from_utf8(out).expect("UTF-8")
}

/// The escaped stderr of the binary equals, byte for byte, what the Action's real relay
/// prints for every shared vector and for malformed UTF-8, LF and CRLF records. So a run of
/// the binary straight in GitHub Actions shows what the Action showed.
#[test]
fn the_binary_escapes_each_input_as_the_real_relay_does() {
    let file: Value = serde_json::from_str(VECTORS).expect("the vector file is JSON");
    let vectors = file["workflow_data"].as_array().expect("an array");
    assert!(vectors.len() >= 50, "the vector file lost its cases");
    let mut inputs: Vec<(String, Vec<u8>)> = vectors
        .iter()
        .map(|v| {
            let name = v["name"].as_str().expect("a name").to_owned();
            (
                name,
                v["input"].as_str().expect("an input").as_bytes().to_vec(),
            )
        })
        .collect();
    for (name, raw) in [
        ("invalid byte", &b"bad \xff byte\n"[..]),
        ("truncated sequence", b"a\xe2\x80 b\n"),
        ("invalid bytes without LF", b"\xc3(\xa0\xa1"),
        ("LF records", b"one\ntwo\n\nthree"),
        ("CRLF records", b"one\r\ntwo\r\n"),
        ("CR before CRLF", b"x\r\r\ny"),
        ("CR at the end of the last record", b"last\r"),
        ("lone LF", b"\n"),
        ("empty", b""),
    ] {
        inputs.push((name.to_owned(), raw.to_vec()));
    }
    let raws: Vec<Vec<u8>> = inputs.iter().map(|(_, raw)| raw.clone()).collect();
    let Some(relayed) = python_relay(&raws) else {
        eprintln!("skipped: python3 is not on PATH, so the relay cannot run");
        return;
    };
    assert_eq!(relayed.len(), inputs.len());
    for ((name, raw), want) in inputs.iter().zip(&relayed) {
        assert_eq!(&escaped(raw), want, "{name}");
    }
}

/// A `--format` value that clap rejects and echoes on stderr.
const HOSTILE: &str = "a%b\rc\n::error::d";

fn usage_stderr(vars: &[(&str, &str)]) -> String {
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
    for (key, value) in vars {
        cmd = cmd.env(key, value);
    }
    let assert = cmd.assert().code(2);
    String::from_utf8(assert.get_output().stderr.clone()).expect("UTF-8 stderr")
}

#[test]
fn a_usage_error_is_escaped_once_for_the_job_log() {
    let err = usage_stderr(&[("GITHUB_ACTIONS", "true")]);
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
    let err = usage_stderr(&[]);
    assert!(err.contains("'a%b\rc\n::error::d'"), "{err:?}");
}

/// The Action relays the stderr of a binary that fails its version gate and escapes it
/// itself, so that binary must write it raw, or the text is escaped twice.
#[test]
fn a_relayed_stderr_is_written_raw_under_github_actions() {
    let err = usage_stderr(&[("GITHUB_ACTIONS", "true"), ("SLOPVAC_STDERR_RELAYED", "1")]);
    assert_eq!(err, usage_stderr(&[]));
}

/// Set on the child run of this test binary that panics.
const PANIC_CHILD: &str = "SLOPVAC_TEST_PANIC_CHILD";

/// Does nothing, except in the child that [`a_panic_keeps_the_diagnostics_of_the_default_hook`]
/// starts: there it panics through the escaping hook.
#[test]
fn panic_child() {
    if std::env::var_os(PANIC_CHILD).is_none() {
        return;
    }
    install_panic_hook(true);
    panic!("boom ::error::x %0A");
}

/// The stderr of the child run of this test binary, with `RUST_BACKTRACE` at `backtrace`.
fn child_panic(backtrace: &str) -> String {
    let out = std::process::Command::new(std::env::current_exe().expect("this test binary"))
        .args(["workflow_stderr::panic_child", "--exact", "--nocapture"])
        .env(PANIC_CHILD, "1")
        .env("RUST_BACKTRACE", backtrace)
        .env_remove("RUST_LIB_BACKTRACE")
        .output_fenced()
        .expect("the child runs");
    assert!(!out.status.success(), "the child did not panic");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_panic_keeps_the_diagnostics_of_the_default_hook() {
    let with = child_panic("1");
    assert!(
        with.contains("' panicked at crates/slopvac/tests/it/workflow_stderr.rs:"),
        "{with}"
    );
    assert!(with.contains("\nboom %3A%3Aerror%3A%3Ax %250A\n"), "{with}");
    assert!(with.contains("\nstack backtrace:\n"), "{with}");
    assert!(!with.contains("::error::"), "{with}");
    let without = child_panic("0");
    assert!(
        without.contains(
            "\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n"
        ),
        "{without}"
    );
    assert!(!without.contains("stack backtrace:"), "{without}");
}

/// Under GitHub Actions, escaping can form a granted value from text that holds none: `%`
/// before text becomes `%25` before it. The production stderr stack checks the escaped bytes,
/// so the final stderr holds the marker, not the value.
#[test]
fn escaping_forms_no_granted_value_in_the_final_stderr() {
    const VALUE: &str = "%25zq-escape-grant-7";
    register(&[("ESCAPEV".to_owned(), EnvValue::from(VALUE.to_owned()))]);
    let actions = MapEnv::new(&[("GITHUB_ACTIONS", "true")], false);
    let mut err = Vec::new();
    let _ = main_with_io(
        ["slopvac", "lint", "--format", "%zq-escape-grant-7", "a.md"],
        &actions,
        &mut Vec::new(),
        &mut err,
    );
    let err = String::from_utf8(err).expect("UTF-8 stderr");
    assert!(err.contains("[redacted:ESCAPEV]"), "{err:?}");
    assert!(!err.contains(VALUE), "{err:?}");
}

/// Set on the child run of this test binary that panics with a granted value: `plain` or
/// `actions`.
const GRANT_PANIC_CHILD: &str = "SLOPVAC_TEST_GRANT_PANIC_CHILD";

/// The value granted in the plain child; its payload holds the value itself.
const PLAIN_GRANT: &str = "plain-panic-grant-5e1";

/// The value granted in the Actions child; its payload holds the text that escapes to it.
const ACTIONS_GRANT: &str = "%25zq-panic-grant-5e1";

/// Does nothing, except in the child that [`an_uncontained_panic_reports_no_granted_value`]
/// starts: there it grants a value, installs the hooks that `main` installs, through the one
/// function `main` calls, and panics.
#[test]
fn grant_panic_child() {
    let Some(mode) = std::env::var_os(GRANT_PANIC_CHILD) else {
        return;
    };
    let actions = mode == "actions";
    let value = if actions { ACTIONS_GRANT } else { PLAIN_GRANT };
    register(&[("PANICV".to_owned(), EnvValue::from(value.to_owned()))]);
    let env = if actions {
        MapEnv::new(&[("GITHUB_ACTIONS", "true")], false)
    } else {
        MapEnv::default()
    };
    install_binary_panic_hooks(&env);
    let payload = if actions {
        "%zq-panic-grant-5e1"
    } else {
        PLAIN_GRANT
    };
    panic!("boom {payload} end");
}

/// An uncontained panic, in either mode, reports the marker of a granted value and never the
/// value: outside GitHub Actions the hook redacts, and under it the escaped report is checked.
#[test]
fn an_uncontained_panic_reports_no_granted_value() {
    for (mode, value) in [("plain", PLAIN_GRANT), ("actions", ACTIONS_GRANT)] {
        let out = std::process::Command::new(std::env::current_exe().expect("this test binary"))
            .args([
                "workflow_stderr::grant_panic_child",
                "--exact",
                "--nocapture",
            ])
            .env(GRANT_PANIC_CHILD, mode)
            .env("RUST_BACKTRACE", "0")
            .env_remove("RUST_LIB_BACKTRACE")
            .env_remove("GITHUB_ACTIONS")
            .output_fenced()
            .expect("the child runs");
        assert!(!out.status.success(), "the {mode} child did not panic");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("\nboom [redacted:PANICV] end\n"),
            "{mode}: {err}"
        );
        assert!(!err.contains(value), "{mode}: {err}");
    }
}

/// `main` installs the panic hooks of [`an_uncontained_panic_reports_no_granted_value`] first and
/// in every mode: the call is a statement of its own in the body of `main`, inside no condition.
/// The release binary has no switch that makes it panic, so this checks its source.
#[test]
fn main_installs_the_panic_hooks_unconditionally() {
    let source = include_str!("../../src/main.rs");
    let body = source
        .split_once("fn main() -> std::process::ExitCode {\n")
        .and_then(|(_, rest)| rest.split_once("\n}\n"))
        .map(|(body, _)| body)
        .expect("main.rs has fn main");
    let code: Vec<&str> = body
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect();
    assert_eq!(
        code,
        [
            "    slopvac_plugins::launch::intercept_for_users();",
            "    slopvac_cli::workflow_stderr::install_binary_panic_hooks(&slopvac_cli::SystemEnv);",
            "    slopvac_cli::main_with(std::env::args_os(), &slopvac_cli::SystemEnv)",
        ],
        "{body}"
    );
}
