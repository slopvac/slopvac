//! Teardown ordering and the process-table helper, observed through the test seam.
//!
//! A teardown reads the process table from `/bin/ps`. These tests point
//! `HostConfig::process_table` at a shell script instead, which the host runs
//! the same way: scrubbed environment, deadline, output limit. A script gets
//! its scratch directory as its first argument and the test process id as its
//! second. `kill_all_live` kills every plugin of the process, so these tests
//! run in their own binary and one at a time.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

use crate::common;
use slopvac_fs::fork_fence::FencedCommand as _;

use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use common::*;
use serde_json::json;
use slopvac_plugins::process::{HookSignal, SignalHook, TableSource};
use slopvac_plugins::{HostConfig, Plugin, kill_all_live};

/// One test at a time, so one test's `kill_all_live` cannot end another's plugin.
static SERIAL: Mutex<()> = Mutex::new(());

/// The production walk deadline.
const WALK: Duration = Duration::from_secs(2);

const PS: &str = "exec /bin/ps -A -o pid=,ppid=,pgid=,stat=,lstart=\n";

/// Log the state of the host's leader (the launcher on Linux, the plugin
/// elsewhere), then print the real table. With a `hold`
/// marker, the first run also creates `ps-started` and waits for `release`,
/// so a teardown is held in flight.
const OBSERVE: &str = r#"d="$1"
leader=$(cat "$d/pids.leader" 2>/dev/null)
if [ -n "$leader" ]; then
  state=$(/bin/ps -o stat= -p "$leader" | tr -d ' ')
  echo "${state:-gone}" >> "$d/leader-states"
fi
if [ -e "$d/hold" ] && mkdir "$d/held" 2>/dev/null; then
  : > "$d/ps-started"
  while [ ! -e "$d/release" ]; do sleep 0.01; done
fi
"#;

/// A scratch directory and a config whose table helper runs `script`, with
/// `deadline` for each teardown's walk.
fn seam(name: &str, script: &str, deadline: Duration) -> (ScratchDir, HostConfig) {
    seam_capped(name, script, deadline, 1024)
}

/// [`seam`] with a cap of `max_held` held descendants per walk.
fn seam_capped(
    name: &str,
    script: &str,
    deadline: Duration,
    max_held: usize,
) -> (ScratchDir, HostConfig) {
    let dir = scratch(name);
    let file = dir.join("table.sh");
    std::fs::write(&file, script).unwrap();
    let cfg = HostConfig {
        process_table: Some(TableSource {
            program: "/bin/sh".into(),
            args: vec![
                file.into(),
                dir.to_path_buf().into(),
                std::process::id().to_string().into(),
            ],
            deadline,
            max_held,
            signals: None,
        }),
        ..cfg()
    };
    (dir, cfg)
}

fn start_mode(mode: &str, dir: &Path, cfg: &HostConfig) -> Plugin {
    Plugin::start(
        &spec_with(mode, &json!({}), Some(&dir.join("pids")), decl()),
        cfg,
        &Allow,
    )
    .unwrap()
}

