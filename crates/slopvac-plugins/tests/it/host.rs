//! Host conformance tests (plugin-protocol.md section 12.1) against a scripted fake plugin.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

use crate::common;
use crate::log_capture;
use slopvac_fs::fork_fence::FencedCommand as _;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::time::{Duration, Instant};

use common::*;
use rstest::rstest;
use serde_json::{Value, json};
use slopvac_plugins::hooks::{
    CompleteItem, CompleteRequest, Completion, Document, Finding, FindingsDocument, ProviderTask,
    RecipeAction, RecipeFile, Rendered, Segment, Span,
};
use slopvac_plugins::{
    BudgetCaps, DrainHook, HookKind, HostConfig, Launch, Plugin, PluginError, PluginSpec, ReadHook,
    RunBudget, SpawnGate,
};

#[test]
fn a_well_behaved_plugin_tags_documents_and_shuts_down_cleanly() {
    // With no variable granted the host keeps the name the plugin reports.
    let p = start_bare("ok");
    assert_eq!(p.negotiated().info.name, "fake");
    let out = p.tag("main", &docs(2)).unwrap();
    assert_eq!(out.len(), 2);
    let tags = out[0].outcome.as_ref().unwrap();
    assert_eq!(tags[0].kind, "code-fence");
    assert_eq!((tags[0].span.start, tags[0].span.end), (0, 6));
    let down = p.shutdown();
    assert!(down.clean(), "{down:?}");
}

#[test]
fn h3_stray_stdout_is_a_framing_error() {
    let r = Plugin::start(&spec("stray-stdout"), &cfg(), &Allow);
    assert_eq!(code(&r), "plugin-protocol-violation");
}

#[test]
fn nightly_h4_silent_initialize_times_out() {
    let mut c = cfg();
    c.timeouts.initialize = Duration::from_millis(400);
    let r = Plugin::start(&spec("silent-init"), &c, &Allow);
    assert_eq!(code(&r), "plugin-timeout");
}

/// Start against a plugin that answers `initialize` with an error object.
fn init_error(numeric: i64, label: &str) -> PluginError {
    let mode = format!("init-error:{numeric}:{label}");
    Plugin::start(&bare(spec(&mode)), &cfg(), &Allow)
        .unwrap_err()
        .error
}

#[rstest]
#[case::plugin_range_claims_the_version_label(-32060, "protocol-version-unsupported")]
#[case::host_reserved_claims_the_version_label(-32012, "protocol-version-unsupported")]
fn h5b_an_initialize_error_with_another_number_is_not_a_version_refusal(
    #[case] numeric: i64,
    #[case] label: &str,
) {
    let err = init_error(numeric, label);
    let PluginError::Rpc(e) = &err else {
        panic!("expected the plain RPC error, got {err:?}");
    };
    assert_eq!(e.code, numeric);
    assert_eq!(err.slopvac_code(), "internal-error");
}

#[rstest]
#[case::another_valid_label("my-own-label")]
#[case::a_host_label("plugin-untrusted")]
fn h5c_minus_32001_is_a_version_refusal_whatever_label_it_carries(#[case] label: &str) {
    assert_eq!(
        init_error(-32001, label),
        PluginError::ProtocolVersionUnsupported {
            host: "1..=1".into(),
            plugin: "[3,4]".into(),
        }
    );
}

#[rstest]
#[case::plugin_range(-32060, "plugin-untrusted", "plugin error -32060: m (internal-error)")]
#[case::offline(-32007, "my-own-label", "plugin error -32007: m (offline)")]
#[case::undefined(5, "plugin-hash-mismatch", "plugin error 5: m (internal-error)")]
fn a_displayed_rpc_error_names_the_contract_code_never_the_plugins_label(
    #[case] numeric: i64,
    #[case] label: &str,
    #[case] want: &str,
) {
    let obj = json!({"code": numeric, "message": "m", "data": {"slopvac_code": label}});
    let e = slopvac_plugins::hooks::parse_error_object(&obj).unwrap();
    assert_eq!(PluginError::Rpc(e).to_string(), want);
}

#[test]
fn h8_a_hook_the_plugin_never_offered_is_not_called() {
    let p = start("ok");
    let r = p.call(HookKind::Scorer, "main", json!({}));
    assert_eq!(code(&r), "plugin-usage");
    let r = p.call(HookKind::Tagger, "ghost", json!({}));
    assert_eq!(code(&r), "plugin-usage");
}

#[test]
fn h10_a_missing_document_rejects_the_whole_result() {
    let p = start("missing-doc");
    assert_eq!(code(&p.tag("main", &docs(3))), "plugin-output-invalid");
}

#[test]
fn h11_a_span_past_the_text_fails_that_document_only() {
    let p = start("bad-span");
    let out = p.tag("main", &docs(2)).unwrap();
    assert_eq!(code(&out[0].outcome), "plugin-output-invalid");
    assert!(out[1].outcome.is_ok());
}

#[test]
fn h12_a_per_document_error_leaves_the_others_standing() {
    let p = start("doc-error");
    let out = p.tag("main", &docs(3)).unwrap();
    assert!(out[0].outcome.is_ok());
    assert_eq!(code(&out[1].outcome), "document-invalid");
    assert!(out[2].outcome.is_ok());
}

#[test]
fn nightly_h13_a_request_past_its_deadline_that_ignores_cancel_kills_the_plugin() {
    let p = Plugin::start(&spec("hang"), &tight(), &Allow).unwrap();
    assert_eq!(code(&p.tag("main", &docs(1))), "plugin-timeout");
    // The hook timeout and the cancel grace of `tight` end it, against a plugin that would
    // hang for 300 s.
    assert_eq!(
        p.failure().map(|e| e.slopvac_code().to_owned()),
        Some("plugin-timeout".into())
    );
    assert!(
        p.tag("main", &docs(1)).is_err(),
        "a killed plugin is not reused"
    );
}

#[test]
fn h14_a_host_cancel_discards_the_cancelled_answer_without_a_diagnostic() {
    let dir = scratch("h14-cancel");
    let pidfile = dir.join("pids");
    let p = Plugin::start(
        &spec_with("cancel-ok", &json!({}), Some(&pidfile), decl()),
        &cfg(),
        &Allow,
    )
    .unwrap();
    let r = std::thread::scope(|s| {
        let h = s.spawn(|| p.tag("main", &docs(1)));
        // The request is pending once the plugin has it.
        wait_received(&pidfile, "tagger/tag");
        p.cancel_pending();
        h.join().unwrap()
    });
    assert_eq!(code(&r), "request-cancelled");
    assert!(
        p.failure().is_none(),
        "the plugin answered the cancel and lives on"
    );
}

#[test]
fn heavy_h14_a_deadline_stands_even_when_the_plugin_answers_the_cancel() {
    let mut c = tight();
    c.timeouts.cancel_grace = cfg().timeouts.cancel_grace;
    let p = Plugin::start(&spec("cancel-late-answer"), &c, &Allow).unwrap();
    assert_eq!(code(&p.tag("main", &docs(1))), "plugin-timeout");
    assert!(
        p.failure().is_none(),
        "an answer inside the grace period saves the process"
    );
}

#[test]
fn h15_a_plugin_that_exits_mid_request_fails_pending_calls_with_its_status_and_stderr() {
    let p = start_bare("exit-mid");
    let err = p.tag("main", &docs(1)).unwrap_err();
    assert_eq!(err.slopvac_code(), "plugin-exited");
    let text = err.to_string();
    assert!(text.contains("boom"), "{text}");
    assert!(text.contains('3'), "{text}");
    assert!(
        !text.contains('\u{1b}'),
        "terminal escapes must not survive: {text:?}"
    );
    assert!(p.tag("main", &docs(1)).is_err(), "no restart");
}

#[test]
fn h16_a_stderr_flood_does_not_stall_the_plugin() {
    let p = start("stderr-flood");
    assert!(p.tag("main", &docs(1)).is_ok());
}

#[test]
fn tm3_stderr_over_the_cap_kills_the_plugin() {
    let mut c = cfg();
    c.caps.stderr_bytes = 1 << 20;
    let p = Plugin::start(&spec("stderr-flood"), &c, &Allow).unwrap();
    let r = p.tag("main", &docs(1));
    assert_eq!(code(&r), "plugin-protocol-violation");
}

#[test]
fn nightly_h17_a_plugin_that_ignores_shutdown_is_killed_with_its_children() {
    let dir = scratch("h17");
    let pidfile = dir.join("pids");
    let p = Plugin::start(
        &spec_with("ignore-shutdown", &json!({}), Some(&pidfile), decl()),
        &tight(),
        &Allow,
    )
    .unwrap();
    let pids = pids_from(&pidfile);
    let guard = EndOnPanic(reach(&pids).1.to_vec());
    let out = p.shutdown();
    let (killed, reported) = reach(&pids);
    let gone = wait_gone(killed);
    end(reported);
    guard.disarm();
    assert!(!out.left, "the plugin did not leave on its own");
    assert!(gone, "children {killed:?} survived");
}

/// Start the `children` fixture: pids[0] stays in the group, pids[1] left it.
fn children(name: &str) -> (ScratchDir, Plugin, Vec<i32>) {
    let dir = scratch(name);
    let pidfile = dir.join("pids");
    let p = Plugin::start(
        &spec_with("children", &json!({}), Some(&pidfile), decl()),
        &cfg(),
        &Allow,
    )
    .unwrap();
    let pids = pids_from(&pidfile);
    (dir, p, pids)
}

#[cfg(target_os = "linux")]
#[test]
fn tm4_children_in_and_out_of_the_process_group_die_with_the_plugin() {
    let (_dir, p, pids) = children("tm4");
    let out = p.shutdown();
    let gone = wait_gone(&pids);
    assert!(out.clean(), "{out:?}");
    assert!(gone, "children {pids:?} survived");
}

/// Without a pidfd the host cannot bind a process outside the group to its
/// id, so it reports that process instead of signalling it (residual R2).
#[cfg(not(target_os = "linux"))]
#[test]
fn tm4_a_child_outside_the_group_is_reported_and_never_signalled() {
    let (_dir, p, pids) = children("tm4-report");
    let guard = EndOnPanic(pids[1..].to_vec());
    let out = p.shutdown();
    let in_group_gone = wait_gone(&pids[..1]);
    let state = slopvac_fs::fork_fence::output(std::process::Command::new("/bin/ps").args([
        "-o",
        "stat=",
        "-p",
        &pids[1].to_string(),
    ]))
    .unwrap();
    let state = String::from_utf8_lossy(&state.stdout).trim().to_owned();
    end(&pids[1..]);
    guard.disarm();
    assert!(in_group_gone, "the group member {} survived", pids[0]);
    assert_eq!(out.teardown.escaped, [pids[1].unsigned_abs()], "{out:?}");
    assert!(!out.clean(), "{out:?}");
    // Sleeping, not stopped or gone: no signal reached it.
    assert!(state.starts_with('S'), "{state:?}");
}

/// TM-4 as the threat model states it. The double-forked grandchild left the
/// group and lost its parent before the kill, so only the launcher, a child
/// subreaper, still links it to the plugin.
#[cfg(target_os = "linux")]
#[test]
fn tm4_children_in_the_group_after_setsid_and_by_double_fork_die_with_a_hung_plugin() {
    let dir = scratch("tm4-three");
    let pidfile = dir.join("pids");
    let p = Plugin::start(
        &spec_with("three-children", &json!({}), Some(&pidfile), decl()),
        &cfg(),
        &Allow,
    )
    .unwrap();
    let pids = pids_n(&pidfile, 3);
    let guard = EndBound::fixture(&pidfile, &pids);
    drop(p);
    let gone = wait_gone(&pids);
    if !gone {
        guard.end();
    }
    assert!(gone, "children {pids:?} survived");
    assert!(guard.unexplained().is_empty(), "{guard:?}");
}

/// The unwind guard ends a fixture process that it holds when a check fails,
/// even when the host's teardown left that process running. The test's own
/// cleanup goes through a marker owner, not the guard under test, and the
/// exit is watched through a pidfd, so a zombie reads as ended.
#[cfg(target_os = "linux")]
#[test]
fn the_unwind_guard_ends_a_held_process_that_the_teardown_left_running() {
    if skip_without_pidfd("the_unwind_guard_ends_a_held_process_that_the_teardown_left_running") {
        return;
    }
    let tmp = tempfile::Builder::new()
        .prefix("slopvac-plugins-guard-unwind-")
        .tempdir()
        .unwrap();
    let pidfile = tmp.path().join("pids");
    let marker = Marker::new("guard-unwind");
    let _owner = marker.owner();
    let mut s = spec_with("children", &json!({}), Some(&pidfile), decl());
    marker.mark(&mut s);
    let p = Plugin::start(&s, &blind_teardown(cfg()), &Allow).unwrap();
    // pids[0] stays in the plugin's group; pids[1] left it with `setsid`.
    let pids = pids_from(&pidfile);
    let watched = marker
        .hold_within(pids[1], NO_HANG)
        .expect("cannot bind the detached child")
        .expect("the detached child carries the marker");
    let guard = EndBound::fixture(&pidfile, &pids);
    let bound = format!("{guard:?}");
    let held = guard.unexplained().is_empty();
    drop(p);
    let left_running = !watched.exited_within(Duration::ZERO);
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _guard = guard;
        panic!("a failed check with the guard in scope");
    }));
    let gone = watched.exited_within(Duration::from_secs(10));
    assert!(unwound.is_err(), "the closure did not unwind");
    assert!(held, "{bound}");
    assert!(left_running, "the teardown ended {} itself", pids[1]);
    assert!(gone, "the guard left {} running", pids[1]);
}

