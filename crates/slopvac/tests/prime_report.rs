//! `slopvac prime report` through the built binary: the text follows the consent record in the
//! state directory, and prime only reads that record.
//!
//! A development build is a stable build (its version has no pre-release part), so these tests
//! see the stable branches. The build of a release PR is a candidate, so the test of a stable
//! branch skips there; `slopvac-agents` tests the candidate branches through the library.
//!
//! Every test points `XDG_STATE_HOME` and `XDG_CACHE_HOME` at its own temporary
//! directories and runs in an empty project, so no real record or config is read.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use rstest::rstest;
use slopvac_cli::report::unattended::Channel;
use snapbox::cmd::{Command, cargo_bin};

/// A valid consent-on record, as `slopvac report consent on` writes it.
const ON: &[u8] = br#"{"schema":1,"consent":"on","recorded":1700000000,"unattended":[]}"#;

struct Dirs {
    state: tempfile::TempDir,
    cache: tempfile::TempDir,
    project: tempfile::TempDir,
}

impl Dirs {
    fn new() -> Self {
        Self {
            state: tempfile::tempdir().unwrap(),
            cache: tempfile::tempdir().unwrap(),
            project: tempfile::tempdir().unwrap(),
        }
    }

    fn record_dir(&self) -> std::path::PathBuf {
        self.state.path().join("slopvac")
    }

    fn stage(&self, bytes: &[u8]) {
        fs::create_dir_all(self.record_dir()).unwrap();
        fs::write(self.record_dir().join("reporting.json"), bytes).unwrap();
    }

    fn prime_report(&self) -> String {
        let mut cmd = Command::new(cargo_bin!("slopvac"));
        for var in [
            "CI",
            "GITHUB_ACTIONS",
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
        ] {
            cmd = cmd.env_remove(var);
        }
        let out = cmd
            .env("NO_COLOR", "1")
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("XDG_STATE_HOME", self.state.path())
            .env("XDG_CACHE_HOME", self.cache.path())
            .current_dir(self.project.path())
            .args(["prime", "report"])
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
}

/// Every file under `dir`, by name, with its bytes.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (
                e.file_name().into_string().unwrap(),
                fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

#[test]
fn a_stable_build_with_consent_on_shows_the_attended_steps_and_no_unattended_filing() {
    if Channel::of(env!("CARGO_PKG_VERSION")) != Channel::Stable {
        return;
    }
    let dirs = Dirs::new();
    dirs.stage(ON);
    let text = dirs.prime_report();
    assert!(
        text.contains("Unattended filing runs only on a release candidate."),
        "{text}"
    );
    assert!(
        text.contains(
            "5. Send the preview and command to the user; only approval of that exact text counts.\n"
        ),
        "{text}"
    );
    assert!(!text.contains("--unattended"), "{text}");
}

#[rstest]
#[case::no_record(None)]
#[case::consent_off(Some(
    &br#"{"schema":1,"consent":"off","recorded":1700000000,"unattended":[]}"#[..]
))]
#[case::damaged_record(Some(&b"{\"schema\":1,\"consent\":\"on\""[..]))]
#[case::unknown_schema(Some(
    &br#"{"schema":2,"consent":"on","recorded":1700000000,"unattended":[]}"#[..]
))]
fn without_a_readable_consent_on_record_prime_asks_for_the_user_s_request(
    #[case] record: Option<&[u8]>,
) {
    let dirs = Dirs::new();
    if let Some(bytes) = record {
        dirs.stage(bytes);
    }
    let text = dirs.prime_report();
    assert!(
        text.contains("File a report only when the user asks for one."),
        "{text}"
    );
    assert!(!text.contains("Unattended filing runs only"), "{text}");
    assert!(!text.contains("--unattended"), "{text}");
}

#[test]
fn prime_report_leaves_the_record_as_it_was_and_adds_no_file() {
    let dirs = Dirs::new();
    dirs.stage(ON);
    let before = files(&dirs.record_dir());
    dirs.prime_report();
    assert_eq!(files(&dirs.record_dir()), before);
}