fn leader_states(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("leader-states"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn the_group_is_signalled_before_its_exited_leader_is_reaped() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (dir, cfg) = seam("reap-order", &format!("{OBSERVE}{PS}"), WALK);
    // A plugin that leaves a same-group child holding its pipes, then exits.
    let p = start_mode("orphan-init", &dir, &cfg);
    let pids = pids_from(&dir.join("pids"));
    // The plugin has exited. Its child dies by the host's teardown kill, or
    // on Linux by the launcher first.
    let gone = wait_gone(&pids);
    // The exit is reported only after the teardown that runs before the reap.
    let end = Instant::now() + NO_HANG;
    while p.failure().is_none() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    let states = leader_states(&dir);
    assert!(gone, "processes {pids:?} survived");
    assert!(!states.is_empty(), "teardown never looked for descendants");
    // A reaped leader no longer shows in `ps`: its ids could name another process.
    assert!(
        states.iter().all(|s| s != "gone"),
        "a kill ran after the leader was reaped: {states:?}"
    );
}

/// Before each read, wait until the host's stop has reached every member of the leader's
/// group, so the table the walk reads shows a settled group and the number of reads does not
/// depend on how fast a signal lands. Then log the leader's state: stopped during the walk
/// of a teardown that stopped it, a zombie in the walk before its reap.
#[cfg(target_os = "linux")]
const LOG_SETTLED: &str = r#"d="$1"
leader=$(cat "$d/pids.leader")
state() { sed 's/.*) //' "/proc/$1/stat" 2>/dev/null | cut -c1; }
settled() {
  for p in $(pgrep -g "$leader"); do
    case "$(state "$p")" in T|Z|'') ;; *) return 1 ;; esac
  done
}
until settled; do sleep 0.01; done
echo "$(state "$leader")" >> "$d/reads"
"#;

