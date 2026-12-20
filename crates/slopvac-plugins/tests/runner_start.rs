//! `Runner::start` keeps the code of a failed `initialize` (plugin-protocol.md section 10).
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt;

use rstest::rstest;
use slopvac_plugins::extract::{ExecSource, tree_hash_as};
use slopvac_plugins::oci::Reference;
use slopvac_plugins::revoke::Revocations;
use slopvac_plugins::sign::KeyPolicy;
use slopvac_plugins::sync::Network;
use slopvac_plugins::trust::{TrustEnv, TrustGate, TrustStore, VerifiedPlugin};
use slopvac_plugins::{Dirs, PluginSpec, Runner};

const NOW: &str = "2026-11-22T00:00:00Z";

/// The code that `Runner::start` reports for a plugin whose `initialize` answers `numeric`.
fn start_code(numeric: i64, label: &str) -> String {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("tree");
    let state = base.path().join("state");
    std::fs::create_dir_all(&root).unwrap();
    let script = root.join("plugin.py");
    std::fs::write(&script, "#!/bin/sh\nexec \"$@\"\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let manifest = common::manifest_of(&root);
    let vp = VerifiedPlugin {
        exec: ExecSource::Modes,
        name: "fake".into(),
        version: Some("1.0.0".into()),
        source: "test".into(),
        runtime: Ok(None),
        manifest,
        tree: tree_hash_as(&root, ExecSource::Modes).unwrap(),
        root: root.clone(),
        manifest_digest: None,
        key_fingerprint: None,
        key_id: None,
        in_place: None,
    };
    let spec = PluginSpec {
        name: "fake".into(),
        program: script,
        args: vec![
            common::python().display().to_string(),
            common::fixture().display().to_string(),
            format!("init-error:{numeric}:{label}"),
            "{}".into(),
        ],
        cwd: root,
        declaration: common::decl(),
        path_env: "/usr/bin:/bin".into(),
        env: vec![],
    };
    let hash = TrustGate::new(TrustStore::open(&state), vec![], vec![vp.clone()])
        .state(&vp, &spec)
        .unwrap()
        .0;
    let source = Reference::parse("127.0.0.1:9/slopvac/revocations:latest").unwrap();
    let revocations = Revocations::new(&state, Vec::new(), source, NOW).unwrap();
    let policy = KeyPolicy::default();
    let dirs = Dirs::new(
        base.path().join("project"),
        base.path().join("cache"),
        &state,
    );
    let runner = Runner::new(dirs, Network::Offline, &policy, &revocations, NOW)
        .with_trusted_env(TrustEnv::new(hash.as_str()));
    let err = runner
        .start(&vp, spec, &common::cfg())
        .map(|_| ())
        .unwrap_err();
    err.code().to_owned()
}

#[rstest]
#[case::input_declined(-32008, "binary-input-declined")]
#[case::malformed(-32009, "extract-malformed")]
#[case::budget(-32010, "extract-budget")]
#[case::encrypted(-32011, "binary-encrypted")]
#[case::offline(-32007, "offline")]
#[case::document_invalid(-32006, "document-invalid")]
fn a_failed_initialize_keeps_its_rpc_code_through_start(#[case] numeric: i64, #[case] want: &str) {
    // The label the plugin sends is its own and never decides the reported code.
    assert_eq!(start_code(numeric, "my-own-label"), want);
}
