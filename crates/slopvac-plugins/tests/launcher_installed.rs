//! A program that calls `launch::intercept` first thing runs
//! `Launcher::CurrentExe` for a plugin start and for a git-source sync. This
//! test binary has its own `main` so that it can be the launcher: the child
//! it starts is this binary again, started with the launcher flag.
//!
//! Without the registration in `intercept`, the plugin start and the sync
//! fail with `launcher-not-installed`.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(
    clippy::print_stdout,
    reason = "test code: it prints diagnostics to the test log"
)]
#![cfg(unix)]

#[path = "it/common/mod.rs"]
mod common;
#[path = "it/oci_server/mod.rs"]
mod oci_server;
#[path = "it/revocations/mod.rs"]
mod revocations;

use slopvac_fs::fork_fence::FencedCommand as _;
use std::fs;
use std::path::Path;
use std::process::Command;

use common::{Allow, cfg, spec};
use revocations::{ListServer, Root, Signed, list_json};
use slopvac_plugins::Plugin;
use slopvac_plugins::extract::tree_hash_as;
use slopvac_plugins::launch::Launcher;
use slopvac_plugins::lock::Lockfile;
use slopvac_plugins::oci::{Anonymous, Client};
use slopvac_plugins::revoke::Revocations;
use slopvac_plugins::sign::KeyPolicy;
use slopvac_plugins::sync::{Change, Network, Store, Syncer};

const LOCKED_HOST: &str = "https://git.test/";

/// The checks, by name.
const CHECKS: &[(&str, fn())] = &[
    (
        "plugin_starts_through_the_current_executable",
        plugin_starts_through_the_current_executable,
    ),
    #[cfg(target_os = "linux")]
    (
        "plugin_starts_after_the_binary_is_replaced_mid_run",
        plugin_starts_after_the_binary_is_replaced_mid_run,
    ),
    #[cfg(target_os = "linux")]
    (
        "an_inherited_unlink_variable_leaves_the_binary_in_place",
        an_inherited_unlink_variable_leaves_the_binary_in_place,
    ),
    #[cfg(target_os = "linux")]
    (
        "the_unlink_mode_refuses_a_path_other_than_its_own",
        the_unlink_mode_refuses_a_path_other_than_its_own,
    ),
    (
        "git_source_syncs_through_the_current_executable",
        git_source_syncs_through_the_current_executable,
    ),
    (
        "a_selection_that_matches_no_check_fails",
        a_selection_that_matches_no_check_fails,
    ),
];

/// A minimal stand-in for the libtest harness, enough for `cargo test` and
/// nextest: `--list` names the checks, and the free arguments select which
/// run (all when none is given). A failed check, or a selection that matches no check,
/// panics and fails the binary.
fn main() {
    slopvac_plugins::launch::intercept();
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(target_os = "linux")]
    if let [flag, expected] = args.as_slice()
        && flag == UNLINK_SELF_AT
    {
        unlink_self_then_start_a_plugin(Path::new(expected));
        return;
    }
    if args.iter().any(|a| a == "--list") {
        if !args.iter().any(|a| a == "--ignored") {
            for (name, _) in CHECKS {
                println!("{name}: test");
            }
        }
        return;
    }
    let wanted: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let mut ran = false;
    for (name, check) in CHECKS {
        if wanted.is_empty() || wanted.iter().any(|w| w == name) {
            check();
            println!("test {name} ... ok");
            ran = true;
        }
    }
    assert!(ran, "no check matches {wanted:?}");
}

fn a_selection_that_matches_no_check_fails() {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["no_such_check", "--exact"])
        .output_fenced()
        .expect("the harness runs");
    assert_eq!(out.status.code(), Some(101));
}

/// The flag that only the replaced-binary check passes, to its scratch copy, with that copy's
/// path: the copy confirms it is running from that path, unlinks it, then starts a plugin.
#[cfg(target_os = "linux")]
const UNLINK_SELF_AT: &str = "--unlink-self-at";

#[cfg(target_os = "linux")]
fn unlink_self_then_start_a_plugin(expected: &Path) {
    let running = std::env::current_exe().unwrap();
    assert_eq!(
        running,
        fs::canonicalize(expected).unwrap(),
        "only the scratch copy unlinks itself"
    );
    fs::remove_file(&running).unwrap();
    plugin_starts_through_the_current_executable();
}

