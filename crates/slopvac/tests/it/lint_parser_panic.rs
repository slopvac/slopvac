//! A panic in a third-party parser is contained: the file becomes a `lint-failed` notice,
//! the run exits 2, other files are still reported, `--fix` leaves the file alone, and the
//! panic message with its registry path reaches neither stdout nor stderr.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: the shared support module panics on a broken fixture"
)]

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use rstest::rstest;

use crate::support;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The first input that `markdown` 1.0.0 panicked on, from markdown-rs PR 208. The vendored
/// copy parses it (markdown-rs#287).
const REPRODUCER: &[u8] = b"=\n=\n=\na\n=\n";

/// A space before a line ending in a link title: `subtokenize.rs:149` in `markdown` 1.0.0,
/// "expected link" (markdown-rs#207).
const LINK_TITLE: &[u8] = b"[x](/x \"> \n\")\n";

/// An MDX JSX tag left open in ATX heading text: the vendored `markdown` still panics at
/// `to_mdast.rs:1252`, "expected heading on stack".
const ATX_UNCLOSED_TAG: &[u8] = b"# <a> #\n";

/// The crash inputs of the `parse_document` fuzz target, without their selector byte.
fn crash(seed: &[u8]) -> Vec<u8> {
    seed[1..].to_vec()
}

fn command(dir: &Path, home: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("the slopvac binary builds");
    cmd.current_dir(dir)
        .args(args)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_STATE_HOME", home.join(".local/state"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1");
    cmd
}

fn slopvac(dir: &Path, home: &Path, args: &[&str]) -> Result<std::process::Output, std::io::Error> {
    command(dir, home, args).output()
}

/// The output holds no panic message and no absolute path, on either stream.
fn assert_quiet(stream: &str, text: &str, dir: &Path, home: &Path) {
    let neutral = support::neutral_dir();
    let temp = std::env::temp_dir();
    for forbidden in [
        "panicked at",
        ".cargo/registry",
        &dir.to_string_lossy(),
        &home.to_string_lossy(),
        &neutral.to_string_lossy(),
        &temp.to_string_lossy(),
        env!("CARGO_MANIFEST_DIR"),
        env!("CARGO_BIN_EXE_slopvac"),
    ] {
        assert!(
            !text.contains(forbidden),
            "{stream} holds {forbidden:?}:\n{text}"
        );
    }
    let piece = absolute_piece(text);
    assert!(
        piece.is_none(),
        "{stream} holds the absolute path {piece:?}:\n{text}"
    );
}

/// The first piece of `text` that starts with `/` once it is split on blanks and on the
/// characters that join or wrap a path in a diagnostic. A relative path such as `a.mdx` is
/// fine.
fn absolute_piece(text: &str) -> Option<&str> {
    text.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '=' | ':' | '(' | ')' | '[' | ']' | '"' | '\'' | '`' | ',' | ';'
            )
    })
    .find(|piece| piece.starts_with('/'))
}

#[rstest]
#[case::assignment("source=/private/parser.rs", Some("/private/parser.rs"))]
#[case::location("at (/home/x/y.rs:1:2)", Some("/home/x/y.rs"))]
#[case::quoted("\"/tmp/a\"", Some("/tmp/a"))]
#[case::relative("a.mdx", None)]
#[case::code("error[lint-failed]:", None)]
#[case::clean("ok.md", None)]
fn the_path_check_flags_absolute_paths(#[case] text: &str, #[case] want: Option<&str>) {
    assert_eq!(absolute_piece(text), want);
}

#[rstest]
#[case::atx_unclosed_tag(ATX_UNCLOSED_TAG.to_vec())]
fn a_parser_panic_is_a_lint_failed_notice(
    #[case] bytes: Vec<u8>,
    #[values(false, true)] fix: bool,
) -> TestResult {
    assert_contained(
        ("a.mdx", &bytes),
        ("ok.md", "# Ok\n\nHello there.\n"),
        &[],
        fix,
    )
}

