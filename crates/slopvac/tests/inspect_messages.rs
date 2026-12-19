//! The text of `slopvac rules` and `slopvac explain`, byte for byte.
//!
//! Each fixture under `tests/fixtures/inspect` holds the output of the binary built from main
//! before the inspection messages moved into the registry. The run starts in `/` with a fixed
//! identity and no `SLOPVAC_LOG`, so nothing but the rule data and the messages shapes the bytes.

use std::path::Path;
use std::time::Duration;

use rstest::rstest;
use snapbox::cmd::{Command, cargo_bin};

/// The binary in a clean environment: a fixed identity, no colour, no update check, no log.
/// `LLVM_PROFILE_FILE` passes through, so a coverage build writes its profile where the run put
/// it and not into `dir`, which is `/` and unwritable.
fn slopvac(dir: &Path) -> Command {
    Command::new(cargo_bin!("slopvac"))
        .env_clear()
        .envs(std::env::var_os("LLVM_PROFILE_FILE").map(|file| ("LLVM_PROFILE_FILE", file)))
        .env_remove("SLOPVAC_LOG")
        .env("USER", "tester")
        .env("LOGNAME", "tester")
        .env("USERNAME", "tester")
        .env("HOME", "/nonexistent-home")
        .env("HOSTNAME", "testhost")
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .timeout(Duration::from_secs(60))
}

/// Run `args` from `/` and return the exit code, stdout and stderr, as bytes.
#[expect(
    clippy::expect_used,
    reason = "a run that cannot start or exit normally fails the test that asked for it"
)]
fn run(args: &[&str]) -> (i32, Vec<u8>, Vec<u8>) {
    let out = slopvac(Path::new("/"))
        .args(args)
        .output()
        .expect("the binary runs");
    (
        out.status.code().expect("the binary exits"),
        out.stdout,
        out.stderr,
    )
}

#[rstest]
#[case::rules_text(&["rules", "--category", "core:orwell", "--kind", "judgement"], include_str!("fixtures/inspect/orwell-text.txt"))]
#[case::rules_md_one_rule(&["rules", "--category", "core:orwell", "--kind", "judgement", "--format", "md"], include_str!("fixtures/inspect/orwell-md-one.txt"))]
#[case::rules_md_many_rules(&["rules", "--category", "core:orwell", "--format", "md"], include_str!("fixtures/inspect/orwell-md.txt"))]
#[case::explain_text(&["explain", "core:ai-residue.chat-leakage"], include_str!("fixtures/inspect/chat-text.txt"))]
#[case::explain_md(&["explain", "core:ai-residue.chat-leakage", "--format", "md"], include_str!("fixtures/inspect/chat-md.txt"))]
#[case::explain_text_judgement(&["explain", "core:orwell.concrete-floor"], include_str!("fixtures/inspect/floor-text.txt"))]
#[case::explain_text_example_note(&["explain", "core:ai-tells-agentic.formulaic-universal-heading"], include_str!("fixtures/inspect/note-text.txt"))]
#[case::explain_md_example_note(&["explain", "core:ai-tells-agentic.formulaic-universal-heading", "--format", "md"], include_str!("fixtures/inspect/note-md.txt"))]
#[case::explain_text_empty_good(&["explain", "core:ai-tells-content-shape.padded-symmetry"], include_str!("fixtures/inspect/padded-text.txt"))]
#[case::explain_md_empty_good(&["explain", "core:ai-tells-content-shape.padded-symmetry", "--format", "md"], include_str!("fixtures/inspect/padded-md.txt"))]
#[case::explain_text_no_good(&["explain", "core:ai-tells-register.false-agency-remainder"], include_str!("fixtures/inspect/agency-text.txt"))]
#[case::explain_md_no_good(&["explain", "core:ai-tells-register.false-agency-remainder", "--format", "md"], include_str!("fixtures/inspect/agency-md.txt"))]
fn a_listing_or_an_explanation_prints_the_bytes_main_prints(
    #[case] args: &[&str],
    #[case] expected: &str,
) {
    let (code, stdout, stderr) = run(args);
    assert_eq!(
        (code, stdout, stderr),
        (0, expected.as_bytes().to_vec(), Vec::new())
    );
}

#[rstest]
#[case::bad_genre(&["rules", "--genre", "Not A Genre"], include_str!("fixtures/inspect/genre-bad.txt"))]
#[case::bare_2x_rule_id(&["explain", "ai-residue.chat-leakage"], include_str!("fixtures/inspect/unknown-hint.txt"))]
#[case::unknown_qualified_rule_id(&["explain", "core:no.such-rule"], include_str!("fixtures/inspect/unknown-qualified.txt"))]
fn a_refused_request_prints_the_error_main_prints(#[case] args: &[&str], #[case] expected: &str) {
    let (code, stdout, stderr) = run(args);
    assert_eq!(
        (code, stdout, stderr),
        (2, Vec::new(), expected.as_bytes().to_vec())
    );
}

/// A project config that turns `chat-leakage` off, in a fresh directory.
#[expect(
    clippy::expect_used,
    reason = "a fixture that cannot be written fails the test that needs it"
)]
fn config_that_turns_the_rule_off() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let file = dir.path().join("slopvac.toml");
    std::fs::write(
        &file,
        "schema_version = 3\n\n[rules]\n\"ai-residue.chat-leakage\" = \"off\"\n",
    )
    .expect("the config is written");
    (dir, file)
}

#[rstest]
#[case::text(&[], include_str!("fixtures/inspect/chat-cfg-text.txt"))]
#[case::markdown(&["--format", "md"], include_str!("fixtures/inspect/chat-cfg-md.txt"))]
fn a_configured_severity_names_the_layer_that_set_it(
    #[case] extra: &[&str],
    #[case] expected: &str,
) {
    let (_dir, file) = config_that_turns_the_rule_off();
    let config = file.to_str().expect("a UTF-8 path");
    let mut args = vec![
        "explain",
        "core:ai-residue.chat-leakage",
        "--config",
        config,
    ];
    args.extend_from_slice(extra);
    let (code, stdout, stderr) = run(&args);
    assert_eq!(
        (code, stdout, stderr),
        (0, expected.as_bytes().to_vec(), Vec::new())
    );
}
