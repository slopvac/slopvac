//! `slopvac plugins add` through the public `command()` and `run()`: the config edit, each
//! refusal, and that the command leaves the lock and the trust store alone.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

mod oci_server;
mod revocations;
mod support;

use std::fs;
use std::path::{Path, PathBuf};

use revocations::{ListServer, Root};
use slopvac_plugins::lock::{ConfiguredPack, ConfiguredSource};
use slopvac_plugins::revoke::Revocations;
use slopvac_plugins::sign::KeyPolicy;
use slopvac_plugins::sync::Network;
use slopvac_plugins::{Dirs, ProjectConfig, RunError, Runner, command, run};

const NOW: &str = "2026-11-22T00:00:00Z";

const CONFIG: &str = "# The project config.\nschema_version = 3 # v3\n\n# Plugins we use.\n[[plugins]]\nid = \"first\" # first one\nsource = \"plugins/first\"\n\n[network]\noffline = true\n";

struct Fixture {
    base: support::Scratch,
    root: Root,
    list: ListServer,
}

/// What `run` printed and returned.
struct Ran {
    result: Result<u8, RunError>,
    out: String,
}

/// How the binary resolved the project config for the run.
enum Config {
    /// No `slopvac.toml` found.
    Missing,
    /// The project config declares the `plugins` list, or no file does.
    Own,
    /// An extended file declares the list.
    Inherited,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self {
            base: support::scratch(),
            root: Root::new(),
            list: ListServer::start(None),
        };
        fs::create_dir_all(fixture.project().join(".slopvac")).unwrap();
        fixture
    }

    fn project(&self) -> PathBuf {
        self.base.path().join("project")
    }

    fn config_path(&self) -> PathBuf {
        self.project().join("slopvac.toml")
    }

    fn write_config(&self, text: &str) {
        fs::write(self.config_path(), text).unwrap();
    }

    fn config(&self) -> String {
        fs::read_to_string(self.config_path()).unwrap()
    }

    /// Run `slopvac plugins add <args>` with `configured` as the ids the config lists.
    fn add(&self, args: &[&str], configured: &[&str], config: &Config) -> Ran {
        let policy = KeyPolicy::default();
        let revocations = Revocations::new(
            self.base.path().join("state"),
            vec![self.root.public()],
            self.list.source(),
            NOW,
        )
        .unwrap();
        let dirs = Dirs::new(
            self.project(),
            self.base.path().join("cache"),
            self.base.path().join("state"),
        );
        let root = self.project();
        let packs = configured
            .iter()
            .map(|id| {
                let source =
                    ConfiguredSource::parse(&format!("plugins/{id}"), &root, &root).unwrap();
                ConfiguredPack::new(id.parse().unwrap(), source, None)
            })
            .collect();
        let mut runner = Runner::new(dirs, Network::Offline, &policy, &revocations, NOW)
            .with_configured_packs(packs);
        runner = match config {
            Config::Missing => runner,
            Config::Own => runner.with_project_config(ProjectConfig::new(
                self.config_path(),
                "slopvac.toml",
                None,
            )),
            Config::Inherited => runner.with_project_config(ProjectConfig::new(
                self.config_path(),
                "slopvac.toml",
                Some("base.toml".to_owned()),
            )),
        };
        let words = ["plugins", "add"].into_iter().chain(args.iter().copied());
        let matches = command().try_get_matches_from(words).unwrap();
        let mut out = Vec::new();
        let result = run(&matches, &runner, &mut out);
        Ran {
            result,
            out: String::from_utf8(out).unwrap(),
        }
    }

    /// The names under the project's `.slopvac` directory and the state directory, which
    /// hold the lock and the trust store.
    fn untouched(&self) -> (Vec<String>, bool) {
        let names = fs::read_dir(self.project().join(".slopvac"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        (names, self.base.path().join("state").join("trust").exists())
    }
}

fn refusal(ran: &Ran) -> (&'static str, String) {
    let err = ran.result.as_ref().expect_err("the add was refused");
    (err.code(), err.to_string())
}

#[test]
fn add_appends_the_entry_and_keeps_the_rest_of_the_file() {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let ran = f.add(
        &[
            "acme",
            "--source",
            "oci://ghcr.io/acme/plugins/acme",
            "--version",
            "^1.2",
        ],
        &["first"],
        &Config::Own,
    );
    assert_eq!(ran.result.unwrap(), 0);
    assert_eq!(ran.out, "acme: added to `slopvac.toml`\n");
    assert_eq!(
        f.config(),
        "# The project config.\nschema_version = 3 # v3\n\n# Plugins we use.\n[[plugins]]\nid = \"first\" # first one\nsource = \"plugins/first\"\n\n[[plugins]]\nid = \"acme\"\nsource = \"oci://ghcr.io/acme/plugins/acme\"\nversion = \"^1.2\"\n\n[network]\noffline = true\n"
    );
}

#[test]
fn add_to_a_config_with_no_list_starts_one() {
    let f = Fixture::new();
    f.write_config("schema_version = 3\n");
    let ran = f.add(&["acme", "--source", "plugins/acme"], &[], &Config::Own);
    assert_eq!(ran.result.unwrap(), 0);
    assert_eq!(
        f.config(),
        "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n"
    );
}

#[test]
fn add_writes_no_lock_and_no_trust() {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let before = f.untouched();
    let ran = f.add(
        &["acme", "--source", "plugins/acme"],
        &["first"],
        &Config::Own,
    );
    assert_eq!(ran.result.unwrap(), 0);
    assert_eq!(f.untouched(), before);
    assert!(before.0.is_empty(), "{before:?}");
}

#[test]
fn a_repeated_id_is_refused_and_the_file_is_kept() {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let ran = f.add(
        &["first", "--source", "plugins/other"],
        &["first"],
        &Config::Own,
    );
    let (code, message) = refusal(&ran);
    assert_eq!(code, "config-invalid-value");
    assert_eq!(
        message,
        "`first` is already in the config; each plugin id appears once"
    );
    assert_eq!(ran.result.as_ref().unwrap_err().exit_code(), 2);
    assert_eq!(f.config(), CONFIG);
}

#[test]
fn the_reserved_id_core_is_refused() {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let ran = f.add(
        &["core", "--source", "plugins/core"],
        &["first"],
        &Config::Own,
    );
    let (code, message) = refusal(&ran);
    assert_eq!(code, "config-invalid-value");
    assert!(message.contains("`core` is reserved"), "{message}");
    assert_eq!(f.config(), CONFIG);
}

#[test]
fn an_invalid_id_is_refused_without_its_value() {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let ran = f.add(&["Bad_Id", "--source", "plugins/x"], &[], &Config::Own);
    let (code, message) = refusal(&ran);
    assert_eq!(code, "config-invalid-value");
    assert!(!message.contains("Bad_Id"), "{message}");
    assert_eq!(f.config(), CONFIG);
}

#[rstest::rstest]
#[case::plain_http_with_credentials("http://user:secret@example.com/acme.tar.gz")]
#[case::git_branch("git+https://example.com/acme.git@main")]
#[case::absolute_path("/abs/path")]
fn an_invalid_source_is_refused_without_its_value(#[case] source: &str) {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let ran = f.add(&["acme", "--source", source], &["first"], &Config::Own);
    let (code, message) = refusal(&ran);
    assert_eq!(code, "config-invalid-value");
    assert_eq!(
        message,
        "the source of plugin `acme` is not a valid plugin source"
    );
    assert_eq!(f.config(), CONFIG);
}

#[test]
fn an_invalid_version_requirement_is_refused() {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let ran = f.add(
        &[
            "acme",
            "--source",
            "plugins/acme",
            "--version",
            "not a range",
        ],
        &["first"],
        &Config::Own,
    );
    let (code, message) = refusal(&ran);
    assert_eq!(code, "config-invalid-value");
    assert_eq!(
        message,
        "the version requirement of plugin `acme` is not a valid range"
    );
    assert_eq!(f.config(), CONFIG);
}

#[test]
fn a_project_with_no_config_is_refused() {
    let f = Fixture::new();
    let ran = f.add(&["acme", "--source", "plugins/acme"], &[], &Config::Missing);
    assert_eq!(refusal(&ran).0, "plugins-add-no-config");
    assert!(!f.config_path().exists());
}

#[test]
fn a_list_from_an_extended_file_is_refused() {
    let f = Fixture::new();
    f.write_config("schema_version = 3\nextends = [\"base.toml\"]\n");
    let ran = f.add(
        &["acme", "--source", "plugins/acme"],
        &["first"],
        &Config::Inherited,
    );
    let (code, message) = refusal(&ran);
    assert_eq!(code, "plugins-add-inherited");
    assert!(message.contains("`base.toml`"), "{message}");
    assert_eq!(
        f.config(),
        "schema_version = 3\nextends = [\"base.toml\"]\n"
    );
}

#[test]
fn a_config_that_cannot_be_read_is_refused() {
    let f = Fixture::new();
    let ran = f.add(&["acme", "--source", "plugins/acme"], &[], &Config::Own);
    let (code, message) = refusal(&ran);
    assert_eq!(code, "plugins-config-write-failed");
    assert!(
        message.starts_with("cannot update `slopvac.toml`: "),
        "{message}"
    );
    assert!(
        !message.contains(&*f.project().to_string_lossy()),
        "{message}"
    );
}

#[test]
fn source_is_required() {
    let words = ["plugins", "add", "acme"];
    let err = command().try_get_matches_from(words).unwrap_err();
    assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
}

#[cfg(unix)]
#[test]
fn a_symlinked_config_is_not_written_through() {
    let f = Fixture::new();
    let target = f.base.path().join("elsewhere.toml");
    fs::write(&target, "schema_version = 3\n").unwrap();
    std::os::unix::fs::symlink(&target, f.config_path()).unwrap();
    let ran = f.add(&["acme", "--source", "plugins/acme"], &[], &Config::Own);
    assert_eq!(refusal(&ran).0, "plugins-config-write-failed");
    assert_eq!(fs::read_to_string(&target).unwrap(), "schema_version = 3\n");
    assert!(Path::new(&f.config_path()).is_symlink());
}
