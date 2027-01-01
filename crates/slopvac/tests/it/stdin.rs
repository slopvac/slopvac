//! Installed-binary tests for `lint --stdin` (compat rows `behavior:stdin-*`,
//! `opt:lint:--stdin`, `opt:lint:--language`; policies.md 1.7).
//!
//! These tests cover input handling, option checks and name redaction. Findings are checked
//! in `lint_engine.rs`.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use crate::support;

use assert_cmd::Command;
use predicates::prelude::*;

fn slopvac() -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    // Tests stay off the network: the update notice may refresh its cache after lint, doctor and prime.
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1");
    cmd.current_dir(support::neutral_dir());
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1");
    cmd
}

fn stdin_lint(args: &[&str]) -> Command {
    let mut cmd = slopvac();
    cmd.arg("lint").arg("--stdin").args(args);
    cmd
}

#[test]
fn utf8_document_on_stdin_is_accepted() {
    stdin_lint(&[])
        .write_stdin("Plain words, nothing more.\n")
        .assert()
        .code(0);
}

#[test]
fn empty_stdin_is_accepted() {
    stdin_lint(&[]).write_stdin("").assert().code(0);
}

#[test]
fn heavy_markdown_and_mdx_languages_are_linted() {
    for language in ["markdown", "mdx"] {
        stdin_lint(&["--language", language])
            .write_stdin("words\n")
            .assert()
            .code(0);
    }
}

#[test]
fn heavy_rst_is_accepted_and_checked_when_a_converter_exists() {
    // Without docutils the run is incomplete (exit 2) but never a usage error.
    let out = stdin_lint(&["--language", "rst"])
        .write_stdin("words\n")
        .output()
        .expect("run");
    assert!(matches!(out.status.code(), Some(0 | 2)), "{out:?}");
    assert!(!String::from_utf8_lossy(&out.stderr).contains("error[usage]"));
}

fn comments_report(source: &str) -> (Option<i32>, serde_json::Value) {
    let out = stdin_lint(&[
        "--mode",
        "code-comments",
        "--language",
        "python",
        "--format",
        "json",
    ])
    .write_stdin(source)
    .output()
    .expect("run");
    let report = serde_json::from_slice(&out.stdout).expect("a JSON report");
    (out.status.code(), report)
}

#[test]
fn a_clean_comment_on_stdin_passes_with_an_info_notice() {
    let (code, report) = comments_report("# Parse the input.\nx = 1\n");
    assert_eq!(code, Some(0), "{report}");
    let notices: Vec<(&str, &str)> = report["documents"][0]["unchecked"]
        .as_array()
        .expect("unchecked")
        .iter()
        .map(|n| {
            (
                n["code"].as_str().expect("code"),
                n["level"].as_str().expect("level"),
            )
        })
        .collect();
    assert_eq!(notices, [("comment-rules-not-run", "info")], "{report}");
}

#[test]
fn a_flagged_comment_on_stdin_fails_the_run() {
    let (code, report) = comments_report("# A silver bullet for parsing.\nx = 1\n");
    assert_eq!(code, Some(1), "{report}");
    let rules: Vec<&str> = report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| f["rule_id"].as_str().expect("rule_id"))
        .collect();
    assert_eq!(rules, ["core:orwell.stale-figure"], "{report}");
}

#[test]
fn truncated_multibyte_sequence_is_rejected() {
    // U+00E9 is C3 A9; the lone lead byte at offset 1 is incomplete.
    stdin_lint(&[])
        .write_stdin(&b"a\xc3"[..])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("(byte 1)"));
}

#[test]
fn error_output_never_shows_a_temporary_directory() {
    let scratch = tempfile::tempdir().expect("tempdir");
    let out = stdin_lint(&[])
        .env("TMPDIR", scratch.path())
        .env("SLOPVAC_LOG", "trace")
        .write_stdin(&b"\xff"[..])
        .output()
        .expect("run");
    let all = [out.stdout, out.stderr].concat();
    let all = String::from_utf8_lossy(&all);
    assert!(all.contains("<stdin>"), "{all}");
    assert!(!all.contains("slopvac-stdin"), "{all}");
    assert!(
        !all.contains(&scratch.path().display().to_string()),
        "{all}"
    );
}

