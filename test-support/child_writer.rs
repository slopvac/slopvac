//! Writes an executable test fixture from a child process, shared by the test binaries that
//! include it with `#[path = "…/test-support/child_writer.rs"]`.
//!
//! A test that writes a script and then runs it must never hold the script's write
//! descriptor itself. A fork on another test thread (any spawn) copies every open descriptor
//! of this process, and running the script before that child reaches `exec` then fails with
//! `ETXTBSY` ("Text file busy"). Here a short-lived `sh` is the only process with the file
//! open for writing, and it has exited when this function returns.
#![cfg(unix)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::path::Path;
use std::process::Command;

/// Write `content` to `path` byte for byte and mark it executable (mode 0755).
///
/// The shell receives the content and the path as positional parameters, so neither is
/// parsed as shell syntax. Panics unless the child succeeds.
#[allow(
    dead_code,
    clippy::expect_used,
    reason = "each test binary uses some of these; a failed write is a failed test"
)]
pub(crate) fn write_executable(path: &Path, content: &str) {
    let status = Command::new("sh")
        .args(["-c", r#"printf '%s' "$1" > "$2" && chmod 755 "$2""#, "sh"])
        .arg(content)
        .arg(path)
        .status_fenced()
        .expect("`sh` starts to write the fixture");
    assert!(status.success(), "writing {}: {status}", path.display());
}