/// A static tree costs the walk two table reads at any depth: one that finds and holds every
/// generation, and one that finds nothing new. A walk that read the table again for each
/// generation would read it thirteen times for this chain.
#[cfg(target_os = "linux")]
#[test]
fn a_static_deep_chain_outside_the_group_costs_the_walk_two_table_reads() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (dir, c) = seam("read-budget", &format!("{LOG_SETTLED}{PS}"), NO_HANG);
    let pidfile = dir.join("pids");
    let p = start_mode("chain:12", &dir, &c);
    let pids = pids_n(&pidfile, 12);
    // Generation 12 first: each later one is a child of the one before.
    let guard = EndBound::fixture(&pidfile, &pids);
    let out = p.shutdown();
    let states: Vec<String> = std::fs::read_to_string(dir.join("reads"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    // The first walk is the one of the shutdown's teardown, which stopped the leader; a later
    // walk before the reap finds the leader a zombie.
    let first_walk = states.iter().take_while(|s| s.starts_with('T')).count();
    let gone = wait_gone(&pids);
    if !gone {
        guard.end();
    }
    assert_eq!(
        first_walk, 2,
        "leader state at each table read: {states:?}; {out:?}"
    );
    assert!(out.teardown.is_complete(), "{out:?}");
    assert!(gone, "generations {pids:?} survived");
    assert!(guard.unexplained().is_empty(), "{guard:?}");
}

/// A hung plugin's chain of twelve generations outside the group dies by the host's kill when
/// the plugin is dropped. The drop sends no `shutdown`: it takes the forced kill, which stops
/// the launcher before the launcher can sweep. A pidfd shows each exit, so a dead process that
/// its adopter has not reaped counts as dead. The owner is armed before the plugin starts, so
/// it also ends a chain that stalls part way.
#[cfg(target_os = "linux")]
#[test]
fn a_hung_plugins_deep_chain_outside_the_group_dies_by_the_hosts_kill() {
    if skip_without_pidfd("a_hung_plugins_deep_chain_outside_the_group_dies_by_the_hosts_kill") {
        return;
    }
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let marker = Marker::new("chain-hang");
    let _owner = marker.owner();
    let (dir, c) = seam("chain-hang", &format!("{LOG_SETTLED}{PS}"), NO_HANG);
    let pidfile = dir.join("pids");
    let mut spec = spec_with("chain-hang:12", &json!({}), Some(&pidfile), decl());
    marker.mark(&mut spec);
    let p = Plugin::start(&spec, &c, &Allow).unwrap();
    let generations: Vec<_> = pids_n(&pidfile, 12)
        .into_iter()
        .map(|pid| {
            marker
                .hold_within(pid, NO_HANG)
                .expect("cannot bind a generation")
                .expect("each generation runs and carries the marker")
        })
        .collect();
    drop(p);
    let end = Instant::now() + NO_HANG;
    let running: Vec<i32> = generations
        .iter()
        .filter(|g| !g.exited_within(end.saturating_duration_since(Instant::now())))
        .map(|g| g.pid)
        .collect();
    assert!(running.is_empty(), "generations {running:?} still run");
}

/// Hold the teardown that starts when the leader exits, run `action` on a
/// thread, and fail if it returns while the teardown is held. `action` may
/// hand the plugin back to be dropped after that check.
fn waits_for_held_teardown(
    name: &str,
    action: impl FnOnce(Plugin) -> Option<Plugin> + Send + 'static,
) {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // The deadline outlasts the hold, so only the release ends the teardown.
    let (dir, cfg) = seam(name, &format!("{OBSERVE}{PS}"), NO_HANG * 3);
    std::fs::write(dir.join("hold"), "").unwrap();
    let p = start_mode("orphan-init", &dir, &cfg);
    let pids = pids_from(&dir.join("pids"));
    // The waiter is now inside its teardown, before the group kill.
    wait_for_file(&dir.join("ps-started"));
    let (tx, rx) = mpsc::channel();
    let t = std::thread::spawn(move || {
        let rest = action(p);
        tx.send(()).unwrap();
        drop(rest);
    });
    // Nothing lets the action finish while the helper holds, so a return
    // inside this window is the bug.
    let early = rx.recv_timeout(Duration::from_secs(1)).is_ok();
    std::fs::write(dir.join("release"), "").unwrap();
    t.join().unwrap();
    let gone = wait_gone(&pids);
    assert!(!early, "returned while the teardown was still in flight");
    assert!(gone, "processes {pids:?} survived");
}

#[test]
fn nightly_dropping_a_plugin_waits_for_a_teardown_in_flight() {
    waits_for_held_teardown("hold-drop", |p| {
        drop(p);
        None
    });
}

#[test]
fn nightly_an_interrupt_waits_for_a_teardown_in_flight() {
    waits_for_held_teardown("hold-interrupt", |p| {
        let _ = kill_all_live();
        Some(p)
    });
}

#[test]
fn nightly_a_hung_table_helper_neither_blocks_the_kill_nor_outlives_it() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (dir, cfg) = seam(
        "hung",
        // Blocks until the test writes `release`, which it withholds while it asserts.
        "echo $$ > \"$1/helper\"\nwhile [ ! -e \"$1/release\" ]; do sleep 0.01; done\n",
        WALK,
    );
    let p = start_mode("children", &dir, &cfg);
    // pids[0] stays in the plugin's group; pids[1] left it with `setsid`.
    let pids = pids_from(&dir.join("pids"));
    // The child that left the group is the test's to end, on unwind too.
    let guard = EndOnPanic(pids[1..].to_vec());
    // The helper never exits by itself, so only the walk deadline can end it.
    // The kill runs on a thread so a teardown that waits for the helper fails
    // as hung instead of stalling the binary.
    let (tx, rx) = mpsc::channel();
    let killer = std::thread::spawn(move || {
        let _ = kill_all_live();
        tx.send(()).unwrap();
    });
    let returned = rx.recv_timeout(NO_HANG).is_ok();
    let helper: i32 = std::fs::read_to_string(dir.join("helper"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // All of this is checked while the release is still withheld.
    let group_gone = returned && wait_gone(&pids[..1]);
    let helper_gone = returned && wait_gone(&[helper]);
    std::fs::write(dir.join("release"), "").unwrap();
    killer.join().unwrap();
    // The walk failed, so the child that left the group is the test's to end.
    let _ = std::process::Command::new("kill")
        .args(["-9", &pids[1].to_string()])
        .status_fenced();
    guard.disarm();
    drop(p);
    assert!(
        returned,
        "the kill hung: it waited for the helper's own exit"
    );
    assert!(group_gone, "the group member {} survived", pids[0]);
    assert!(helper_gone, "the helper {helper} survived its deadline");
}

#[test]
fn a_walk_that_cannot_read_the_process_table_is_reported_incomplete() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (dir, cfg) = seam("failed-walk", "exit 1\n", WALK);
    let p = start_mode("ok", &dir, &cfg);
    let out = p.shutdown();
    assert!(out.left, "{out:?}");
    assert!(out.teardown.incomplete, "{out:?}");
    assert!(!out.clean(), "{out:?}");
}

#[test]
fn repeated_kills_walk_the_process_table_once() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // A helper that fails ends its walk after one run, so runs count walks.
    let (dir, cfg) = seam("walk-once", "echo run >> \"$1/runs\"\nexit 1\n", WALK);
    let p = start_mode("hang", &dir, &cfg);
    let _ = pids_n(&dir.join("pids"), 1);
    let _ = kill_all_live();
    let _ = kill_all_live();
    // Fails the plugin, kills it again and waits for the reap.
    drop(p);
    let runs = std::fs::read_to_string(dir.join("runs")).unwrap_or_default();
    assert_eq!(runs.lines().count(), 1, "{runs:?}");
}