/// The owner ends the processes that carry its marker when it drops on
/// unwind, and signals no process without the marker.
#[test]
fn the_owner_ends_its_marked_processes_on_unwind_and_no_other() {
    if skip_without_pidfd("the_owner_ends_its_marked_processes_on_unwind_and_no_other") {
        return;
    }
    let marker = Marker::new("owner-unwind");
    let sleeper = ["-c", "import time; time.sleep(300)"];
    let mut ours = OwnedChild::new(
        marker
            .command(python())
            .args(sleeper)
            .spawn_fenced()
            .unwrap(),
    );
    let mut other = OwnedChild::new(
        std::process::Command::new(python())
            .args(sleeper)
            .spawn_fenced()
            .unwrap(),
    );
    let id = i32::try_from(ours.get_mut().id()).unwrap();
    let end = Instant::now() + NO_HANG;
    let mut found = marker.live();
    while found != [id] && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
        found = marker.live();
    }
    let owner = marker.owner();
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _owner = owner;
        panic!("a failed check with the owner in scope");
    }));
    let mut ended = None;
    while ended.is_none() && Instant::now() < end {
        ended = ours.get_mut().try_wait().unwrap();
        std::thread::sleep(Duration::from_millis(20));
    }
    let other_running = other.get_mut().try_wait().unwrap().is_none();
    other.finish();
    ours.finish();
    assert!(unwound.is_err(), "the closure did not unwind");
    assert_eq!(found, [id], "the marker names only the marked child");
    assert!(ended.is_some(), "the owner left the marked child running");
    assert!(
        other_running,
        "the owner signalled a process without its marker"
    );
}

/// A missing pidfd fails a test in CI whatever the opt-out says. Outside CI
/// it fails too, unless `SLOPVAC_ALLOW_NO_PIDFD=1` opts out, and then the
/// skip line names the test, the reason and the variable.
#[rstest]
#[case::ci_without_opt_out(true, false, false)]
#[case::ci_with_opt_out(true, true, false)]
#[case::local_without_opt_out(false, false, false)]
#[case::local_with_opt_out(false, true, true)]
fn a_missing_pidfd_skips_only_outside_ci_with_the_opt_out(
    #[case] ci: bool,
    #[case] allowed: bool,
    #[case] skips: bool,
) {
    let verdict = no_pidfd_verdict("probe_test", "Operation not permitted", ci, allowed);
    assert_eq!(verdict.is_ok(), skips, "{verdict:?}");
    let text = verdict.unwrap_or_else(|failure| failure);
    assert!(text.contains("probe_test"), "{text}");
    assert!(text.contains("Operation not permitted"), "{text}");
    assert!(text.contains(NO_PIDFD_OPT_OUT), "{text}");
}

/// A killed child that nobody has reaped is a zombie: the id probe still
/// finds it, and the pidfd shows that it exited.
#[cfg(target_os = "linux")]
#[test]
fn a_held_process_reads_as_exited_while_it_is_a_zombie() {
    if skip_without_pidfd("a_held_process_reads_as_exited_while_it_is_a_zombie") {
        return;
    }
    let marker = Marker::new("zombie");
    let mut child = OwnedChild::new(
        marker
            .command(python())
            .args(["-c", "import time; time.sleep(300)"])
            .spawn_fenced()
            .unwrap(),
    );
    let id = i32::try_from(child.get_mut().id()).unwrap();
    let held = marker
        .hold_within(id, NO_HANG)
        .expect("cannot bind the child")
        .expect("the child carries the marker");
    let target = rustix::process::Pid::from_raw(id).unwrap();
    rustix::process::kill_process(target, rustix::process::Signal::KILL).unwrap();
    let exited = held.exited_within(Duration::from_secs(10));
    let probed_gone = wait_gone_within(&[id], Duration::from_millis(300));
    child.finish();
    assert!(exited, "the pidfd showed no exit");
    assert!(!probed_gone, "the unreaped child was reaped");
}

/// The unwind guard holds a process only below a parent that it holds, so
/// a failed test never signals a process outside the fixture's tree. The
/// test's own child has a parent the guard does not hold.
#[cfg(target_os = "linux")]
#[test]
fn the_unwind_guard_leaves_a_process_whose_parent_it_does_not_hold() {
    let mut other = OwnedChild::new(
        std::process::Command::new("/bin/sleep")
            .arg("300")
            .spawn_fenced()
            .unwrap(),
    );
    let id = i32::try_from(other.get_mut().id()).unwrap();
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let guard = EndBound::of(&[], &[id]);
        let left = guard.unexplained();
        panic!("{left:?}");
    }));
    let running = other.get_mut().try_wait().unwrap().is_none();
    other.finish();
    let left = *unwound.unwrap_err().downcast::<String>().unwrap();
    assert_eq!(
        left,
        format!("[({id}, Parent({}))]", std::process::id()),
        "the guard held a process outside its tree"
    );
    assert!(running, "the guard signalled a process it did not hold");
}

/// A process name that is not UTF-8 hides nothing from the walk.
#[cfg(target_os = "linux")]
#[test]
fn nightly_tm4_a_child_outside_the_group_with_a_name_that_is_not_utf8_dies_with_the_plugin() {
    let dir = scratch("tm4-odd-name");
    let pidfile = dir.join("pids");
    let p = Plugin::start(
        &spec_with("odd-name:stay", &json!({}), Some(&pidfile), decl()),
        &cfg(),
        &Allow,
    )
    .unwrap();
    let pids = pids_n(&pidfile, 1);
    let guard = EndBound::fixture(&pidfile, &pids);
    let out = p.shutdown();
    let gone = wait_gone(&pids);
    if !gone {
        guard.end();
    }
    assert!(gone, "the child {pids:?} survived");
    assert!(out.teardown.is_complete(), "{out:?}");
    assert!(guard.unexplained().is_empty(), "{guard:?}");
}

/// The same child, left behind by a plugin that exits on its own, dies in
/// the launcher's cleanup.
#[cfg(target_os = "linux")]
#[test]
fn a_child_with_a_name_that_is_not_utf8_left_by_an_exiting_plugin_dies() {
    let dir = scratch("odd-name-exit");
    let pidfile = dir.join("pids");
    let p = Plugin::start(
        &spec_with("odd-name:exit", &json!({}), Some(&pidfile), decl()),
        &cfg(),
        &Allow,
    )
    .unwrap();
    let pids = pids_n(&pidfile, 1);
    let guard = EndBound::fixture(&pidfile, &pids);
    let gone = wait_gone(&pids);
    let end_at = Instant::now() + NO_HANG;
    while p.failure().is_none() && Instant::now() < end_at {
        std::thread::sleep(Duration::from_millis(10));
    }
    let left = p.teardown();
    if !gone {
        guard.end();
    }
    assert!(gone, "the child {pids:?} survived");
    assert!(left.is_complete(), "{left:?}");
}

#[cfg(target_os = "linux")]
#[test]
fn tm4_a_child_of_a_child_that_left_the_group_dies_with_the_plugin() {
    let dir = scratch("tm4-nested");
    let pidfile = dir.join("pids");
    let p = Plugin::start(
        &spec_with("nested", &json!({}), Some(&pidfile), decl()),
        &cfg(),
        &Allow,
    )
    .unwrap();
    // pids[0] called `setsid`; pids[1] is its own child.
    let pids = pids_from(&pidfile);
    drop(p);
    let gone = wait_gone(&pids);
    assert!(gone, "descendants {pids:?} survived");
}

#[test]
fn tm4_a_hung_leader_that_moved_to_another_process_group_is_killed() {
    let dir = scratch("tm4-moved");
    let pidfile = dir.join("pids");
    let p = Plugin::start(
        &spec_with("move-group", &json!({}), Some(&pidfile), decl()),
        &cfg(),
        &Allow,
    )
    .unwrap();
    // The leader moved into the group its child pids[1] heads, then stopped reading.
    let pids = pids_from(&pidfile);
    let guard = EndOnPanic(reach(&pids).1.to_vec());
    drop(p);
    let (killed, reported) = reach(&pids);
    let gone = wait_gone(killed);
    end(reported);
    guard.disarm();
    assert!(gone, "processes {killed:?} survived");
}

/// Each generation is found only once its parent is stopped, one level per
/// walk round, so the walk runs to its fixpoint and not to a round count.
#[cfg(target_os = "linux")]
#[test]
fn nightly_tm4_a_chain_of_twelve_generations_outside_the_group_dies_with_the_plugin() {
    let dir = scratch("tm4-chain");
    let pidfile = dir.join("pids");
    let p = Plugin::start(
        &spec_with("chain:12", &json!({}), Some(&pidfile), decl()),
        &cfg(),
        &Allow,
    )
    .unwrap();
    let pids = pids_n(&pidfile, 12);
    // Generation 12 first: each later one is a child of the one before.
    let guard = EndBound::fixture(&pidfile, &pids);
    let out = p.shutdown();
    let gone = wait_gone(&pids);
    if !gone {
        guard.end();
    }
    assert!(gone, "generations {pids:?} survived");
    assert!(out.teardown.is_complete(), "{out:?}");
    assert!(guard.unexplained().is_empty(), "{guard:?}");
}

#[test]
fn dropping_a_plugin_kills_its_process_group() {
    let (_dir, p, pids) = children("drop");
    let guard = EndOnPanic(reach(&pids).1.to_vec());
    drop(p);
    let (killed, reported) = reach(&pids);
    let gone = wait_gone(killed);
    end(reported);
    guard.disarm();
    assert!(gone, "children {killed:?} survived");
}

#[test]
fn h19_a_network_plugin_does_not_spawn_in_offline_mode() {
    let mut d = decl();
    d.network = true;
    let mut s = spec_with("ok", &json!({}), None, d);
    s.program = PathBuf::from("/nonexistent/never-spawned");
    let mut c = cfg();
    c.offline = true;
    let err = Plugin::start(&s, &c, &Allow).unwrap_err().error;
    assert_eq!(err, PluginError::Offline("fake".into()));
    assert_eq!(err.to_string(), "offline: fake needs the network");
    assert_eq!(err.slopvac_code(), "offline-network-needed");
}

#[test]
fn h20_an_untrusted_or_changed_plugin_does_not_spawn() {
    let mut s = spec("ok");
    s.program = PathBuf::from("/nonexistent/never-spawned");
    for e in [
        PluginError::Untrusted("fake".into()),
        PluginError::HashMismatch("fake".into()),
    ] {
        let err = Plugin::start(&s, &cfg(), &Deny(e.clone()))
            .unwrap_err()
            .error;
        assert_eq!(err, e);
    }
}

#[test]
fn h21_the_plugin_sees_a_path_only_when_document_path_was_granted() {
    let mut d = decl();
    d.features.optional = vec!["document-path".into()];
    let o = json!({"capabilities": {"features": {"optional": ["document-path"]}}});
    let granted = Plugin::start(&spec_with("paths", &o, None, d), &cfg(), &Allow).unwrap();
    let denied = start("paths");
    let mut doc = docs(1);
    doc[0].path = Some("docs/a.md".into());
    let evidence = |p: &Plugin| {
        p.tag("main", &doc).unwrap()[0].outcome.as_ref().unwrap()[0]
            .evidence
            .clone()
    };
    assert_eq!(evidence(&granted), "\"docs/a.md\"");
    assert_eq!(evidence(&denied), "null");
}

#[test]
fn h24_a_response_with_an_unknown_id_is_ignored() {
    let p = start("unknown-id");
    assert!(p.tag("main", &docs(1)).is_ok());
}

/// The host logs the dropped reply with the plugin and the id, as it logs a second reply.
#[test]
fn h24_a_response_with_an_unknown_id_is_logged() {
    let capture = log_capture::Capture::default();
    tracing::subscriber::with_default(capture.clone(), || {
        let p = start("unknown-id");
        assert!(p.tag("main", &docs(1)).is_ok());
    });
    let events = capture.events();
    let logged = events.iter().any(|(level, fields)| {
        *level == tracing::Level::DEBUG
            && fields.iter().any(|(k, _)| k == "plugin")
            && fields.contains(&("id".to_owned(), "9999".to_owned()))
    });
    assert!(logged, "{events:?}");
}

/// A late answer reaches the host after its call returned and its registration dropped, by a
/// cancel or by the deadline. The host logs it as a reply to no waiting request, with the
/// dropped call's id, and the plugin lives on.
#[rstest]
#[case::after_a_cancel(false, "request-cancelled")]
#[case::after_the_deadline(true, "plugin-timeout")]
fn heavy_h24_an_answer_after_its_call_was_dropped_is_logged(
    #[case] by_deadline: bool,
    #[case] want: &str,
) {
    let dir = scratch("h24-dropped");
    let pidfile = dir.join("pids");
    let mut c = if by_deadline { tight() } else { cfg() };
    c.timeouts.cancel_grace = cfg().timeouts.cancel_grace;
    let capture = log_capture::Capture::default();
    tracing::subscriber::with_default(capture.clone(), || {
        let p = Plugin::start(
            &spec_with("answer-after-drop", &json!({}), Some(&pidfile), decl()),
            &c,
            &Allow,
        )
        .unwrap();
        let first = std::thread::scope(|s| {
            let h = s.spawn(|| p.tag("main", &docs(1)));
            if !by_deadline {
                wait_received(&pidfile, "tagger/tag");
                p.cancel_pending();
            }
            h.join().unwrap()
        });
        assert_eq!(code(&first), want);
        assert!(p.tag("main", &docs(1)).is_ok(), "the plugin lives on");
    });
    let dropped = received(&pidfile)
        .into_iter()
        .find(|m| m["method"] == "tagger/tag")
        .expect("the first tag request")["id"]
        .to_string();
    let events = capture.events();
    let logged = events.iter().any(|(level, fields)| {
        *level == tracing::Level::DEBUG
            && fields.contains(&("id".to_owned(), dropped.clone()))
            && fields.contains(&(
                "message".to_owned(),
                "dropped a reply to no waiting request".to_owned(),
            ))
    });
    assert!(logged, "id {dropped}: {events:?}");
}

