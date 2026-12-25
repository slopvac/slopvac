//! `take_stdout` keeps the frame stream private: after it, a write to descriptor 1 by this
//! process or by a child that inherits it reaches standard error, and only frames reach the
//! original standard output (P14). This binary holds one test, because the test points the
//! process's descriptors 1 and 2 at pipes.
#![cfg(unix)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::process::Command;

#[test]
fn after_take_stdout_only_frames_reach_the_original_stdout() {
    let saved_out = std::io::stdout().as_fd().try_clone_to_owned().unwrap();
    let saved_err = std::io::stderr().as_fd().try_clone_to_owned().unwrap();
    let (mut out_read, out_write) = std::io::pipe().unwrap();
    let (mut err_read, err_write) = std::io::pipe().unwrap();
    rustix::stdio::dup2_stdout(&out_write).unwrap();
    rustix::stdio::dup2_stderr(&err_write).unwrap();
    drop((out_write, err_write));

    let mut frames = slopvac_plugin::take_stdout().unwrap();
    std::io::stdout().write_all(b"from the process\n").unwrap();
    std::io::stdout().flush().unwrap();
    let child = Command::new("sh")
        .args(["-c", "echo from a child"])
        .status_fenced()
        .unwrap();
    frames.write_all(b"FRAME").unwrap();
    drop(frames);

    // Put the test's own streams back; that closes the last write ends of both pipes.
    rustix::stdio::dup2_stdout(&saved_out).unwrap();
    rustix::stdio::dup2_stderr(&saved_err).unwrap();
    let (mut stdout, mut stderr) = (String::new(), String::new());
    out_read.read_to_string(&mut stdout).unwrap();
    err_read.read_to_string(&mut stderr).unwrap();

    assert!(child.success());
    assert_eq!(stdout, "FRAME");
    assert_eq!(stderr, "from the process\nfrom a child\n");
}
