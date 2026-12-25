//! The workspace's `clippy.toml` refuses a bare spawn: `Command::spawn`, `Command::output` and
//! `Command::status` fire `clippy::disallowed_methods` outside the fork fence, so no spawn can
//! bypass the fence unnoticed.
//!
//! The test runs Clippy with the workspace configuration on a fixture crate and reads the
//! diagnostics from Clippy's JSON output. The fixture calls each method once, in a function of
//! its own, and a control function calls methods of the same names on another type. Each
//! diagnostic is charged to the fixture function that holds it, and the test requires one per
//! method by name, so a call that goes missing fails the test instead of shrinking it.

use std::collections::BTreeMap;
use std::path::Path;

use slopvac_fs::fork_fence::FencedCommand as _;

const FIXTURE: &str = "\
use std::process::Command;

/// Methods named like the refused ones on another type, which the lint leaves alone.
pub struct Local;

impl Local {
    pub fn spawn(&self) {}
    pub fn output(&self) {}
    pub fn status(&self) {}
}

pub fn control() {
    Local.spawn();
    Local.output();
    Local.status();
    let _ = Command::new(\"true\").arg(\"x\").get_program();
}

pub fn bare_spawn() -> std::io::Result<std::process::Child> {
    Command::new(\"true\").spawn()
}

pub fn bare_output() -> std::io::Result<std::process::Output> {
    Command::new(\"true\").output()
}

pub fn bare_status() -> std::io::Result<std::process::ExitStatus> {
    Command::new(\"true\").status()
}
";

/// The top-level fixture function at or above the 1-based `line`, or `None` above the first.
fn function_at(line: u64) -> Option<&'static str> {
    FIXTURE
        .lines()
        .zip(1..)
        .take_while(|&(_, n)| n <= line)
        .filter_map(|(l, _)| l.strip_prefix("pub fn "))
        .filter_map(|rest| rest.split('(').next())
        .last()
}

#[test]
fn clippy_refuses_a_bare_spawn_output_and_status() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // Under the workspace, so the fixture builds with the workspace's pinned toolchain.
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    // Its own `[workspace]`, so Cargo does not take it for a member of this one.
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"bare-spawn\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[workspace]\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("src/lib.rs"), FIXTURE).unwrap();

    let out = std::process::Command::new(env!("CARGO"))
        .args(["clippy", "--quiet", "--offline", "--message-format=json"])
        .current_dir(dir.path())
        .env("CARGO_TARGET_DIR", dir.path().join("target"))
        .env("CLIPPY_CONF_DIR", &workspace)
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .output_fenced()
        .unwrap();
    assert!(
        out.status.success(),
        "clippy failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // The fixture function of each diagnostic, and the method it names.
    let mut fired: BTreeMap<Option<&str>, Vec<String>> = BTreeMap::new();
    for m in out
        .stdout
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_slice::<serde_json::Value>(l).unwrap())
        .filter(|m| m["reason"] == "compiler-message")
        .map(|m| m["message"].clone())
        .filter(|m| m["code"]["code"] == "clippy::disallowed_methods")
    {
        let line = m["spans"][0]["line_start"].as_u64().unwrap();
        let text = m["message"].as_str().unwrap();
        let method = text.split('`').nth(1).unwrap_or(text).to_owned();
        fired.entry(function_at(line)).or_default().push(method);
    }
    let one = |method: &str| vec![format!("std::process::Command::{method}")];
    let expected = BTreeMap::from([
        (Some("bare_output"), one("output")),
        (Some("bare_spawn"), one("spawn")),
        (Some("bare_status"), one("status")),
    ]);
    assert_eq!(fired, expected);
}
