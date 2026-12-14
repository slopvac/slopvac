//! `slopvac lsp` frames standard input with bounded reads: a hostile `Content-Length` or
//! header ends the process with exit 2 and a code, never an abort, a panic or a huge
//! allocation (CWE-400, CWE-789).
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

mod support;

use std::time::Duration;

use assert_cmd::Command;
use predicates::prelude::*;

const LIMIT: Duration = Duration::from_secs(30);

fn lsp(input: &[u8]) -> assert_cmd::assert::Assert {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    cmd.arg("lsp")
        .current_dir(support::neutral_dir())
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .env_remove("SLOPVAC_LOG")
        .timeout(LIMIT)
        .write_stdin(input.to_vec())
        .assert()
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
        .stderr(predicate::str::contains("panicked at").not());
}

#[test]
fn exit_without_shutdown_still_exits_one() {
    lsp(&session(&[INITIALIZE, INITIALIZED, EXIT])).code(1);
}

#[test]
fn a_hostile_length_before_the_handshake_is_a_protocol_error() {
    for length in [
        "67108865",
        "3000000000",
        "18446744073709551615",
        "18446744073709551616",
    ] {
        let input = format!("Content-Length: {length}\r\n\r\n");
        lsp(input.as_bytes())
            .code(2)
            .stderr(predicate::str::contains("lsp-protocol-error"))
            .stderr(predicate::str::contains("panicked at").not());
    }
}

#[test]
fn a_hostile_length_after_the_handshake_is_an_io_failure() {
    let mut input = session(&[INITIALIZE, INITIALIZED]);
    input.extend_from_slice(b"Content-Length: 3000000000\r\n\r\n");
    lsp(&input)
        .code(2)
        .stderr(predicate::str::contains("lsp-io-failed"))
        .stderr(predicate::str::contains("frame too large"))
        .stderr(predicate::str::contains("panicked at").not());
}

#[test]
fn an_endless_header_line_is_refused() {
    let mut input = vec![b'a'; 1 << 20];
    input.extend_from_slice(b"\r\n\r\n");
    lsp(&input)
        .code(2)
        .stderr(predicate::str::contains("lsp-protocol-error"))
        .stderr(predicate::str::contains("panicked at").not());
}

#[test]
fn an_error_never_quotes_the_client() {
    let mut input = session(&[INITIALIZE, INITIALIZED]);
    input.extend_from_slice(&frame("{\"secret-token\": not json"));
    lsp(&input)
        .code(2)
        .stderr(predicate::str::contains("lsp-io-failed"))
        .stderr(predicate::str::contains("secret-token").not());
}
