//! `slopvac lsp` answers a document over the 64 MiB cap with the `document-too-large`
//! diagnostic and keeps the session (policies.md, section 3, document cap in the language
//! server). The test drives the real stdio transport and asserts on the JSON-RPC frames.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "the shared support module expects a working fixture"
)]

use std::fs;
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

use crate::support;
use support::lsp::{Server, TestResult};

const CAP: usize = 64 * 1024 * 1024;
const SLOPPY: &str = "# Title\n\nWe leverage a robust, seamless solution to delve into the data.\n";

fn open(server: &mut Server, uri: &str, text: &str) -> TestResult {
    server.notify(
        "textDocument/didOpen",
        &json!({"textDocument": {"uri": uri, "languageId": "markdown", "version": 1, "text": text}}),
    )
}

fn published(server: &Server, uri: &str) -> TestResult<Value> {
    let frame = server.wait_for(|m| {
        m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri
    })?;
    Ok(frame["params"]["diagnostics"].clone())
}

/// A document one byte over the cap gets one `document-too-large` diagnostic and no finding,
/// the session stays up, and a later document is linted and the shutdown exits with success.
#[test]
fn nightly_a_document_over_the_cap_is_refused_and_the_session_stays_up() -> TestResult {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n")?;
    let root = dir.path().canonicalize()?;
    let big = format!("file://{}/big.md", root.display());
    let small = format!("file://{}/small.md", root.display());
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_slopvac"));
    cmd.arg("lsp").current_dir(&root);
    let mut server = Server::spawn(cmd, &json!({}), Duration::from_secs(60))?;

    open(&mut server, &big, &"a".repeat(CAP + 1))?;
    let refused = published(&server, &big)?;
    let codes: Vec<&Value> = refused
        .as_array()
        .unwrap()
        .iter()
        .map(|d| &d["code"])
        .collect();
    assert_eq!(codes, [&json!("document-too-large")], "{refused}");

    open(&mut server, &small, SLOPPY)?;
    let linted = published(&server, &small)?;
    assert!(!linted.as_array().unwrap().is_empty(), "{linted}");
    server.finish()
}