/// A binary replaced mid-run (an upgrade, a rebuild) leaves `current_exe` naming a path that no
/// longer exists. Linux still opens the running image through `/proc/self/exe`, so the plugin
/// starts. macOS and Windows have no such path: there the start fails with
/// `plugin-spawn-failed`, which the launcher documents instead of testing.
#[cfg(target_os = "linux")]
fn plugin_starts_after_the_binary_is_replaced_mid_run() {
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("replaced");
    fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
    let out = Command::new(&copy)
        .arg(UNLINK_SELF_AT)
        .arg(&copy)
        .output_fenced()
        .expect("the copy runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!copy.exists(), "the copy did not unlink itself");
}

/// A copy told to unlink another path fails and unlinks nothing.
#[cfg(target_os = "linux")]
fn the_unlink_mode_refuses_a_path_other_than_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("runs");
    let other = dir.path().join("other");
    fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
    fs::copy(&copy, &other).unwrap();
    let out = Command::new(&copy)
        .arg(UNLINK_SELF_AT)
        .arg(&other)
        .output_fenced()
        .expect("the copy runs");
    assert_eq!(out.status.code(), Some(101));
    assert!(copy.is_file() && other.is_file());
}

/// The variable an earlier version of this harness read to unlink its own binary.
#[cfg(target_os = "linux")]
const INHERITED_UNLINK_VARIABLE: &str = "SLOPVAC_TEST_UNLINK_SELF";

/// A run of the plugin-start check that inherits the old unlink variable, even an empty one,
/// leaves its binary in place. Run on a copy, so a regression unlinks the copy, not the test
/// binary itself.
#[cfg(target_os = "linux")]
fn an_inherited_unlink_variable_leaves_the_binary_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("inherits");
    fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
    let out = Command::new(&copy)
        .arg("plugin_starts_through_the_current_executable")
        .env(INHERITED_UNLINK_VARIABLE, "")
        .output_fenced()
        .expect("the copy runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        copy.is_file(),
        "the inherited variable unlinked {}",
        copy.display()
    );
}

fn plugin_starts_through_the_current_executable() {
    let mut c = cfg();
    c.launcher = Launcher::CurrentExe;
    let p = Plugin::start(&spec("ok"), &c, &Allow).expect("plugin starts through CurrentExe");
    assert!(p.shutdown().clean());
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .env("GIT_AUTHOR_DATE", "2026-11-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-11-01T00:00:00Z")
        .args(args)
        .output_fenced()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn git_source_syncs_through_the_current_executable() {
    let manifest = common::plugin_manifest("style", "1.0.0", "data");
    let files: &[(&str, &[u8])] = &[
        ("slopvac-plugin.toml", manifest.as_bytes()),
        ("pack.toml", b"id = \"style\"\n"),
        ("rules/a.yml", b"rule: a\n"),
    ];
    let remote = tempfile::tempdir().unwrap();
    let work = remote.path().join("repo");
    fs::create_dir(&work).unwrap();
    git(&work, &["init", "--quiet"]);
    let plain = tempfile::tempdir().unwrap();
    for (name, data) in files {
        for root in [&work, plain.path()] {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, data).unwrap();
        }
        git(&work, &["add", "--", name]);
    }
    git(&work, &["commit", "--quiet", "-m", "pack"]);
    let commit = git(&work, &["rev-parse", "HEAD"]);
    let digest = tree_hash_as(plain.path(), slopvac_plugins::extract::ExecSource::Modes)
        .unwrap()
        .to_string();
    let lock = Lockfile::parse(&format!(
        "schema_version = 3\n\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.0.0\"\n\
         slopvac_api = 1\nsource = \"git+{LOCKED_HOST}repo@{commit}\"\ndigest = \"{digest}\"\n",
    ))
    .unwrap();

    let root = Root::new();
    let empty = Signed::by(
        &root,
        list_json("2026-11-01T00:00:00Z", "2026-12-01T00:00:00Z", &[], &[]),
    );
    let list = ListServer::start(Some(empty));
    let data = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let store = Store::new(data.path().join("slopvac"));
    let revocations = Revocations::new(
        data.path().join("state"),
        vec![root.public()],
        list.source(),
        "2026-11-14T00:00:00Z",
    )
    .unwrap();
    let client = Client::with_loopback_http_for_tests(Box::new(Anonymous));
    let policy = KeyPolicy::default();
    let served_from = format!("file://{}/", remote.path().display());

    let report = Syncer::new(
        &store,
        Network::Online(&client),
        &policy,
        project.path(),
        &revocations,
    )
    .with_launcher(Launcher::CurrentExe)
    .with_git_rewrite_for_tests(LOCKED_HOST, &served_from)
    .sync(&lock)
    .expect("git source syncs through CurrentExe");

    assert_eq!(report.packs[0].change, Change::Installed);
    assert_eq!(
        fs::read(report.packs[0].tree.join("rules/a.yml")).unwrap(),
        b"rule: a\n"
    );
}
