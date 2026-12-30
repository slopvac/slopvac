//! `slopvac lsp` frames standard input with bounded reads: a hostile `Content-Length` or
//! header ends the process with exit 2 and a code, never an abort, a panic or a huge
//! allocation (CWE-400, CWE-789).
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]
#![allow(clippy::panic, reason = "test code: a timeout fails the test")]

use crate::support;
use slopvac_fs::fork_fence::FencedCommand as _;

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(30);

/// What a child printed and how it ended.
struct Ran {
    code: Option<i32>,
    stderr: String,
}

impl Ran {
    fn code(self, want: i32) -> Self {
        assert_eq!(self.code, Some(want), "stderr: {}", self.stderr);
        self
    }

    fn stderr_has(self, text: &str) -> Self {
        assert!(self.stderr.contains(text), "stderr: {}", self.stderr);
        self
    }

    fn stderr_lacks(self, text: &str) -> Self {
        assert!(!self.stderr.contains(text), "stderr: {}", self.stderr);
        self
    }
}

// This uses `std::process`, not `assert_cmd` or snapbox: snapbox 1.2.2 joins its stdin
// writer before it waits (`cmd.rs:409`, "Finish writing stdin before waiting"), so a child
// that stops reading would hang the test with no deadline. The departure is recorded in
// `docs/engineering.md`.
/// Run `cmd` with `input` on its standard input. The deadline starts before the first
/// write, and the writer and both readers run on threads, so a child that stops reading
/// cannot hold the test past `limit`: the exact child is killed and the test fails.
fn run_within(mut cmd: Command, input: Vec<u8>, limit: Duration) -> Ran {
    let deadline = Instant::now() + limit;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_fenced()
        .expect("child starts");
    let mut stdin = child.stdin.take().expect("piped stdin");
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    // A write that fails because the child exited is not an error of the test.
    let writer = thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let out = thread::spawn(move || {
        let mut sink = Vec::new();
        let _ = stdout.read_to_end(&mut sink);
    });
    let (tx, rx) = mpsc::channel();
    let err = thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stderr.read_to_end(&mut text);
        let _ = tx.send(String::from_utf8_lossy(&text).into_owned());
    });
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait on the child") {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().expect("kill the timed-out child");
            child.wait().expect("reap the killed child");
            let _ = (writer.join(), out.join(), err.join());
            panic!("the child did not finish within {limit:?} and was killed (timeout)");
        }
        thread::sleep(Duration::from_millis(10));
    };
    // The child is gone, so every pipe is at its end and the threads finish.
    let _ = (writer.join(), out.join());
    let stderr = rx.recv().expect("stderr reader reports");
    let _ = err.join();
    Ran {
        code: status.code(),
        stderr,
    }
}

fn lsp(input: &[u8]) -> Ran {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_slopvac"));
    cmd.arg("lsp")
        .current_dir(support::neutral_dir())
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .env_remove("SLOPVAC_LOG");
    run_within(cmd, input.to_vec(), LIMIT)
}

fn frame(body: &str) -> Vec<u8> {
    let mut out = b"Content-Length: ".to_vec();
    out.extend_from_slice(body.len().to_string().as_bytes());
    out.extend_from_slice(b"\r\n\r\n");
    out.extend_from_slice(body.as_bytes());
    out
}

const INITIALIZE: &str =
    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#;
const INITIALIZED: &str = r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#;
const SHUTDOWN: &str = r#"{"jsonrpc":"2.0","id":2,"method":"shutdown","params":null}"#;
const EXIT: &str = r#"{"jsonrpc":"2.0","method":"exit","params":null}"#;

fn session(parts: &[&str]) -> Vec<u8> {
    parts.iter().flat_map(|p| frame(p)).collect()
}

#[test]
fn a_valid_session_still_exits_zero() {
    lsp(&session(&[INITIALIZE, INITIALIZED, SHUTDOWN, EXIT]))
        .code(0)
        .stderr_lacks("panicked at");
}

#[test]
fn exit_without_shutdown_still_exits_one() {
    lsp(&session(&[INITIALIZE, INITIALIZED, EXIT])).code(1);
}

