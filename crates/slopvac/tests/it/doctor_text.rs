//! The text report of `slopvac doctor`, line by line, against the built binary.
//!
//! The first line names the version, the install channel and the platform, which vary with the
//! host, so each test checks its start and end and compares every other byte exactly.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::time::Duration;

use snapbox::cmd::{Command, cargo_bin};

/// A project directory, and the directories the report reads, all under one temporary root.
struct World {
    root: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temp dir");
        for dir in ["project", "cache", "xdg-config"] {
            fs::create_dir(root.path().join(dir)).expect("directory");
        }
        Self { root }
    }

    fn project(&self) -> std::path::PathBuf {
        self.root.path().join("project")
    }

    fn write(&self, rel: &str, body: &str) {
        let path = self.project().join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        fs::write(path, body).expect("file");
    }

    /// `slopvac <args>` in the project, with the identity variables fixed and every variable
    /// that moves a directory or the install channel pointed into the temporary root.
    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(cargo_bin!("slopvac"));
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "AXOUPDATER_CONFIG_PATH",
            "CARGO_HOME",
            "CI",
            "NO_UPDATE_NOTIFIER",
            "DO_NOT_TRACK",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
        ] {
            cmd = cmd.env_remove(var);
        }
        cmd.env("NO_COLOR", "1")
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("USER", "zz-fixture-user")
            .env("LOGNAME", "zz-fixture-login")
            .env("USERNAME", "zz-fixture-name")
            .env("HOME", "/zz-fixture-home")
            .env("HOSTNAME", "zz-fixture-host")
            .env("SLOPVAC_CACHE_DIR", self.root.path().join("cache"))
            .env("XDG_DATA_HOME", self.root.path().join("xdg-data"))
            .env("XDG_STATE_HOME", self.root.path().join("xdg-state"))
            .env("XDG_CONFIG_HOME", self.root.path().join("xdg-config"))
            .current_dir(self.project())
            .timeout(Duration::from_secs(60))
            .args(args)
    }

    /// The exit code and the report text after its first line.
    fn report(&self, args: &[&str]) -> (i32, String) {
        let assert = self.command(args).arg("doctor").assert();
        let output = assert.get_output();
        let stdout = String::from_utf8(output.stdout.clone()).expect("utf8");
        let (first, rest) = stdout.split_once('\n').expect("a first line");
        let prefix = format!("slopvac {} (", env!("CARGO_PKG_VERSION"));
        let suffix = format!(") on {}/{}", std::env::consts::OS, std::env::consts::ARCH);
        assert!(
            first.starts_with(&prefix) && first.ends_with(&suffix),
            "{first}"
        );
        assert_eq!(output.stderr, b"", "stderr");
        (output.status.code().expect("an exit code"), rest.to_owned())
    }
}

/// The lines that follow the config lines in a run with no lockfile, no trust store and no data
/// or state directory. The cache directory exists and is empty.
const QUIET_TAIL: &str = "plugins: .slopvac/plugins.lock absent\n\
trust: absent (0 plugin approvals, 0 pinned keys)\n\
revocations: absent\n\
cache dir: $SLOPVAC_CACHE_DIR (exists, 0 bytes)\n\
data dir: $XDG_DATA_HOME/slopvac (absent)\n\
state dir: $XDG_STATE_HOME/slopvac (absent)\n\
warning[revocation-list-missing]: no revocation list has been fetched; run `slopvac plugins sync` online\n";

