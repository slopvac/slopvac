//! A refused `--config` file shows the label that every other config failure shows
//! (policies.md, section 1.7): `<external>/<file name>` when the file the read reaches is
//! outside the working directory, also when the name goes through `link/..`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Output;

use snapbox::cmd::{Command, cargo_bin};

fn slopvac(dir: &Path, args: &[&str]) -> Output {
    Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

/// `work/link` points at `outside/dir`, so `link/..` is `outside`, where `x.toml` has an
/// unknown key on line 2. A `x.toml` also sits in `work`, as a lexical fold would find it.
fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let guard = tempfile::tempdir().unwrap();
    let root = guard.path().canonicalize().unwrap();
    let work = root.join("work");
    fs::create_dir_all(root.join("outside/dir")).unwrap();
    fs::create_dir(&work).unwrap();
    fs::write(work.join("in.md"), "Hello.\n").unwrap();
    let bad = "schema_version = 3\nbogus = 1\n";
    fs::write(root.join("outside/x.toml"), bad).unwrap();
    fs::write(work.join("x.toml"), bad).unwrap();
    symlink(root.join("outside/dir"), work.join("link")).unwrap();
    (guard, work)
}

fn first_location(err: &str) -> &str {
    err.lines().find(|l| l.starts_with(" --> ")).unwrap_or("")
}

#[test]
fn a_rejected_config_behind_link_dotdot_shows_its_physical_label() {
    let (_guard, work) = fixture();
    let out = slopvac(&work, &["lint", "--config", "link/../x.toml", "in.md"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "stderr: {err}");
    assert!(err.contains("error[config-unknown-key]:"), "stderr: {err}");
    assert_eq!(first_location(&err), " --> <external>/x.toml:2:1", "{err}");
}

#[test]
fn a_rejected_config_outside_the_working_directory_shows_the_external_label() {
    let (_guard, work) = fixture();
    let out = slopvac(&work, &["lint", "--config", "../outside/x.toml", "in.md"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(first_location(&err), " --> <external>/x.toml:2:1", "{err}");
}

#[test]
fn a_rejected_config_inside_the_working_directory_keeps_its_name() {
    let (_guard, work) = fixture();
    let out = slopvac(&work, &["lint", "--config", "x.toml", "in.md"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(first_location(&err), " --> x.toml:2:1", "{err}");
}

#[test]
fn a_rejected_config_below_the_working_directory_shows_its_project_relative_path() {
    let (_guard, work) = fixture();
    fs::create_dir(work.join("sub")).unwrap();
    fs::write(work.join("sub/x.toml"), "schema_version = 3\nbogus = 1\n").unwrap();
    let out = slopvac(&work, &["lint", "--config", "sub/x.toml", "in.md"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(first_location(&err), " --> sub/x.toml:2:1", "{err}");
}
