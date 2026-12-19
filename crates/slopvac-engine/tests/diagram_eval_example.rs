//! The `diagram_eval` example reads capped regular files and escapes what it prints to stderr.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(missing_docs, reason = "test crate: nothing public to document")]

use std::process::{Command, Output};

/// Runs the example through Cargo, which rebuilds it when its source changed; the test
/// harness does not build examples on its own.
fn run(arg: &std::ffi::OsStr) -> Output {
    use std::io::Read;
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    let mut child = Command::new(env!("CARGO"))
        .args(["run", "-q", "--locked", "-p", "slopvac-engine"])
        .args(["--example", "diagram_eval", "--"])
        .arg(arg)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run diagram_eval");
    // A reader that blocks on a FIFO must fail the test, not hang it. The build is a no-op
    // after the first run, so the deadline covers a cold build too.
    let deadline = Instant::now() + Duration::from_secs(600);
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll") {
            break status;
        }
        if Instant::now() > deadline {
            child.kill().expect("kill the child this test started");
            child.wait().expect("reap");
            panic!("diagram_eval did not exit within the deadline");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    child
        .stdout
        .take()
        .unwrap()
        .read_to_end(&mut stdout)
        .unwrap();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_end(&mut stderr)
        .unwrap();
    Output {
        status,
        stdout,
        stderr,
    }
}

#[test]
fn stderr_escapes_control_characters_in_a_path() {
    use std::os::unix::ffi::OsStrExt;
    let out = run(std::ffi::OsStr::from_bytes(b"\x1b[31mmissing.txt"));
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(!err.contains('\u{1b}'), "raw escape in stderr: {err:?}");
    assert!(err.contains("\\u{1b}"), "escape not shown: {err:?}");
}

#[test]
fn a_fifo_is_refused_instead_of_read() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("pipe.md");
    let status = Command::new("mkfifo").arg(&fifo).status().unwrap();
    assert!(status.success());
    let out = run(fifo.as_os_str());
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

#[test]
fn a_file_over_the_cap_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let big = dir.path().join("big.md");
    let file = std::fs::File::create(&big).unwrap();
    file.set_len(slopvac_engine::MAX_FILE_BYTES + 1).unwrap();
    let out = run(big.as_os_str());
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}
