//! The config origin and a typed rule id reach `rules` and `explain` escaped: a config file
//! name is chosen by the checkout, and a rule id is typed by the user.

use std::path::{Path, PathBuf};
use std::time::Duration;

use snapbox::cmd::{Command, cargo_bin};

mod stderr_mode;

const RULE: &str = "core:ai-residue.chat-leakage";
const CONFIG: &str = "schema_version = 3\n\n[rules]\n\"ai-residue.chat-leakage\" = \"off\"\n";
/// A name with a terminal title sequence in it.
const ESC_RAW: &str = "a\u{1b}]0;x\u{7}b";
const ESC_SAFE: &str = "a\\u{1b}]0;x\\u{7}b";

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
    for c in ['\u{1b}', '\u{7}'] {
        assert!(!text.contains(c), "raw {c:?} in {text:?}");
    }
}

#[test]
fn rules_markdown_escapes_the_config_origin() {
    let (_dir, file) = config_named(&format!("{ESC_RAW}.toml"));
    let (code, out, _) = run(&["rules", "--format", "md", "--config", path_str(&file)]);
    assert_eq!(code, 0);
    no_control(&out);
    assert!(out.contains(&format!("{ESC_SAFE}.toml")), "{out}");
}

#[test]
fn explain_text_and_markdown_escape_the_config_origin() {
    let (_dir, file) = config_named(&format!("{ESC_RAW}.toml"));
    for format in ["text", "md"] {
        let args = [
            "explain",
            RULE,
            "--format",
            format,
            "--config",
            path_str(&file),
        ];
        let (code, out, _) = run(&args);
        assert_eq!(code, 0, "{format}");
        no_control(&out);
        assert!(out.contains(&format!("{ESC_SAFE}.toml")), "{format}: {out}");
    }
}

#[cfg(unix)]
#[test]
fn a_newline_in_the_config_name_stays_on_one_line() {
    let (_dir, file) = config_named("a\nb.toml");
    let (_, out, _) = run(&["explain", RULE, "--config", path_str(&file)]);
    let configured = out
        .lines()
        .find(|l| l.starts_with("configured: "))
        .unwrap_or_else(|| panic!("no configured line in {out:?}"));
    assert!(configured.contains("a\\u{a}b.toml"), "{configured}");
}

#[test]
fn explain_escapes_a_typed_rule_id_in_the_unknown_rule_error() {
    for typed in [format!("x:{ESC_RAW}"), ESC_RAW.to_owned()] {
        let (code, _, err) = run(&["explain", &typed]);
        assert_eq!(code, 2, "{typed:?}");
        no_control(&err);
        assert!(err.starts_with("error[unknown-rule]: "), "{err}");
        assert!(err.contains(ESC_SAFE), "{err}");
    }
}
