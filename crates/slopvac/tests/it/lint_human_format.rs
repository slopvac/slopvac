//! How `slopvac lint` picks its human format and styles it, through a fake environment.
//!
//! The format resolves in this order: an explicit `--format`, then `--out` or `--open`
//! without one (`html`), then `pretty` when standard output is a terminal and `text`
//! otherwise. Colour applies to `pretty` only, so `text` stays byte-stable on any stream.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::path::{Path, PathBuf};

use slopvac_cli::env::MapEnv;
use slopvac_cli::main_with_io;

/// A document with an error finding from the slop lexicon, at line 1, column 4.
const DOC: &str = "We leverage the data to move fast.\n";
/// The config file `project` writes beside the document.
const CONFIG: &str = "slopvac.toml";
const RULE: &str = "core:prose-inflation.slop-lexicon";

struct Project {
    _dir: tempfile::TempDir,
    doc: PathBuf,
}

fn project() -> Project {
    let dir = tempfile::tempdir().expect("tempdir");
    let doc = dir.path().join("doc.md");
    std::fs::write(&doc, DOC).expect("write");
    // An explicit config keeps the run off the repository's own `slopvac.toml`, which the
    // working directory would otherwise select, and off its plugins.
    std::fs::write(dir.path().join(CONFIG), "schema_version = 3\n").expect("config");
    Project { _dir: dir, doc }
}

/// Standard output of `slopvac lint <doc> <args>` in `env`.
fn lint(doc: &Path, args: &[&str], env: &MapEnv) -> String {
    let doc = doc.to_str().expect("utf-8 path");
    let config = doc_dir_config(doc);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let _ = main_with_io(
        ["slopvac", "lint", doc, "--config", config.as_str()]
            .into_iter()
            .chain(args.iter().copied()),
        env,
        &mut out,
        &mut err,
    );
    String::from_utf8(out).expect("utf-8 stdout")
}

/// The absolute path of the config `project` wrote beside `doc`.
fn doc_dir_config(doc: &str) -> String {
    Path::new(doc)
        .with_file_name(CONFIG)
        .to_str()
        .expect("utf-8 path")
        .to_owned()
}

fn terminal(vars: &[(&str, &str)]) -> MapEnv {
    MapEnv::new(vars, true)
}

fn pipe(vars: &[(&str, &str)]) -> MapEnv {
    MapEnv::new(vars, false)
}

/// The flat `text` finding line: `path:line:column severity rule message`.
fn is_text(out: &str) -> bool {
    out.lines()
        .any(|l| l.contains(&format!(":1:4 error {RULE} ")))
}

/// The `pretty` document header: the path, then the counted findings and the verdict.
fn is_pretty(out: &str) -> bool {
    out.lines()
        .map(plain)
        .any(|l| l.contains("doc.md") && l.contains("  2 findings: FAIL, score "))
}

/// `line` without the SGR sequences of the styles.
fn plain(line: &str) -> String {
    let mut text = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for c in chars.by_ref() {
                if c == 'm' {
                    break;
                }
            }
        } else {
            text.push(c);
        }
    }
    text
}

#[test]
fn a_terminal_without_a_format_gets_pretty() {
    let p = project();
    let out = lint(&p.doc, &[], &terminal(&[]));
    assert!(is_pretty(&out), "{out}");
    assert!(!is_text(&out), "{out}");
}

#[test]
fn a_pipe_without_a_format_gets_text() {
    let p = project();
    let out = lint(&p.doc, &[], &pipe(&[]));
    assert!(is_text(&out), "{out}");
    assert!(!is_pretty(&out), "{out}");
}

#[test]
fn format_text_on_a_terminal_stays_flat_and_plain() {
    let p = project();
    let out = lint(&p.doc, &["--format", "text"], &terminal(&[]));
    assert_eq!(out, lint(&p.doc, &[], &pipe(&[])));
    assert!(is_text(&out), "{out}");
    assert!(!out.contains('\u{1b}'), "{out:?}");
}