#[test]
fn h26_a_reply_wider_than_the_manifest_is_a_declaration_mismatch() {
    let cases = [
        json!({"capabilities": {"requiresNetwork": true}}),
        json!({"capabilities": {"hooks": [{"kind": "tagger", "id": "extra"}]}}),
        json!({"capabilities": {"features": {"required": ["document-path"]}}}),
        json!({"capabilities": {"features": {"optional": ["document-path"]}}}),
    ];
    for o in cases {
        let r = Plugin::start(&spec_with("ok", &o, None, decl()), &cfg(), &Allow);
        assert_eq!(code(&r), "plugin-declaration-mismatch", "{o}");
    }
}

#[test]
fn h26_an_optional_feature_cannot_become_required_in_the_reply() {
    let mut d = decl();
    d.features.optional = vec!["document-path".into()];
    let o = json!({"capabilities": {"features": {"required": ["document-path"]}}});
    let r = Plugin::start(&spec_with("ok", &o, None, d), &cfg(), &Allow);
    assert_eq!(code(&r), "plugin-declaration-mismatch");
}

/// The host takes the required features of the reply in reply order, host support first and the
/// manifest second for each one (`plugin-protocol.md`, section 3): a feature the host lacks is
/// `required-feature-missing` unless an earlier feature already failed the manifest check.
#[test]
fn h26_required_features_of_the_reply_are_checked_in_reply_order() {
    let lacked = || PluginError::RequiredFeatureMissing("telepathy".into());
    let cases = [
        (["telepathy", "document-path"], Some(lacked())),
        (["document-path", "telepathy"], None),
    ];
    for (reply, want) in cases {
        let o = json!({"capabilities": {"features": {"required": reply}}});
        let r = Plugin::start(&bare(spec_with("ok", &o, None, decl())), &cfg(), &Allow);
        match want {
            Some(want) => assert_eq!(r.unwrap_err().error, want, "{reply:?}"),
            None => assert_eq!(code(&r), "plugin-declaration-mismatch", "{reply:?}"),
        }
    }
}

#[test]
fn h26_a_hook_of_a_known_kind_the_host_does_not_call_is_still_checked_against_the_manifest() {
    let mut c = cfg();
    c.hook_kinds = vec![HookKind::Tagger];
    let o = json!({"capabilities": {"hooks": [
        {"kind": "tagger", "id": "main"}, {"kind": "fixer", "id": "extra"}]}});
    let r = Plugin::start(&spec_with("ok", &o, None, decl()), &c, &Allow);
    assert_eq!(code(&r), "plugin-declaration-mismatch");
}

#[test]
fn h26_a_declared_hook_of_a_kind_the_host_does_not_call_loads_and_is_not_offered() {
    let mut c = cfg();
    c.hook_kinds = vec![HookKind::Tagger];
    let o = json!({"capabilities": {"hooks": [
        {"kind": "tagger", "id": "main"}, {"kind": "fixer", "id": "main"}]}});
    let p = Plugin::start(&spec_with("ok", &o, None, decl()), &c, &Allow).unwrap();
    assert_eq!(p.negotiated().hooks.len(), 1);
    assert_eq!(
        code(&p.call(HookKind::Fixer, "main", json!({}))),
        "plugin-usage"
    );
}

#[test]
fn h26_a_plugin_may_offer_fewer_hooks_than_it_declared() {
    let o = json!({"capabilities": {"hooks": [{"kind": "tagger", "id": "main"}]}});
    assert!(Plugin::start(&spec_with("ok", &o, None, decl()), &cfg(), &Allow).is_ok());
}

#[test]
fn h27_a_fixer_edit_outside_its_finding_rejects_that_document() {
    let findings = vec![Finding {
        rule: "core:x".into(),
        severity: "warning".into(),
        span: Span { start: 2, end: 4 },
        message: "m".into(),
    }];
    let doc = |id: &str| FindingsDocument {
        document: Document {
            id: id.into(),
            text: "abcdef".into(),
            media_type: None,
            path: None,
        },
        findings: findings.clone(),
    };
    let good = start("ok").fix("main", &[doc("a")]).unwrap();
    assert_eq!(good[0].outcome.as_ref().unwrap()[0].text, "fixed");
    let bad = start("fix-outside").fix("main", &[doc("a")]).unwrap();
    assert_eq!(code(&bad[0].outcome), "plugin-output-invalid");
}

#[test]
fn h30_limits_above_the_host_ceilings_are_rejected_not_clamped() {
    let cases = [
        (
            json!({"limits": {"maxInFlight": 17}}),
            "/limits/maxInFlight",
        ),
        (
            json!({"limits": {"maxMessageBytes": 1u64 << 40}}),
            "/limits/maxMessageBytes",
        ),
        (
            json!({"limits": {"maxMessageBytes": 100}}),
            "/limits/maxMessageBytes",
        ),
        (
            json!({"limits": {"maxBatchDocuments": 65}}),
            "/limits/maxBatchDocuments",
        ),
        (json!({"limits": {"maxInFlight": 0}}), "/limits/maxInFlight"),
    ];
    for (o, pointer) in cases {
        let r = Plugin::start(&bare(spec_with("ok", &o, None, decl())), &cfg(), &Allow);
        assert_eq!(code(&r), "plugin-output-invalid", "{o}");
        assert_eq!(r.unwrap_err().error.pointer(), Some(pointer), "{o}");
    }
}

#[test]
fn nightly_h32_a_request_the_plugin_never_reads_ends_in_a_timeout_without_blocking_the_host() {
    let o = json!({"limits": {"maxMessageBytes": 8 << 20}});
    let p = Plugin::start(&spec_with("no-read", &o, None, decl()), &tight(), &Allow).unwrap();
    let mut big = docs(1);
    big[0].text = "x".repeat(4 << 20);
    assert_eq!(code(&p.tag("main", &big)), "plugin-timeout");
}

#[test]
fn nightly_h33_a_frame_that_stops_halfway_ends_in_a_timeout() {
    let p = Plugin::start(&spec("partial-frame"), &tight(), &Allow).unwrap();
    assert_eq!(code(&p.tag("main", &docs(1))), "plugin-timeout");
}

#[test]
fn h1_a_body_over_the_limit_is_refused_before_it_is_read() {
    // The fixture sends no body and the hook timer is 30 s: a host that waited
    // for it would report a timeout, not a violation.
    let p = start("oversize");
    assert_eq!(code(&p.tag("main", &docs(1))), "plugin-protocol-violation");
}

/// Threat model TM-1: a `Content-Length` of 4 GiB under the 16 MiB ceiling,
/// with a 16 MiB + 1 byte body behind it. The fixture survives a closed pipe,
/// so only the host's kill ends it, and a respawn would log a second
/// `initialize`.
#[test]
fn tm1_an_oversized_header_kills_the_plugin_and_the_next_call_reuses_nothing() {
    // Declared before the plugin, so the plugin drops first, on unwind too.
    let dir = tempfile::Builder::new()
        .prefix("slopvac-plugins-tm1-")
        .tempdir()
        .unwrap();
    let pidfile = dir.path().join("pids");
    let o = json!({"limits": {"maxMessageBytes": 16 << 20}});
    let p = Plugin::start(
        &bare(spec_with("oversize-4g", &o, Some(&pidfile), decl())),
        &cfg(),
        &Allow,
    )
    .unwrap();
    let pid = pids_n(&pidfile, 1);

    let first = p.tag("main", &docs(1));
    let gone = wait_gone(&pid);
    let second = p.tag("main", &docs(1));
    let methods: Vec<Value> = received(&pidfile)
        .into_iter()
        .map(|m| m["method"].clone())
        .collect();
    // A plugin still running is ended through the host's own handle on its
    // group, never by signalling a PID that may have been reused.
    drop(p);

    assert_eq!(code(&first), "plugin-protocol-violation");
    // The length check refused it before any parse or read of what followed.
    let Err(PluginError::ProtocolViolation(refusal)) = &first else {
        panic!("{first:?}");
    };
    let why = &refusal.reason;
    assert!(
        why.contains("body of 4294967296 bytes exceeds the limit of 16777216"),
        "{why}"
    );
    assert!(gone, "the plugin {pid:?} outlived the framing error");
    assert_eq!(code(&second), "plugin-protocol-violation");
    assert_eq!(
        methods,
        [
            json!("initialize"),
            json!("initialized"),
            json!("tagger/tag")
        ],
        "the second call reached a process"
    );
}

#[test]
fn tm2_a_flood_of_unsolicited_messages_kills_the_plugin() {
    let p = start("flood");
    let r = p.tag("main", &docs(1));
    assert_eq!(code(&r), "plugin-protocol-violation");
}

/// Threat model 5.5: the cap counts every byte read from standard output.
/// 40 frames carry about 1.8 KB of bodies and about 290 KB of headers, so
/// only the headers can pass a 64 KB cap.
#[test]
fn tm5_5_header_bytes_count_toward_the_standard_output_cap() {
    let mut c = cfg();
    c.caps.stdout_bytes = 64 << 10;
    let p = Plugin::start(&spec("header-padding"), &c, &Allow).unwrap();
    let r = p.tag("main", &docs(1));
    assert_eq!(code(&r), "plugin-protocol-violation");
}

#[test]
fn tm8_the_plugin_environment_holds_only_the_allowlist() {
    let p = start("env");
    let out = p.tag("main", &docs(1)).unwrap();
    let env: Value = serde_json::from_str(&out[0].outcome.as_ref().unwrap()[0].evidence).unwrap();
    let mut keys: Vec<&str> = env
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    // The Python runtime and macOS add these two.
    keys.retain(|k| *k != "LC_CTYPE" && *k != "__CF_USER_TEXT_ENCODING");
    assert_eq!(keys, ["ALLOWED_VAR", "LANG", "PATH"]);
    assert_eq!(env["PATH"], "/usr/bin:/bin");
}

/// Threat model P12 (TM-8), the inner half of the test below: a descriptor
/// that the host holds without close-on-exec, as one its own parent passed
/// in, never reaches the plugin. It runs in a child test process of its own
/// and does nothing in any other run, so no other test's child can inherit
/// the descriptor.
#[test]
fn tm8_inner_a_descriptor_the_host_holds_without_close_on_exec_never_reaches_the_plugin() {
    use std::os::unix::fs::MetadataExt;
    if std::env::var_os("SLOPVAC_TM8_FD_INNER").is_none() {
        return;
    }
    let file = tempfile::tempfile().unwrap();
    rustix::io::fcntl_setfd(&file, rustix::io::FdFlags::empty()).unwrap();
    let meta = file.metadata().unwrap();
    let p = start("fds");
    let out = p.tag("main", &docs(1)).unwrap();
    drop(p);
    let fds: Vec<Value> =
        serde_json::from_str(&out[0].outcome.as_ref().unwrap()[0].evidence).unwrap();
    let leaked = fds
        .iter()
        .any(|f| f["dev"].as_u64() == Some(meta.dev()) && f["ino"].as_u64() == Some(meta.ino()));
    assert!(
        !leaked,
        "the plugin holds the host's descriptor {}: {fds:?}",
        std::os::fd::AsRawFd::as_raw_fd(&file)
    );
    println!("tm8-fd-inner-ran");
}

#[test]
fn tm8_a_descriptor_the_host_holds_without_close_on_exec_never_reaches_the_plugin() {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "host::tm8_inner_a_descriptor_the_host_holds_without_close_on_exec_never_reaches_the_plugin",
            "--nocapture",
        ])
        .env("SLOPVAC_TM8_FD_INNER", "1")
        .output_fenced()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains("tm8-fd-inner-ran"),
        "the inner test ran: {stdout}"
    );
}

const TM20_KEYS: [(&str, &str); 2] = [
    ("OPENAI_API_KEY", "sk-tm20-openai-secret"),
    ("ANTHROPIC_API_KEY", "sk-tm20-anthropic-secret"),
];

/// A key that reaches the launcher only through its own prefix. The clear in
/// `launch::command` is the only thing that stops a prefixed host variable
/// from reaching the plugin.
const TM20_PREFIXED: (&str, &str) = (
    "SLOPVAC_PLUGIN_ENV_GOOGLE_API_KEY",
    "sk-tm20-prefixed-secret",
);

type Env = std::collections::BTreeMap<String, String>;

/// The environment a plugin reported. A failure message names a key and never
/// prints the environment.
fn reported_env(evidence: &str) -> Env {
    serde_json::from_str(evidence).unwrap()
}

/// A key only a provider is given. It differs from the inherited test keys.
const TM20_PROVIDER_ONLY: (&str, &str) = ("MOONSHOT_API_KEY", "sk-tm20-provider-only-secret");

/// Fails when a named key is present, or a secret occurs anywhere inside an
/// environment key or value. The message names the key and never the value.
fn assert_env_lacks(env: &Env, seeded: &[(&str, &str)]) {
    for (name, secret) in seeded {
        assert!(!env.contains_key(*name), "{name} reached the plugin");
        assert!(
            !env.iter()
                .any(|(k, v)| k.contains(secret) || v.contains(secret)),
            "the secret of {name} reached the plugin under another name"
        );
    }
}

