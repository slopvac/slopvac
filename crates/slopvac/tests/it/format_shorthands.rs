//! The format shorthands (`--json`, `--sarif`, …) name the same format as `--format <name>`.
//!
//! A shorthand counts as naming the format: it wins over the `--out` fallback and the terminal
//! default, and it cannot be combined with `--format` or another shorthand. The tests run the
//! built binary through snapbox. Only the simulated terminal goes through `main_with_io` with a
//! fake `Env`, because a test cannot give the binary a real terminal.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use slopvac_cli::env::MapEnv;
use slopvac_cli::main_with_io;
use slopvac_report::Format;
use snapbox::cmd::{Command, cargo_bin};

const DOC: &str = "We leverage the data to move fast.\n";
const RULE: &str = "core:prose-inflation.slop-lexicon";

struct Project {
    dir: tempfile::TempDir,
}

impl Project {
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
}

fn project() -> Project {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("doc.md"), DOC).expect("write");
    Project { dir }
}

/// Outcome of one run of the built binary.
#[derive(Debug, PartialEq, Eq)]
struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn binary(dir: &Path) -> Command {
    Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env_remove("SLOPVAC_LOG")
        .env_remove("CI")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .timeout(Duration::from_secs(60))
}

fn finish(cmd: Command) -> Run {
    let assert = cmd.assert();
    let out = assert.get_output();
    Run {
        code: out.status.code(),
        stdout: String::from_utf8(out.stdout.clone()).expect("utf-8 stdout"),
        stderr: String::from_utf8(out.stderr.clone()).expect("utf-8 stderr"),
    }
}

/// Run `slopvac <args>` in the project's directory.
///
/// The cache directory is private to the project and emptied before each run: doctor samples
/// its live bytes, so a shared or leftover cache would make two runs of one command differ.
fn run(p: &Project, args: &[&str]) -> Run {
    let cache = p.dir.path().join(".slopvac-cache");
    if cache.exists() {
        std::fs::remove_dir_all(&cache).expect("empty the cache");
    }
    std::fs::create_dir(&cache).expect("create the cache");
    finish(
        binary(p.dir.path())
            .env("SLOPVAC_CACHE_DIR", &cache)
            .args(args),
    )
}

/// Run `slopvac lint doc.md <flags>`.
fn lint(p: &Project, flags: &[&str]) -> Run {
    let mut args = vec!["lint", "doc.md"];
    args.extend_from_slice(flags);
    run(p, &args)
}

#[test]
fn nightly_every_lint_shorthand_equals_its_format() {
    let p = project();
    let mut count = 0;
    for format in Format::ALL.into_iter().filter(|f| !f.is_human()) {
        let flag = format!("--{}", format.name());
        let short = lint(&p, &[&flag]);
        let long = lint(&p, &["--format", format.name()]);
        assert_eq!(short, long, "{flag}");
        assert!(!short.stdout.is_empty(), "{flag}");
        count += 1;
    }
    assert!(count > 0);
}

#[test]
fn a_shorthand_selects_its_format_on_a_terminal() {
    // The binary cannot get a terminal in a test, so this one case uses the fake `Env`.
    let p = project();
    let doc = p.path("doc.md");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let _ = main_with_io(
        [
            "slopvac",
            "lint",
            doc.to_str().expect("utf-8 path"),
            "--json",
        ],
        &MapEnv::new(&[], true),
        &mut out,
        &mut err,
    );
    let out = String::from_utf8(out).expect("utf-8 stdout");
    // Not `pretty`: the whole output is one JSON document.
    let value: serde_json::Value = serde_json::from_str(&out).expect("JSON output");
    assert!(value.is_object());
}

#[test]
fn the_human_formats_have_no_shorthand() {
    let p = project();
    for name in ["text", "pretty"] {
        let r = lint(&p, &[&format!("--{name}")]);
        assert_eq!(r.code, Some(2), "--{name}");
        assert!(r.stderr.contains("unexpected argument"), "--{name}");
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
        let r = lint(&p, flags);
        assert_eq!(r.code, Some(2), "{flags:?}");
        assert!(r.stdout.is_empty(), "{flags:?}");
        assert!(r.stderr.contains("cannot be used with"), "{flags:?}");
    }
}

#[test]
fn a_shorthand_beats_the_out_fallback() {
    let p = project();
    let target = p.path("r.json");
    let r = lint(&p, &["--json", "--out", target.to_str().expect("utf-8")]);
    assert_eq!(r.code, Some(1));
    let written = std::fs::read_to_string(&target).expect("report file");
    let value: serde_json::Value = serde_json::from_str(&written).expect("the file is JSON");
    assert!(value.is_object());
    assert!(!written.contains("<html"));
}

#[test]
fn html_with_out_writes_the_page() {
    let p = project();
    let target = p.path("page.html");
    let r = lint(&p, &["--html", "--out", target.to_str().expect("utf-8")]);
    assert_eq!(r.code, Some(1));
    assert!(r.stdout.starts_with("report: "), "{}", r.stdout);
    assert!(
        std::fs::read_to_string(&target)
            .expect("page")
            .contains("<html")
    );
}

