//! `slopvac setup` refuses, before any write, a layout where the steering file is the
//! shared skill that the command keeps.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use std::path::Path;

fn slopvac(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env_remove("SLOPVAC_OFFLINE")
        .env("NO_COLOR", "1")
        .current_dir(dir);
    cmd
}

#[cfg(unix)]
#[test]
fn a_retained_skill_that_is_the_steering_file_is_refused_with_its_path() {
    let dir = tempfile::tempdir().unwrap();
    slopvac(dir.path())
        .args(["setup", "agents"])
        .assert()
        .code(0);
    let skill = ".agents/skills/slopvac-prose/SKILL.md";
    fs::remove_file(dir.path().join("AGENTS.md")).unwrap();
    std::os::unix::fs::symlink(skill, dir.path().join("AGENTS.md")).unwrap();
    fs::write(
        dir.path().join("AGENTS.override.md"),
        "<!-- slopvac:begin -->\nx\n<!-- slopvac:end -->\n",
    )
    .unwrap();
    let before = fs::read(dir.path().join(skill)).unwrap();
    slopvac(dir.path())
        .args(["setup", "agents", "--no-skill"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains(skill));
    assert_eq!(fs::read(dir.path().join(skill)).unwrap(), before);
}