fn assert_no_seeded_key(env: &Env) {
    let bare = TM20_PREFIXED.0.trim_start_matches("SLOPVAC_PLUGIN_ENV_");
    let mut seeded = TM20_KEYS.to_vec();
    seeded.push(TM20_PREFIXED);
    seeded.push((bare, TM20_PREFIXED.1));
    seeded.push(TM20_PROVIDER_ONLY);
    assert_env_lacks(env, &seeded);
}

/// Runs the named inner test in a child test process whose environment holds
/// the seeded keys, plain and launcher-prefixed. The library forbids `unsafe`,
/// so a test cannot set them in its own process.
fn in_seeded_child(inner: &str) {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("host::{inner}"), "--nocapture"])
        .env("SLOPVAC_TM20_INNER", "1")
        .envs(TM20_KEYS)
        .env(TM20_PREFIXED.0, TM20_PREFIXED.1)
        .output_fenced()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    // The child's output can carry an environment, so it is never shown.
    assert!(out.status.success(), "the inner test {inner} failed");
    assert!(stdout.contains("tm20-inner-ran"), "{inner} did not run");
}

/// True in the seeded child, after checking that it holds every seeded key.
fn seeded_child() -> bool {
    if std::env::var_os("SLOPVAC_TM20_INNER").is_none() {
        return false;
    }
    for (k, v) in TM20_KEYS.into_iter().chain([TM20_PREFIXED]) {
        assert_eq!(std::env::var(k).as_deref(), Ok(v), "the child holds {k}");
    }
    true
}

/// Threat model O11 (TM-20), host path. The inner half of the test below: it
/// does nothing outside the seeded child.
#[test]
fn tm20_inner_the_host_does_not_pass_its_provider_keys_to_a_plugin() {
    if !seeded_child() {
        return;
    }
    let p = start("env");
    let out = p.tag("main", &docs(1)).unwrap();
    let seen = reported_env(&out[0].outcome.as_ref().unwrap()[0].evidence);
    assert_no_seeded_key(&seen);
    assert!(seen.contains_key("ALLOWED_VAR"), "the plugin ran");
    println!("tm20-inner-ran");
}

#[test]
fn tm20_provider_keys_in_the_host_environment_never_reach_a_plugin() {
    in_seeded_child("tm20_inner_the_host_does_not_pass_its_provider_keys_to_a_plugin");
}

/// Threat model O11 (TM-20), launcher path: keys in the launcher's own
/// environment are dropped, and only the prefixed entries reach the plugin.
#[test]
fn tm20_the_launcher_passes_only_the_plugins_own_entries() {
    let script = "import json, os; print(json.dumps(dict(os.environ)))";
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_slopvac-plugin-launcher"))
        .args([
            slopvac_plugins::launch::FLAG,
            "cpu=60",
            "nofile=256",
            "fsize=1048576",
            "data=1073741824",
            "sweep=0",
            "--",
            python().to_str().unwrap(),
            "-c",
            script,
        ])
        .env_clear()
        .envs(TM20_KEYS)
        .env("SLOPVAC_PLUGIN_ENV_ALLOWED_VAR", "1")
        .output_fenced()
        .unwrap();
    assert!(out.status.success(), "the launcher failed");
    let seen = reported_env(String::from_utf8_lossy(&out.stdout).trim());
    assert_no_seeded_key(&seen);
    assert!(
        seen.contains_key("ALLOWED_VAR"),
        "the launcher ran the plugin"
    );
}

/// Threat model O11 (TM-20), end to end. The inner half of the test below:
/// two trusted plugins run at once, and the first, the provider, is given a
/// key through its own environment entries. The second plugin, a real process
/// beside it, reports an environment with no key. The first reports the key,
/// so the check cannot pass for a provider that never held one.
#[test]
fn tm20_inner_a_second_plugin_beside_a_provider_with_a_key_has_no_key() {
    if !seeded_child() {
        return;
    }
    let (key, secret) = TM20_PROVIDER_ONLY;
    let mut provider_spec = spec_with("env", &offer_all(), None, decl_all());
    provider_spec.name = "provider".into();
    provider_spec.env.push((key.into(), secret.into()));
    let provider = Plugin::start(&provider_spec, &cfg(), &Allow).unwrap();
    let other = start("env");

    let others = other.tag("main", &docs(1)).unwrap();
    let item = CompleteItem {
        id: "i1".into(),
        text: "x".into(),
        instruction: None,
    };
    let answers = provider
        .complete(
            "main",
            &CompleteRequest::new(ProviderTask::Rewrite, Some("m".into()), vec![item]),
        )
        .unwrap();
    let provider_env = reported_env(&answers[0].as_ref().unwrap().text);
    let other_env = reported_env(&others[0].outcome.as_ref().unwrap()[0].evidence);

    assert!(
        provider_env.get(key).map(String::as_str) == Some(secret),
        "the provider did not receive {key}"
    );
    assert_env_lacks(&provider_env, &TM20_KEYS);
    assert!(other_env.contains_key("ALLOWED_VAR"), "the plugin ran");
    assert_no_seeded_key(&other_env);
    assert!(provider.shutdown().clean());
    assert!(other.shutdown().clean());
    println!("tm20-inner-ran");
}

#[test]
fn tm20_a_second_plugin_beside_a_provider_with_a_key_has_no_key() {
    in_seeded_child("tm20_inner_a_second_plugin_beside_a_provider_with_a_key_has_no_key");
}

#[test]
fn h15_an_exit_is_reported_at_once_when_a_child_keeps_standard_output_open() {
    let dir = scratch("h15-orphan");
    let pidfile = dir.join("pids");
    let p = Plugin::start(
        &spec_with("orphan-tag", &json!({}), Some(&pidfile), decl()),
        &cfg(),
        &Allow,
    )
    .unwrap();
    let err = p.tag("main", &docs(1)).unwrap_err();
    let pids = pids_from(&pidfile);
    let gone = wait_gone(&pids);
    assert_eq!(err.slopvac_code(), "plugin-exited", "{err}");
    // The hook timer is 30 s: `plugin-exited` came from the exit, not the timer.
    assert!(err.to_string().contains('3'), "{err}");
    assert!(gone, "processes {pids:?} survived");
}

#[test]
fn nightly_tm5_the_lifetime_cap_kills_an_idle_plugin_and_its_children() {
    let dir = scratch("tm5");
    let pidfile = dir.join("pids");
    let mut c = cfg();
    // Long enough for the handshake under load; nothing else ends the plugin.
    c.caps.wall_clock = Duration::from_secs(3);
    let p = Plugin::start(
        &spec_with("children", &json!({}), Some(&pidfile), decl()),
        &c,
        &Allow,
    )
    .unwrap();
    let pids = pids_from(&pidfile);
    let guard = EndOnPanic(reach(&pids).1.to_vec());
    let (killed, reported) = reach(&pids);
    let gone = wait_gone_within(killed, NO_HANG);
    end(reported);
    guard.disarm();
    let code = p.failure().map(|e| e.slopvac_code().to_owned());
    assert!(gone, "children {killed:?} survived the cap");
    assert_eq!(code.as_deref(), Some("plugin-timeout"));
    assert!(p.tag("main", &docs(1)).is_err());
}

#[test]
fn nightly_tm5_the_lifetime_cap_fails_a_request_that_is_waiting() {
    let dir = scratch("tm5-waiting");
    let pidfile = dir.join("pids");
    let mut c = cfg();
    c.caps.wall_clock = Duration::from_secs(3);
    c.timeouts.hook = Duration::from_mins(5);
    let p = Plugin::start(
        &spec_with("hang", &json!({}), Some(&pidfile), decl()),
        &c,
        &Allow,
    )
    .unwrap();
    let err = p.tag("main", &docs(1)).unwrap_err();
    let got = received(&pidfile);
    assert!(
        got.iter().any(|m| m["method"] == "tagger/tag"),
        "the request was in flight"
    );
    assert_eq!(err.slopvac_code(), "plugin-timeout");
    assert!(err.to_string().contains("wall-clock cap"), "{err}");
}

#[test]
fn nightly_h13_the_hung_process_is_dead_after_the_kill() {
    let dir = scratch("h13");
    let pidfile = dir.join("pids");
    let p = Plugin::start(
        &spec_with("hang", &json!({}), Some(&pidfile), decl()),
        &tight(),
        &Allow,
    )
    .unwrap();
    let pids = pids_n(&pidfile, 1);
    assert!(alive(pids[0]));
    assert_eq!(code(&p.tag("main", &docs(1))), "plugin-timeout");
    let gone = wait_gone(&pids);
    assert!(gone, "hung plugin {pids:?} survived");
}

#[test]
fn tm11_hostile_stderr_reaches_the_error_as_visible_escapes() {
    let p = start_bare("exit-hostile");
    let text = p.tag("main", &docs(1)).unwrap_err().to_string();
    let want = "\nstderr:\nx\\u{1b}]8;;https://evil.example\\u{7}link\\u{1b}]8;;\\u{7}\\u{9b}31m\\u{202e}RTL\\u{200b}\n\\u{3a}:error::injected\nkept\ttab";
    assert!(text.ends_with(want), "{text:?}");
}

/// Threat model P14 (TM-10): a plugin's stderr reaches the user only inside
/// the error of a failed run, as its last 4 KiB. The mode writes 20,000 lines
/// of 11 bytes, so the 4,096-byte tail loses its trailing newline to the trim.
#[test]
fn tm10_a_failed_run_shows_only_the_last_4_kib_of_stderr() {
    let p = start_bare("stderr-tail");
    let text = p.tag("main", &docs(1)).unwrap_err().to_string();
    let shown = text.split_once("\nstderr:\n").expect("a stderr section").1;
    assert_eq!(shown.len(), 4096 - 1, "{} bytes", shown.len());
    assert!(shown.ends_with("line-19999"), "the newest line is last");
    assert!(!text.contains("line-00000"), "the oldest line is dropped");
    // The header text around the tail stays short.
    assert!(text.len() < 4096 + 200, "{} bytes", text.len());
}

/// A subscriber that records only the events at `max` or more severe, as the
/// level in `SLOPVAC_LOG` selects.
struct AtMost(tracing::Level, log_capture::Capture);

impl tracing::Subscriber for AtMost {
    fn enabled(&self, m: &tracing::Metadata<'_>) -> bool {
        *m.level() <= self.0
    }
    fn new_span(&self, a: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        self.1.new_span(a)
    }
    fn record(&self, i: &tracing::span::Id, v: &tracing::span::Record<'_>) {
        self.1.record(i, v);
    }
    fn record_follows_from(&self, a: &tracing::span::Id, b: &tracing::span::Id) {
        self.1.record_follows_from(a, b);
    }
    fn event(&self, e: &tracing::Event<'_>) {
        self.1.event(e);
    }
    fn enter(&self, i: &tracing::span::Id) {
        self.1.enter(i);
    }
    fn exit(&self, i: &tracing::span::Id) {
        self.1.exit(i);
    }
}

/// A clean run of a plugin that writes `first line` to stderr, under a
/// subscriber at `level`. Returns every text the run produced for the user:
/// the tag results, the shutdown report and the logged event fields.
fn clean_run_with_stderr(level: tracing::Level) -> Vec<String> {
    let capture = log_capture::Capture::default();
    let mut shown = Vec::new();
    tracing::subscriber::with_default(AtMost(level, capture.clone()), || {
        let p = start_bare("stderr-lines");
        shown.push(format!("{:?}", p.tag("main", &docs(1)).unwrap()));
        let down = p.shutdown();
        assert!(down.clean(), "{down:?}");
        shown.push(format!("{down:?}"));
    });
    shown.extend(
        capture
            .events()
            .into_iter()
            .map(|(level, fields)| format!("{level} {fields:?}")),
    );
    shown
}

#[test]
fn tm10_the_stderr_of_a_clean_run_is_in_no_output_without_debug_logging() {
    let shown = clean_run_with_stderr(tracing::Level::INFO);
    assert!(
        shown.iter().all(|t| !t.contains("first line")),
        "stderr leaked: {shown:?}"
    );
}

#[test]
fn tm10_the_stderr_of_a_clean_run_is_logged_when_debug_logging_is_on() {
    let shown = clean_run_with_stderr(tracing::Level::DEBUG);
    assert!(
        shown.iter().any(|t| t.contains("first line")),
        "stderr not logged: {shown:?}"
    );
}

/// A plugin that receives an allowed variable can echo its value to standard error before it
/// fails. The host then keeps that text out of the error and out of the debug log, even with
/// line logging on, and no `Debug` form of the launch prints the value (plugin-protocol.md,
/// section 7).
#[test]
fn the_stderr_of_a_plugin_that_receives_a_variable_reaches_no_error_and_no_log() {
    const SECRET: &str = "synthetic-secret-5b1e9c";
    let mut spec = spec("echo-token-and-exit");
    spec.env = vec![("TOKEN".into(), SECRET.into())];
    let shown_spec = format!("{spec:?}");
    assert!(shown_spec.contains("TOKEN"), "{shown_spec}");
    assert!(!shown_spec.contains(SECRET), "{shown_spec}");
    let capture = log_capture::Capture::default();
    let failed =
        tracing::subscriber::with_default(AtMost(tracing::Level::DEBUG, capture.clone()), || {
            let p = Plugin::start(&spec, &cfg(), &Allow).unwrap();
            p.tag("main", &docs(1))
        });
    assert_eq!(code(&failed), "plugin-exited");
    let error = failed.unwrap_err();
    for shown in [error.to_string(), format!("{error:?}")] {
        assert!(!shown.contains(SECRET), "{shown}");
    }
    let lines: Vec<Vec<(String, String)>> = capture
        .events()
        .into_iter()
        .map(|(_, fields)| fields)
        .filter(|fields| {
            fields
                .iter()
                .any(|(name, text)| name == "plugin" && text.contains("fake"))
        })
        .collect();
    let stderr_lines: Vec<_> = lines
        .iter()
        .filter(|fields| fields.iter().any(|(name, _)| name == "bytes"))
        .collect();
    assert_eq!(
        stderr_lines.len(),
        1,
        "one logged line, by its length: {lines:?}"
    );
    assert!(
        lines
            .iter()
            .flatten()
            .all(|(_, text)| !text.contains(SECRET)),
        "{lines:?}"
    );
}

