//! The config origin and a typed rule id reach `rules` and `explain` escaped: a config file
//! name is chosen by the checkout, and a rule id is typed by the user.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rstest::rstest;
use snapbox::cmd::{Command, cargo_bin};

use crate::stderr_mode;

const RULE: &str = "core:ai-residue.chat-leakage";
const CONFIG: &str = "schema_version = 3\n\n[rules]\n\"ai-residue.chat-leakage\" = \"off\"\n";

/// Run `slopvac <args>` from `/` and return (code, stdout, stderr).
#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn run(args: &[&str]) -> (i32, String, String) {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    for var in stderr_mode::TERMINAL_STDERR {
        cmd = cmd.env_remove(var);
    }
    let assert = cmd
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir("/")
        .timeout(Duration::from_secs(30))
        .args(args)
        .assert();
    let out = assert.get_output();
    let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).expect("utf8");
    (
        out.status.code().expect("exit code"),
        text(&out.stdout),
        text(&out.stderr),
    )
}

/// A config file called `name` in a new directory.
#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn config_named(name: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join(name);
    std::fs::write(&file, CONFIG).expect("write");
    (dir, file)
}

#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn path_str(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

fn no_control(text: &str) {
    for c in ['\u{1b}', '\u{7}', '\r'] {
        assert!(!text.contains(c), "raw {c:?} in {text:?}");
    }
}

/// A config file name, and the origin that `explain --format text` shows for it: the
/// terminal escape of the name, one line.
#[cfg(unix)]
#[rstest]
#[case::title_sequence("a\u{1b}]0;x\u{7}b.toml", "a\\u{1b}]0;x\\u{7}b.toml")]
#[case::newline("a\nb.toml", "a\\u{a}b.toml")]
#[case::carriage_return("a\rb.toml", "a\\u{d}b.toml")]
#[case::osc8_hyperlink(
    "a\u{1b}]8;;http:x\u{1b}\\b.toml",
    "a\\u{1b}]8;;http:x\\u{1b}\\\\b.toml"
)]
fn explain_text_escapes_the_config_origin(#[case] name: &str, #[case] want: &str) {
    let (_dir, file) = config_named(name);
    let (code, out, _) = run(&["explain", RULE, "--config", path_str(&file)]);
    assert_eq!(code, 0);
    no_control(&out);
    let configured = out
        .lines()
        .find(|l| l.starts_with("configured: "))
        .unwrap_or_else(|| panic!("no configured line in {out:?}"));
    assert!(configured.contains(want), "{configured}");
}

/// A config file name, and what the Markdown of `rules` and `explain` holds for it: every
/// Markdown and HTML control character backslash-escaped, one line, escaped once.
#[cfg(unix)]
#[rstest]
#[case::ordinary("slopvac-2_a.toml", "slopvac\\-2\\_a\\.toml")]
#[case::title_sequence("a\u{1b}]0;x\u{7}b.toml", "a\\\\u\\{1b\\}\\]0;x\\\\u\\{7\\}b\\.toml")]
#[case::html_tag("<b>x.toml", "\\<b\\>x\\.toml")]
#[case::backticks("a`b`c.toml", "a\\`b\\`c\\.toml")]
#[case::link("[a](b).toml", "\\[a\\]\\(b\\)\\.toml")]
#[case::pipe("a|b.toml", "a\\|b\\.toml")]
#[case::newline("a\nb.toml", "a\\\\u\\{a\\}b\\.toml")]
#[case::carriage_return("a\rb.toml", "a\\\\u\\{d\\}b\\.toml")]
fn markdown_escapes_the_config_origin(#[case] name: &str, #[case] want: &str) {
    let (_dir, file) = config_named(name);
    let config = path_str(&file);
    for args in [
        vec!["rules", "--format", "md", "--config", config],
        vec!["explain", RULE, "--format", "md", "--config", config],
    ] {
        let (code, out, _) = run(&args);
        assert_eq!(code, 0, "{args:?}");
        no_control(&out);
        let origin: Vec<_> = out.lines().filter(|l| l.contains(want)).collect();
        assert_eq!(origin.len(), 1, "{args:?}: {out}");
        assert!(origin[0].starts_with("- "), "{}", origin[0]);
        assert!(!origin[0].contains(name), "raw name in {}", origin[0]);
    }
}

/// A typed rule id, and the error line that shows it: escaped for a terminal.
#[rstest]
#[case::title_sequence("a\u{1b}]0;x\u{7}b", "a\\u{1b}]0;x\\u{7}b")]
#[case::title_sequence_after_a_plugin("x:a\u{1b}]0;x\u{7}b", "x:a\\u{1b}]0;x\\u{7}b")]
#[case::carriage_return("a\rb", "a\\u{d}b")]
#[case::osc8_hyperlink("a\u{1b}]8;;http://x\u{1b}\\b", "a\\u{1b}]8;;http://x\\u{1b}\\\\b")]
fn explain_escapes_a_typed_rule_id_in_the_unknown_rule_error(
    #[case] typed: &str,
    #[case] want: &str,
) {
    let (code, _, err) = run(&["explain", typed]);
    assert_eq!(code, 2, "{typed:?}");
    no_control(&err);
    assert!(err.starts_with("error[unknown-rule]: "), "{err}");
    assert!(err.contains(want), "{err}");
}
