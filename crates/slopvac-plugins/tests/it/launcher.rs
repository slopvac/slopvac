//! The plugin launcher, run directly as the host runs it: limits under an
//! inherited ceiling, and refusals of malformed invocations.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

use crate::common;
use crate::stand_in;
use slopvac_fs::fork_fence::FencedCommand as _;

use std::process::{Command, Output};

use slopvac_plugins::launch::FLAG;

fn launcher() -> &'static str {
    env!("CARGO_BIN_EXE_slopvac-plugin-launcher")
}

/// Run the launcher under `sh`, after `prelude`, with `args` after the flag.
fn run_launcher(prelude: &str, args: &[&str]) -> Output {
    let script = format!("{prelude}\nexec \"$0\" \"$@\"");
    Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg(launcher())
        .arg(FLAG)
        .args(args)
        .env_clear()
        .output_fenced()
        .unwrap()
}

#[test]
fn the_launcher_never_raises_a_hard_limit_already_in_place() {
    let python = common::python();
    let report =
        "import resource as r; print(r.getrlimit(r.RLIMIT_NOFILE), r.getrlimit(r.RLIMIT_CPU))";
    let out = run_launcher(
        // Soft and hard: below what the launcher asks for.
        "ulimit -n 32 && ulimit -t 50",
        &[
            "cpu=100",
            "nofile=64",
            "fsize=1048576",
            "data=536870912",
            "sweep=2000",
            "--",
            python.to_str().unwrap(),
            "-c",
            report,
        ],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(stdout.trim(), "(32, 32) (50, 50)", "{out:?}");
}

/// The descriptor above the lowered open-file limit in the P12 tests.
const HIGH_FD: u32 = 1100;

/// The launcher's open-file limit in the P12 tests.
const NOFILE: u32 = 16;

/// Descriptors left free just below [`NOFILE`]. On musl, `Command::spawn`
/// opens the exec-error pipe (two descriptors) after the limit drops, and the
/// launcher fails closed with `EMFILE` when none is free. glibc and macOS need
/// no descriptor to start the plugin, so there every slot below the limit is
/// taken and no descriptor is free to list the others.
const SPAWN_ROOM: u32 = if cfg!(target_env = "musl") { 2 } else { 0 };

/// Run the launcher, under the open-file limit [`NOFILE`], from a Python
/// process that holds descriptors 3 up to `NOFILE - SPAWN_ROOM` and [`HIGH_FD`], all without
/// close-on-exec, so that each one would reach `program`. The process closes
/// the [`SPAWN_ROOM`] slots below the limit, so that a descriptor the test
/// harness passed in can't take them.
fn run_launcher_holding(program: &[&str]) -> Output {
    const SETUP: &str = r#"
import os, resource, sys
high, fill, limit = int(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])
soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
if soft != resource.RLIM_INFINITY and soft <= high:
    resource.setrlimit(resource.RLIMIT_NOFILE, (high + 1, hard))
src = os.open("/dev/null", os.O_RDONLY)
# os.dup2 makes the new descriptor inheritable and replaces any in its place.
os.dup2(src, high)
os.close(src)
for fd in range(3, fill):
    os.dup2(high, fd)
for fd in range(fill, limit):
    try:
        os.close(fd)
    except OSError:
        pass
os.execv(sys.argv[4], sys.argv[4:])
"#;
    Command::new(common::python())
        .arg("-c")
        .arg(SETUP)
        .arg(HIGH_FD.to_string())
        .arg((NOFILE - SPAWN_ROOM).to_string())
        .arg(NOFILE.to_string())
        .arg(launcher())
        .arg(FLAG)
        .arg("cpu=10")
        .arg(format!("nofile={NOFILE}"))
        .args(["fsize=1048576", "data=536870912", "sweep=2000", "--"])
        .args(program)
        .env_clear()
        .output_fenced()
        .unwrap()
}

/// Threat model P12: the plugin never gets a descriptor numbered above the
/// open-file limit that the launcher sets, while every descriptor below that
/// limit is taken, so no descriptor is free under it to list the others.
///
/// This guards the listing sweep that macOS relies on, and the order that
/// seals the descriptors before the limit drops. On Linux, `close_range`
/// marks the descriptors without the listing fallback of `close_fds`, so this
/// test does not reach that fallback there; the unit tests in `launch` cover
/// the Linux fdinfo check.
#[test]
fn p12_a_descriptor_above_the_lowered_open_file_limit_never_reaches_the_plugin() {
    let out = run_launcher_holding(&["/bin/ls", "/dev/fd/"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    let fds: Vec<&str> = stdout.split_whitespace().collect();
    assert!(
        fds.contains(&"0"),
        "the plugin listed its descriptors: {out:?}"
    );
    assert!(
        !fds.contains(&HIGH_FD.to_string().as_str()),
        "the plugin holds descriptor {HIGH_FD}: {fds:?}"
    );
}

#[test]
fn a_malformed_launcher_invocation_runs_nothing_and_exits_127() {
    let dir = common::scratch("launcher-malformed");
    let marker = dir.join("ran");
    let m = marker.to_str().unwrap();
    let ok = [
        "cpu=5",
        "nofile=64",
        "fsize=10",
        "data=20",
        "sweep=0",
        "--",
        "/usr/bin/touch",
        m,
    ];
    // Each case breaks one part of a valid invocation.
    let cases: Vec<Vec<&str>> = vec![
        ok[..6].to_vec(),                      // no program
        [&ok[..5], &["-"], &ok[6..]].concat(), // no `--`
        [&["cpu=+5"], &ok[1..]].concat(),      // a sign
        [&["cpu="], &ok[1..]].concat(),        // no digits
        [&[ok[1], ok[0]], &ok[2..]].concat(),  // out of order
        [&ok[..6], &["touch", m]].concat(),    // a relative program
    ];
    let mut failures = Vec::new();
    for args in &cases {
        let out = run_launcher(":", args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if out.status.code() != Some(127)
            || !stderr.starts_with("slopvac plugin launcher: ")
            || marker.exists()
        {
            failures.push(format!("{args:?}: {out:?}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn arg0_starts_the_program_under_that_name() {
    let dir = tempfile::tempdir().unwrap();
    let link = stand_in::argv0_printer(dir.path(), "shim");
    let run = |extra: &[&str]| {
        let mut args = vec![
            "cpu=100",
            "nofile=64",
            "fsize=1048576",
            "data=536870912",
            "sweep=2000",
        ];
        args.extend(extra);
        args.extend(["--", link.to_str().unwrap()]);
        let out = run_launcher("", &args);
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(run(&["arg0=git"]), "git");
    // Without it, the program starts under its path.
    assert_eq!(run(&[]), link.to_str().unwrap());
}