/// The `Display` and `Debug` forms of every error a caller can see from a plugin that receives
/// `TOKEN` and runs in `mode`: the start's error, or the tag call's error or the outcome of its
/// one document, then the plugin's failure and its shutdown. Each is returned with its code.
fn errors_of_a_granted_plugin(mode: &str, secret: &str) -> Vec<(String, String)> {
    fn forms(code: &str, e: &impl std::fmt::Debug, shown: &impl ToString) -> (String, String) {
        (code.to_owned(), format!("{}\n{e:?}", shown.to_string()))
    }
    let mut spec = spec(mode);
    spec.env = vec![("TOKEN".into(), secret.into())];
    let p = match Plugin::start(&spec, &cfg(), &Allow) {
        Ok(p) => p,
        Err(e) => return vec![forms(e.error.slopvac_code(), &e, &e)],
    };
    let mut seen = Vec::new();
    match p.tag("main", &docs(1)) {
        Err(e) => seen.push(forms(e.slopvac_code(), &e, &e)),
        Ok(outcomes) => {
            for o in outcomes {
                if let Err(e) = o.outcome {
                    seen.push(forms(e.slopvac_code(), &e, &e));
                }
            }
        }
    }
    if let Some(e) = p.failure() {
        seen.push(forms(e.slopvac_code(), &e, &e));
    }
    let down = p.shutdown();
    if let Some(e) = &down.refused {
        seen.push(forms(e.slopvac_code(), e, e));
    }
    seen
}

/// A plugin that receives a variable can quote its value in an error answer: to `initialize`,
/// to a request, to one document of a batch, or in the standard error of an exit. The host
/// keeps the code that the number selects and withholds the plugin's message and data from
/// the `Display` and the `Debug` form of every error that a library caller can see
/// (config.md, section 1.3.1).
#[rstest]
#[case::initialize_error("init-error-token", "invalid-params")]
#[case::initialize_version("version-token", "protocol-version-unsupported")]
#[case::request_error("tag-error-token", "invalid-params")]
#[case::document_error("entry-error-token", "invalid-params")]
#[case::refused_frame("dup-key-token", "plugin-protocol-violation")]
#[case::refused_result("output-token", "plugin-output-invalid")]
#[case::exit("echo-token-and-exit", "plugin-exited")]
fn an_error_of_a_plugin_that_receives_a_variable_withholds_the_plugin_text(
    #[case] mode: &str,
    #[case] want: &str,
) {
    const SECRET: &str = "synthetic-token-7d3a51";
    let seen = errors_of_a_granted_plugin(mode, SECRET);
    assert_eq!(
        seen.first().map(|(code, _)| code.as_str()),
        Some(want),
        "{seen:?}"
    );
    let leaked: Vec<&String> = seen
        .iter()
        .map(|(_, shown)| shown)
        .filter(|shown| shown.contains(SECRET))
        .collect();
    assert_eq!(leaked, Vec::<&String>::new());
}

/// The marker that stands in place of text that a plugin which receives a variable wrote.
const WITHHELD: &str =
    "withheld, because the plugin receives environment variables that can hold a secret";

/// A plugin that receives a variable can quote its value in the name and the version of a
/// successful `initialize` reply. The host keeps the negotiated limits and hooks and stores the
/// withholding marker in place of both, so neither `Debug` form shows the value. A plugin that
/// receives none keeps the identity it reported (config.md, section 1.3.1).
#[test]
fn the_reported_identity_of_a_plugin_that_receives_a_variable_is_withheld() {
    const SECRET: &str = "synthetic-identity-4c2f80";
    let mut granted = spec("info-token");
    granted.env = vec![("TOKEN".into(), SECRET.into())];
    let p = Plugin::start(&granted, &cfg(), &Allow).unwrap();
    let control = Plugin::start(&bare(spec("info-token")), &cfg(), &Allow).unwrap();
    let (n, c) = (p.negotiated(), control.negotiated());
    assert_eq!(
        (n.info.name.as_str(), n.info.version.as_str()),
        (WITHHELD, WITHHELD)
    );
    assert_eq!(
        (c.info.name.as_str(), c.info.version.as_str()),
        ("fake-", "0.1-")
    );
    assert_eq!(
        (
            n.max_message_bytes,
            n.max_batch_documents,
            n.max_in_flight,
            &n.hooks,
            n.document_path
        ),
        (
            c.max_message_bytes,
            c.max_batch_documents,
            c.max_in_flight,
            &c.hooks,
            c.document_path
        ),
    );
    assert_ne!(n.hooks.len(), 0);
    let shown: Vec<String> = vec![format!("{p:?}"), format!("{n:?}"), format!("{p:#?}")];
    let leaked: Vec<&String> = shown.iter().filter(|s| s.contains(SECRET)).collect();
    assert_eq!(leaked, Vec::<&String>::new());
    assert!(format!("{control:?}").contains("fake-"), "{control:?}");
    assert!(p.shutdown().acknowledged);
    assert!(control.shutdown().acknowledged);
}

/// The shutdown report of a plugin that receives a variable and wrote a frame the strict reader
/// refuses names the same registered marker as its failure, not the reason of a plugin that
/// receives none, which says the output was withheld because it can quote the document.
#[test]
fn the_shutdown_violation_of_a_plugin_that_receives_a_variable_is_the_marker() {
    const SECRET: &str = "synthetic-violation-91e0a2";
    let violation_of = |granted: bool| {
        let mut s = bare(spec("dup-key-token"));
        if granted {
            s.env = vec![("TOKEN".into(), SECRET.into())];
        }
        let p = Plugin::start(&s, &cfg(), &Allow).unwrap();
        assert_eq!(code(&p.tag("main", &docs(1))), "plugin-protocol-violation");
        let failure = match p.failure() {
            Some(PluginError::ProtocolViolation(r)) => r.reason,
            other => panic!("{other:?}"),
        };
        (failure, p.shutdown().violation)
    };
    let (failure, violation) = violation_of(true);
    assert_eq!(failure, format!("fake: {WITHHELD}"));
    assert_eq!(violation, Some(failure));
    let (_, control) = violation_of(false);
    assert_eq!(
        control.as_deref(),
        Some(
            "fake: its output breaks the protocol; the output is withheld because it \
             can quote the document"
        )
    );
}

/// The start of `spec` under a subscriber at `level` and `cfg`: its error and the messages of
/// the events it logged at debug level that came from the launcher's standard error.
#[cfg(unix)]
fn busy_start(
    level: tracing::Level,
    spec: &PluginSpec,
    cfg: &HostConfig,
) -> (slopvac_plugins::StartError, Vec<String>) {
    let capture = log_capture::Capture::default();
    let err = tracing::subscriber::with_default(AtMost(level, capture.clone()), || {
        Plugin::start(spec, cfg, &Allow).map(|_| ()).unwrap_err()
    });
    let launcher_lines = capture
        .events()
        .into_iter()
        .filter(|(l, _)| *l == tracing::Level::DEBUG)
        .flat_map(|(_, fields)| fields)
        .filter(|(name, text)| name == "message" && text.starts_with("slopvac plugin launcher:"))
        .map(|(_, text)| text)
        .collect();
    (err, launcher_lines)
}

/// The launcher tries a busy plugin file again without a word, so a file that stays busy
/// fails its start the same way with and without debug logging, under a standard-error cap
/// that holds the launcher's one failure line but not a line for each try. The debug log
/// holds that failure line alone.
#[cfg(unix)]
#[test]
fn a_busy_plugin_file_fails_its_start_alike_with_and_without_debug_logging() {
    let dir = scratch("busy-start");
    let program = dir.join("plugin");
    std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    // Held open for writing across both starts, so every try finds the file busy.
    let _open = std::fs::OpenOptions::new()
        .write(true)
        .open(&program)
        .unwrap();
    // Linux refuses to run a file open for writing with `ETXTBSY`; macOS runs it. The probe
    // tells which this system does, and the test asserts the same outcome for both starts
    // either way, plus the busy-file failure itself only where exec refuses the file.
    let refuses = match std::process::Command::new(&program).status_fenced() {
        Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => true,
        Ok(_) => false,
        Err(e) => panic!("probe the busy file: {e}"),
    };
    let mut spec = bare(spec("ok"));
    spec.program = program;
    spec.args = vec![];
    let mut c = cfg();
    c.caps.stderr_bytes = 200;
    let (info, info_lines) = busy_start(tracing::Level::INFO, &spec, &c);
    let (debug, debug_lines) = busy_start(tracing::Level::DEBUG, &spec, &c);
    // Both starts fail the same way whatever the log level, on every platform.
    assert_eq!(debug.error, info.error);
    assert_eq!(debug.to_string(), info.to_string());
    assert!(info_lines.is_empty(), "{info_lines:?}");
    if refuses {
        // The launcher's own failure after its last try, through its exit status and stderr.
        let PluginError::Exited { status, stderr, .. } = &info.error else {
            panic!("not an exit: {info:?}");
        };
        assert_eq!(status, "exit status: 127");
        assert!(stderr.contains("Text file busy"), "{stderr:?}");
        assert_eq!(debug_lines.len(), 1, "{debug_lines:?}");
        assert!(
            debug_lines[0].contains("cannot run the plugin"),
            "{debug_lines:?}"
        );
    } else {
        // The file ran, so no start found it busy and the launcher logged no failure.
        assert!(debug_lines.is_empty(), "{debug_lines:?}");
    }
}

#[test]
fn h1_the_body_limit_is_exact_before_and_after_initialize() {
    // (mode, negotiated maxMessageBytes, passes)
    let cases: [(&str, u64, bool); 6] = [
        ("init-body:1048576", 1 << 20, true),
        ("init-body:1048577", 1 << 20, false),
        ("body:65536", 65_536, true),
        ("body:65537", 65_536, false),
        // Larger than the pre-initialize 1 MiB, inside the negotiated 4 MiB.
        ("body:2097152", 4 << 20, true),
        ("body:4194305", 4 << 20, false),
    ];
    for (mode, negotiated, passes) in cases {
        let o = json!({"limits": {"maxMessageBytes": negotiated}});
        let r = Plugin::start(&spec_with(mode, &o, None, decl()), &cfg(), &Allow);
        let r = r
            .map_err(|e| e.error)
            .and_then(|p| p.tag("main", &docs(1)).map(|_| ()));
        if passes {
            assert!(r.is_ok(), "{mode}: {r:?}");
        } else {
            assert_eq!(code(&r), "plugin-protocol-violation", "{mode}");
        }
    }
}

#[test]
fn h23_documents_over_the_message_limit_go_out_as_two_requests() {
    let o = json!({"limits": {"maxMessageBytes": 65_536}});
    let p = Plugin::start(&spec_with("count", &o, None, decl()), &cfg(), &Allow).unwrap();
    let mut two = docs(2);
    for d in &mut two {
        d.text = "y".repeat(40_000);
    }
    let out = p.tag("main", &two).unwrap();
    let evidence = |i: usize| out[i].outcome.as_ref().unwrap()[0].evidence.clone();
    // The plugin counts the tagger requests it received.
    assert_eq!((evidence(0).as_str(), evidence(1).as_str()), ("1", "2"));
}

#[test]
fn h24_a_second_response_to_a_finished_id_is_ignored() {
    let p = start("duplicate-response");
    assert!(p.tag("main", &docs(1)).is_ok());
    assert!(p.tag("main", &docs(1)).is_ok(), "the plugin lives on");
    assert!(p.failure().is_none());
}

#[test]
fn h25_a_top_level_array_is_a_protocol_violation() {
    let p = start("top-array");
    assert_eq!(code(&p.tag("main", &docs(1))), "plugin-protocol-violation");
}

#[test]
fn h35_integer_fields_given_as_floats_or_past_2_pow_53_are_rejected() {
    let typed = [
        json!({"limits": {"maxInFlight": 1.0}}),
        json!({"limits": {"maxBatchDocuments": 64.0}}),
        json!({"limits": {"maxMessageBytes": 1_048_576.0}}),
    ];
    for o in typed {
        let r = Plugin::start(&bare(spec_with("ok", &o, None, decl())), &cfg(), &Allow);
        assert_eq!(code(&r), "plugin-output-invalid", "{o}");
    }
    let o = json!({"limits": {"maxMessageBytes": 9_007_199_254_740_992u64}});
    let r = Plugin::start(&spec_with("ok", &o, None, decl()), &cfg(), &Allow);
    assert_eq!(code(&r), "plugin-protocol-violation");
}

#[test]
fn h34_request_ids_keep_counting_after_completion() {
    let p = start("ids");
    let id = |p: &Plugin| {
        p.tag("main", &docs(1)).unwrap()[0]
            .outcome
            .as_ref()
            .unwrap()[0]
            .evidence
            .clone()
    };
    // `initialize` took id 1.
    assert_eq!([id(&p), id(&p), id(&p)], ["2", "3", "4"]);
}

