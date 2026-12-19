//! Conformance tests R1 to R4 and C1 to C5 (policies.md section 4): what the installed binary
//! logs, and how it colours its output.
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

    const TERMS: &str =
        "schema_version = 3\n\n[[terms]]\nterm = \"Zorblaxsentinel\"\nkind = \"product\"\n";

    /// Conformance: R1
    #[test]
    fn trace_logging_copies_no_text_match_front_matter_or_term() {
        let doc = "---\ntitle: FMSENTINEL-7731\n---\n\n# Title\n\nBODYSENTINEL-4471 runs zorblaxsentinel today.\n";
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
        let log = text(&out.stderr);
        assert!(log.contains("lint start"), "no log lines: {log}");
        for sentinel in ["FMSENTINEL", "BODYSENTINEL", "orblaxsentinel"] {
            assert!(
                !log.to_lowercase().contains(&sentinel.to_lowercase()),
                "`{sentinel}` leaked into the log: {log}"
            );
        }
    }

    /// Conformance: R2
    #[test]
    fn a_stdin_run_logs_the_stdin_name_and_no_temporary_path() {
        let dir = project("");
        let tmp = dir.path().join("tmp");
        let out = slopvac(dir.path())
            .env("SLOPVAC_LOG", "trace")
            .args(["lint", "--stdin"])
            .write_stdin(FINDINGS)
            .output()
            .expect("run");
        let all = everything(&out);
        assert!(all.contains("<stdin>"), "{all}");
        assert!(!all.contains(&tmp.display().to_string()), "{all}");
        assert!(!all.contains(&dir.path().display().to_string()), "{all}");

        // An error about the stdin document names it the same way.
        let bad = slopvac(dir.path())
            .env("SLOPVAC_LOG", "trace")
            .args(["lint", "--stdin"])
            .write_stdin([0x66_u8, 0xff, 0x6f])
            .output()
            .expect("run");
        let all = everything(&bad);
        assert_eq!(bad.status.code(), Some(2), "{all}");
        assert!(all.contains("<stdin>"), "{all}");
        assert!(!all.contains(&dir.path().display().to_string()), "{all}");
    }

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
        let all = everything(&out);
        assert!(all.contains("doc.md:3:"), "{all}");
        assert!(all.contains("bad.md: "), "{all}");
        assert!(all.contains("<external>/far.md"), "{all}");
        assert!(all.contains("<external>/bad.md"), "{all}");
        for root in [dir.path(), outside.path()] {
            assert!(!all.contains(&root.display().to_string()), "{all}");
        }
    }

    /// Conformance: R4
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
    #[rstest]
    fn no_format_carries_an_escape_byte_on_a_pipe(
        #[values(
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
            "html"
        )]
        format: &str,
    ) {
        let dir = project(FINDINGS);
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

    /// Conformance: C2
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

    /// Conformance: C4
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

    /// Conformance: C5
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
