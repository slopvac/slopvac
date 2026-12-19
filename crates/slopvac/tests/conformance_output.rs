//! Conformance tests R1 to R4 and C1 to C4 (policies.md section 4): what the installed binary
//! logs, and how it colours its output. The R1, R2, R3, C1 and C3 tests carry a row marker. The
//! other rows are on the ungated list in `tests/contract/test_policies_section4_rows.py` until a
//! test proves them. The `TERM=dumb` test carries no row marker; see its doc comment.
//!
//! Each test runs the built binary with an isolated home, cache and working directory, with the
//! update check off and every colour, logging and CI variable removed. A test sets the variables
//! it needs.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

mod stderr_mode;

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
    cmd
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

/// The first REPRODUCER of `lint_parser_panic.rs`: the MDX parser panics on it.
const PARSER_PANIC: &[u8] = b"=\n=\n=\na\n=\n";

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

    /// The trace records name the document `<stdin>` and hold no path of the run. The report,
    /// the error and the panic diagnostic name it `<stdin>` too.
    /// Conformance: R2
    #[test]
    fn a_stdin_run_logs_the_stdin_name_and_no_temporary_path() {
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
            (out.status.code(), parts)
        };

        let run_rest = |args: &[&str], stdin: &[u8]| {
            let (code, parts) = run(args, stdin);
            (code, parts.rest)
        };
        let (code, parts) = run(&["lint", "--stdin"], FINDINGS.as_bytes());
        let rest = parts.rest;
        assert!(
            parts.logs.contains("lint target document=\"<stdin>\""),
            "the logs name no stdin document: {}",
            parts.logs
        );
        assert_eq!(code, Some(1), "{rest}");
        assert!(rest.contains("<stdin>:3:"), "the report: {rest}");

        // An error about the stdin document names it the same way.
        let (code, rest) = run_rest(&["lint", "--stdin"], &[0x66, 0xff, 0x6f]);
        assert_eq!(code, Some(2), "{rest}");
        assert!(rest.contains("<stdin>"), "the error: {rest}");

        // So does the diagnostic of a contained parser panic.
        let (code, rest) = run_rest(&["lint", "--stdin", "--language", "mdx"], PARSER_PANIC);
        assert_eq!(code, Some(2), "{rest}");
        assert!(
            rest.contains("error[lint-failed]: <stdin>: the parser failed on this input"),
            "the panic diagnostic: {rest}"
        );
        assert!(!rest.contains("panicked at"), "{rest}");
    }

    /// The trace records name each file relative to the project root, or as
    /// `<external>/<file name>`, and hold no absolute path of either root. The report and the
    /// errors use the same labels.
    /// Conformance: R3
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
        for label in ["doc.md", "bad.md", "<external>/far.md", "<external>/bad.md"] {
            let record = format!("lint target document=\"{label}\"");
            assert!(logs.contains(&record), "no record `{record}`: {logs}");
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

    #[rstest]
    #[case::lint(&["lint", "doc.md"])]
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

    /// Conformance: C1
    #[test]
    fn no_format_carries_an_escape_byte_on_a_pipe() {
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

    #[rstest]
    #[case::no_color_variable(&[], &[("NO_COLOR", "1"), ("FORCE_COLOR", "1")])]
    #[case::color_never(&["--color", "never"], &[("FORCE_COLOR", "1")])]
    #[case::no_color_flag(&["--no-color"], &[("FORCE_COLOR", "1")])]
    fn colour_off_removes_every_escape_even_with_force_color(
        #[case] args: &[&str],
        #[case] env: &[(&str, &str)],
    ) {
        for format in ["pretty", "full"] {
            let dir = project(FINDINGS);
            let mut cmd = slopvac(dir.path());
            for (name, value) in env {
                cmd.env(name, value);
            }
            let out = cmd
                .args(["lint", "--format", format])
                .args(args)
                .arg("doc.md")
                .output()
                .expect("run");
            let shown = text(&out.stdout);
            assert!(shown.contains("leverage"), "{format}: {shown}");
            assert!(!shown.contains('\u{1b}'), "{format}: {shown:?}");
        }
    }

    /// Conformance: C3
    #[test]
    fn color_always_colours_a_pipe_and_wins_over_no_color() {
        let plain = pretty(&[], &[]);
        assert!(!plain.contains('\u{1b}'), "{plain:?}");
        let forced = pretty(&["--color", "always"], &[]);
        assert!(forced.contains("\u{1b}["), "{forced:?}");
        let beats_no_color = pretty(&["--color", "always"], &[("NO_COLOR", "1")]);
        assert!(beats_no_color.contains("\u{1b}["), "{beats_no_color:?}");
    }

    #[rstest]
    fn every_severity_and_verdict_is_a_word_once_the_escapes_are_stripped(
        #[values("pretty", "full")] format: &str,
    ) {
        let dir = project(FINDINGS);
        let run = |color: &str| {
            let out = slopvac(dir.path())
                .args(["lint", "--format", format, "--color", color, "doc.md"])
                .output()
                .expect("run");
            text(&out.stdout)
        };
        let coloured = run("always");
        assert!(coloured.contains('\u{1b}'), "{coloured:?}");
        let stripped = strip_escapes(&coloured);
        // Colour adds a column layout, so compare the words, not the line breaks.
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
        for word in ["error", "warning", "FAIL"] {
            assert!(stripped.contains(word), "no `{word}` in {stripped}");
        }
        fs::write(
            dir.path().join("clean.md"),
            "# Title\n\nPlain words here.\n",
        )
        .expect("clean");
        let out = slopvac(dir.path())
            .args(["lint", "--format", format, "--color", "always", "clean.md"])
            .output()
            .expect("run");
        assert!(strip_escapes(&text(&out.stdout)).contains("PASS"));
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