/// The `..` refusal names the path as typed when it cannot leave the working directory
/// (policies.md, 1.7). A path that climbs out, or goes through a link, keeps `<external>/`.
/// `{cwd}` stands for the working directory.
#[cfg(unix)]
#[rstest::rstest]
#[case::inside("nope/../x.md", "nope/../x.md")]
#[case::below_a_directory("docs/nope/../x.md", "docs/nope/../x.md")]
#[case::absolute_inside("{cwd}/nope/../x.md", "nope/../x.md")]
#[case::climbs_out("../nope/../x.md", "<external>/x.md")]
#[case::climbs_out_later("nope/../../x.md", "<external>/x.md")]
#[case::through_a_link("link/nope/../x.md", "<external>/x.md")]
#[case::link_after_a_missing_directory("nope/../link/gone/../x.md", "<external>/x.md")]
fn the_stdin_filename_refusal_names_a_path_inside_the_working_directory(
    #[case] given: &str,
    #[case] shown: &str,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let outside = tempfile::tempdir().expect("outside");
    let cwd = dir.path().canonicalize().expect("canonical");
    std::fs::create_dir(cwd.join("docs")).expect("docs");
    std::os::unix::fs::symlink(outside.path(), cwd.join("link")).expect("link");
    let given = given.replace("{cwd}", &cwd.display().to_string());
    stdin_lint(&["--stdin-filename", &given])
        .current_dir(&cwd)
        .write_stdin("words\n")
        .assert()
        .code(2)
        // A usage error has no structured form.
        .stderr(predicate::str::contains(format!(
            "--stdin-filename {shown} keeps"
        )));
}

#[test]
fn trace_logging_never_copies_stdin_text() {
    let sentinel = "ZX9-STDIN-SENTINEL-3302";
    let out = stdin_lint(&[])
        .env("SLOPVAC_LOG", "trace")
        .write_stdin(format!("# {sentinel}\n"))
        .output()
        .expect("run");
    let all = [out.stdout, out.stderr].concat();
    assert!(!String::from_utf8_lossy(&all).contains(sentinel));
}

#[test]
fn rejected_combinations_are_usage_errors() {
    let cases: &[(&[&str], &str)] = &[
        (&["README.md"], "PATH must be empty"),
        (
            &["--diff-base", "HEAD"],
            "--diff-base is not supported with --stdin.",
        ),
        (
            &["--diff-working-tree"],
            "--diff-working-tree is not supported with --stdin.",
        ),
        (
            &["--fix"],
            "--fix is not supported with --stdin because stdin has no file to write back to.",
        ),
        (&["--open"], "--open is not supported with --stdin."),
        (
            &["--mode", "code-comments"],
            "--language is required with --stdin in code-comments mode, set by --mode.",
        ),
        (
            &["--language", "unknown"],
            "--language \"unknown\" is not valid for any mode. Valid values: c, clojure, cpp, csharp, css, dart, elixir, fsharp, go, haskell, html, java, javascript, julia, kotlin, less, lua, markdown, mdx, perl, php, powershell, proto, python, r, rst, ruby, rust, scala, scss, shell, swift, text, toml, typescript.",
        ),
        (
            &["--mode", "prose", "--language", "python"],
            "not valid for mode prose, set by --mode",
        ),
        (
            &["--language", "python"],
            "not valid for mode prose, set by the default",
        ),
        (
            &["--mode", "code-comments", "--language", "markdown"],
            "not valid for mode code-comments",
        ),
    ];
    for (args, message) in cases {
        stdin_lint(args).write_stdin("x\n").assert().code(2).stderr(
            predicate::str::starts_with("error[usage]: ").and(predicate::str::contains(*message)),
        );
    }
}

#[test]
fn language_without_stdin_is_a_usage_error() {
    slopvac()
        .args(["lint", "--language", "markdown", "README.md"])
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with("error[usage]: "));
}

