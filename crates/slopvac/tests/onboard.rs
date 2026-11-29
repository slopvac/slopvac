//! `slopvac onboard` through the built binary: the agent onboarding text, as 2.x printed it.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::Path;

use snapbox::cmd::{Command, cargo_bin};

/// What 2.x printed: `steering.ONBOARD_TEXT`, which ends in a line feed, and the line feed
/// that `click.echo` adds after it.
const ONBOARD: &str = concat!(
    "# Slopvac agent setup\n",
    "\n",
    "Run `slopvac init` for generic `AGENTS.md` steering. Add `--harness <name>`,\n",
    "once per harness, to write that harness's steering and its `slopvac-prose`\n",
    "skill instead. `slopvac setup --list` names the harnesses, and\n",
    "`slopvac setup <harness>` installs one into an existing project. The managed\n",
    "block stays intentionally small.\n",
    "\n",
    "Run `slopvac prime` whenever you need the current detailed lint workflow.\n",
    "\n",
);

fn slopvac(dir: &Path) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
}

#[test]
fn a_config_that_does_not_parse_does_not_stop_onboard() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), "{{{ not toml").unwrap();
    let out = slopvac(dir.path()).arg("onboard").output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout.as_slice(), ONBOARD.as_bytes());
}

#[test]
fn onboard_refuses_an_argument_as_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let out = slopvac(dir.path())
        .args(["onboard", "extra"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.starts_with("error[usage]: "), "{stderr}");
}

mod compat {
    mod preserve {
        use super::super::*;

        /// Compat: cmd:onboard
        #[test]
        fn onboard_exits_0_and_writes_nothing_to_stderr() {
            let dir = tempfile::tempdir().unwrap();
            let out = slopvac(dir.path()).arg("onboard").output().unwrap();
            assert_eq!(out.status.code(), Some(0));
            assert_eq!(String::from_utf8_lossy(&out.stderr), "");
        }

        /// Compat: behavior:onboard-output
        #[test]
        fn onboard_prints_the_agent_onboarding_text() {
            let dir = tempfile::tempdir().unwrap();
            let out = slopvac(dir.path()).arg("onboard").output().unwrap();
            // The bytes are compared as they are, so a CRLF line ending fails.
            assert_eq!(out.stdout.as_slice(), ONBOARD.as_bytes());
        }
    }
}
