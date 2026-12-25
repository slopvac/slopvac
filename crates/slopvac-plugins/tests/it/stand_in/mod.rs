//! A native stand-in that reports the name it was started under. A script
//! cannot show that name: the kernel starts a script with its own path.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// C source that prints `argv[0]` exactly, then exits 0.
const PRINT_ARGV0: &str = r"
#include <stdio.h>
int main(int argc, char **argv) {
    (void)argc;
    fputs(argv[0], stdout);
    return 0;
}
";

/// C source that answers a credential request only when `argv[0]` is exactly `EXPECTED`.
const CREDENTIAL_FOR_NAME: &str = r#"
#include <stdio.h>
#include <string.h>
int main(int argc, char **argv) {
    (void)argc;
    if (strcmp(argv[0], "EXPECTED") != 0) return 1;
    puts("{\"ServerURL\":\"ghcr.io\",\"Username\":\"bob\",\"Secret\":\"tok\"}");
    return 0;
}
"#;

fn compile(dir: &Path, source: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let c = dir.join("tool.c");
    let tool = dir.join("tool");
    std::fs::write(&c, source).unwrap();
    let built = std::process::Command::new("cc")
        .arg("-o")
        .arg(&tool)
        .arg(&c)
        .status_fenced()
        .expect("a C compiler (`cc`, which Rust links with) builds the stand-in");
    assert!(built.success(), "cc failed: {built:?}");
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    tool
}

/// In `dir`: a native `tool` that prints its `argv[0]`, and a link `link` to it.
/// Returns the link.
#[allow(dead_code, reason = "each test binary uses some of these")]
pub(crate) fn argv0_printer(dir: &Path, link: &str) -> PathBuf {
    compile(dir, PRINT_ARGV0);
    let path = dir.join(link);
    std::os::unix::fs::symlink("tool", &path).unwrap();
    path
}

/// In `dir`: a native `tool` that answers with a credential only when started as
/// `expected`, and a link `expected` to it. Returns the link.
#[allow(dead_code, reason = "each test binary uses some of these")]
pub(crate) fn credential_helper(dir: &Path, expected: &str) -> PathBuf {
    compile(dir, &CREDENTIAL_FOR_NAME.replace("EXPECTED", expected));
    let path = dir.join(expected);
    std::os::unix::fs::symlink("tool", &path).unwrap();
    path
}
