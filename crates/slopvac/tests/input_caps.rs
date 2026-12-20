//! Installed-binary tests for the document size cap (policies.md 1.9): an input one byte over
//! 64 MiB is refused whole with `document-too-large` and exit 2. The reader's boundary
//! (exactly at the cap) is tested in `slopvac-fs`.
//!
//! The refusals of `lint --fix` and of the changed-line scope are tested in `lint_fix.rs` and
//! `lint_diff_scope.rs`.

mod support;

use assert_cmd::Command;
use predicates::prelude::*;

const CAP: usize = 64 * 1024 * 1024;

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
fn slopvac() -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    // Tests stay off the network: the update notice may refresh its cache after lint, doctor and prime.
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1");
    cmd.current_dir(support::neutral_dir()).env("NO_COLOR", "1");
    for var in ["SLOPVAC_OFFLINE", "SLOPVAC_LOG", "FORCE_COLOR"] {
        cmd.env_remove(var);
    }
    cmd
}

#[test]
fn stdin_over_the_cap_is_refused() {
    slopvac()
        .args(["lint", "--stdin"])
        .write_stdin(vec![b'a'; CAP + 1])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("document-too-large"))
        .stderr(predicate::str::contains("<stdin>"));
}

#[test]
fn file_over_the_cap_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("big.md");
    std::fs::File::create(&file)
        .and_then(|f| f.set_len(CAP as u64 + 1))
        .expect("sparse file");
    slopvac()
        .current_dir(dir.path())
        .args(["lint", "big.md"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("document-too-large"))
        .stderr(predicate::str::contains("big.md"));
}

/// An oversized binary container is refused where discovery finds it, as a text file is:
/// its skip keeps its place among the other skips, and `--explain-config` refuses it too.
#[rstest::rstest]
#[case::container_before_missing(
    &["lint", "big.excalidraw.png", "missing.md"],
    &[
        "error[document-too-large]: big.excalidraw.png: larger than the 64 MiB document limit",
        "error[input-unreadable]: missing.md: not found",
    ],
)]
#[case::missing_before_container(
    &["lint", "missing.md", "big.excalidraw.png"],
    &[
        "error[input-unreadable]: missing.md: not found",
        "error[document-too-large]: big.excalidraw.png: larger than the 64 MiB document limit",
    ],
)]
#[case::explain_config(
    &["lint", "--explain-config", "big.excalidraw.png"],
    &["error[document-too-large]: big.excalidraw.png: larger than the 64 MiB document limit"],
)]
fn container_over_the_cap_is_refused_in_discovery_order(
    #[case] args: &[&str],
    #[case] errors: &[&str],
) {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::File::create(dir.path().join("big.excalidraw.png"))
        .and_then(|f| f.set_len(CAP as u64 + 1))
        .expect("sparse file");
    let output = slopvac()
        .current_dir(dir.path())
        .args(args)
        .assert()
        .code(2)
        .get_output()
        .clone();
    let stderr = String::from_utf8(output.stderr).expect("utf-8 stderr");
    let shown: Vec<&str> = stderr.lines().filter(|l| l.starts_with("error[")).collect();
    assert_eq!(shown, errors);
}
