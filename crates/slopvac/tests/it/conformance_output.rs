//! Conformance tests R1 to R4 and C1 to C4 (policies.md section 4): what the installed binary
//! logs, and how it colours its output. Only the tests of rows R1 to R4 and C1 to C4 carry a row
//! marker. The other rows are on the ungated list in `tests/contract/test_policies_section4_rows.py` until
//! a test proves them. The `TERM=dumb` test carries no row marker; see its doc comment.
//!
//! Each test runs the built binary with an isolated home, cache and working directory, with the
//! update check off and every colour, logging and CI variable removed. A test sets the variables
//! it needs.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::stderr_mode;

use assert_cmd::Command;
use std::fs;
use std::path::Path;

/// Every report format `lint --format` takes.
const FORMATS: [&str; 12] = [
    "text",
    "pretty",
    "full",
    "json",
    "github",
    "sarif",
    "rdjsonl",
    "codeclimate",
    "junit",
    "checkstyle",
    "markdown",
    "html",
];

/// A document that yields both an error and a warning.
const FINDINGS: &str = "# Title\n\nWe leverage the tools.\n";

fn slopvac(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    isolate(&mut cmd, dir);
    cmd
}

/// Give `cmd` the isolated home, cache and working directory, and none of the variables that
/// change colour, logging or the workflow mode.
fn isolate(cmd: &mut Command, dir: &Path) {
    cmd.current_dir(dir)
        .env("HOME", dir)
        .env("SLOPVAC_CACHE_DIR", dir.join("cache"))
        .env("XDG_CACHE_HOME", dir.join("xdg-cache"))
        .env("XDG_DATA_HOME", dir.join("xdg-data"))
        .env("XDG_STATE_HOME", dir.join("xdg-state"))
        .env("TMPDIR", dir.join("tmp"))
        .env("SLOPVAC_NO_UPDATE_CHECK", "1");
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "NO_COLOR",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
        "TERM",
        "GH_TOKEN",
        "GITHUB_TOKEN",
    ] {
        cmd.env_remove(var);
    }
    for var in stderr_mode::TERMINAL_STDERR {
        cmd.env_remove(var);
    }
}

