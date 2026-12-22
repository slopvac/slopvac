//! Hook wiring S4, the fixer: `lint --fix --dry-run`. Written from
//! `hook-wiring-design-r3.md` section 4 ("Preview") alone.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

mod hooks_s4;

use hooks_s4::{EVALUATIVE, acme, replace_robust};
use rstest::rstest;

const DOC: &str = "# T\n\nIt is robust.\n";

/// > `lint --fix --dry-run` prints the unified diff and leaves the files as they are. The flag
/// > works only with a text-shaped format, the default `text` included.
///
/// > A dry run calls the callback, because the diff needs the edits, and runs no step.
#[test]
fn a_dry_run_prints_the_plugin_diff_and_writes_nothing() {
    let world = acme(&[EVALUATIVE], "");
    world.write("a.md", DOC);
    world.script("acme", &replace_robust());
    let before = world.mtime("a.md");
    let run = world.run(&["lint", "--fix", "--dry-run", "a.md"]);
    assert!(
        run.stdout().lines().any(|l| l == "+It is acmefixed."),
        "stdout: {}\nstderr: {}",
        run.stdout(),
        run.stderr()
    );
    assert_eq!(world.fix_requests("acme").len(), 1);
    assert_eq!(world.text("a.md"), DOC);
    assert_eq!(world.mtime("a.md"), before);
}

/// > The exit code follows the report of the unfixed text.
///
/// The unfixed text has an error finding, so the dry run exits 1. The real run, whose report is
/// of the fixed file, exits 0.
#[test]
fn a_dry_run_exit_code_follows_the_unfixed_text() {
    let world = acme(&[EVALUATIVE, "core:prose-inflation.slop-lexicon"], "");
    world.write("a.md", DOC);
    world.script("acme", &replace_robust());
    let dry = world.run(&["lint", "--fix", "--dry-run", "a.md"]);
    assert_eq!(dry.code(), Some(1), "{}", dry.stderr());
    let real = world.fix("a.md", &[]);
    assert_eq!(real.code(), Some(0), "{}", real.stderr());
}

/// > With a machine format such as `json` or `sarif` it is a usage error, so a diff never shares
/// > stdout with a report.
///
/// The positive control first: the same flag works with the default format.
#[rstest]
#[case::json("json")]
#[case::sarif("sarif")]
fn a_dry_run_with_a_machine_format_is_a_usage_error(#[case] format: &str) {
    let world = acme(&[EVALUATIVE], "");
    world.write("a.md", DOC);
    world.script("acme", &replace_robust());
    let control = world.run(&["lint", "--fix", "--dry-run", "a.md"]);
    assert!(
        control.stdout().contains("acmefixed"),
        "the control run prints a diff: {}",
        control.stderr()
    );
    let run = world.run(&["lint", "--fix", "--dry-run", "--format", format, "a.md"]);
    assert_eq!(run.code(), Some(2), "{}", run.stderr());
    assert!(run.stderr().contains("dry-run"), "{}", run.stderr());
    assert!(run.stdout().is_empty(), "{}", run.stdout());
    assert_eq!(world.text("a.md"), DOC);
}

/// > `--dry-run` without `--fix` is a usage error.
///
/// The positive control first: with `--fix` the flag is accepted.
#[test]
fn a_dry_run_without_fix_is_a_usage_error() {
    let world = acme(&[EVALUATIVE], "");
    world.write("a.md", DOC);
    world.script("acme", &replace_robust());
    let control = world.run(&["lint", "--fix", "--dry-run", "a.md"]);
    assert!(
        control.stdout().contains("acmefixed"),
        "{}",
        control.stderr()
    );
    let run = world.run(&["lint", "--dry-run", "a.md"]);
    assert_eq!(run.code(), Some(2), "{}", run.stderr());
    assert!(run.stderr().contains("dry-run"), "{}", run.stderr());
    assert_eq!(world.text("a.md"), DOC);
}
