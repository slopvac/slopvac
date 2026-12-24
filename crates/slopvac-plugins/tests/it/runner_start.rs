//! `Runner::start` keeps the code of a failed `initialize` (plugin-protocol.md section 10).
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

use crate::common;

use crate::child_writer;

use std::sync::Barrier;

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
    start_failure(numeric, label, None).0
}

/// The code and the message of the failure that `Runner::start` reports for a plugin whose
/// `initialize` answers `numeric`. With `ready`, the start waits there once the plugin's tree
/// is written, so the starts of a round all run at once.
fn start_failure(numeric: i64, label: &str, ready: Option<&Barrier>) -> (String, String) {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("tree");
    let state = base.path().join("state");
    std::fs::create_dir_all(&root).unwrap();
    let script = root.join("plugin.py");
    child_writer::write_executable(&script, "#!/bin/sh\nexec \"$@\"\n");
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
    if let Some(ready) = ready {
        ready.wait();
    }
    let err = runner
        .start(&vp, spec, &common::cfg())
        .map(|_| ())
        .unwrap_err();
    (err.code().to_owned(), err.to_string())
}

/// The nightly stress form of the run copy's start: every start writes its run copy while the
/// other threads spawn their plugins.
mod stress {
    use std::sync::Barrier;

    /// Plugins started at once per round, one per thread.
    const THREADS: usize = 8;

    /// Rounds per run: the race it guards failed about one round in 200 under load.
    const ROUNDS: usize = 200;

    /// Start [`THREADS`] plugins at once, each from its own run copy, and return the failures
    /// that did not come from the plugin's `initialize` answer. A copy that a sibling's fork
    /// still held open for writing fails its `exec` with `ETXTBSY` and shows here. Each tree is
    /// written before the barrier, so no fork of the test itself runs during the starts.
    fn concurrent_misses() -> Vec<(String, String)> {
        let ready = Barrier::new(THREADS);
        std::thread::scope(|s| {
            let starts: Vec<_> = (0..THREADS)
                .map(|_| s.spawn(|| super::start_failure(-32008, "declined", Some(&ready))))
                .collect();
            starts
                .into_iter()
                .map(|t| t.join().unwrap())
                .filter(|(code, _)| code != "binary-input-declined")
                .collect()
        })
    }

    #[test]
    fn plugins_started_at_once_reach_initialize_in_every_round() {
        let mut failed = 0;
        let mut first = None;
        for _ in 0..ROUNDS {
            let misses = concurrent_misses();
            if !misses.is_empty() {
                failed += 1;
                first.get_or_insert(misses);
            }
        }
        assert_eq!(
            failed, 0,
            "{failed} of {ROUNDS} rounds failed; the first: {first:?}"
        );
    }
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