#[test]
fn table_rows_naming_the_host_or_init_as_descendants_are_never_signalled() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // The fixture writes the host's leader to `pids.leader`. The rows
    // claim the host and pid 1 as stopped children of the stopped leader.
    let forged = r#"leader=$(cat "$1/pids.leader")
t='Sat Nov 14 23:00:07 2026'
echo "1 $leader 1 T $t"
echo "$leader $2 $leader T $t"
echo "$2 $leader $2 T $t"
"#;
    let (dir, cfg) = seam("forged", forged, WALK);
    let p = start_mode("hang", &dir, &cfg);
    let leader = pids_n(&dir.join("pids"), 1);
    // A stopped host would hang here; a killed one would end the test binary.
    let _ = kill_all_live();
    let gone = wait_gone(&leader);
    drop(p);
    assert!(gone, "the leader {leader:?} survived");
}

/// On Linux each descendant is signalled through a pidfd whose parent is
/// checked after it is opened, so a row that lies about the parent of an
/// unrelated process does not reach it.
#[cfg(target_os = "linux")]
#[test]
fn a_row_that_lies_about_a_process_parent_does_not_reach_that_process() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut victim = OwnedChild::new(
        std::process::Command::new("/bin/sleep")
            .arg("300")
            .spawn_fenced()
            .unwrap(),
    );
    let vid = victim.get_mut().id();
    let forged = format!(
        r#"leader=$(cat "$1/pids.leader")
t='Sat Nov 14 23:00:07 2026'
echo "$leader $2 $leader T $t"
echo "{vid} $leader {vid} S $t"
"#
    );
    let (dir, cfg) = seam("forged-parent", &forged, WALK);
    let p = start_mode("hang", &dir, &cfg);
    let leader = pids_n(&dir.join("pids"), 1);
    let _ = kill_all_live();
    let gone = wait_gone(&leader);
    let untouched = victim.get_mut().try_wait().unwrap().is_none()
        && std::fs::read_to_string(format!("/proc/{vid}/stat"))
            .unwrap()
            .rsplit(')')
            .next()
            .is_some_and(|rest| rest.trim_start().starts_with('S'));
    victim.finish();
    drop(p);
    assert!(gone, "the leader {leader:?} survived");
    assert!(untouched, "the unrelated process was signalled");
}

/// A descendant the walk has not stopped yet can kill the launcher while the
/// host walks. The launcher's orphans then go to init, so the teardown must
/// not report complete. The table helper stands in for that descendant.
#[cfg(target_os = "linux")]
#[test]
fn a_launcher_killed_during_the_walk_leaves_the_teardown_incomplete() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let script = format!(
        "if mkdir \"$1/killed\" 2>/dev/null; then kill -KILL \"$(cat \"$1/pids.leader\")\"; fi\n{PS}"
    );
    let (dir, cfg) = seam("killed-mid-walk", &script, WALK);
    let p = start_mode("hang", &dir, &cfg);
    let _ = pids_n(&dir.join("pids"), 1);
    let left = kill_all_live();
    let ran = dir.join("killed").exists();
    drop(p);
    assert!(ran, "the helper never ran");
    assert!(left.incomplete, "{left:?}");
}

