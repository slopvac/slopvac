//! Hook wiring S4, the fixer: `lint --fix --dry-run`. Written from
//! `hook-wiring-design-r3.md` section 4 ("Preview") alone.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::hooks_s4;

use hooks_s4::{MARKETING, acme, replace_effortless};
use rstest::rstest;

const DOC: &str = "# T\n\nIt is effortless.\n";

/// > `lint --fix --dry-run` prints the unified diff and leaves the files as they are. The flag
/// > works only with a text-shaped format, the default `text` included.
///
/// > A dry run calls the callback, because the diff needs the edits, and runs no step.
#[test]
fn a_dry_run_prints_the_plugin_diff_and_writes_nothing() {
    let world = acme(&[MARKETING], "");
    world.write("a.md", DOC);
    world.script("acme", &replace_effortless());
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
fn nightly_a_dry_run_exit_code_follows_the_unfixed_text() {
    let world = acme(&[MARKETING, "core:prose-inflation.slop-lexicon"], "");
    world.write("a.md", DOC);
    world.script("acme", &replace_effortless());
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
fn heavy_a_dry_run_with_a_machine_format_is_a_usage_error(#[case] format: &str) {
    let world = acme(&[MARKETING], "");
    world.write("a.md", DOC);
    world.script("acme", &replace_effortless());
    let control = world.run(&["lint", "--fix", "--dry-run", "a.md"]);
    assert!(
        control.stdout().contains("acmefixed"),
        "the control run prints a diff: {}",
        control.stderr()
    );
    let run = world.run(&["lint", "--fix", "--dry-run", "--format", format, "a.md"]);
    run.expect_refused("dry-run-format-unsupported");
    assert_eq!(world.text("a.md"), DOC);
}

/// > `--dry-run` without `--fix` is a usage error.
///
/// The positive control first: with `--fix` the flag is accepted.
#[test]
fn heavy_a_dry_run_without_fix_is_a_usage_error() {
    let world = acme(&[MARKETING], "");
    world.write("a.md", DOC);
    world.script("acme", &replace_effortless());
    let control = world.run(&["lint", "--fix", "--dry-run", "a.md"]);
    assert!(
        control.stdout().contains("acmefixed"),
        "{}",
        control.stderr()
    );
    let run = world.run(&["lint", "--dry-run", "a.md"]);
    run.expect_refused("dry-run-needs-fix");
    assert_eq!(world.text("a.md"), DOC);
}

/// > ... a file destination is a usage error: the preview writes nothing.
///
/// Explicit `--format text` is text-shaped, so only the destination refuses the run, before
/// the lint: no report file, no fixer request, the source as it was.
#[rstest]
#[case::out_with_text(&["--format", "text", "--out", "report.txt"])]
#[case::out_alone(&["--out", "report.txt"])]
fn heavy_a_dry_run_with_a_file_destination_is_a_usage_error_and_creates_no_file(
    #[case] extra: &[&str],
) {
    let world = acme(&[MARKETING], "");
    world.write("a.md", DOC);
    world.script("acme", &replace_effortless());
    let mut args = vec!["lint", "--fix", "--dry-run"];
    args.extend_from_slice(extra);
    args.push("a.md");
    let run = world.run(&args);
    run.expect_refused("dry-run-out-unsupported");
    assert!(!world.project().join("report.txt").exists());
    assert_eq!(world.fix_requests("acme"), Vec::<serde_json::Value>::new());
    assert_eq!(world.text("a.md"), DOC);
}

/// The preview options are checked before any report can be delivered, the refused report of
/// a config that does not load included: a malformed `--config` with an absent `--out` file,
/// or `--open`, still stops with the option code, and no report file or temporary HTML page
/// appears. The temporary directory and an empty `PATH` keep a regressed run from reaching an
/// opener.
#[rstest]
#[case::out_with_text(&["--format", "text", "--out", "report.txt"])]
#[case::open(&["--open"])]
fn heavy_a_dry_run_destination_is_refused_before_a_config_refusal(#[case] extra: &[&str]) {
    let world = acme(&[MARKETING], "");
    world.write("a.md", DOC);
    world.write("bad.toml", "schema_version = [\n");
    world.write("tmp/.keep", "");
    world.write("bin/.keep", "");
    let mut args = vec!["lint", "--config", "bad.toml", "--fix", "--dry-run"];
    args.extend_from_slice(extra);
    args.push("a.md");
    let out = world
        .slopvac()
        .env("TMPDIR", world.project().join("tmp"))
        .env("PATH", world.project().join("bin"))
        .args(&args)
        .output()
        .expect("run");
    let run = hooks_s4::Run { out, json: None };
    run.expect_refused("dry-run-out-unsupported");
    assert!(!world.project().join("report.txt").exists());
    let temp: Vec<_> = std::fs::read_dir(world.project().join("tmp"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .filter(|name| name != ".keep")
        .collect();
    assert_eq!(temp, Vec::<std::ffi::OsString>::new());
    assert_eq!(world.text("a.md"), DOC);
}

/// > The diff is escaped for the terminal at delivery.
///
/// A source line near the change carries an escape sequence. The diff shows it as text.
#[test]
fn nightly_a_dry_run_diff_escapes_terminal_controls_of_existing_source_lines() {
    let world = acme(&[MARKETING], "");
    let doc = "# T\n\nGrey \u{1b}[31mred\u{7} text.\n\nIt is effortless.\n";
    world.write("a.md", doc);
    world.script("acme", &replace_effortless());
    let run = world.run(&["lint", "--fix", "--dry-run", "a.md"]);
    assert!(
        run.stdout().contains("+It is acmefixed."),
        "{}",
        run.stdout()
    );
    assert!(!run.out.stdout.contains(&0x1b), "{:?}", run.stdout());
    assert!(!run.out.stdout.contains(&0x07), "{:?}", run.stdout());
    assert!(run.stdout().contains("\\u{1b}[31mred"), "{}", run.stdout());
    assert_eq!(world.text("a.md"), doc);
}
