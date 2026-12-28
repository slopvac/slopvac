//! `slopvac claims` and `slopvac review --dry-run` through the built binary: stdout is the
//! published wire format. The snapshots are the ones that the `slopvac-agents` tests pin at the
//! library boundary (`tests/it/wire_output.rs`), so the binary and the library cannot drift
//! apart. Insta compares the text; a carriage return, or a missing final newline, fails the test on its own.

use std::fs;
use std::path::Path;

use snapbox::cmd::{Command, cargo_bin};

const ORIGINAL: &str = include_str!("../../../slopvac-agents/tests/fixtures/claims/original.md");
const REVISED: &str = include_str!("../../../slopvac-agents/tests/fixtures/claims/revised.md");
const HOSTILE_ORIGINAL: &str =
    include_str!("../../../slopvac-agents/tests/fixtures/claims-hostile/original.md");
const HOSTILE_REVISED: &str =
    include_str!("../../../slopvac-agents/tests/fixtures/claims-hostile/revised.md");

fn project() -> Result<tempfile::TempDir, std::io::Error> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("old.md"), ORIGINAL)?;
    fs::write(dir.path().join("new.md"), REVISED)?;
    Ok(dir)
}

fn slopvac(dir: &Path) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
}

/// Assert exit 0 and pin stdout as the shared snapshot `name`.
fn assert_stdout(cmd: Command, name: &str) -> Result<(), std::io::Error> {
    let out = cmd.output()?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!out.stdout.contains(&b'\r'), "stdout has a carriage return");
    assert!(
        out.stdout.ends_with(b"}\n"),
        "stdout ends with the object and one newline"
    );
    let mut settings = insta::Settings::clone_current();
    settings.set_snapshot_path(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../slopvac-agents/tests/it/snapshots"
    ));
    settings.set_prepend_module_to_snapshot(false);
    settings.bind(|| insta::assert_snapshot!(name, String::from_utf8_lossy(&out.stdout)));
    Ok(())
}

#[test]
fn claims_prints_the_pinned_json_report() -> Result<(), std::io::Error> {
    let dir = project()?;
    let cmd = slopvac(dir.path()).args(["claims", "new.md", "--original", "old.md"]);
    assert_stdout(cmd, "wire_claims")
}

/// Document text with an escape sequence, a tab, a CR, a multiline fenced block (its newlines
/// stay in `text`) and `::` lines reaches stdout as JSON string escapes (`\u001b`, `\t`, `\n`),
/// never as raw control characters or a line that starts with `::`.
#[test]
fn claims_prints_the_pinned_json_report_for_hostile_document_text() -> Result<(), std::io::Error> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("old.md"), HOSTILE_ORIGINAL)?;
    fs::write(dir.path().join("new.md"), HOSTILE_REVISED)?;
    let cmd = slopvac(dir.path()).args(["claims", "new.md", "--original", "old.md"]);
    assert_stdout(cmd, "wire_claims_hostile")
}

#[test]
fn review_dry_run_prints_the_pinned_json_plan() -> Result<(), std::io::Error> {
    let dir = project()?;
    let cmd = slopvac(dir.path()).args([
        "review",
        "new.md",
        "--original",
        "old.md",
        "--dry-run",
        "--author-model",
        "gpt-5",
        "--reviewer-model",
        "gpt-5",
    ]);
    assert_stdout(cmd, "wire_plan_dry_run")
}