/// `SystemOpener` spawns a program only on macOS and Linux (`output.rs`), so the fake opener
/// has nothing to catch elsewhere.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn html_with_open_shows_the_page() {
    use std::os::unix::fs::PermissionsExt;
    let p = project();
    let bin = tempfile::tempdir().expect("tempdir");
    let name = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let script = bin.path().join(name);
    let calls = bin.path().join("calls");
    std::fs::write(
        &script,
        format!("#!/bin/sh\necho \"$1\" >> \"{}\"\n", calls.display()),
    )
    .expect("script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("mode");
    let path = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let target = p.path("page.html");
    let r = finish(
        binary(p.dir.path())
            .env("PATH", path)
            .args(["lint", "doc.md", "--html", "--open", "--out"])
            .arg(&target),
    );
    assert_eq!(r.code, Some(1), "{}", r.stderr);
    let opened = std::fs::read_to_string(&calls).expect("the opener ran");
    assert!(opened.trim_end().ends_with("page.html"), "{opened}");
}

#[test]
fn heavy_open_with_a_non_html_format_names_the_flag_passed_and_a_fix_that_parses() {
    let p = project();
    for (flags, flag) in [
        (&["--open", "--json"][..], "--json"),
        (&["--open", "--format", "json"][..], "--format json"),
    ] {
        let r = lint(&p, flags);
        assert_eq!(r.code, Some(2), "{flags:?}");
        assert!(
            r.stderr.contains(&format!("remove {flag},")),
            "{}",
            r.stderr
        );
        assert!(
            r.stderr.contains("use --html or --format html"),
            "{}",
            r.stderr
        );
    }
}

#[test]
fn explain_config_takes_json_and_names_the_flag_it_refuses() {
    let p = project();
    let short = lint(&p, &["--explain-config", "--json"]);
    assert_eq!(short.code, Some(0));
    assert_eq!(short, lint(&p, &["--explain-config", "--format", "json"]));
    for (flags, flag) in [
        (&["--explain-config", "--sarif"][..], "--sarif"),
        (
            &["--explain-config", "--format", "sarif"][..],
            "--format sarif",
        ),
    ] {
        let r = lint(&p, flags);
        assert_eq!(r.code, Some(2), "{flags:?}");
        assert!(
            r.stderr.contains(&format!("remove `{flag}`.")),
            "{}",
            r.stderr
        );
    }
}

#[test]
fn nightly_rules_explain_and_doctor_shorthands_equal_their_formats() {
    let p = project();
    let cases: [(&[&str], &[&str]); 5] = [
        (&["rules", "--json"], &["rules", "--format", "json"]),
        (&["rules", "--md"], &["rules", "--format", "md"]),
        (
            &["explain", RULE, "--json"],
            &["explain", RULE, "--format", "json"],
        ),
        (
            &["explain", RULE, "--md"],
            &["explain", RULE, "--format", "md"],
        ),
        (&["doctor", "--json"], &["doctor", "--format", "json"]),
    ];
    for (short, long) in cases {
        let short_run = run(&p, short);
        assert_eq!(short_run, run(&p, long), "{short:?}");
        assert!(!short_run.stdout.is_empty(), "{short:?}");
    }
}

#[test]
fn shorthands_do_not_combine_on_the_other_commands() {
    let p = project();
    for args in [
        &["rules", "--json", "--md"][..],
        &["rules", "--json", "--format", "json"][..],
        &["doctor", "--json", "--format", "text"][..],
        &["doctor", "--md"][..],
    ] {
        assert_eq!(run(&p, args).code, Some(2), "{args:?}");
    }
}

#[test]
fn help_lists_each_shorthand_with_its_description() {
    let p = project();
    let mut shown = Vec::new();
    for command in ["lint", "explain", "rules", "doctor"] {
        let r = run(&p, &[command, "--help"]);
        shown.push(format!("{command}:"));
        shown.extend(shorthand_entries(&r.stdout));
    }
    insta::assert_snapshot!(shown.join("\n"));
}

/// Each shorthand's entry in a help page: its flag line and the lines that wrap under it.
fn shorthand_entries(help: &str) -> Vec<String> {
    let mut names: Vec<&str> = Format::ALL
        .into_iter()
        .filter(|f| !f.is_human())
        .map(Format::name)
        .collect();
    names.push("md");
    let mut out = Vec::new();
    let mut inside = false;
    for line in help.lines() {
        let flag = line.trim_start().strip_prefix("--").map(|rest| {
            rest.split(|c: char| c.is_whitespace() || c == '=')
                .next()
                .unwrap_or("")
        });
        match flag {
            Some(name) => inside = names.contains(&name),
            None if line.trim().is_empty() || line.trim_start().starts_with('-') => {
                inside = false;
            }
            None => {}
        }
        if inside {
            out.push(line.trim().to_owned());
        }
    }
    out
}