#[test]
fn heavy_a_hostile_length_before_the_handshake_is_a_protocol_error() {
    for length in [
        "68157441",
        "3000000000",
        "18446744073709551615",
        "18446744073709551616",
    ] {
        let input = format!("Content-Length: {length}\r\n\r\n");
        lsp(input.as_bytes())
            .code(2)
            .stderr_has("lsp-protocol-error")
            .stderr_lacks("panicked at");
    }
}

#[test]
fn a_hostile_length_after_the_handshake_is_an_io_failure() {
    let mut input = session(&[INITIALIZE, INITIALIZED]);
    input.extend_from_slice(b"Content-Length: 3000000000\r\n\r\n");
    lsp(&input)
        .code(2)
        .stderr_has("lsp-io-failed")
        .stderr_has("invalid data")
        .stderr_lacks("panicked at");
}

/// A well-formed notification whose `params` array holds more separators than the value
/// budget allows, in about 2 MiB.
fn too_many_values() -> Vec<u8> {
    let items = vec!["0"; (1 << 20) + 1].join(",");
    frame(&format!(
        r#"{{"jsonrpc":"2.0","method":"x","params":[{items}]}}"#
    ))
}

#[test]
fn a_message_over_the_value_budget_in_a_running_session_is_an_io_failure() {
    let mut input = session(&[INITIALIZE, INITIALIZED]);
    input.extend_from_slice(&too_many_values());
    lsp(&input)
        .code(2)
        .stderr_has("lsp-io-failed")
        .stderr_lacks("panicked at");
}

/// A well-formed notification named `method` whose `params` array is over the value budget.
fn oversized(method: &str) -> String {
    let items = vec!["0"; (1 << 20) + 1].join(",");
    format!(r#"{{"jsonrpc":"2.0","method":"{method}","params":[{items}]}}"#)
}

/// The `initialized` notification is oversized but otherwise valid, and a normal `shutdown`
/// and `exit` follow. Without the bound the session would exit 0; with it the read in the
/// handshake refuses the frame with a protocol error.
#[test]
fn an_oversized_initialized_is_a_protocol_error() {
    let mut input = session(&[INITIALIZE]);
    input.extend_from_slice(&frame(&oversized("initialized")));
    input.extend_from_slice(&session(&[SHUTDOWN, EXIT]));
    lsp(&input)
        .code(2)
        .stderr_has("lsp-protocol-error")
        .stderr_lacks("panicked at");
}

/// An oversized `exit` after a valid `shutdown` is refused too; bypassing the bound would
/// exit 0.
#[test]
fn an_oversized_exit_after_shutdown_is_refused() {
    let mut input = session(&[INITIALIZE, INITIALIZED, SHUTDOWN]);
    input.extend_from_slice(&frame(&oversized("exit")));
    lsp(&input)
        .code(2)
        .stderr_has("lsp-protocol-error")
        .stderr_lacks("panicked at");
}

#[test]
fn an_endless_header_line_is_refused() {
    let mut input = vec![b'a'; 1 << 20];
    input.extend_from_slice(b"\r\n\r\n");
    lsp(&input)
        .code(2)
        .stderr_has("lsp-protocol-error")
        .stderr_lacks("panicked at");
}

#[test]
fn an_error_never_quotes_the_client() {
    let mut input = session(&[INITIALIZE, INITIALIZED]);
    input.extend_from_slice(&frame("{\"secret-token\": not json"));
    lsp(&input)
        .code(2)
        .stderr_has("lsp-io-failed")
        .stderr_lacks("secret-token");
}

/// A child that never reads standard input fails by timeout and is killed, rather than
/// hanging the test on a 1 MiB write.
#[cfg(unix)]
#[test]
#[should_panic(expected = "timeout")]
fn nightly_a_child_that_never_reads_stdin_fails_by_timeout() {
    let mut cmd = Command::new("sleep");
    cmd.arg("60");
    run_within(cmd, vec![b'a'; 1 << 20], Duration::from_secs(2));
}
