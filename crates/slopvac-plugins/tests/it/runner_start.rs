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

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use rstest::rstest;
use slopvac_plugins::extract::{ExecSource, tree_hash_as};
use slopvac_plugins::oci::Reference;
use slopvac_plugins::revoke::Revocations;
use slopvac_plugins::sign::KeyPolicy;
use slopvac_plugins::sync::Network;
use slopvac_plugins::trust::{TrustEnv, TrustGate, TrustStore, VerifiedPlugin};
use slopvac_plugins::{Dirs, PluginSpec, Runner};

const NOW: &str = "2026-11-22T00:00:00Z";

/// The code of a start that the gate released because another start's setup failed.
const SIBLING_FAILED: &str = "another start's setup failed";

/// The code that `Runner::start` reports for a plugin whose `initialize` answers `numeric`.
fn start_code(numeric: i64, label: &str) -> String {
    start_failure(numeric, label, None).0
}

/// The code and the message of the failure that `Runner::start` reports for a plugin whose
/// `initialize` answers `numeric`. With `ready`, the start waits there once the plugin's tree
/// is written, so the starts of a round all run at once. A start that the gate opened on a
/// failed setup elsewhere starts nothing and returns [`SIBLING_FAILED`] as its code.
fn start_failure(numeric: i64, label: &str, ready: Option<&Gate>) -> (String, String) {
    let arrival = ready.map(Gate::arrival);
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
    if arrival.is_some_and(|a| !a.wait()) {
        return (SIBLING_FAILED.to_owned(), String::new());
    }
    let err = runner
        .start(&vp, spec, &common::cfg())
        .map(|_| ())
        .unwrap_err();
    (err.code().to_owned(), err.to_string())
}

/// A start gate for a fixed number of starts. It opens once every start has arrived, or as
/// soon as one start's setup fails before it arrives, so a failed setup cannot leave the other
/// starts waiting.
struct Gate {
    starts: usize,
    /// The starts arrived so far, and whether one failed before it arrived.
    state: Mutex<(usize, bool)>,
    opened: Condvar,
}

/// One start's place at a [`Gate`]. Dropping it without [`Arrival::wait`], as a panic in the
/// setup does, opens the gate as failed.
struct Arrival<'a>(Option<&'a Gate>);

impl Gate {
    fn new(starts: usize) -> Self {
        Self {
            starts,
            state: Mutex::new((0, false)),
            opened: Condvar::new(),
        }
    }

    /// Take a place before the setup that can fail.
    fn arrival(&self) -> Arrival<'_> {
        Arrival(Some(self))
    }

    fn state(&self) -> MutexGuard<'_, (usize, bool)> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Open the gate as failed, for a start that never took its place. Every start that waits
    /// now or arrives later finds it open.
    fn cancel(&self) {
        self.state().1 = true;
        self.opened.notify_all();
    }
}

/// Run `work` on `starts` threads at once, each with its index and `gate`, and return their
/// results in order.
/// `launch` gives the builder of each thread by its index, or the error of a thread that cannot
/// start. A thread that cannot start never takes its place at the gate, so the round cancels the
/// gate before the scope joins the threads already started, and returns that error.
fn round<T: Send>(
    gate: &Gate,
    starts: usize,
    launch: impl Fn(usize) -> std::io::Result<std::thread::Builder>,
    work: impl Fn(usize, &Gate) -> T + Sync,
) -> std::io::Result<Vec<T>> {
    let work = &work;
    std::thread::scope(|s| {
        let mut running = Vec::with_capacity(starts);
        for i in 0..starts {
            match launch(i).and_then(|b| b.spawn_scoped(s, move || work(i, gate))) {
                Ok(h) => running.push(h),
                Err(e) => {
                    gate.cancel();
                    // The started threads end once the gate lets them go; a panic in one still
                    // fails the test here.
                    for h in running {
                        h.join().unwrap();
                    }
                    return Err(e);
                }
            }
        }
        Ok(running.into_iter().map(|h| h.join().unwrap()).collect())
    })
}