/// What the report says about `a.mdx`.
enum Read {
    /// A document result and no notice.
    Document,
    /// No document result and one MDX syntax notice at this position.
    SyntaxError(&'static str),
}

/// Inputs on which `markdown` 1.0.0 panicked in `to_mdast` (lines 193 and 1277) or in
/// `subtokenize.rs` (line 149). The vendored copy reads each one: the file lints, or it is an
/// MDX syntax error, and never the contained parser failure. `--fix` leaves a file that does not parse alone.
#[rstest]
#[case::reproducer(REPRODUCER.to_vec(), Read::Document)]
#[case::link_title(LINK_TITLE.to_vec(), Read::Document)]
// The inputs below are copies of the `fuzz/seeds/parse_document/` seeds, kept in the crate so CI routes and rebuilds on them.
#[case::crash_344aa5(
    crash(include_bytes!("../fixtures/parser-panic/rv-panic-344aa588808f60139d8a067bc94945fe84745d11")),
    Read::Document
)]
#[case::crash_22a208(
    crash(include_bytes!("../fixtures/parser-panic/rv-panic-22a20801bc5dd27aa199713efcc606621787b19a")),
    Read::SyntaxError("line 2, column 3")
)]
#[case::crash_8876287(
    crash(include_bytes!("../fixtures/parser-panic/rv-panic-8876287c440a163b5092f9fd23942e85a65a673e")),
    Read::SyntaxError("line 2, column 4")
)]
#[case::crash_3e8920(
    crash(include_bytes!("../fixtures/parser-panic/rv-panic-3e89200fff3d19a8033a373f3a5ae6094f1b4e78")),
    Read::SyntaxError("line 2, column 3")
)]
fn a_former_parser_panic_is_not_a_parser_failure(
    #[case] bytes: Vec<u8>,
    #[case] read: Read,
    #[values(false, true)] fix: bool,
) -> TestResult {
    let dir = tempfile::tempdir_in(support::neutral_dir())?;
    let home = tempfile::tempdir_in(support::neutral_dir())?;
    fs::write(dir.path().join("a.mdx"), &bytes)?;
    let mut args = vec!["lint", "--format", "json"];
    if fix {
        args.push("--fix");
    }
    args.push("a.mdx");
    let out = slopvac(dir.path(), home.path(), &args)?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("panicked at"), "{stderr}");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let documents: Vec<&serde_json::Value> = report["documents"]
        .as_array()
        .expect("the report has documents")
        .iter()
        .map(|d| &d["path"])
        .collect();
    let notices = report["notices"]
        .as_array()
        .expect("the report has notices");
    match read {
        Read::Document => {
            assert_eq!(out.status.code(), Some(0), "{stderr}");
            assert_eq!(documents, ["a.mdx"]);
            assert!(notices.is_empty(), "{notices:?}");
        }
        Read::SyntaxError(at) => {
            assert_eq!(out.status.code(), Some(2), "{stderr}");
            assert!(documents.is_empty(), "{documents:?}");
            assert_eq!(
                *notices,
                [serde_json::json!({
                    "code": "lint-failed",
                    "level": "warning",
                    "message": format!("a.mdx: MDX syntax error: at {at}"),
                    "path": "a.mdx",
                })]
            );
            assert_eq!(fs::read(dir.path().join("a.mdx"))?, bytes);
        }
    }
    Ok(())
}

/// The input of pulldown-cmark issue 1200, which panics at `firstpass.rs:2086`: a task item
/// that holds only a backslash hard break, then a setext underline.
/// <https://github.com/pulldown-cmark/pulldown-cmark/issues/1200>
const TASK_BREAK: &str = "- [ ] \\\n  ---\n";

