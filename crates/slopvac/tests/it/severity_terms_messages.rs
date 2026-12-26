//! The term-input and severity messages of the CLI, as the built binary prints them.
//!
//! Each expected line is written out by hand from the published wording. The
//! `terms-invalid` entry numbers, `has an unknown key` and `is malformed` are pinned by
//! `terms_wiring.rs`, the `--config` refusal and the `unknown-style` text by `inspect.rs`.
use std::path::Path;
use std::time::Duration;

use snapbox::cmd::{Command, cargo_bin};

fn slopvac(dir: &Path) -> Command {
    Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("USER", "tester")
        .env("LOGNAME", "tester")
        .env("USERNAME", "tester")
        .env("HOME", dir)
        .env("HOSTNAME", "testhost")
        // The parent's log setting would add log lines to stderr.
        .env_remove("SLOPVAC_LOG")
        .current_dir(dir)
        .timeout(Duration::from_secs(60))
}

/// A project whose `slopvac.toml` holds `config`, with `name` holding `body` and a document.
#[expect(
    clippy::expect_used,
    reason = "test helper: a panic is a failed test, and clippy.toml covers only test functions"
)]
fn project(config: &str, name: &str, body: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("slopvac.toml"), config).expect("config");
    std::fs::write(dir.path().join(name), body).expect("input file");
    std::fs::write(dir.path().join("doc.md"), "one two three\n").expect("document");
    dir
}

/// Run `slopvac lint doc.md` in `dir`, expect exit 2, and return stdout and stderr.
#[expect(
    clippy::expect_used,
    reason = "test helper: a panic is a failed test, and clippy.toml covers only test functions"
)]
fn refused(dir: &Path) -> (String, String) {
    let assert = slopvac(dir).args(["lint", "doc.md"]).assert().code(2);
    let out = assert.get_output();
    (
        String::from_utf8(out.stdout.clone()).expect("utf8 stdout"),
        String::from_utf8(out.stderr.clone()).expect("utf8 stderr"),
    )
}

const TERMS_CONFIG: &str = "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\n";
/// A rule that reads the blocklist is on, so the run draws no `config-blocklists-unused`
/// notice ahead of the refusal under test.
const BLOCKLIST_CONFIG: &str = "schema_version = 3\n\n[terms]\nblocklists = [\"words.toml\"]\n\n[rules]\n\"core:ste-words.word-outside-controlled-vocabulary\" = \"warning\"\n";

/// The values below are the bytes the base commit's binary prints for these inputs. A lint run
/// that refuses its term inputs prints the refusal as a notice with the empty score line on
/// stdout, and as the error on stderr, and exits 2.
#[rstest::rstest]
#[case::terms_with_an_old_version(
    TERMS_CONFIG,
    "terms.toml",
    "schema_version = 2\n\n[[terms]]\nterm = \"Zorblax\"\n",
    "terms.toml: cannot load the terms file: has an unsupported `schema_version`; set `schema_version = 3`"
)]
#[case::blocklist_without_a_version(
    BLOCKLIST_CONFIG,
    "words.toml",
    "[[entries]]\nword = \"synergize\"\n",
    "words.toml: cannot load the blocklist: has no `schema_version`; set `schema_version = 3`"
)]
fn a_refused_terms_input_prints_its_published_line(
    #[case] config: &str,
    #[case] name: &str,
    #[case] body: &str,
    #[case] refusal: &str,
) {
    let dir = project(config, name, body);
    let (stdout, stderr) = refused(dir.path());
    assert_eq!(
        stdout,
        format!(
            "FAIL: 0 documents, 0 errors, 0 warnings, 0 suggestions, 1 notice, 0 words\n\
             score 100.0, -\n\
             notice[terms-invalid]: {refusal}\n"
        )
    );
    assert_eq!(stderr, format!("error[terms-invalid]: {refusal}\n"));
}

/// A refused `--config` of `rules` is described by its diagnostics: the message, the pointer on
/// the next line with one space of indent, the help after `help: `, and `error[code]: ` before
/// each diagnostic after the first. The expected bytes are the base commit's output.
#[test]
fn a_refused_config_prints_its_diagnostics_as_published() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(
        dir.path().join("bad.toml"),
        "schema_version = 3\nlocale = \"xx\"\nbogus = 1\n",
    )
    .expect("config");
    let assert = slopvac(dir.path())
        .args(["rules", "--config", "bad.toml"])
        .assert()
        .code(2);
    assert_eq!(assert.get_output().stdout, b"");
    assert_eq!(
        String::from_utf8(assert.get_output().stderr.clone()).expect("utf8"),
        "error[config-invalid-value]: `xx` is not an accepted value\n \
         --> bad.toml:2:10\nhelp: use one of `en-US`, `en-GB`, `und`\n\
         error[config-unknown-key]: unknown key `bogus`\n --> bad.toml:3:1\n"
    );
}