/// A project directory with a config, so that it is the project root, and one document.
fn project(doc: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::create_dir(dir.path().join("tmp")).expect("tmp dir");
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("config");
    fs::write(dir.path().join("doc.md"), doc).expect("doc");
    dir
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// `output` as stdout then stderr, for a search over both.
fn everything(output: &std::process::Output) -> String {
    format!("{}\n{}", text(&output.stdout), text(&output.stderr))
}

/// Whether `line` is a record of the trace logger: `<RFC 3339 time>Z <LEVEL> ...`.
fn is_trace_record(line: &str) -> bool {
    let bytes = line.as_bytes();
    let dated = bytes.len() > 11
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[10] == b'T';
    dated
        && line.split_once("Z ").is_some_and(|(_, rest)| {
            ["TRACE ", "DEBUG ", "INFO ", "WARN ", "ERROR "]
                .iter()
                .any(|level| rest.trim_start().starts_with(level))
        })
}

/// The output of a run split in two: the trace records on stderr, and the rest of both
/// streams (reports, errors, notices and panic diagnostics).
struct Split {
    logs: String,
    rest: String,
}

fn split(output: &std::process::Output) -> Split {
    let (logs, errors): (Vec<&str>, Vec<&str>) = std::str::from_utf8(&output.stderr)
        .expect("utf-8 stderr")
        .lines()
        .partition(|line| is_trace_record(line));
    Split {
        logs: logs.join("\n"),
        rest: format!("{}\n{}", text(&output.stdout), errors.join("\n")),
    }
}

/// `ATX_UNCLOSED_TAG` of `lint_parser_panic.rs`: the vendored MDX parser panics on it
/// (`to_mdast.rs:1252`).
const PARSER_PANIC: &[u8] = b"# <a> #\n";

/// Remove every ANSI escape sequence: `ESC [ ... final byte`, and `ESC ] ... BEL` or `ESC \`.
fn strip_escapes(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for next in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&next) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(next) = chars.next() {
                    if next == '\u{7}' || (next == '\u{1b}' && chars.next() == Some('\\')) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

mod conformance {
    use super::*;
    use rstest::rstest;

    const TERMS: &str = "schema_version = 3\n\n[[terms]]\nterm = \"Zorblaxsentinel\"\nkind = \"product\"\n\n[[terms]]\nterm = \"Fmsentinel7731\"\nkind = \"product\"\n";

    /// The front matter sentinel sits in `slopvac.terms.allow`, an effective setting, and the
    /// first `assert!` below proves that the setting took effect. The title holds a second one.
    /// Conformance: R1
    #[test]
    fn trace_logging_copies_no_text_match_front_matter_or_term() {
        let doc = "---\ntitle: TITLESENTINEL-5519\nslopvac:\n  v: 3\n  terms:\n    allow: [fmsentinel7731]\n---\n\n# Title\n\nBODYSENTINEL-4471 runs zorblaxsentinel and fmsentinel7731 today.\n";
        let dir = project(doc);
        fs::write(dir.path().join("terms.toml"), TERMS).expect("terms");
        fs::write(
            dir.path().join("slopvac.toml"),
            "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\n",
        )
        .expect("config");
        let out = slopvac(dir.path())
            .env("SLOPVAC_LOG", "trace")
            .args(["lint", "--format", "json", "doc.md"])
            .output()
            .expect("run");
        let stdout = text(&out.stdout);
        // The control: the report carries the match, so the document was linted.
        assert!(stdout.contains("core:terms.casing"), "{stdout}");
        // The front matter setting is in effect: it allows the spelling the config term forbids.
        assert!(
            stdout.contains("\\\"zorblaxsentinel\\\" is not"),
            "{stdout}"
        );
        assert!(
            !stdout.contains("\\\"fmsentinel7731\\\" is not"),
            "{stdout}"
        );
        let log = text(&out.stderr);
        assert!(log.contains("lint start"), "no log lines: {log}");
        for sentinel in [
            "FMSENTINEL",
            "TITLESENTINEL",
            "BODYSENTINEL",
            "orblaxsentinel",
        ] {
            assert!(
                !log.to_lowercase().contains(&sentinel.to_lowercase()),
                "`{sentinel}` leaked into the log: {log}"
            );
        }
    }

    /// The trace record of the input names the document `<stdin>`, and no log, report, error
    /// or panic diagnostic holds the temporary path or the project path.
    /// Conformance: R2
    #[test]
    fn heavy_a_stdin_run_logs_the_stdin_name_and_no_temporary_path() {
        let dir = project("");
        let tmp = dir.path().join("tmp");
        let forbidden = [tmp.display().to_string(), dir.path().display().to_string()];
        let run = |args: &[&str], stdin: &[u8]| {
            let out = slopvac(dir.path())
                .env("SLOPVAC_LOG", "trace")
                .args(args)
                .write_stdin(stdin.to_vec())
                .output()
                .expect("run");
            let parts = split(&out);
            assert!(
                parts.logs.contains("resolved globals"),
                "no trace records: {}",
                everything(&out)
            );
            for path in &forbidden {
                assert!(!parts.logs.contains(path.as_str()), "logs: {}", parts.logs);
                assert!(
                    !parts.rest.contains(path.as_str()),
                    "output: {}",
                    parts.rest
                );
            }
            (out.status.code(), parts.rest, parts.logs)
        };

        let (code, rest, logs) = run(&["lint", "--stdin"], FINDINGS.as_bytes());
        assert_eq!(code, Some(1), "{rest}");
        assert!(
            logs.contains(r#"lint input document="<stdin>""#),
            "the trace record names no stdin document: {logs}"
        );
        assert!(rest.contains("<stdin>:3:"), "the report: {rest}");

        // An error about the stdin document names it the same way.
        let (code, rest, logs) = run(&["lint", "--stdin"], &[0x66, 0xff, 0x6f]);
        assert_eq!(code, Some(2), "{rest}");
        assert!(rest.contains("<stdin>"), "the error: {rest}");
        assert!(
            logs.contains(r#"lint input document="<stdin>""#),
            "a stdin that is not UTF-8 still gets its trace record: {logs}"
        );

        // So does the diagnostic of a contained parser panic.
        let (code, rest, _) = run(&["lint", "--stdin", "--language", "mdx"], PARSER_PANIC);
        assert_eq!(code, Some(2), "{rest}");
        assert!(
            rest.contains("error[lint-failed]: <stdin>: the parser failed on this input"),
            "the panic diagnostic: {rest}"
        );
        assert!(!rest.contains("panicked at"), "{rest}");
    }

    /// The trace records name each document relative to the project root inside it and as
    /// `<external>/<file name>` outside it, and hold no absolute path of either root. The report
    /// and the errors use the same labels.
    /// Row R3 stays ungated: `lint .` logs the directory argument, not the documents under it.
    #[test]
    fn paths_log_relative_inside_the_root_and_as_external_outside_it() {
        let dir = project(FINDINGS);
        let outside = tempfile::tempdir().expect("outside dir");
        fs::write(outside.path().join("far.md"), FINDINGS).expect("far doc");
        fs::write(outside.path().join("bad.md"), [0xff_u8]).expect("bad doc");
        fs::write(dir.path().join("bad.md"), [0xff_u8]).expect("bad doc");
        let out = slopvac(dir.path())
            .env("SLOPVAC_LOG", "trace")
            .args(["lint", "doc.md", "bad.md"])
            .arg(outside.path().join("far.md"))
            .arg(outside.path().join("bad.md"))
            .output()
            .expect("run");
        let Split { logs, rest } = split(&out);
        assert!(
            logs.contains("lint start"),
            "no trace records: {}",
            everything(&out)
        );
        for label in [
            r#"document="doc.md""#,
            r#"document="bad.md""#,
            r#"document="<external>/far.md""#,
            r#"document="<external>/bad.md""#,
        ] {
            assert!(logs.contains(label), "no record `{label}`: {logs}");
        }
        assert!(rest.contains("doc.md:3:"), "{rest}");
        assert!(rest.contains("bad.md: "), "{rest}");
        assert!(rest.contains("<external>/far.md"), "{rest}");
        assert!(rest.contains("<external>/bad.md"), "{rest}");
        for root in [dir.path(), outside.path()] {
            let root = root.display().to_string();
            assert!(!logs.contains(&root), "logs: {logs}");
            assert!(!rest.contains(&root), "output: {rest}");
        }
    }

    /// A fake `gh` on its own `PATH` directory. It records `GH_TOKEN` in a file, so the test
    /// knows that `gh` held the token, and writes the token to its standard error, as an error
    /// of the real `gh` can. With `fail` it also writes it to standard output and exits 1 for
    /// the call in `fail`.
    fn token_leaking_gh(dir: &Path, fail: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let seen = dir.join("seen-token.log");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$GH_TOKEN\" >> \"$SEEN_LOG\"\nprintf 'gh: %s\\n' \"$GH_TOKEN\" >&2\nif [ \"$1\" = '{fail}' ]; then printf '%s\\n' \"$GH_TOKEN\"; exit 1; fi\nif [ \"$1\" = auth ]; then exit 0; fi\necho https://github.com/slopvac/slopvac/issues/5\n"
        );
        let bin = dir.join("gh");
        fs::write(&bin, script).expect("fake gh");
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).expect("mode");
        seen
    }

    /// Conformance: R4
    #[rstest]
    #[case::filed("none")]
    #[case::login_check_fails("auth")]
    #[case::create_fails("issue")]
    fn a_token_in_gh_output_reaches_no_log_error_or_notice_of_report_gh(#[case] fail: &str) {
        const TOKEN: &str = "ghp_TOKSECRET99";
        let dir = project(FINDINGS);
        let bin_dir = tempfile::tempdir().expect("tempdir");
        let seen = token_leaking_gh(bin_dir.path(), fail);
        let body = dir.path().join("body.md");
        let out = slopvac(dir.path())
            .env("PATH", bin_dir.path())
            .env("SLOPVAC_LOG", "trace")
            .env("GH_TOKEN", TOKEN)
            .env("SEEN_LOG", &seen)
            .args(["report", "bug", "--title", "crash on empty input"])
            .args([
                "--field",
                "agent=Claude Code",
                "--field",
                "model=test-model",
                "--field",
                "harness=test-harness 1.0",
                "--field",
                "latest=Yes",
                "--field",
                "duplicates=true",
                "--field",
                "environment={\"ok\":true}",
                "--field",
                "command=slopvac lint doc.md",
                "--field",
                "what-happened=it crashed",
                "--field",
                "expected=no crash",
                "--field",
                "reporter=true",
            ])
            .arg("--body-file")
            .arg(&body)
            .args(["--gh", "--yes"])
            .output()
            .expect("run");
        let all = everything(&out);
        // The run reached `gh`, which held the token, and the outcome is the one under test.
        let held = fs::read_to_string(&seen).expect("gh ran");
        assert!(held.contains(TOKEN), "gh did not receive GH_TOKEN");
        let expected = if fail == "none" { 0 } else { 2 };
        assert_eq!(out.status.code(), Some(expected), "{fail}: {all}");
        assert!(!all.contains("SECRET"), "{fail}: leaked: {all}");
        assert!(!all.contains("gh: "), "{fail}: gh stderr forwarded: {all}");
        let written = fs::read_to_string(&body).expect("the body file");
        assert!(!written.contains("SECRET"), "{fail}: body file: {written}");
    }

    #[rstest]
    #[case::doctor(&["doctor"])]
    #[case::plugins_list(&["plugins", "list"])]
    #[case::plugins_sync(&["plugins", "sync", "--offline"])]
    #[case::add_https(&["plugins", "add", "acme", "--source", "https://user:PWSECRET@h.example/x.tar.gz"])]
    #[case::add_oci(&["plugins", "add", "acme", "--source", "oci://user:PWSECRET@h.example/x:1"])]
    fn a_token_and_registry_credentials_appear_in_no_log_error_or_notice(#[case] args: &[&str]) {
        let dir = project(FINDINGS);
        // A registry URL with credentials, in the config.
        fs::write(
            dir.path().join("slopvac.toml"),
            "schema_version = 3\n\n[[index.extra]]\nname = \"acme\"\nsource = \"https://user:PWSECRET@h.example/x?token=PWSECRET\"\n",
        )
        .expect("config");
        for config_with_credentials in [true, false] {
            if !config_with_credentials {
                fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").expect("config");
            }
            let out = slopvac(dir.path())
                .env("SLOPVAC_LOG", "trace")
                .env("GH_TOKEN", "ghp_TOKSECRET99")
                .args(args)
                .output()
                .expect("run");
            let all = everything(&out);
            assert!(!all.contains("SECRET"), "{args:?} leaked: {all}");
        }
    }

    /// The case of [`a_token_and_registry_credentials_appear_in_no_log_error_or_notice`] that takes 1 s or more, for the merge queue.
    #[rstest]
    #[case::lint(&["lint", "doc.md"])]
    fn heavy_a_token_and_registry_credentials_appear_in_no_log_error_or_notice(
        #[case] args: &[&str],
    ) {
        a_token_and_registry_credentials_appear_in_no_log_error_or_notice(args);
    }

    /// Conformance: C1
    #[test]
    fn nightly_no_format_carries_an_escape_byte_on_a_pipe() {
        let dir = project(FINDINGS);
        for format in FORMATS {
            let out = slopvac(dir.path())
                .args(["lint", "--format", format, "doc.md"])
                .output()
                .expect("run");
            assert!(!text(&out.stdout).is_empty(), "{format}: empty report");
            assert!(
                !out.stdout.contains(&0x1b),
                "{format}: escape byte in stdout"
            );
            assert!(
                !out.stderr.contains(&0x1b),
                "{format}: escape byte in stderr"
            );
        }
    }

    /// Run `pretty` with the given colour arguments and environment.
    fn pretty(args: &[&str], env: &[(&str, &str)]) -> String {
        let dir = project(FINDINGS);
        let mut cmd = slopvac(dir.path());
        for (name, value) in env {
            cmd.env(name, value);
        }
        let out = cmd
            .args(["lint", "--format", "pretty"])
            .args(args)
            .arg("doc.md")
            .output()
            .expect("run");
        text(&out.stdout)
    }

    /// Run `lint` with the trace logger on, and return the raw stdout and stderr.
    fn logged(format: &str, args: &[&str], env: &[(&str, &str)]) -> (String, String) {
        let dir = project(FINDINGS);
        let mut cmd = slopvac(dir.path());
        for (name, value) in env {
            cmd.env(name, value);
        }
        let out = cmd
            .env("SLOPVAC_LOG", "trace")
            .args(["lint", "--format", format])
            .args(args)
            .arg("doc.md")
            .output()
            .expect("run");
        (text(&out.stdout), text(&out.stderr))
    }

    /// Conformance: C2
    #[rstest]
    #[case::no_color_variable(&[], &[("NO_COLOR", "1"), ("FORCE_COLOR", "1")])]
    #[case::no_color_flag(&["--no-color"], &[("FORCE_COLOR", "1")])]
    fn heavy_colour_off_removes_every_escape_from_both_streams_with_logging_on(
        #[case] args: &[&str],
        #[case] env: &[(&str, &str)],
    ) {
        for format in ["pretty", "full"] {
            // The control: `FORCE_COLOR` alone colours the report and the log lines, so the
            // same run with a colour-off choice is clean because of that choice.
            let (forced_out, forced_err) = logged(format, &[], &[("FORCE_COLOR", "1")]);
            assert!(forced_out.contains('\u{1b}'), "{format}: {forced_out:?}");
            assert!(forced_err.contains('\u{1b}'), "{format}: {forced_err:?}");
            let (shown, log) = logged(format, args, env);
            assert!(shown.contains("leverage"), "{format}: {shown}");
            assert!(!shown.contains('\u{1b}'), "{format}: {shown:?}");
            assert!(log.contains("lint start"), "{format}: no log lines: {log}");
            assert!(!log.contains('\u{1b}'), "{format}: {log:?}");
        }
    }

    // The cases of `heavy_colour_off_removes_every_escape_from_both_streams_with_logging_on` that run in the nightly tier.
    #[rstest]
    #[case::color_never(&["--color", "never"], &[("FORCE_COLOR", "1")])]
    fn nightly_colour_off_removes_every_escape_from_both_streams_with_logging_on(
        #[case] args: &[&str],
        #[case] env: &[(&str, &str)],
    ) {
        heavy_colour_off_removes_every_escape_from_both_streams_with_logging_on(args, env);
    }

    /// Conformance: C3
    #[test]
    fn heavy_color_always_colours_a_pipe_and_wins_over_no_color() {
        let plain = pretty(&[], &[]);
        assert!(!plain.contains('\u{1b}'), "{plain:?}");
        let forced = pretty(&["--color", "always"], &[]);
        assert!(forced.contains("\u{1b}["), "{forced:?}");
        let beats_no_color = pretty(&["--color", "always"], &[("NO_COLOR", "1")]);
        assert!(beats_no_color.contains("\u{1b}["), "{beats_no_color:?}");
    }

    /// A document with two errors, one warning and one suggestion. The config turns a warning
    /// rule down to the suggestion severity, which no default rule of this document has.
    const ALL_SEVERITIES: &str = "# Title\n\nWe leverage the tools.\n\nIt is important to note that this is a game-changer.\n";
    const SUGGESTION_CONFIG: &str =
        "schema_version = 3\n\n[rules]\n\"prose-craft.first-person-plural\" = \"suggestion\"\n";

    /// Conformance: C4
    #[rstest]
    fn heavy_every_severity_and_verdict_is_a_word_once_the_escapes_are_stripped(
        #[values("text", "pretty", "full")] format: &str,
        #[values(true, false)] findings: bool,
    ) {
        let dir = project(if findings {
            ALL_SEVERITIES
        } else {
            "# Title\n\nPlain words here.\n"
        });
        if findings {
            fs::write(dir.path().join("slopvac.toml"), SUGGESTION_CONFIG).expect("config");
        }
        let run = |color: &str| {
            let out = slopvac(dir.path())
                .args(["lint", "--format", format, "--color", color, "doc.md"])
                // The layout depends on the width, and the binary reads `COLUMNS` even on a
                // pipe, so the snapshots pin it.
                .env("COLUMNS", "80")
                .output()
                .expect("run");
            text(&out.stdout)
        };
        let coloured = run("always");
        let stripped = strip_escapes(&coloured);
        if format != "text" {
            assert!(coloured.contains('\u{1b}'), "{coloured:?}");
        }
        // Colour adds a column layout, so the comparison with `never` is by words.
        let words = |shown: &str| {
            let mut words: Vec<String> = shown.split_whitespace().map(str::to_owned).collect();
            words.sort();
            words
        };
        assert_eq!(
            words(&stripped),
            words(&run("never")),
            "colour changed more than the escapes"
        );
        // The snapshot pins the words themselves, not only their agreement with `never`.
        let verdict = if findings { "FAIL" } else { "PASS" };
        for word in ["error", "warning", "suggestion"]
            .iter()
            .filter(|_| findings)
        {
            assert!(stripped.contains(word), "no `{word}` in {stripped}");
        }
        assert!(stripped.contains(verdict), "no `{verdict}` in {stripped}");
        insta::assert_snapshot!(format!("stripped_{format}_{verdict}"), stripped);
    }

    /// Toward row C5, which stays ungated: stdout here is a pipe, so the binary turns colour
    /// off before it reads `TERM`, and the test support has no terminal to run it on.
    #[rstest]
    fn a_dumb_terminal_gets_no_escape_no_box_border_and_no_cursor_control(
        #[values("text", "pretty", "full")] format: &str,
    ) {
        let dir = project(FINDINGS);
        let out = slopvac(dir.path())
            .env("TERM", "dumb")
            .args(["lint", "--format", format, "doc.md"])
            .output()
            .expect("run");
        let shown = text(&out.stdout);
        assert!(shown.contains("leverage"), "{shown}");
        assert!(!shown.contains('\u{1b}'), "{shown:?}");
        assert!(!shown.contains('\r'), "carriage return in {shown:?}");
        assert!(
            !shown
                .chars()
                .any(|c| ('\u{2500}'..='\u{257f}').contains(&c)),
            "box-drawing border in {shown}"
        );
    }
}
