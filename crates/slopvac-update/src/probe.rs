//! Ask an installed executable which version it is.
//!
//! The update lock needs the version of the file on disk, and that file may not be the process
//! that runs the update: another installer can have replaced it since this process started. The
//! only evidence about such a file is what it reports, so this runs it as
//! `slopvac --offline --version --json`, with a deadline and a cap on the output, and parses a
//! strict semantic version out of the document. Any failure is an error: the caller treats an
//! unknown version as a reason to refuse, never as a version.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use thiserror::Error;

use crate::document::Document;
use crate::messages::{UpdatePhrase, UpdateText};

mod cause;

use cause::Unparseable;

/// How long the executable has to answer.
pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
/// The most output that is read. The document is under 1 KiB without notices.
const MAX_OUTPUT_BYTES: u64 = 64 * 1024;
/// How often the wait for the child checks it.
const POLL: Duration = Duration::from_millis(10);

/// Why the version could not be established.
#[derive(Debug, Error)]
pub(crate) enum ProbeError {
    /// The executable did not start.
    #[error("{}", spawn_text(.0))]
    Spawn(std::io::Error),
    /// The executable did not answer in time.
    #[error("{}", timeout_text(*.0))]
    Timeout(Duration),
    /// The executable exited with a failure.
    #[error("{}", failed_text(*.0))]
    Failed(std::process::ExitStatus),
    /// The output was larger than the cap.
    #[error("{}", too_large_text())]
    TooLarge,
    /// The output is not a slopvac version document. The cause is the error's source.
    #[error("{}", UpdatePhrase::ProbeUnparseable.as_static())]
    Unparseable(#[source] Unparseable),
    /// Reading the output failed.
    #[error("{}", read_text(.0))]
    Read(std::io::Error),
}

fn spawn_text(source: &std::io::Error) -> String {
    UpdateText::ProbeSpawn {
        detail: source.to_string(),
    }
    .to_string()
}

fn timeout_text(timeout: Duration) -> String {
    UpdateText::ProbeTimeout {
        seconds: timeout.as_secs_f32().to_string(),
    }
    .to_string()
}

fn failed_text(status: std::process::ExitStatus) -> String {
    UpdateText::ProbeFailed {
        status: status.to_string(),
    }
    .to_string()
}

fn too_large_text() -> String {
    UpdateText::ProbeTooLarge {
        limit: MAX_OUTPUT_BYTES,
    }
    .to_string()
}

fn read_text(source: &std::io::Error) -> String {
    UpdateText::ProbeRead {
        detail: source.to_string(),
    }
    .to_string()
}

/// The version that the executable at `exe` reports.
pub(crate) fn installed_version(
    exe: &Path,
    timeout: Duration,
) -> Result<semver::Version, ProbeError> {
    let deadline = Instant::now() + timeout;
    // The fence wait spends the same budget, so a writer that holds the fence cannot keep the
    // update lock past it.
    let mut child = slopvac_fs::fork_fence::spawn_by(
        Command::new(exe)
            .args(["--offline", "--version", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
        deadline,
    )
    .map_err(|e| match e.kind() {
        std::io::ErrorKind::TimedOut => ProbeError::Timeout(timeout),
        _ => ProbeError::Spawn(e),
    })?;
    let stdout = child
        .stdout
        .take()
        .ok_or(ProbeError::Unparseable(Unparseable::MissingStdout))?;
    let (tx, rx) = mpsc::channel();
    // The reader is never joined: a grandchild that keeps the pipe open must not hold us.
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let read = stdout
            .take(MAX_OUTPUT_BYTES + 1)
            .read_to_end(&mut buf)
            .map(|_| buf);
        let _ = tx.send(read); // The receiver is gone after a timeout; nothing to report.
    });
    let status = loop {
        match child.try_wait().map_err(ProbeError::Read)? {
            Some(status) => break status,
            None if Instant::now() < deadline => std::thread::sleep(POLL),
            None => {
                let _ = child.kill(); // It may have exited since the last check.
                let _ = child.wait(); // Reaps the child; the error adds nothing.
                return Err(ProbeError::Timeout(timeout));
            }
        }
    };
    // Size is judged before the exit status: a child that writes past the cap may die of the
    // closed pipe, and the cap is the more useful report.
    let remaining = deadline.saturating_duration_since(Instant::now());
    let output = rx
        .recv_timeout(remaining)
        .map_err(|_| ProbeError::Timeout(timeout))?
        .map_err(ProbeError::Read)?;
    if output.len() as u64 > MAX_OUTPUT_BYTES {
        return Err(ProbeError::TooLarge);
    }
    if !status.success() {
        return Err(ProbeError::Failed(status));
    }
    parse(&output)
}

/// The version in a `--version --json` document, which must name `slopvac`. Members and notice
/// fields that this build does not know are ignored: the executable may be a newer one.
fn parse(output: &[u8]) -> Result<semver::Version, ProbeError> {
    // A derived struct also reads a JSON array in field order, and the document is an object. A
    // `Value` would keep the last of two equal keys, so check the first byte instead.
    if output.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(ProbeError::Unparseable(Unparseable::NotAnObject));
    }
    // `from_slice` skips an ignored member's string without checking UTF-8, so check it here.
    let text = std::str::from_utf8(output)
        .map_err(|e| ProbeError::Unparseable(Unparseable::NotUtf8(e)))?;
    let doc: Document = serde_json::from_str(text)
        .map_err(|e| ProbeError::Unparseable(Unparseable::Document(e)))?;
    if doc.name != "slopvac" {
        return Err(ProbeError::Unparseable(Unparseable::WrongName));
    }
    semver::Version::parse(&doc.version)
        .map_err(|e| ProbeError::Unparseable(Unparseable::Version(e)))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A script that stands in for the installed executable.
    fn script(body: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("slopvac");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, path)
    }

    const LONG: Duration = Duration::from_secs(300);

    #[test]
    fn the_reported_version_is_parsed() {
        let (_dir, exe) = script(
            r#"echo '{"name":"slopvac","version":"3.3.0","install_method":"x","notices":[]}'"#,
        );
        assert_eq!(
            installed_version(&exe, LONG).unwrap(),
            semver::Version::new(3, 3, 0)
        );
    }

    /// The document that the 3.x writer before the typed document printed: every key, a notice,
    /// and no `schema_version`. A binary that was installed earlier still prints this.
    const OLD_WRITER_DOCUMENT: &str = concat!(
        r#"{"install_method":"installer","name":"slopvac","notices":[{"code":"update-available","#,
        r#""level":"info","message":"slopvac 3.9.0 is available (you have 3.3.0). Upgrade with "#,
        r#"`slopvac self update`.","x-current":"3.3.0","x-latest":"3.9.0","#,
        r#""x-upgrade-command":"slopvac self update"}],"schema_versions":{"config":[3],"#,
        r#""lint-report":[3]},"slopvac_api":[1],"version":"3.3.0"}"#
    );

    #[test]
    fn a_document_from_the_old_writer_is_read() {
        let (_dir, exe) = script(&format!("echo '{OLD_WRITER_DOCUMENT}'"));
        assert_eq!(
            installed_version(&exe, LONG).unwrap(),
            semver::Version::new(3, 3, 0)
        );
    }

    #[test]
    fn keys_and_notice_fields_of_a_newer_binary_are_ignored() {
        let (_dir, exe) = script(
            r#"echo '{"name":"slopvac","version":"3.4.0","install_method":"cargo","future":{"a":[1]},"notices":[{"code":"c","level":"info","message":"m","x-current":"3.4.0","x-latest":"3.5.0","new-field":1}],"schema_versions":{"config":[3,4],"newer":[1]},"slopvac_api":[1,2]}'"#,
        );
        assert_eq!(
            installed_version(&exe, LONG).unwrap(),
            semver::Version::new(3, 4, 0)
        );
    }

    #[test]
    fn a_document_with_the_current_schema_version_is_read() {
        let (_dir, exe) = script(
            r#"echo '{"install_method":"cargo","name":"slopvac","notices":[],"schema_version":3,"schema_versions":{"version":[3]},"slopvac_api":[1],"version":"3.5.0"}'"#,
        );
        assert_eq!(
            installed_version(&exe, LONG).unwrap(),
            semver::Version::new(3, 5, 0)
        );
    }

    #[test]
    fn a_document_of_another_schema_version_is_refused() {
        // The caller treats an unknown version as a reason to refuse. A document this build
        // cannot read says nothing it can trust, like any other artifact of another version.
        let (_dir, exe) =
            script(r#"echo '{"name":"slopvac","schema_version":4,"version":"4.0.0"}'"#);
        let err = installed_version(&exe, LONG).unwrap_err();
        assert!(
            matches!(err, ProbeError::Unparseable(Unparseable::Document(_))),
            "{err}"
        );
    }

    #[test]
    fn the_probe_passes_the_flags_that_print_the_version_document() {
        let (_dir, exe) = script(
            r#"[ "$*" = "--offline --version --json" ] && echo '{"name":"slopvac","version":"3.3.0"}'"#,
        );
        assert!(installed_version(&exe, LONG).is_ok());
    }

    /// The cause that the probe reports for the output of the script `body`.
    fn cause(body: &str) -> Unparseable {
        let (_dir, exe) = script(body);
        let err = installed_version(&exe, LONG).unwrap_err();
        // Any other error maps to a cause that no test expects, so the assertion fails.
        let ProbeError::Unparseable(cause) = err else {
            return Unparseable::MissingStdout;
        };
        cause
    }

    #[test]
    fn output_that_is_not_an_object_names_that_cause() {
        for body in [
            "echo hello",
            // An array in field order would fill the struct, but a document is an object.
            r#"echo '["cargo","slopvac",[],3,{},[1],"3.4.0"]'"#,
        ] {
            assert!(matches!(cause(body), Unparseable::NotAnObject), "{body}");
        }
    }

    #[test]
    fn output_that_is_not_utf8_keeps_the_utf8_error() {
        // serde_json skips an ignored member's string without checking UTF-8.
        let cause = cause(r#"printf '{"name":"slopvac","version":"3.3.0","x":"\377"}'"#);
        assert!(matches!(cause, Unparseable::NotUtf8(_)), "{cause}");
        assert!(std::error::Error::source(&cause).is_some());
    }

    #[test]
    fn a_document_that_does_not_parse_keeps_the_json_error() {
        for body in [
            "echo '{}'",
            r#"echo '{"name":"slopvac","version":330}'"#,
            // Two `version` members leave no single version to trust.
            r#"echo '{"name":"slopvac","version":"3.0.0","version":"9.9.9"}'"#,
        ] {
            let cause = cause(body);
            assert!(matches!(cause, Unparseable::Document(_)), "{body}: {cause}");
            assert!(std::error::Error::source(&cause).is_some(), "{body}");
        }
    }

    #[test]
    fn a_document_for_another_program_names_that_cause() {
        let cause = cause(r#"echo '{"name":"other","version":"3.3.0"}'"#);
        assert!(matches!(cause, Unparseable::WrongName), "{cause}");
    }

    #[test]
    fn a_version_that_is_not_semver_keeps_the_semver_error() {
        for body in [
            r#"echo '{"name":"slopvac","version":"3"}'"#,
            r#"echo '{"name":"slopvac","version":"v3.3.0"}'"#,
        ] {
            let cause = cause(body);
            assert!(matches!(cause, Unparseable::Version(_)), "{body}: {cause}");
            assert!(std::error::Error::source(&cause).is_some(), "{body}");
        }
    }

    #[test]
    fn the_unparseable_error_shows_the_registry_text_and_chains_its_cause() {
        let (_dir, exe) = script("echo hello");
        let err = installed_version(&exe, LONG).unwrap_err();
        assert_eq!(err.to_string(), UpdatePhrase::ProbeUnparseable.as_static());
        assert!(std::error::Error::source(&err).is_some());
    }

    #[test]
    fn an_executable_that_fails_is_an_error_even_if_it_printed_a_version() {
        let (_dir, exe) = script(r#"echo '{"name":"slopvac","version":"3.3.0"}'; exit 3"#);
        let err = installed_version(&exe, LONG).unwrap_err();
        assert!(matches!(err, ProbeError::Failed(_)), "{err}");
    }

    // The deadline has passed when the first check runs, and the child never exits by itself,
    // so the outcome does not depend on how fast the machine is.
    #[test]
    fn an_executable_that_has_not_answered_by_the_deadline_is_a_timeout() {
        let (_dir, exe) = script("exec sleep 3600");
        let err = installed_version(&exe, Duration::ZERO).unwrap_err();
        assert!(matches!(err, ProbeError::Timeout(_)), "{err}");
    }

    #[test]
    fn output_over_the_cap_is_refused() {
        let (_dir, exe) = script("exec head -c 200000 /dev/zero");
        let err = installed_version(&exe, LONG).unwrap_err();
        assert!(matches!(err, ProbeError::TooLarge), "{err}");
    }

    #[test]
    fn a_file_that_is_not_executable_is_a_spawn_error() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("slopvac");
        std::fs::write(&exe, b"binary").unwrap();
        let err = installed_version(&exe, LONG).unwrap_err();
        assert!(matches!(err, ProbeError::Spawn(_)), "{err}");
    }

    /// A fence held for writing must not stretch the probe's budget, so its spawn takes the fence
    /// with the budget's deadline. With the budget spent, both runs give up at the fence, and
    /// the executable never starts: a spawn that ignored the deadline would start it, or fail on
    /// the file that is not executable. The test counts the give-ups of its own thread and holds
    /// no fence, so other tests in the same process neither move the count nor wait on this test.
    #[test]
    fn a_spent_budget_gives_up_at_the_fence_without_starting_the_probe() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("started");
        let (_exe_dir, exe) = script(&format!(": > '{}'", marker.display()));
        let not_executable = dir.path().join("slopvac");
        std::fs::write(&not_executable, b"binary").unwrap();
        let before = slopvac_fs::fork_fence::timed_out_here();
        let started = installed_version(&exe, Duration::ZERO).unwrap_err();
        let refused = installed_version(&not_executable, Duration::ZERO).unwrap_err();
        let gave_up = slopvac_fs::fork_fence::timed_out_here() - before;
        assert!(matches!(started, ProbeError::Timeout(_)), "{started}");
        assert!(matches!(refused, ProbeError::Timeout(_)), "{refused}");
        assert_eq!(gave_up, 2, "both runs give up at the fence on this thread");
        assert!(!marker.exists(), "the probe started");
    }
}