#[test]
fn an_install_receipt_names_the_channel_in_the_first_line() {
    let w = World::new();
    // A receipt whose prefix is the directory of the running binary makes it an installer
    // install, whatever the host has.
    let exe = fs::canonicalize(cargo_bin!("slopvac")).expect("binary path");
    let receipts = w.root.path().join("receipts");
    fs::create_dir(&receipts).expect("directory");
    fs::write(
        receipts.join("slopvac-receipt.json"),
        serde_json::json!({
            "binaries": ["slopvac"],
            "install_layout": "flat",
            "install_prefix": exe.parent().expect("binary directory"),
            "provider": {"source": "cargo-dist", "version": "0.34.0"},
            "source": {"app_name": "slopvac", "name": "slopvac", "owner": "slopvac", "release_type": "github"},
            "version": "3.0.0",
        })
        .to_string(),
    )
    .expect("receipt");
    let assert = w
        .command(&[])
        .env("AXOUPDATER_CONFIG_PATH", &receipts)
        .arg("doctor")
        .assert()
        .code(0);
    let stdout = &assert.get_output().stdout;
    let expected = format!(
        "slopvac {} (installer) on {}/{}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    // The raw bytes, so a `\r\n` terminator would fail the comparison.
    assert_eq!(
        &stdout[..expected.len().min(stdout.len())],
        expected.as_bytes()
    );
}

#[test]
fn an_empty_project_reports_the_defaults() {
    let w = World::new();
    let (code, rest) = w.report(&[]);
    assert_eq!(code, 0);
    assert_eq!(
        rest,
        format!(
            "update: no cached check\n\
update checks: off (env)\n\
config: none found, defaults apply\n\
{QUIET_TAIL}ok\n"
        )
    );
}

#[test]
fn the_offline_flag_is_named_as_the_source() {
    let w = World::new();
    let (code, rest) = w.report(&["--offline"]);
    assert_eq!(code, 0);
    assert_eq!(
        rest,
        format!(
            "update: no cached check\n\
update checks: off (offline)\n\
offline: on (flag)\n\
config: none found, defaults apply\n\
{QUIET_TAIL}ok\n"
        )
    );
}

#[test]
fn a_valid_config_file_is_listed_with_its_layer_and_status() {
    let w = World::new();
    w.write("slopvac.toml", "schema_version = 3\n");
    let (code, rest) = w.report(&[]);
    assert_eq!(code, 0);
    assert_eq!(
        rest,
        format!(
            "update: no cached check\n\
update checks: off (env)\n\
config project: slopvac.toml ok\n\
{QUIET_TAIL}ok\n"
        )
    );
}

#[test]
fn a_failing_config_file_is_listed_with_its_fixed_message() {
    let w = World::new();
    w.write("slopvac.toml", "schema_version = 3\n{{{\n");
    let (code, rest) = w.report(&[]);
    assert_eq!(code, 2);
    assert_eq!(
        rest,
        format!(
            "update: no cached check\n\
update checks: off (env)\n\
config project: slopvac.toml invalid: not valid TOML (line 2): run `slopvac lint --config <entry config path> .` [config-parse]\n\
{QUIET_TAIL}problems found\n"
        )
    );
}

#[test]
fn a_lockfile_that_is_not_a_regular_file_is_reported_with_its_fixed_message() {
    let w = World::new();
    fs::create_dir_all(w.project().join(".slopvac/plugins.lock")).expect("directory");
    let (code, rest) = w.report(&[]);
    assert_eq!(code, 2);
    assert_eq!(
        rest,
        "update: no cached check\n\
update checks: off (env)\n\
config: none found, defaults apply\n\
plugins: .slopvac/plugins.lock unreadable: not a regular file\n\
trust: absent (0 plugin approvals, 0 pinned keys)\n\
revocations: absent\n\
cache dir: $SLOPVAC_CACHE_DIR (exists, 0 bytes)\n\
data dir: $XDG_DATA_HOME/slopvac (absent)\n\
state dir: $XDG_STATE_HOME/slopvac (absent)\n\
warning[revocation-list-missing]: no revocation list has been fetched; run `slopvac plugins sync` online\n\
problems found\n"
    );
}

#[test]
fn a_locked_plugin_is_listed_under_the_lockfile_line() {
    let w = World::new();
    w.write(
        ".slopvac/plugins.lock",
        "schema_version = 3\n\n[[plugins]]\nid = \"acme-tagger\"\nkind = \"code\"\nversion = \"0.3.1\"\nslopvac_api = 1\nsource = \"git+https://github.com/acme/tagger@0123456789abcdef0123456789abcdef01234567\"\ndigest = \"sha256:fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210\"\n",
    );
    let (code, rest) = w.report(&[]);
    assert_eq!(code, 0);
    assert_eq!(
        rest,
        "update: no cached check\n\
update checks: off (env)\n\
config: none found, defaults apply\n\
plugins: .slopvac/plugins.lock ok\n\
\u{20}\u{20}acme-tagger 0.3.1 (code) not-installed\n\
trust: absent (0 plugin approvals, 0 pinned keys)\n\
revocations: absent\n\
cache dir: $SLOPVAC_CACHE_DIR (exists, 0 bytes)\n\
data dir: $XDG_DATA_HOME/slopvac (absent)\n\
state dir: $XDG_STATE_HOME/slopvac (absent)\n\
warning[revocation-list-missing]: no revocation list has been fetched; run `slopvac plugins sync` online\n\
ok\n"
    );
}

#[test]
fn a_directory_with_files_reports_its_size() {
    let w = World::new();
    fs::write(w.root.path().join("cache").join("a"), b"12345").expect("file");
    let (_, rest) = w.report(&[]);
    assert!(
        rest.contains("cache dir: $SLOPVAC_CACHE_DIR (exists, 5 bytes)\n"),
        "{rest}"
    );
}