#[test]
fn color_always_on_a_pipe_still_gets_plain_text() {
    let p = project();
    let out = lint(&p.doc, &["--color", "always"], &pipe(&[]));
    assert_eq!(out, lint(&p.doc, &[], &pipe(&[])));
    assert!(!out.contains('\u{1b}'), "{out:?}");
}

#[rstest::rstest]
#[case::no_color_variable(&[("NO_COLOR", "1")], &[])]
#[case::no_color_flag(&[], &["--no-color"])]
#[case::color_never(&[], &["--color", "never"])]
#[case::no_color_beats_force_color(&[("NO_COLOR", "1"), ("FORCE_COLOR", "1")], &[])]
fn colour_off_leaves_pretty_without_escapes(#[case] vars: &[(&str, &str)], #[case] args: &[&str]) {
    let p = project();
    let out = lint(&p.doc, args, &terminal(vars));
    assert!(is_pretty(&out), "{out}");
    assert!(!out.contains('\u{1b}'), "{out:?}");
}

#[rstest::rstest]
#[case::terminal(true, &[])]
#[case::pipe(false, &["--format", "pretty"])]
fn force_color_styles_pretty(#[case] tty: bool, #[case] args: &[&str]) {
    let p = project();
    let env = MapEnv::new(&[("FORCE_COLOR", "1")], tty);
    let out = lint(&p.doc, args, &env);
    assert!(out.contains("\u{1b}[1m\u{1b}[31merror\u{1b}[0m"), "{out:?}");
    assert!(out.contains("2 findings: "), "{out:?}");
}

#[test]
fn out_without_a_format_still_writes_html() {
    let p = project();
    let page = p.doc.with_file_name("report.html");
    let page_arg = page.to_str().expect("utf-8 path");
    let out = lint(&p.doc, &["--out", page_arg], &terminal(&[]));
    assert!(out.contains("report.html"), "{out}");
    let html = std::fs::read_to_string(&page).expect("report written");
    assert!(html.starts_with("<!doctype html>"), "{html}");
}

#[test]
fn format_pretty_on_a_pipe_has_single_space_cells() {
    let p = project();
    let out = lint(&p.doc, &["--format", "pretty"], &pipe(&[]));
    assert!(is_pretty(&out), "{out}");
    assert!(
        out.lines()
            .any(|l| l.starts_with("1:4 error ") && l.ends_with(&format!(" {RULE}"))),
        "{out}"
    );
    assert!(!out.contains("  1:4"), "{out}");
}

/// Visible columns of `line`, without the SGR sequences of the styles.
fn columns(line: &str) -> usize {
    plain(line).chars().count()
}

/// Colour on a pipe lays `pretty` out to a width. The width comes from `COLUMNS`, or 80 when
/// `COLUMNS` is unset: never from the real terminal of the test process.
#[test]
fn a_pipe_with_colour_lays_out_to_columns_or_80() {
    let p = project();
    let args = ["--format", "pretty", "--color", "always"];
    let rows = |out: &str| -> Vec<String> {
        out.lines()
            .filter(|l| l.starts_with("  "))
            .map(str::to_owned)
            .collect()
    };
    let unset = lint(&p.doc, &args, &pipe(&[]));
    assert_eq!(unset, lint(&p.doc, &args, &pipe(&[("COLUMNS", "80")])));
    assert!(unset.lines().all(|l| columns(l) <= 80), "{unset}");

    let wide = lint(&p.doc, &args, &pipe(&[("COLUMNS", "200")]));
    assert!(
        wide.contains("  \u{1b}[90m1:4\u{1b}[0m  "),
        "padded: {wide:?}"
    );
    let (wide, unset) = (rows(&wide), rows(&unset));
    assert!(wide.iter().any(|l| columns(l) > 80), "{wide:?}");
    assert!(wide.len() < unset.len(), "80 columns wrap more: {unset:?}");
}
