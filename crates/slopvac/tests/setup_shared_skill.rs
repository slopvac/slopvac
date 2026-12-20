//! `slopvac setup` refuses, before any write, a layout where the steering file is the
//! shared skill that the command keeps; `slopvac init --no-skills` ignores a skill path
//! that cannot exist.

use std::fs;
use std::path::Path;

use snapbox::cmd::{Command, cargo_bin};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn slopvac(dir: &Path) -> Command {
    Command::new(cargo_bin!("slopvac"))
        .env_remove("SLOPVAC_OFFLINE")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .current_dir(dir)
}

#[cfg(unix)]
#[test]
fn a_retained_skill_that_is_the_steering_file_is_refused_with_its_path() -> TestResult {
    let dir = tempfile::tempdir()?;
    let setup = slopvac(dir.path()).args(["setup", "agents"]).output()?;
    assert_eq!(setup.status.code(), Some(0));
    let skill = ".agents/skills/slopvac-prose/SKILL.md";
    fs::remove_file(dir.path().join("AGENTS.md"))?;
    std::os::unix::fs::symlink(skill, dir.path().join("AGENTS.md"))?;
    fs::write(
        dir.path().join("AGENTS.override.md"),
        "<!-- slopvac:begin -->\nx\n<!-- slopvac:end -->\n",
    )?;
    let before = fs::read(dir.path().join(skill))?;
    let out = slopvac(dir.path())
        .args(["setup", "agents", "--no-skill"])
        .output()?;
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains(skill));
    assert_eq!(fs::read(dir.path().join(skill))?, before);
    Ok(())
}

#[test]
fn init_no_skills_writes_both_files_when_the_skill_directory_is_a_file() -> TestResult {
    let dir = tempfile::tempdir()?;
    fs::create_dir_all(dir.path().join(".agents/skills"))?;
    fs::write(
        dir.path().join(".agents/skills/slopvac-prose"),
        "not a directory",
    )?;
    let out = slopvac(dir.path()).args(["init", "--no-skills"]).output()?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(dir.path().join("slopvac.toml").is_file());
    assert!(dir.path().join("AGENTS.md").is_file());
    Ok(())
}