/// Lints `file` and the clean `companion` and checks that the contained panic is a
/// `lint-failed` notice, that the companion is still reported and that `file` is untouched.
fn assert_contained(
    (file, bytes): (&str, &[u8]),
    (companion, clean): (&str, &str),
    flags: &[&str],
    fix: bool,
) -> TestResult {
    let dir = tempfile::tempdir_in(support::neutral_dir())?;
    let home = tempfile::tempdir_in(support::neutral_dir())?;
    fs::write(dir.path().join(file), bytes)?;
    fs::write(dir.path().join(companion), clean)?;
    let mut args = vec!["lint"];
    args.extend(flags);
    if fix {
        args.push("--fix");
    }
    args.extend([file, companion]);
    let out = slopvac(dir.path(), home.path(), &args)?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let all = format!("{stdout}{stderr}");
    assert_eq!(out.status.code(), Some(2), "{all}");
    assert!(all.contains("lint-failed"), "{all}");
    assert!(all.contains("the parser failed on this input"), "{all}");
    assert!(
        all.contains(companion),
        "the clean file is still reported:\n{all}"
    );
    assert_quiet("stdout", &stdout, dir.path(), home.path());
    assert_quiet("stderr", &stderr, dir.path(), home.path());
    assert_eq!(fs::read(dir.path().join(file))?, bytes);
    Ok(())
}

#[rstest]
fn a_markdown_parser_panic_is_a_lint_failed_notice(#[values(false, true)] fix: bool) -> TestResult {
    assert_contained(
        ("a.md", TASK_BREAK.as_bytes()),
        ("ok.md", "# Ok\n\nHello there.\n"),
        &[],
        fix,
    )
}

/// The comment text of `lib.rs` reads back, after the `//` markers and one blank of each
/// line are dropped, as the issue input. The companion is a source file too: `ok.md` is not
/// one, and code-comment mode reports it as unreadable.
#[rstest]
fn a_markdown_parser_panic_in_a_source_file_comment_is_a_lint_failed_notice(
    #[values(false, true)] fix: bool,
) -> TestResult {
    assert_contained(
        ("lib.rs", b"// - [ ] \\\n//   ---\nfn main() {}\n"),
        ("ok.rs", "fn ok() {}\n"),
        &["--mode", "code-comments"],
        fix,
    )
}

/// The same comment on standard input. `--stdin` takes no `--fix` and no paths; the source
/// file case above covers `--fix`.
#[test]
fn a_markdown_parser_panic_in_a_code_comment_is_a_lint_failed_notice() -> TestResult {
    let dir = tempfile::tempdir_in(support::neutral_dir())?;
    let home = tempfile::tempdir_in(support::neutral_dir())?;
    let args = [
        "lint",
        "--stdin",
        "--mode",
        "code-comments",
        "--language",
        "rust",
    ];
    let out = command(dir.path(), home.path(), &args)
        .write_stdin("// - [ ] \\\n//   ---\nfn main() {}\n")
        .output()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let all = format!("{stdout}{stderr}");
    assert_eq!(out.status.code(), Some(2), "{all}");
    assert!(all.contains("lint-failed"), "{all}");
    assert!(all.contains("the parser failed on this input"), "{all}");
    assert_quiet("stdout", &stdout, dir.path(), home.path());
    assert_quiet("stderr", &stderr, dir.path(), home.path());
    Ok(())
}

