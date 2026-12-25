//! The terms reference example binary.
//!
//! These tests run the `slopvac_terms_reference` example, which they build inside the run. They
//! live in their own test binary so that a nextest setup script prebuilds the example only for
//! them; the page tests in `reference.rs` never need it.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::ffi::OsStr;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use slopvac_terms::reference_pages;

fn page() -> String {
    let pages = reference_pages();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].0, "terms/index.md");
    pages[0].1.clone()
}

/// The cargo profile this test binary was built with, from its path: `target/<dir>/deps/<test>`
/// in cargo's older layout, `target/<dir>/build/<package>/<hash>/out/<test>` in the newer one,
/// where `debug` is the `dev` profile.
fn profile() -> String {
    let exe = std::env::current_exe().unwrap();
    let layer = exe
        .ancestors()
        .find(|a| a.file_name().is_some_and(|n| n == "deps" || n == "build"))
        .expect("the test binary sits under a `deps` or `build` directory");
    let dir = layer.parent().unwrap().file_name().unwrap();
    match dir.to_str().unwrap() {
        "debug" => "dev".to_owned(),
        other => other.to_owned(),
    }
}

/// Run the example with `args`. It holds a lock that every test in this file
/// takes, and builds the example under it.
///
/// Each test process builds the example, and cargo replaces the executable
/// on every build, even when nothing changed: it removes the file and links
/// it again. Without the lock, a build in a parallel test process can remove
/// the file just as another test starts it, and the start fails with
/// `NotFound`.
fn run_example(args: &[&OsStr]) -> Output {
    let lock =
        File::create(Path::new(env!("CARGO_TARGET_TMPDIR")).join("slopvac-terms-example.lock"))
            .unwrap();
    lock.lock().unwrap();
    Command::new(example()).args(args).output_fenced().unwrap()
}

/// Build the example with the test's own profile and return the executable
/// path that cargo reports, so any profile or target directory works. Building
/// here also covers `cargo test --test reference`, which skips examples.
/// Call it only while holding the lock in [`run_example`].
fn example() -> PathBuf {
    static BUILT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BUILT
        .get_or_init(|| {
            let output = Command::new(env!("CARGO"))
                .args(["build", "--quiet", "--example", "slopvac_terms_reference"])
                .args(["--profile", &profile(), "--message-format=json"])
                .args([
                    "--manifest-path",
                    concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"),
                ])
                .output_fenced()
                .unwrap();
            assert!(output.status.success(), "building the example failed");
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                .filter(|m| {
                    m["reason"] == "compiler-artifact"
                        && m["target"]["name"] == "slopvac_terms_reference"
                })
                .find_map(|m| m["executable"].as_str().map(PathBuf::from))
                .expect("cargo reported no executable for the example")
        })
        .clone()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("slopvac-terms-ref-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_example_writes_terms_index_md_under_the_out_dir() {
    let out = scratch("write");
    assert!(run_example(&[out.as_os_str()]).status.success());
    let written = std::fs::read_to_string(out.join("terms/index.md")).unwrap();
    assert_eq!(written, page());
    // Running again over existing output succeeds and rewrites the page.
    assert!(run_example(&[out.as_os_str()]).status.success());
    std::fs::remove_dir_all(&out).unwrap();
}

#[test]
fn the_example_fails_without_writing_when_the_out_dir_is_a_file() {
    let dir = scratch("io-failure");
    let blocker: &Path = &dir.join("not-a-dir");
    std::fs::write(blocker, "x").unwrap();
    let output = run_example(&[blocker.as_os_str()]);
    assert!(!output.status.success());
    assert!(!String::from_utf8_lossy(&output.stderr).is_empty());
    assert_eq!(std::fs::read_to_string(blocker).unwrap(), "x");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_example_needs_an_out_dir_argument() {
    let output = run_example(&[]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("usage: slopvac_terms_reference <out-dir>")
    );
}
