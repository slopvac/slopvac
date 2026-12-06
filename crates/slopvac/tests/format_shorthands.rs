//! The format shorthands (`--json`, `--sarif`, …) name the same format as `--format <name>`.
//!
//! A shorthand counts as naming the format: it wins over the terminal default, and it cannot
//! be combined with `--format` or another shorthand.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use slopvac_cli::env::MapEnv;
use slopvac_cli::main_with_io;
use slopvac_report::Format;

const DOC: &str = "We leverage the data to move fast.\n";

struct Project {
    _dir: tempfile::TempDir,
    doc: PathBuf,
}

fn project() -> Project {
    let dir = tempfile::tempdir().expect("tempdir");
    let doc = dir.path().join("doc.md");
    std::fs::write(&doc, DOC).expect("write");
    Project { _dir: dir, doc }
}

/// Run slopvac with `args` in `env`: the exit code, standard output and standard error.
fn run(args: &[&str], env: &MapEnv) -> (ExitCode, String, String) {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = main_with_io(
        std::iter::once("slopvac").chain(args.iter().copied()),
        env,
        &mut out,
        &mut err,
    );
    (
        code,
        String::from_utf8(out).expect("utf-8 stdout"),
        String::from_utf8(err).expect("utf-8 stderr"),
    )
}

fn lint(doc: &Path, flags: &[&str], env: &MapEnv) -> (ExitCode, String, String) {
    let doc = doc.to_str().expect("utf-8 path");
    let mut args = vec!["lint", doc];
    args.extend_from_slice(flags);
    run(&args, env)
}

fn pipe() -> MapEnv {
    MapEnv::new(&[], false)
}

fn terminal() -> MapEnv {
    MapEnv::new(&[], true)
}

#[test]
fn every_lint_shorthand_equals_its_format() {
    let p = project();
    let mut count = 0;
    for format in Format::ALL.into_iter().filter(|f| !f.is_human()) {
        let flag = format!("--{}", format.name());
        let short = lint(&p.doc, &[&flag], &pipe());
        let long = lint(&p.doc, &["--format", format.name()], &pipe());
        assert_eq!(short.1, long.1, "{flag}");
        assert_eq!(short.0, long.0, "{flag}");
        assert!(!short.1.is_empty(), "{flag}");
        count += 1;
    }
    assert_eq!(count, 9);
}

#[test]
fn a_shorthand_selects_its_format_on_a_terminal() {
    let p = project();
    let (_, out, _) = lint(&p.doc, &["--json"], &terminal());
    assert_eq!(out, lint(&p.doc, &["--format", "json"], &pipe()).1);
    assert!(out.trim_start().starts_with('{'));
}

#[test]
fn the_human_formats_have_no_shorthand() {
    let p = project();
    for name in ["text", "pretty"] {
        let (code, _, err) = lint(&p.doc, &[&format!("--{name}")], &pipe());
        assert_eq!(code, ExitCode::from(2), "--{name}");
        assert!(err.contains("unexpected argument"), "--{name}: {err}");
    }
}

#[test]
fn the_command_tree_has_exactly_one_shorthand_per_machine_format() {
    let cmd = slopvac_cli::cli::command();
    let lint = cmd.find_subcommand("lint").expect("lint");
    for format in Format::ALL {
        let named = lint
            .get_arguments()
            .filter(|a| a.get_long() == Some(format.name()))
            .count();
        assert_eq!(named, usize::from(!format.is_human()), "{}", format.name());
    }
}

#[test]
fn two_shorthands_or_a_shorthand_and_format_are_usage_errors() {
    let p = project();
    for flags in [
        &["--json", "--sarif"][..],
        &["--json", "--format", "json"][..],
        &["--format", "text", "--html"][..],
    ] {
        let (code, out, err) = lint(&p.doc, flags, &pipe());
        assert_eq!(code, ExitCode::from(2), "{flags:?}");
        assert!(out.is_empty(), "{flags:?}");
        assert!(err.contains("cannot be used with"), "{flags:?}: {err}");
    }
}

#[test]
fn html_with_out_writes_the_page() {
    let p = project();
    let page = p.doc.with_file_name("page.html");
    let (code, out, _) = lint(
        &p.doc,
        &["--html", "--out", page.to_str().expect("utf-8")],
        &pipe(),
    );
    assert_eq!(code, ExitCode::from(1));
    assert!(out.starts_with("report: "), "{out}");
    let written = std::fs::read_to_string(&page).expect("page");
    assert!(written.contains("<html"), "{written}");
}

#[test]
fn open_with_a_non_html_shorthand_is_refused() {
    let p = project();
    let (code, _, err) = lint(&p.doc, &["--open", "--json"], &pipe());
    let (long_code, _, long_err) = lint(&p.doc, &["--open", "--format", "json"], &pipe());
    assert_eq!(code, ExitCode::from(2));
    assert_eq!((code, err), (long_code, long_err));
}

#[test]
fn explain_config_takes_json_and_refuses_the_other_shorthands() {
    let p = project();
    let (code, out, _) = lint(&p.doc, &["--explain-config", "--json"], &pipe());
    assert_eq!(code, ExitCode::SUCCESS);
    assert_eq!(
        out,
        lint(&p.doc, &["--explain-config", "--format", "json"], &pipe()).1
    );
    let short = lint(&p.doc, &["--explain-config", "--sarif"], &pipe());
    let long = lint(&p.doc, &["--explain-config", "--format", "sarif"], &pipe());
    assert_eq!(short.0, ExitCode::from(2));
    assert_eq!(short, long);
}

#[test]
fn rules_explain_and_doctor_shorthands_equal_their_formats() {
    let rule = "core:prose-inflation.slop-lexicon";
    let cases: [(&[&str], &[&str]); 5] = [
        (&["rules", "--json"], &["rules", "--format", "json"]),
        (&["rules", "--md"], &["rules", "--format", "md"]),
        (
            &["explain", rule, "--json"],
            &["explain", rule, "--format", "json"],
        ),
        (
            &["explain", rule, "--md"],
            &["explain", rule, "--format", "md"],
        ),
        (&["doctor", "--json"], &["doctor", "--format", "json"]),
    ];
    for (short, long) in cases {
        let short_run = run(short, &pipe());
        let long_run = run(long, &pipe());
        assert_eq!(short_run.1, long_run.1, "{short:?}");
        assert_eq!(short_run.0, long_run.0, "{short:?}");
        assert!(!short_run.1.is_empty(), "{short:?}");
    }
}

#[test]
fn shorthands_do_not_combine_on_the_other_commands() {
    for args in [
        &["rules", "--json", "--md"][..],
        &["rules", "--json", "--format", "json"][..],
        &["doctor", "--json", "--format", "text"][..],
        &["doctor", "--md"][..],
    ] {
        let (code, _, _) = run(args, &pipe());
        assert_eq!(code, ExitCode::from(2), "{args:?}");
    }
}

#[test]
fn help_lists_each_shorthand_with_the_registry_text() {
    let mut shown = Vec::new();
    for args in [
        &["lint", "--help"][..],
        &["rules", "--help"][..],
        &["doctor", "--help"][..],
    ] {
        let (_, out, _) = run(args, &pipe());
        shown.push(format!("{}:", args[0]));
        shown.extend(
            out.lines()
                .filter(|l| l.contains("Alias for"))
                .map(|l| l.trim().to_owned()),
        );
    }
    insta::assert_snapshot!(shown.join("\n"));
}