/// The inputs below are copies of the `fuzz/seeds/config_load/` seeds. `toml_edit` 0.25.21
/// panics on them when it is built with `toml_parser` 1.1.7, and the shipped lock holds
/// `toml_edit` 0.25.22, which returns an error. With the shipped lock these inputs do not
/// panic, so this test pins the `config-parse` error path (exit 2) and that stdout and stderr
/// carry no panic output, absolute paths or registry text.
#[rstest]
#[case::config_d33d6d(include_bytes!("../fixtures/parser-panic/config-rv-panic-d33d6db442e836adc88e145c0573b79e23639bd8").to_vec())]
#[case::config_cbc7a1(include_bytes!("../fixtures/parser-panic/config-rv-panic-cbc7a19558595013399799c6256ae0ada049b2c6").to_vec())]
fn a_toml_parser_panic_in_the_config_is_a_config_parse_error(#[case] bytes: Vec<u8>) -> TestResult {
    let dir = tempfile::tempdir_in(support::neutral_dir())?;
    let home = tempfile::tempdir_in(support::neutral_dir())?;
    fs::write(dir.path().join("slopvac.toml"), &bytes)?;
    fs::write(dir.path().join("ok.md"), "# Ok\n\nHello there.\n")?;
    let out = slopvac(dir.path(), home.path(), &["lint", "ok.md"])?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let all = format!("{stdout}{stderr}");
    assert_eq!(out.status.code(), Some(2), "{all}");
    assert!(all.contains("config-parse"), "{all}");
    assert_quiet("stdout", &stdout, dir.path(), home.path());
    assert_quiet("stderr", &stderr, dir.path(), home.path());
    Ok(())
}

/// An MDX syntax error is a `lint-failed` notice that names where the error is and quotes no
/// document text: the tag name in the parser's reason is the user's own text (policies
/// section 1.7). The position counts the front matter. The test reads the JSON report with
/// this file's own runner and `serde_json`, not snapbox, because it matches one field.
#[test]
fn an_mdx_syntax_error_notice_quotes_no_document_text() -> TestResult {
    let dir = tempfile::tempdir_in(support::neutral_dir())?;
    let home = tempfile::tempdir_in(support::neutral_dir())?;
    fs::write(
        dir.path().join("a.mdx"),
        "---\ntitle: x\n---\n# T\n\n<Sentinelco>\n\nhi </Other>\n",
    )?;
    let out = slopvac(
        dir.path(),
        home.path(),
        &["lint", "a.mdx", "--format", "json"],
    )?;
    assert_eq!(out.status.code(), Some(2));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let notices = report["notices"]
        .as_array()
        .expect("the report has notices");
    let failed: Vec<&serde_json::Value> = notices
        .iter()
        .filter(|n| n["code"] == "lint-failed")
        .collect();
    assert_eq!(failed.len(), 1, "one lint-failed notice: {notices:?}");
    let message = failed[0]["message"]
        .as_str()
        .expect("a notice has a message");
    // Line 8 counts the three front matter lines.
    assert!(message.contains("line 8, column 4"), "{message}");
    for tag in ["Sentinelco", "Other"] {
        assert!(
            !message.contains(tag),
            "the notice quotes the document: {message}"
        );
        assert!(!String::from_utf8_lossy(&out.stderr).contains(tag));
    }
    Ok(())
}

/// A character reference with no `;` at the end of a JSX attribute value made `markdown`
/// 1.0.0 index past the value (markdown-rs#265), so the file was a `lint-failed` notice with
/// exit 2. It now lints: exit 0 or 1, and no `lint-failed` notice in the JSON report.
#[rstest]
#[case::abbreviation("<abbr title=\"AT&T\">AT&T</abbr> is a company.\n")]
#[case::minimal("<a b=\"&a\">x</a>\n")]
fn an_attribute_reference_with_no_semicolon_lints(#[case] text: &str) -> TestResult {
    let dir = tempfile::tempdir_in(support::neutral_dir())?;
    let home = tempfile::tempdir_in(support::neutral_dir())?;
    fs::write(dir.path().join("a.mdx"), text)?;
    let out = slopvac(
        dir.path(),
        home.path(),
        &["lint", "a.mdx", "--format", "json"],
    )?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(matches!(out.status.code(), Some(0 | 1)), "{stderr}");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let notices = report["notices"]
        .as_array()
        .expect("the report has notices");
    assert!(
        notices.iter().all(|n| n["code"] != "lint-failed"),
        "{notices:?}"
    );
    Ok(())
}