#[test]
fn h34_a_cancelled_request_id_is_not_reused() {
    let dir = scratch("h34-cancel");
    let pidfile = dir.join("pids");
    let p = Plugin::start(
        &spec_with("ids-cancel", &json!({}), Some(&pidfile), decl()),
        &cfg(),
        &Allow,
    )
    .unwrap();
    let first = std::thread::scope(|s| {
        let h = s.spawn(|| p.tag("main", &docs(1)));
        wait_received(&pidfile, "tagger/tag");
        p.cancel_pending();
        h.join().unwrap()
    });
    assert_eq!(code(&first), "request-cancelled");
    // `initialize` was 1 and the cancelled request 2.
    let next = p.tag("main", &docs(1));
    assert_eq!(next.unwrap()[0].outcome.as_ref().unwrap()[0].evidence, "3");
}

#[test]
fn standard_output_ending_before_the_exit_does_not_spoil_a_clean_shutdown() {
    // The fixture closes standard output, then exits only after the host has
    // closed standard input, so the reader sees end of stream first.
    let out = start("eof-before-exit").shutdown();
    assert!(out.clean(), "{out:?}");
}

/// plugin-protocol.md section 3: after `shutdown` and `exit` a plugin exits with status 0.
#[test]
fn a_plugin_that_acknowledges_shutdown_and_then_exits_3_has_not_shut_down_cleanly() {
    let out = start("exit-3").shutdown();
    assert!(out.acknowledged && out.left, "{out:?}");
    assert_eq!(out.status.and_then(|s| s.code()), Some(3), "{out:?}");
    assert!(!out.clean(), "{out:?}");
}

#[test]
fn nightly_a_plugin_killed_at_shutdown_reports_the_kill_as_its_exit_status() {
    use std::os::unix::process::ExitStatusExt;
    // The plugin reads no input, so `shutdown` gets no answer and the exit timer kills it.
    let p = Plugin::start(&spec("no-read"), &tight(), &Allow).unwrap();
    let out = p.shutdown();
    assert!(!out.left, "{out:?}");
    assert_eq!(out.status.and_then(|s| s.signal()), Some(9), "{out:?}");
}

#[test]
fn a_plugin_that_refuses_shutdown_has_not_shut_down_cleanly_even_if_it_exits_0() {
    let out = start("refuse-shutdown").shutdown();
    assert!(!out.acknowledged, "{out:?}");
    assert!(out.left, "{out:?}");
    assert_eq!(out.status.and_then(|s| s.code()), Some(0), "{out:?}");
    assert!(!out.clean(), "{out:?}");
}

#[test]
fn a_plugin_that_ended_before_shutdown_has_not_shut_down_cleanly_even_with_status_0() {
    // The leader exits 0 after `initialized`; its child keeps standard output open.
    let p = start("orphan-init");
    let end = Instant::now() + NO_HANG;
    while p.failure().is_none() {
        assert!(Instant::now() < end, "the exit was never reported");
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = p.shutdown();
    assert!(!out.acknowledged, "{out:?}");
    assert!(out.left, "{out:?}");
    assert_eq!(out.status.and_then(|s| s.code()), Some(0), "{out:?}");
    assert!(!out.clean(), "{out:?}");
}

/// A start that fails after the spawn still reports what its teardown left:
/// a child outside the group dies on Linux and is reported elsewhere. The
/// test reads liveness by process id and ends a survivor only through its
/// marker owner, so it never signals a saved id, and signals nothing once the
/// child is gone.
#[test]
fn a_failed_start_reports_what_its_teardown_left() {
    let tmp = tempfile::Builder::new()
        .prefix("slopvac-plugins-start-stray-")
        .tempdir()
        .unwrap();
    let pidfile = tmp.path().join("pids");
    let marker = Marker::new("start-stray");
    let _owner = marker.owner();
    // The host refuses a reply with `maxInFlight` 0.
    let o = json!({"limits": {"maxInFlight": 0}});
    let mut s = spec_with("stray-init", &o, Some(&pidfile), decl());
    marker.mark(&mut s);
    let err = Plugin::start(&s, &cfg(), &Allow).unwrap_err();
    let stray = pids_n(&pidfile, 1);
    // The probe fails the test when it cannot read the process table, so an
    // unreadable answer never passes for a dead child.
    let gone = if cfg!(target_os = "linux") {
        wait_gone(&stray)
    } else {
        !alive(stray[0])
    };
    let ended = marker.end_all(NO_HANG);
    // A survivor that the owner could not see is still found here.
    let cleaned = gone || wait_gone(&stray);
    assert_eq!(err.error.slopvac_code(), "plugin-output-invalid", "{err:?}");
    let ended = ended.expect("the owner could not end the marked processes");
    assert!(ended.is_empty(), "the owner could not end {ended:?}");
    assert!(cleaned, "the child {stray:?} outlived the owner's cleanup");
    if cfg!(target_os = "linux") {
        assert!(gone, "the child {stray:?} survived");
        assert!(err.teardown.is_complete(), "{err:?}");
    } else {
        assert!(!gone, "the host signalled the child {stray:?}");
        assert_eq!(err.teardown.escaped, [stray[0].unsigned_abs()], "{err:?}");
    }
}

#[test]
fn h1_a_frame_sent_with_the_initialize_reply_meets_the_negotiated_limit() {
    // One write holds the reply and an unsolicited notification of `size`
    // bytes. (negotiated maxMessageBytes, size, passes)
    let cases: [(u64, usize, bool); 2] = [
        // Over the pre-initialize 1 MiB, inside the negotiated 4 MiB.
        (4 << 20, 2 << 20, true),
        // Inside the pre-initialize 1 MiB, over the negotiated 64 KiB.
        (65_536, 100_000, false),
    ];
    for (negotiated, size, passes) in cases {
        let o = json!({"limits": {"maxMessageBytes": negotiated}});
        let mode = format!("init-then:{size}");
        let r = Plugin::start(&spec_with(&mode, &o, None, decl()), &cfg(), &Allow);
        let r = r
            .map_err(|e| e.error)
            .and_then(|p| p.tag("main", &docs(1)).map(|_| ()));
        if passes {
            assert!(r.is_ok(), "{mode}: {r:?}");
        } else {
            assert_eq!(code(&r), "plugin-protocol-violation", "{mode}");
        }
    }
}

/// Start the fixture offering every hook kind, logging what it receives.
fn typed(name: &str) -> (ScratchDir, Plugin, PathBuf) {
    let dir = scratch(name);
    let pidfile = dir.join("pids");
    let p = Plugin::start(
        &bare(spec_with("ok", &offer_all(), Some(&pidfile), decl_all())),
        &cfg(),
        &Allow,
    )
    .unwrap();
    (dir, p, pidfile)
}

/// The params of the one request with `method` the fixture received.
fn sent_params(pidfile: &std::path::Path, method: &str) -> Value {
    let got: Vec<Value> = received(pidfile)
        .into_iter()
        .filter(|m| m["method"] == method)
        .collect();
    assert_eq!(got.len(), 1, "{method}: {got:?}");
    got[0]["params"].clone()
}

fn finding(start: u64, end: u64) -> Finding {
    Finding {
        rule: "core:x".into(),
        severity: "warning".into(),
        span: Span { start, end },
        message: "m".into(),
    }
}

#[test]
fn extract_returns_the_segments_of_each_document() {
    let (_dir, p, pidfile) = typed("extract");
    let out = p.extract("main", &docs(1)).unwrap();
    let sent = sent_params(&pidfile, "extractor/extract");
    let want = Segment {
        span: Span { start: 0, end: 4 },
        context: "prose".into(),
        text: Some("TEXT".into()),
    };
    assert_eq!(out[0].outcome.as_ref().unwrap(), &vec![want]);
    assert_eq!(
        sent,
        json!({"extractor": "main", "documents": [{"id": "d0", "text": "text 0"}]})
    );
}

#[test]
fn score_returns_a_score_per_document_and_none_where_the_scorer_skips() {
    let (_dir, p, pidfile) = typed("score");
    let mut d = docs(2);
    d[0].text = "abcdef".into();
    let input = vec![
        FindingsDocument {
            document: d[0].clone(),
            findings: vec![finding(0, 2), finding(3, 4)],
        },
        FindingsDocument {
            document: d[1].clone(),
            findings: vec![],
        },
    ];
    let out = p.score("main", &input).unwrap();
    let sent = sent_params(&pidfile, "scorer/score");
    // 1.5 per finding.
    assert_eq!(out[0].outcome, Ok(Some(3.0)));
    assert_eq!(out[1].outcome, Ok(None));
    let f = |s: u64, e: u64| json!({"rule": "core:x", "severity": "warning", "span": {"start": s, "end": e}, "message": "m"});
    assert_eq!(
        sent,
        json!({"scorer": "main", "documents": [
            {"id": "d0", "text": "abcdef", "findings": [f(0, 2), f(3, 4)]},
            {"id": "d1", "text": "text 1", "findings": []},
        ]})
    );
}

/// The code of a failed outcome.
fn invalid<T>(r: &Result<T, PluginError>) -> Option<&'static str> {
    r.as_ref().err().map(PluginError::slopvac_code)
}

/// A bare `1e999` fails only the entry that holds it, where a number or a string belongs, and
/// the same digits inside a string are text (plugin-protocol.md section 2.2).
#[test]
fn an_out_of_range_number_fails_only_its_entry_and_its_digits_in_a_string_are_text() {
    let (_dir, p, _pidfile) = typed("overflow");
    let mut d = docs(2);
    d[0].text = "overflow".into();
    let input: Vec<FindingsDocument> = d
        .iter()
        .map(|doc| FindingsDocument {
            document: doc.clone(),
            findings: vec![finding(0, 1)],
        })
        .collect();
    let scored = p.score("main", &input).unwrap();
    assert_eq!(invalid(&scored[0].outcome), Some("plugin-output-invalid"));
    assert_eq!(
        scored[0].outcome.as_ref().unwrap_err().pointer(),
        Some("/results/0/score")
    );
    assert_eq!(scored[1].outcome, Ok(Some(1.5)));

    // An out-of-range number in an ignored field does not take the place of the real fault:
    // the score that is not a number keeps the ordinary typed refusal.
    let mut d = docs(1);
    d[0].text = "mixed".into();
    let input = [FindingsDocument {
        document: d[0].clone(),
        findings: vec![finding(0, 1)],
    }];
    let scored = p.score("main", &input).unwrap();
    assert_eq!(invalid(&scored[0].outcome), Some("plugin-output-invalid"));
    assert_eq!(
        scored[0].outcome.as_ref().unwrap_err().pointer(),
        Some("/results/0/score")
    );

    let mut d = docs(3);
    d[0].text = "overflow-string rest".into();
    d[1].text = "overflow-number rest".into();
    let extracted = p.extract("main", &d).unwrap();
    let text = |i: usize| extracted[i].outcome.as_ref().unwrap()[0].text.clone();
    assert_eq!(text(0).as_deref(), Some("1e999"));
    assert_eq!(
        invalid(&extracted[1].outcome),
        Some("plugin-output-invalid")
    );
    assert_eq!(
        extracted[1].outcome.as_ref().unwrap_err().pointer(),
        Some("/results/1/segments/0/text")
    );
    assert_eq!(text(2).as_deref(), Some("TEXT"));

    // Extension data is ignored at every depth: an ordinary object keyed like the old in-band
    // marker, and a bare 1e999 inside an extension field (plugin-protocol.md section 2.2).
    let mut d = docs(2);
    d[0].text = "marker-literal rest".into();
    d[1].text = "overflow-extension rest".into();
    let extracted = p.extract("main", &d).unwrap();
    assert_eq!(
        extracted[0].outcome.as_ref().unwrap()[0].text.as_deref(),
        Some("MARKER-LITERAL")
    );
    assert_eq!(
        extracted[1].outcome.as_ref().unwrap()[0].text.as_deref(),
        Some("OVERFLOW-EXTENSION")
    );
}

/// An `initialize` result starts the plugin when an extension holds the marker-shaped object or
/// a bare 1e999, and fails when a typed limit holds 1e999.
#[test]
fn initialize_ignores_an_out_of_range_number_in_an_extension_but_not_in_a_limit() {
    let start = |extra: Value| {
        let mut overrides = offer_all();
        overrides
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        Plugin::start(
            &bare(spec_with("ok", &overrides, None, decl_all())),
            &cfg(),
            &Allow,
        )
    };
    start(json!({
        "x-meta": {"slopvac-number-out-of-range": "1e999"},
        "x-big": ["@@1e999@@"],
    }))
    .unwrap();
    let err = start(json!({"limits": {
        "maxMessageBytes": 1_048_576,
        "maxBatchDocuments": 64,
        "maxInFlight": "@@1e999@@",
    }}))
    .unwrap_err();
    assert_eq!(err.error.slopvac_code(), "plugin-output-invalid");
    assert_eq!(err.error.pointer(), Some("/limits/maxInFlight"));
}

#[test]
fn render_returns_the_reporter_output() {
    let (_dir, p, pidfile) = typed("render");
    let report = json!({"schema_version": 3});
    let options = json!({"width": 80});
    let out = p.render("main", &report, &options).unwrap();
    let sent = sent_params(&pidfile, "reporter/render");
    assert_eq!(
        out,
        Rendered {
            output: "3:80".into(),
            media_type: "text/plain".into(),
        }
    );
    assert_eq!(
        sent,
        json!({"reporter": "main", "report": {"schema_version": 3}, "options": {"width": 80}})
    );
}