/// The `launch` of [`round`] when every thread starts with the default builder.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the shape of the `launch` that `round` takes"
)]
fn any_thread(_: usize) -> std::io::Result<std::thread::Builder> {
    Ok(std::thread::Builder::new())
}

impl Arrival<'_> {
    /// Arrive and wait until the gate opens. Returns whether every start arrived.
    fn wait(mut self) -> bool {
        let gate = self.0.take().expect("an arrival waits once");
        let mut state = gate.state();
        state.0 += 1;
        gate.opened.notify_all();
        let state = gate
            .opened
            .wait_while(state, |&mut (arrived, failed)| {
                arrived < gate.starts && !failed
            })
            .unwrap_or_else(PoisonError::into_inner);
        !state.1
    }
}

impl Drop for Arrival<'_> {
    fn drop(&mut self) {
        if let Some(gate) = self.0 {
            gate.state().1 = true;
            gate.opened.notify_all();
        }
    }
}

mod gate {
    use std::sync::Mutex;

    use super::{Gate, any_thread, round};

    #[test]
    fn the_gate_opens_once_every_start_has_arrived() {
        let gate = Gate::new(3);
        let opened = round(&gate, 3, any_thread, |_, g| g.arrival().wait()).unwrap();
        assert_eq!(opened, [true; 3]);
    }

    /// A thread that cannot start after another has started fails the round with its error,
    /// and the gate lets the started one go as failed instead of leaving it waiting for a
    /// start that never comes. If the round did not cancel the gate, this test would hang
    /// until the runner's timeout ends it.
    #[test]
    fn a_thread_that_cannot_start_ends_the_round_with_its_error() {
        let gate = Gate::new(3);
        let opened = Mutex::new(Vec::new());
        let got = round(
            &gate,
            3,
            |i| {
                if i == 1 {
                    Err(std::io::Error::other("injected: no thread"))
                } else {
                    Ok(std::thread::Builder::new())
                }
            },
            |_, g| {
                let all = g.arrival().wait();
                opened.lock().unwrap().push(all);
            },
        );
        let err = got.unwrap_err();
        assert_eq!(
            (err.kind(), err.to_string()),
            (std::io::ErrorKind::Other, "injected: no thread".to_owned())
        );
        assert_eq!(*opened.lock().unwrap(), [false]);
    }

    /// A start whose setup fails drops its arrival unused, which opens the gate for the others
    /// as failed, so the round reports the failure instead of hanging.
    #[test]
    fn a_start_that_fails_before_the_gate_releases_the_others() {
        let gate = Gate::new(3);
        let opened = round(&gate, 3, any_thread, |i, g| {
            let arrival = g.arrival();
            (i != 2).then(|| arrival.wait())
        })
        .unwrap();
        assert_eq!(opened, [Some(false), Some(false), None]);
    }
}

/// The nightly stress form of the run copy's start: every start writes its run copy while the
/// other threads spawn their plugins.
mod stress {
    use super::{Gate, any_thread, round};

    /// Plugins started at once per round, one per thread.
    const THREADS: usize = 8;

    /// Rounds per run: the race it guards failed about one round in 200 under load.
    const ROUNDS: usize = 200;

    /// Start [`THREADS`] plugins at once, each from its own run copy, and return the failures
    /// that did not come from the plugin's `initialize` answer. A copy that a sibling's fork
    /// still held open for writing fails its `exec` with `ETXTBSY` and shows here. Each tree is
    /// written before the gate, so no fork of the test itself runs during the starts. A setup
    /// that panics opens the gate for the others, and its panic fails the test at the join. A
    /// thread that cannot start fails the test with its error.
    fn concurrent_misses() -> Vec<(String, String)> {
        let ready = Gate::new(THREADS);
        round(&ready, THREADS, any_thread, |_, g| {
            super::start_failure(-32008, "declined", Some(g))
        })
        .expect("start every thread of the round")
        .into_iter()
        .filter(|(code, _)| code != "binary-input-declined")
        .collect()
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