#[test]
fn bad_options_fail_before_stdin_is_read() {
    stdin_lint(&["--fix"])
        .write_stdin(&b"\xff"[..])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--fix is not supported"))
        .stderr(predicate::str::contains("UTF-8").not());
}

mod compat {
    mod preserve {
        use super::super::*;

        const SLOP: &str = "We leverage synergy to delve into robust solutions.\n";

        /// The exit code and stdout of `lint --stdin --format <format> <extra>` on `SLOP`.
        fn stdin_run(format: &str, extra: &[&str]) -> (Option<i32>, Vec<u8>) {
            let out = stdin_lint(&["--format", format])
                .args(extra)
                .write_stdin(SLOP)
                .output()
                .expect("run");
            (out.status.code(), out.stdout)
        }

        /// Compat: opt:lint:--stdin, behavior:stdin-text
        #[test]
        fn stdin_is_linted_as_one_document() {
            let (code, stdout) = stdin_run("json", &[]);
            assert_eq!(code, Some(1));
            let report: serde_json::Value = serde_json::from_slice(&stdout).expect("JSON");
            assert_eq!(report["summary"]["documents"], 1, "{report}");
            let rules: Vec<&str> = report["documents"][0]["findings"]
                .as_array()
                .expect("findings")
                .iter()
                .map(|f| f["rule_id"].as_str().expect("rule_id"))
                .collect();
            assert!(
                rules.contains(&"core:prose-inflation.slop-lexicon"),
                "{rules:?}"
            );
        }

        /// Every report names the document `<stdin>`, and a `--stdin-filename` never shows.
        /// Compat: behavior:stdin-name-redaction
        #[test]
        fn stdin_shows_as_stdin_in_every_output() {
            let hidden = ["--stdin-filename", "private-dir/hidden-name.md"];
            let run = |format: &str| {
                let (code, stdout) = stdin_run(format, &hidden);
                assert_eq!(code, Some(1), "{format}");
                let leaked = stdout.windows(11).any(|w| w == b"hidden-name");
                assert!(!leaked, "{format} shows the --stdin-filename");
                stdout
            };
            // Six independent runs, side by side.
            let [json_out, sarif, rdjsonl, text, github, html] = std::thread::scope(|scope| {
                ["json", "sarif", "rdjsonl", "text", "github", "html"]
                    .map(|format| scope.spawn(move || run(format)))
                    .map(|handle| handle.join().expect("the run thread"))
            });
            let json = |bytes: &[u8]| -> serde_json::Value {
                serde_json::from_slice(bytes).expect("JSON output")
            };
            assert_eq!(json(&json_out)["documents"][0]["path"], "<stdin>");
            for result in json(&sarif)["runs"][0]["results"]
                .as_array()
                .expect("results")
            {
                let uri = &result["locations"][0]["physicalLocation"]["artifactLocation"]["uri"];
                assert_eq!(uri, "%3Cstdin%3E");
            }
            for line in rdjsonl.split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
                let diagnostic: serde_json::Value = serde_json::from_slice(line).expect("rdjsonl");
                assert_eq!(diagnostic["location"]["path"], "<stdin>");
            }
            for (out, name) in [
                (text, &b"<stdin>"[..]),
                (github, b"file=<stdin>"),
                (html, b"&lt;stdin&gt;"),
            ] {
                let shown = out.windows(name.len()).any(|w| w == name);
                assert!(shown, "{}", String::from_utf8_lossy(name));
            }
        }

        /// Compat: behavior:stdin-invalid-utf8
        #[test]
        fn invalid_utf8_names_stdin_and_the_first_bad_byte() {
            // "abc" is three valid bytes, so the first bad byte sits at offset 3.
            stdin_lint(&[])
                .write_stdin(&b"abc\xff text.\n"[..])
                .assert()
                .code(2)
                .stderr(predicate::str::starts_with(
                    "error[input-not-utf8]: <stdin>: not valid UTF-8 (byte 3)",
                ))
                .stdout(predicate::str::is_empty());
        }
    }
}