#[test]
fn complete_returns_an_answer_or_an_error_per_item() {
    let (_dir, p, pidfile) = typed("complete");
    let items = [
        CompleteItem {
            id: "i1".into(),
            text: "abc".into(),
            instruction: None,
        },
        CompleteItem {
            id: "i2".into(),
            text: "x".into(),
            instruction: Some("fail".into()),
        },
    ];
    let out = p
        .complete(
            "main",
            &CompleteRequest::new(ProviderTask::Rewrite, Some("m1".into()), items.to_vec()),
        )
        .unwrap();
    let sent = sent_params(&pidfile, "provider/complete");
    assert_eq!(
        out[0],
        Ok(Completion {
            item: "i1".into(),
            text: "cba".into(),
            model: "m1-echo".into(),
        })
    );
    assert_eq!(out[1].as_ref().unwrap_err().code_name(), "offline");
    assert_eq!(
        sent,
        json!({"provider": "main", "task": "rewrite", "model": "m1", "items": [
            {"id": "i1", "text": "abc"},
            {"id": "i2", "text": "x", "instruction": "fail"},
        ]})
    );
}

#[test]
fn recipe_returns_the_planned_files() {
    let (_dir, p, pidfile) = typed("recipe");
    let out = p
        .recipe("main", "claude", &json!({"marker": "hi"}))
        .unwrap();
    let sent = sent_params(&pidfile, "recipe/plan");
    assert_eq!(
        out,
        vec![
            RecipeFile {
                path: "claude/AGENTS.md".into(),
                action: RecipeAction::Write,
                content: Some("hi".into()),
            },
            RecipeFile {
                path: "old.md".into(),
                action: RecipeAction::Remove,
                content: None,
            },
        ]
    );
    assert_eq!(
        sent,
        json!({"recipe": "main", "harness": "claude", "options": {"marker": "hi"}})
    );
}

/// A config whose plugins share one budget with the given aggregate caps.
fn budgeted(caps: BudgetCaps) -> HostConfig {
    let mut c = cfg();
    c.caps.unsolicited_messages = 100_000;
    c.budget = RunBudget::shared(caps);
    c
}

