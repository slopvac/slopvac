//! Runs a test body in a child process of this test binary.
//!
//! The crate's integration tests share one binary. Under nextest each test is its own process,
//! but `cargo test --test it` runs them as threads of one process. A test that changes
//! process-wide state, such as the working directory, would then leave it changed for every
//! test after it, or race one that runs beside it. Such a test runs its body here instead: the
//! parent starts this binary again with `--exact <test>`, and only that child runs the body.

use slopvac_fs::fork_fence::FencedCommand as _;
use std::process::Command;

/// Set in the child to the name of the test whose body it runs.
const CHILD: &str = "SLOPVAC_IT_OWN_PROCESS";
/// The child prints this after the body returns. A libtest run that matched no test also exits
/// 0, so the parent needs it to know the body ran.
const RAN: &str = "own-process body ran: ";

/// The libtest name of a test function of the calling module: its module path without the
/// crate, then `fn_name`.
#[macro_export]
macro_rules! test_name {
    ($fn_name:literal) => {
        $crate::own_process::without_crate(concat!(module_path!(), "::", $fn_name))
    };
}

/// `path` without its first segment, the crate name of the binary.
pub(crate) fn without_crate(path: &'static str) -> &'static str {
    path.split_once("::").map_or(path, |(_, rest)| rest)
}

/// Run `body` only in a child process started for the test named `test`.
///
/// In the parent it starts the child, waits for it and panics unless the child exits with
/// success and reports that the body ran. The child runs with one test thread, so the body is
/// the only thing in its process.
#[allow(
    clippy::expect_used,
    clippy::print_stdout,
    reason = "test code: a child that cannot start is a failed test, and the child reports on stdout"
)]
pub(crate) fn in_own_process(test: &str, body: impl FnOnce()) {
    if std::env::var_os(CHILD).is_some_and(|name| name == test) {
        body();
        println!("{RAN}{test}");
        return;
    }
    let exe = std::env::current_exe().expect("the path of this test binary");
    let out = Command::new(exe)
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env(CHILD, test)
        .output_fenced()
        .expect("start this test binary again");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "child {test}: {}\n{stdout}{stderr}",
        out.status
    );
    assert!(
        stdout.contains(&format!("{RAN}{test}")),
        "child {test} did not run the body:\n{stdout}{stderr}"
    );
}