/// The cap on held descendants ends the walk as incomplete, and the
/// descendant it already holds still dies.
#[cfg(target_os = "linux")]
#[test]
fn a_walk_that_reaches_its_cap_is_incomplete_and_kills_what_it_holds() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (dir, cfg) = seam_capped("cap", PS, WALK, 1);
    let _p = start_mode("nested", &dir, &cfg);
    // pids[0] left the group with `setsid`; its child pids[1] is past the cap.
    let pids = pids_from(&dir.join("pids"));
    let guard = EndOnPanic(pids[1..].to_vec());
    let left = kill_all_live();
    let held_gone = wait_gone(&pids[..1]);
    end(&pids[1..]);
    guard.disarm();
    assert!(left.incomplete, "{left:?}");
    assert!(held_gone, "the held descendant {} survived", pids[0]);
}
/// A pid no table row or live process of this test names.
const FAKE: u32 = 999_999;

/// `EPERM` and `ESRCH` as the raw values both Linux and macOS use.
const EPERM: i32 = 1;
const ESRCH: i32 = 3;

/// Run a kill with a hook in place of the pidfd of one forged descendant
/// outside the leader's group. The hook fails `fail` with `errno` and
/// succeeds on the other signal. Returns the teardown report and each signal
/// the hook received.
fn forged_descendant(
    name: &str,
    fail: HookSignal,
    errno: i32,
) -> (slopvac_plugins::process::Teardown, Vec<(u32, HookSignal)>) {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Both rows are stopped, so the walk settles after one round.
    let table = format!(
        r#"leader=$(cat "$1/pids.leader")
t='Sat Nov 14 23:00:07 2026'
echo "$leader $2 $leader T $t"
echo "{FAKE} $leader {FAKE} T $t"
"#
    );
    let (dir, mut cfg) = seam(name, &table, WALK);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    cfg.process_table.as_mut().unwrap().signals = Some(SignalHook(Arc::new(move |pid, sig| {
        log.lock().unwrap().push((pid, sig));
        if sig == fail { Err(errno) } else { Ok(()) }
    })));
    let p = start_mode("hang", &dir, &cfg);
    let leader = pids_n(&dir.join("pids"), 1);
    let left = kill_all_live();
    let gone = wait_gone(&leader);
    drop(p);
    assert!(gone, "the leader {leader:?} survived");
    let calls = seen.lock().unwrap().clone();
    (left, calls)
}

#[test]
fn a_descendant_that_cannot_be_stopped_is_reported_escaped_unless_it_is_gone() {
    // (errno of the failed stop, escaped)
    for (errno, escaped) in [(EPERM, vec![FAKE]), (ESRCH, vec![])] {
        let (left, calls) = forged_descendant("stop-fails", HookSignal::Stop, errno);
        assert_eq!(left.escaped, escaped, "errno {errno}: {left:?}");
        assert_eq!(calls, [(FAKE, HookSignal::Stop)], "errno {errno}");
    }
}

#[test]
fn a_descendant_that_cannot_be_killed_is_reported_escaped_unless_it_is_gone() {
    for (errno, escaped) in [(EPERM, vec![FAKE]), (ESRCH, vec![])] {
        let (left, calls) = forged_descendant("kill-fails", HookSignal::Kill, errno);
        assert_eq!(left.escaped, escaped, "errno {errno}: {left:?}");
        let want = [(FAKE, HookSignal::Stop), (FAKE, HookSignal::Kill)];
        assert_eq!(calls, want, "errno {errno}");
    }
}