/// Poll until one of `plugins` has failed; its error code.
fn first_failure_code(plugins: &[&Plugin]) -> String {
    let t = Instant::now();
    while t.elapsed() < NO_HANG {
        if let Some(e) = plugins.iter().find_map(|p| p.failure()) {
            return e.slopvac_code().to_owned();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("no plugin failed within {NO_HANG:?}");
}

fn refused_start_code(c: &HostConfig) -> String {
    code(&Plugin::start(&spec("ok"), c, &Allow))
}

/// Each flood plugin sends 1,500 unsolicited messages, under the per-plugin cap of
/// the test config. Two are 3,000 in all, over the aggregate cap of 2,000.
#[test]
fn tm2b_unsolicited_messages_add_up_across_plugins() {
    let c = budgeted(BudgetCaps {
        unsolicited_messages: 2000,
        ..BudgetCaps::default()
    });
    let first = Plugin::start(&spec("flood"), &c, &Allow).unwrap();
    assert!(
        first.tag("main", &docs(1)).is_ok(),
        "1,500 are within 2,000"
    );
    let second = Plugin::start(&spec("flood"), &c, &Allow).unwrap();
    assert_eq!(
        code(&second.tag("main", &docs(1))),
        "plugin-protocol-violation"
    );
    assert_eq!(refused_start_code(&c), "plugin-protocol-violation");
}

/// Each header-padding plugin reads about 290 KB, under the per-plugin default.
#[test]
fn tm2b_standard_output_bytes_add_up_across_plugins() {
    let c = budgeted(BudgetCaps {
        stdout_bytes: 400 << 10,
        ..BudgetCaps::default()
    });
    let first = Plugin::start(&spec("header-padding"), &c, &Allow).unwrap();
    assert!(
        first.tag("main", &docs(1)).is_ok(),
        "290 KB is within 400 KB"
    );
    let second = Plugin::start(&spec("header-padding"), &c, &Allow).unwrap();
    assert_eq!(
        code(&second.tag("main", &docs(1))),
        "plugin-protocol-violation"
    );
    assert_eq!(refused_start_code(&c), "plugin-protocol-violation");
}

/// Each stderr-flood plugin writes 10 MiB, under the per-plugin default. Two
/// are 20 MiB, over the aggregate cap of 15 MiB, so one of them dies.
#[test]
fn tm2b_standard_error_bytes_add_up_across_plugins() {
    let c = budgeted(BudgetCaps {
        stderr_bytes: 15 << 20,
        ..BudgetCaps::default()
    });
    let a = Plugin::start(&spec("stderr-flood"), &c, &Allow).unwrap();
    let b = Plugin::start(&spec("stderr-flood"), &c, &Allow).unwrap();
    assert_eq!(first_failure_code(&[&a, &b]), "plugin-protocol-violation");
    assert_eq!(refused_start_code(&c), "plugin-protocol-violation");
}

#[test]
fn separate_budgets_do_not_share_counts() {
    let caps = BudgetCaps {
        unsolicited_messages: 2000,
        ..BudgetCaps::default()
    };
    for _ in 0..2 {
        let c = budgeted(caps);
        let p = Plugin::start(&spec("flood"), &c, &Allow).unwrap();
        assert!(p.tag("main", &docs(1)).is_ok());
    }
}

/// A breach of the whole-run budget by any plugin of the run ends a plugin that is already live:
/// its next request is refused before it is queued, and it stays failed. The wait hook counts
/// each request frame the host queued.
#[test]
fn a_live_plugin_gets_no_request_after_the_run_budget_breaks() {
    let queued = Arc::new(AtomicU64::new(0));
    let mut c = budgeted(BudgetCaps {
        stdout_bytes: 1 << 20,
        ..BudgetCaps::default()
    });
    let seen = Arc::clone(&queued);
    c.wait_hook = Some(ReadHook::new(move |_| {
        seen.fetch_add(1, AtomicOrdering::SeqCst);
    }));
    let live = Plugin::start(&spec("flood"), &c, &Allow).unwrap();
    assert!(live.tag("main", &docs(1)).is_ok(), "within the budget");
    let before = queued.load(AtomicOrdering::SeqCst);

    // Another plugin of the run reads past the cap.
    assert!(c.budget.charge_stdout(2 << 20).is_err());

    assert_eq!(
        code(&live.tag("main", &docs(1))),
        "plugin-protocol-violation"
    );
    assert_eq!(
        queued.load(AtomicOrdering::SeqCst),
        before,
        "no frame queued"
    );
    assert_eq!(
        live.failure().map(|e| e.slopvac_code()),
        Some("plugin-protocol-violation")
    );
}

/// A breach of the whole-run budget by another plugin while this plugin's writer holds a frame
/// it took from the queue, before its first write: the writer writes no byte of it and ends the
/// plugin. The frame was queued before the breach, so only the writer's admission stops it.
#[test]
fn a_frame_held_before_its_first_write_sends_no_byte_after_a_breach() {
    let mut c = budgeted(BudgetCaps {
        stdout_bytes: 1 << 20,
        ..BudgetCaps::default()
    });
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let written = Arc::new(AtomicU64::new(0));
    let (held_tx, held_rx) = crossbeam_channel::bounded::<()>(0);
    let (release_tx, release_rx) = crossbeam_channel::bounded::<()>(0);
    let hold = Arc::clone(&armed);
    let counted = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let start = Arc::clone(&counted);
    // The writer is one thread: it takes a frame only after the last write of the one before,
    // so arming the count as it takes the held frame counts that frame's writes alone.
    c.write_hook = Some(ReadHook::new(move |_| {
        if hold.swap(false, AtomicOrdering::SeqCst) {
            start.store(true, AtomicOrdering::SeqCst);
            held_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }
    }));
    let count = Arc::clone(&written);
    let after = Arc::clone(&counted);
    c.written_hook = Some(ReadHook::new(move |n| {
        if after.load(AtomicOrdering::SeqCst) {
            count.fetch_add(n, AtomicOrdering::SeqCst);
        }
    }));
    let live = Arc::new(Plugin::start(&spec("ok"), &c, &Allow).unwrap());
    assert!(live.tag("main", &docs(1)).is_ok(), "within the budget");
    armed.store(true, AtomicOrdering::SeqCst);

    let caller = {
        let live = Arc::clone(&live);
        std::thread::spawn(move || code(&live.tag("main", &docs(1))))
    };
    held_rx.recv().unwrap();
    // Another plugin of the run reads past the cap while the frame is held.
    assert!(c.budget.charge_stdout(2 << 20).is_err());
    release_tx.send(()).unwrap();

    assert_eq!(caller.join().unwrap(), "plugin-protocol-violation");
    assert_eq!(written.load(AtomicOrdering::SeqCst), 0, "no byte written");
    assert_eq!(
        live.failure().map(|e| e.slopvac_code()),
        Some("plugin-protocol-violation")
    );
}

/// The rule for a frame that has started: a breach of the whole-run budget while the writer
/// waits for room in a full pipe stops the frame there. The rest is never written, and the
/// plugin is ended at once rather than at the request's deadline, so it never holds the whole
/// request. The plugin reads nothing, so the 4 MiB frame cannot finish.
#[test]
fn a_started_frame_stops_at_a_breach_and_the_rest_is_never_written() {
    let mut c = budgeted(BudgetCaps {
        stdout_bytes: 1 << 20,
        ..BudgetCaps::default()
    });
    // The writer reports the size of the frame it takes, then each write of it; only the
    // writes of the big frame count.
    let (frame, written) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let (started_tx, started_rx) = crossbeam_channel::bounded::<()>(1);
    let taken = Arc::clone(&frame);
    c.write_hook = Some(ReadHook::new(move |size| {
        taken.store(size, AtomicOrdering::SeqCst);
    }));
    let (size, count) = (Arc::clone(&frame), Arc::clone(&written));
    c.written_hook = Some(ReadHook::new(move |n| {
        if size.load(AtomicOrdering::SeqCst) > 4 << 20 {
            count.fetch_add(n, AtomicOrdering::SeqCst);
            let _ = started_tx.try_send(());
        }
    }));
    let o = json!({"limits": {"maxMessageBytes": 8 << 20}});
    let live =
        Arc::new(Plugin::start(&spec_with("no-read", &o, None, decl()), &c, &Allow).unwrap());
    let mut big = docs(1);
    big[0].text = "x".repeat(4 << 20);

    let caller = {
        let live = Arc::clone(&live);
        std::thread::spawn(move || code(&live.tag("main", &big)))
    };
    started_rx.recv().unwrap();
    assert!(c.budget.charge_stdout(2 << 20).is_err());

    assert_eq!(caller.join().unwrap(), "plugin-protocol-violation");
    let sent = written.load(AtomicOrdering::SeqCst);
    assert!(
        sent > 0 && sent < frame.load(AtomicOrdering::SeqCst),
        "the frame stopped part way: {sent} bytes"
    );
    assert_eq!(
        live.failure().map(|e| e.slopvac_code()),
        Some("plugin-protocol-violation")
    );
}

/// Four plugins send 1,001 unsolicited messages each. The per-plugin cap of
/// 1,000 rejects each 1,001st, and that message still counts: 4 x 1,001 is
/// 4,004, over the aggregate cap of 4,000.
#[test]
fn tm2b_messages_past_the_plugin_cap_still_count_toward_the_run() {
    let mut c = budgeted(BudgetCaps::default());
    c.caps.unsolicited_messages = 1000;
    for _ in 0..4 {
        let p = Plugin::start(&spec("flood:1001"), &c, &Allow).unwrap();
        assert_eq!(code(&p.tag("main", &docs(1))), "plugin-protocol-violation");
    }
    assert_eq!(refused_start_code(&c), "plugin-protocol-violation");
}

/// A body that never completes is read from the pipe, so it counts: 600,000
/// bytes of a 1,000,000-byte body against an aggregate cap of 300,000.
#[test]
fn tm2b_an_incomplete_frame_counts_toward_the_run() {
    let c = budgeted(BudgetCaps {
        stdout_bytes: 300_000,
        ..BudgetCaps::default()
    });
    let p = Plugin::start(&spec("partial-big"), &c, &Allow).unwrap();
    let r = p.tag("main", &docs(1));
    assert_eq!(code(&r), "plugin-protocol-violation");
    assert!(
        r.unwrap_err().to_string().contains("whole-run budget"),
        "the run budget made the kill"
    );
}

/// A gate that holds the start between its checks and the spawn.
struct BlockingGate {
    entered: crossbeam_channel::Sender<()>,
    release: crossbeam_channel::Receiver<()>,
}

impl SpawnGate for BlockingGate {
    fn check(&self, spec: &PluginSpec) -> Result<Launch, PluginError> {
        self.entered.send(()).unwrap();
        self.release.recv().unwrap();
        Ok(Launch::as_named(spec))
    }
}

/// A start that passed the early budget check and waits in its gate must not
/// spawn once another plugin has tripped the budget.
#[test]
fn tm2b_a_start_blocked_in_its_gate_does_not_spawn_after_a_breach() {
    let c = budgeted(BudgetCaps {
        unsolicited_messages: 10,
        ..BudgetCaps::default()
    });
    let (entered_tx, entered) = crossbeam_channel::bounded(1);
    let (release_tx, release) = crossbeam_channel::bounded(1);
    let gate = BlockingGate {
        entered: entered_tx,
        release,
    };
    let pidfile = std::env::temp_dir().join(format!("slopvac-gate-{}", std::process::id()));
    let _ = std::fs::remove_file(&pidfile);
    let blocked_spec = spec_with("hang", &json!({}), Some(&pidfile), decl());
    std::thread::scope(|s| {
        let blocked = s.spawn(|| Plugin::start(&blocked_spec, &c, &gate));
        entered
            .recv_timeout(NO_HANG)
            .expect("the start reached its gate");
        let flooder = Plugin::start(&spec("flood"), &c, &Allow).unwrap();
        assert_eq!(
            code(&flooder.tag("main", &docs(1))),
            "plugin-protocol-violation"
        );
        release_tx.send(()).unwrap();
        let r = blocked.join().unwrap();
        assert_eq!(code(&r), "plugin-protocol-violation");
    });
    assert!(!pidfile.exists(), "the blocked plugin was spawned");
}

/// The lookup of a `#!` interpreter holds no lock of the run budget: while one start waits on
/// a lookup that does not answer, another plugin still breaches the budget, and the waiting
/// start ends with `plugin-timeout` at its `initialize` timeout and never spawns.
#[test]
fn heavy_a_start_blocked_in_its_interpreter_lookup_times_out_and_leaves_the_budget_free() {
    let flooding = budgeted(BudgetCaps {
        unsolicited_messages: 10,
        ..BudgetCaps::default()
    });
    let (entered_tx, entered) = crossbeam_channel::bounded(1);
    let (release_tx, release) = crossbeam_channel::bounded::<()>(1);
    let mut blocking = flooding.clone();
    blocking.timeouts.initialize = Duration::from_secs(5);
    blocking.interpreter_lookup_hook = Some(DrainHook::new(move || {
        let _ = entered_tx.send(());
        let _ = release.recv();
    }));
    let pidfile = std::env::temp_dir().join(format!("slopvac-lookup-{}", std::process::id()));
    let _ = std::fs::remove_file(&pidfile);
    let blocked_spec = spec_with("hang", &json!({}), Some(&pidfile), decl());
    std::thread::scope(|s| {
        let blocked = s.spawn(|| Plugin::start(&blocked_spec, &blocking, &Allow));
        entered
            .recv_timeout(NO_HANG)
            .expect("the start reached its lookup");
        let flooder = Plugin::start(&spec("flood"), &flooding, &Allow).unwrap();
        assert_eq!(
            code(&flooder.tag("main", &docs(1))),
            "plugin-protocol-violation"
        );
        assert!(
            flooding.budget.breach().is_some(),
            "the breach is published"
        );
        assert!(
            !blocked.is_finished(),
            "the breach came only after the blocked start gave up"
        );
        let r = blocked.join().unwrap();
        assert_eq!(code(&r), "plugin-timeout");
        release_tx.send(()).unwrap();
    });
    assert!(!pidfile.exists(), "the blocked plugin was spawned");
}

/// The plugin acknowledges shutdown, writes 2 MiB to standard error and exits
/// 0. The aggregate cap is one byte short of that, so the crossing byte is in
/// the last 64 KiB, which sits in the pipe when the plugin leaves.
#[test]
fn tm2b_output_after_the_shutdown_acknowledgement_makes_it_unclean() {
    let c = budgeted(BudgetCaps {
        stderr_bytes: (2 << 20) - 1,
        ..BudgetCaps::default()
    });
    let p = Plugin::start(&spec("stderr-after-exit"), &c, &Allow).unwrap();
    let out = p.shutdown();
    assert!(out.acknowledged, "{out:?}");
    assert!(out.violation.is_some(), "{out:?}");
    assert!(!out.clean(), "{out:?}");
}
/// A hook that holds the stderr reader at its final read of 2 MiB until
/// `release` fires, or for `NO_HANG`.
fn hold_final_stderr_read(release: crossbeam_channel::Receiver<()>) -> ReadHook {
    ReadHook::new(move |total| {
        if total >= 2 << 20 {
            let _ = release.recv_timeout(NO_HANG);
        }
    })
}

/// The plugin writes 2 MiB to standard error and leaves with status 0, while
/// the host has read the last chunk but not charged it. The final charge
/// crosses the cap after the leader is reaped and before the drain ends.
#[test]
fn tm2b_a_cap_crossing_charge_that_lands_during_the_drain_is_reported() {
    let (release_tx, release) = crossbeam_channel::bounded(1);
    let mut c = budgeted(BudgetCaps {
        stderr_bytes: (2 << 20) - 1,
        ..BudgetCaps::default()
    });
    c.stderr_read_hook = Some(hold_final_stderr_read(release));
    // The shutdown has reaped the leader and is entering the drain: release
    // the held read, and start the drain wait only once the run budget shows
    // the crossing charge.
    let budget = Arc::clone(&c.budget);
    c.drain_hook = Some(DrainHook::new(move || {
        release_tx.send(()).unwrap();
        let end = Instant::now() + NO_HANG;
        while budget.breach().is_none() && Instant::now() < end {
            std::thread::yield_now();
        }
    }));
    let p = Plugin::start(&spec("stderr-after-exit"), &c, &Allow).unwrap();
    let out = p.shutdown();
    assert!(
        out.acknowledged && out.left,
        "the exit was voluntary: {out:?}"
    );
    assert!(out.status.is_some_and(|s| s.success()), "{out:?}");
    assert!(out.violation.is_some(), "{out:?}");
    assert!(!out.clean(), "{out:?}");
}

/// The reader stays paused past the drain wait, as if a descendant held the
/// pipe open: the accounting is unfinished, so the shutdown is not clean.
#[test]
fn tm2b_a_reader_that_outlasts_the_drain_wait_makes_the_shutdown_unclean() {
    let (release_tx, release) = crossbeam_channel::bounded(1);
    let mut c = budgeted(BudgetCaps::default());
    c.stderr_read_hook = Some(hold_final_stderr_read(release));
    let p = Plugin::start(&spec("stderr-after-exit"), &c, &Allow).unwrap();
    let out = p.shutdown();
    release_tx.send(()).unwrap();
    assert!(out.acknowledged && out.left, "{out:?}");
    assert!(out.violation.is_none(), "{out:?}");
    assert!(out.accounting_incomplete, "{out:?}");
    assert!(!out.clean(), "{out:?}");
}

/// The plugin ends after `shutdown` began and before the host registers its `shutdown`
/// request. The ordering is fixed: the request waits until both the end of the output and the
/// exit of the process have failed the waiting requests. The request still sees the end, so the
/// shutdown reports an exit, not a timeout.
#[test]
fn an_end_before_the_shutdown_request_registers_is_reported_as_an_exit() {
    use std::sync::atomic::{AtomicI32, Ordering};

    let dir = scratch("end-before-shutdown");
    let pidfile = dir.join("pids");
    let (released_tx, released) = crossbeam_channel::bounded::<()>(2);
    let group = Arc::new(AtomicI32::new(0));
    let mut c = cfg();
    c.release_hook = Some(DrainHook::new(move || {
        let _ = released_tx.try_send(());
    }));
    let target = Arc::clone(&group);
    c.shutdown_request_hook = Some(DrainHook::new(move || {
        let id = target.load(Ordering::SeqCst);
        let _ = std::process::Command::new("kill")
            .args(["-9", "--", &format!("-{id}")])
            .status_fenced();
        for end in ["the end of the output", "the exit of the process"] {
            assert!(
                released.recv_timeout(NO_HANG).is_ok(),
                "{end} never failed the waiting requests"
            );
        }
    }));
    let p = Plugin::start(
        &spec_with("ok", &json!({}), Some(&pidfile), decl()),
        &c,
        &Allow,
    )
    .unwrap();
    // The fixture writes its process group before it answers `initialize`.
    let leader = std::fs::read_to_string(pidfile.with_extension("leader")).unwrap();
    group.store(leader.trim().parse().unwrap(), Ordering::SeqCst);

    let down = p.shutdown();

    assert_eq!(
        down.refused.as_ref().map(PluginError::slopvac_code),
        Some("plugin-exited"),
        "{down:?}"
    );
}

/// `common::scratch` removes its directory when the guard drops.
#[test]
fn the_scratch_directory_is_removed_on_drop() {
    let dir = scratch("drop-removes");
    let root = dir.to_path_buf();
    std::fs::write(root.join("f"), b"x").unwrap();
    assert!(root.is_dir());

    drop(dir);

    assert!(!root.exists(), "{} was left behind", root.display());
}

/// Conformance tests V3 and V4 (policies.md section 4): a plugin message with an unknown field is
/// ignored, and the handshake follows section 3.4.
mod conformance {
    use super::*;

    /// Conformance: V4
    #[test]
    fn h5_version_outside_the_host_range_is_not_loaded() {
        // The plugin refuses with its own range in `data.supported`: both ranges print.
        let r = Plugin::start(&bare(spec("version-unsupported")), &cfg(), &Allow);
        assert_eq!(code(&r), "protocol-version-unsupported");
        let shown = r.unwrap_err().error.to_string();
        assert!(shown.contains("host speaks 1..=1"), "{shown}");
        assert!(shown.contains("plugin speaks [5,6]"), "{shown}");
        // A reply with a version outside the host range prints the range and that version.
        let r = Plugin::start(
            &bare(spec_with(
                "ok",
                &json!({"protocolVersion": 2}),
                None,
                decl(),
            )),
            &cfg(),
            &Allow,
        );
        assert_eq!(code(&r), "protocol-version-unsupported");
        let shown = r.unwrap_err().error.to_string();
        assert!(shown.contains("host speaks 1..=1"), "{shown}");
        assert!(shown.contains("plugin speaks 2"), "{shown}");
    }

    /// Conformance: V4
    ///
    /// A reply version past `u32::MAX` is still a whole number of 1 or more
    /// (`ProtocolVersion` has no upper bound), so it is a version the host does not speak, not
    /// an invalid reply.
    #[rstest::rstest]
    #[case::past_u32(4_294_967_296_u64)]
    #[case::largest_wire_integer(9_007_199_254_740_991_u64)]
    fn h5_reply_version_past_u32_is_unsupported_not_invalid(#[case] version: u64) {
        let r = Plugin::start(
            &bare(spec_with(
                "ok",
                &json!({"protocolVersion": version}),
                None,
                decl(),
            )),
            &cfg(),
            &Allow,
        );
        assert_eq!(code(&r), "protocol-version-unsupported");
        assert_eq!(
            r.unwrap_err().error,
            PluginError::ProtocolVersionUnsupported {
                host: "1..=1".into(),
                plugin: version.to_string(),
            }
        );
    }

    /// Conformance: V4
    #[test]
    fn h6_required_feature_the_host_lacks_stops_the_load_before_spawn() {
        let mut d = decl();
        d.features.required = vec!["telepathy".into()];
        let mut s = spec_with("ok", &json!({}), None, d);
        s.program = PathBuf::from("/nonexistent/never-spawned");
        let err = Plugin::start(&s, &cfg(), &Allow).unwrap_err().error;
        assert_eq!(err, PluginError::RequiredFeatureMissing("telepathy".into()));
    }

    /// Conformance: V4
    #[test]
    fn h6_unknown_private_optional_feature_loads() {
        let mut d = decl();
        d.features.optional = vec!["x-private".into()];
        let o = json!({"capabilities": {"features": {"optional": ["x-private"]}}});
        assert!(Plugin::start(&spec_with("ok", &o, None, d), &cfg(), &Allow).is_ok());
    }

    /// Conformance: V4
    #[test]
    fn h7_unknown_hook_kinds_are_ignored_and_known_ones_work() {
        let o = json!({"capabilities": {"hooks": [
            {"kind": "tagger", "id": "main"}, {"kind": "telepath", "id": "x"}]}});
        let p = Plugin::start(&spec_with("ok", &o, None, decl()), &cfg(), &Allow).unwrap();
        assert_eq!(p.negotiated().hooks.len(), 1);
        assert!(p.tag("main", &docs(1)).is_ok());
    }

    /// Conformance: V3
    #[test]
    fn an_unknown_field_in_a_plugin_message_is_ignored() {
        let o = json!({
            "mystery": {"nested": true},
            "capabilities": {"hooks": [{"kind": "tagger", "id": "main", "mystery": 1}]}
        });
        let p = Plugin::start(&spec_with("ok", &o, None, decl()), &cfg(), &Allow).unwrap();
        assert_eq!(p.negotiated().hooks.len(), 1);
        assert!(p.tag("main", &docs(1)).is_ok());
    }
}

/// A message that the strict reader refuses fails the plugin, and the error that a caller
/// gets from the running host names the container that holds the duplicate.
#[test]
fn a_strict_refusal_from_a_running_host_names_its_place() {
    let p = start_bare("dup-key");
    let err = p.tag("main", &docs(1)).unwrap_err();
    assert_eq!(
        code(&Err::<(), _>(err.clone())),
        "plugin-protocol-violation"
    );
    assert_eq!(err.pointer(), Some("/result"), "{err:?}");
}

/// An envelope refusal reaches the caller with the place the envelope check found.
#[test]
fn an_envelope_refusal_from_a_running_host_names_its_place() {
    let p = start_bare("bad-envelope");
    let err = p.tag("main", &docs(1)).unwrap_err();
    assert_eq!(
        code(&Err::<(), _>(err.clone())),
        "plugin-protocol-violation"
    );
    assert_eq!(err.pointer(), Some("/jsonrpc"), "{err:?}");
}

/// An error reply has no result, so a refusal of its error object is relative to the message,
/// not to a result: the pointer starts at `/error`.
#[test]
fn a_broken_error_object_from_a_running_host_is_named_relative_to_the_message() {
    let p = start_bare("bad-error-object");
    let err = p.tag("main", &docs(1)).unwrap_err();
    assert_eq!(code(&Err::<(), _>(err.clone())), "plugin-output-invalid");
    assert_eq!(err.pointer(), Some("/error/code"), "{err:?}");
}
