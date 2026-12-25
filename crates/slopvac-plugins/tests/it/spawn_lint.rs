//! The workspace's `clippy.toml` refuses a bare spawn: `Command::spawn`, `Command::output` and
//! `Command::status` fire `clippy::disallowed_methods` outside the fork fence, so no spawn can
//! bypass the fence unnoticed.
//!
//! The test runs Clippy with the workspace configuration on a fixture crate that calls each
//! method once, and reads the diagnostics from Clippy's JSON output.

use std::collections::BTreeSet;
use std::path::Path;

use slopvac_fs::fork_fence::FencedCommand as _;

/// One function per refused method, so each diagnostic names the line of its call.
const FIXTURE: &str = "\
use std::process::Command;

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

/// The 1-based lines of the fixture that call a refused method.
fn expected_lines() -> BTreeSet<u64> {
    FIXTURE
        .lines()
        .zip(1..)
        .filter(|(l, _)| {
            [".spawn()", ".output()", ".status()"]
                .iter()
                .any(|m| l.contains(m))
        })
        .map(|(_, n)| n)
        .collect()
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

    let fired: BTreeSet<u64> = out
        .stdout
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_slice::<serde_json::Value>(l).unwrap())
        .filter(|m| m["reason"] == "compiler-message")
        .map(|m| m["message"].clone())
        .filter(|m| m["code"]["code"] == "clippy::disallowed_methods")
        .filter_map(|m| m["spans"][0]["line_start"].as_u64())
        .collect();
    assert_eq!(fired, expected_lines());
}
