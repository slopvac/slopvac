//! `slopvac lint --format full` through the binary: the snippet, the colour switch and the
//! fallback for a run on stdin.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::fs;

use snapbox::cmd::{Command, cargo_bin};

/// `<p>We ` is 6 bytes, so `leverage` starts at column 7 of line 2. The `\u{1b}` and the tab
/// before it make the sanitized line longer than the source.
const PAGE: &str = "<html><body>\n<p>\u{1b}\t We leverage the data.</p>\n</body></html>\n";

fn lint(extra: &[(&str, &str)], args: &[&str], stdin: Option<&str>) -> String {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(dir.path().join("page.html"), PAGE).expect("write");
    let mut cmd = Command::new(cargo_bin!("slopvac"))
        .env_remove("FORCE_COLOR")
        .env_remove("CLICOLOR_FORCE")
        .env_remove("GITHUB_ACTIONS")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path());
    for (key, value) in extra {
        cmd = cmd.env(key, value);
    }
    cmd = cmd.arg("lint").args(args);
    if let Some(text) = stdin {
        cmd = cmd.stdin(text);
    }
    String::from_utf8(cmd.assert().code(1).get_output().stdout.clone()).expect("UTF-8")
}

#[test]
fn a_piped_run_quotes_the_line_without_a_control_byte() {
    let out = lint(
        &[("NO_COLOR", "1")],
        &["--format", "full", "page.html"],
        None,
    );

    assert!(out.contains("--> page.html:2:"), "{out}");
    assert!(out.contains("\\u{1b}\\u{9}"), "{out}");
    assert!(!out.chars().any(|c| c.is_control() && c != '\n'), "{out:?}");
    let source = out
        .lines()
        .position(|l| l.contains("We leverage"))
        .expect("source line");
    let caret = out.lines().nth(source + 1).expect("caret line");
    let under = &caret[caret.find('^').expect("caret")..];
    assert!(under.starts_with("^^"), "{out}");
    assert_eq!(
        caret.find('^'),
        out.lines().nth(source).and_then(|l| l.find("We")),
        "{out}"
    );
}

#[test]
fn heavy_forced_colour_styles_the_snippet_and_no_colour_removes_it() {
    let styled = lint(
        &[("CLICOLOR_FORCE", "1")],
        &["--format", "full", "page.html"],
        None,
    );
    let plain = lint(
        &[("CLICOLOR_FORCE", "1")],
        &["--format", "full", "--no-color", "page.html"],
        None,
    );

    assert!(styled.contains('\u{1b}'), "{styled:?}");
    assert!(!plain.contains('\u{1b}'), "{plain:?}");
}

#[test]
fn a_run_on_stdin_quotes_the_text_it_read() {
    let out = lint(
        &[("NO_COLOR", "1")],
        &["--format", "full", "--stdin"],
        Some(PAGE),
    );

    assert!(out.contains("--> <stdin>:2:7"), "{out}");
    assert!(out.contains("^^"), "{out}");
}
