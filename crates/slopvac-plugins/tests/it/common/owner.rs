//! A per-test owner of fixture processes, found by an environment marker.
//!
//! A test makes a [`Marker`], sets it on the plugin spec or command it starts,
//! and holds an [`Owner`]. Every process started from that spec inherits the
//! variable [`OWNER_VAR`] with the marker's value, so the owner finds the
//! test's processes without a saved process id and without the guard that a
//! test may be checking. The owner ends them when it drops, on unwind too.
//!
//! The marker authorises cleanup only. A scan can miss a live process whose
//! marker it cannot read, so no test reads "no marked process" as "no live
//! process": each test checks liveness on its own, by process id, pidfd or
//! process group.
//!
//! How a process is found and ended:
//!
//! - Linux: the owner reads `/proc/<pid>/environ`, opens a pidfd, reads the
//!   environment again and checks that the pidfd shows no exit. Only then does
//!   it signal, through the pidfd, so a process that took a reused id is never
//!   signalled. A zombie has no environment left, so it does not count as
//!   live.
//! - macOS has no pidfd. The owner reads environments with `ps -E`, checks the
//!   marker of one id again just before it signals that id, and signals by id.
//!   The second check narrows the race with a process that takes a reused id,
//!   but it does not bound it: the id can still change hands between the
//!   check and the signal. `ps -E` shows no environment for a platform binary
//!   such as `/bin/sleep`, so a marked macOS fixture runs the test's
//!   `python3`. Python does not guarantee that the marker is visible either:
//!   the `/usr/bin/python3` shim, for one, hides it while it starts the real
//!   interpreter. `ps` prints the command line and the environment as one
//!   list of words, so a command-line word equal to the marker's entry would
//!   match too; no fixture passes one.

use std::io;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use rustix::process::{Pid, Signal};
use slopvac_plugins::PluginSpec;

/// The variable that carries a test's marker.
pub const OWNER_VAR: &str = "SLOPVAC_TEST_OWNER";

/// A marker unique to one test run: the test's name, this process's id, a
/// counter and the clock, so a process left by an earlier run never matches.
#[derive(Debug, Clone)]
pub struct Marker {
    value: String,
}

impl Marker {
    pub fn new(name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let value = format!(
            "{name}-{}-{}-{nanos}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        assert!(
            value.bytes().all(|b| b.is_ascii_graphic()),
            "a marker is one word: {value:?}"
        );
        Self { value }
    }

    /// The environment entry, as `NAME=value`.
    fn entry(&self) -> String {
        format!("{OWNER_VAR}={}", self.value)
    }

    /// Set the marker on the environment `spec` gives the plugin.
    pub fn mark(&self, spec: &mut PluginSpec) {
        spec.env.push((OWNER_VAR.into(), self.value.clone().into()));
    }

    /// A command for `program` that carries the marker.
    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut cmd = Command::new(program);
        cmd.env(OWNER_VAR, &self.value);
        cmd
    }

    /// An owner that ends this marker's processes when it drops.
    pub fn owner(&self) -> Owner {
        Owner(self.clone())
    }

    /// The ids of the live processes that carry the marker. A read that
    /// fails fails the test.
    pub fn live(&self) -> Vec<i32> {
        self.scan()
            .unwrap_or_else(|e| panic!("cannot list the processes of {}: {e}", self.value))
    }

    /// Kill every live process that carries the marker, again and again for
    /// up to `within`, so a process forked meanwhile dies too. Returns the ids
    /// still live at the end, or the first error: a failed scan or an
    /// unexpected signal or pidfd error. An error is never read as a clean
    /// end. The marker only authorises the kill: a process whose marker the
    /// scan cannot see is not found, so a test checks liveness on its own.
    pub fn end_all(&self, within: Duration) -> io::Result<Vec<i32>> {
        let end = Instant::now() + within;
        loop {
            let left = self.scan()?;
            if left.is_empty() || Instant::now() >= end {
                return Ok(left);
            }
            for pid in left {
                self.kill(pid)?;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The live marked processes, or the error that stopped the read.
    fn scan(&self) -> io::Result<Vec<i32>> {
        let entry = self.entry();
        let mut found = Vec::new();
        for (pid, env) in environments()? {
            if carries(&env, &entry) {
                found.push(pid);
            }
        }
        Ok(found)
    }

    /// Kill `pid` through its pidfd if it still carries the marker. A process
    /// that has gone is no error.
    #[cfg(target_os = "linux")]
    fn kill(&self, pid: i32) -> io::Result<()> {
        let Some(held) = self.hold(pid)? else {
            return Ok(());
        };
        match rustix::process::pidfd_send_signal(&held.fd, Signal::KILL) {
            Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// Kill `pid` if it still carries the marker. A process that has gone is
    /// no error.
    #[cfg(not(target_os = "linux"))]
    fn kill(&self, pid: i32) -> io::Result<()> {
        let Some(target) = Pid::from_raw(pid) else {
            return Ok(());
        };
        if !environment_of(pid).is_some_and(|env| carries(&env, &self.entry())) {
            return Ok(());
        }
        match rustix::process::kill_process(target, Signal::KILL) {
            Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// A pidfd bound to `pid`, if `pid` is a live process that carries the
    /// marker: the environment is read after the pidfd opens, and the pidfd
    /// shows no exit after that read. `Ok(None)` means the process is gone or
    /// does not carry the marker. A pidfd or poll error other than "no such
    /// process" is returned, so a test can tell it from a process that is
    /// gone.
    #[cfg(target_os = "linux")]
    pub fn hold(&self, pid: i32) -> io::Result<Option<Held>> {
        let Some(target) = Pid::from_raw(pid) else {
            return Ok(None);
        };
        let fd = match rustix::process::pidfd_open(target, rustix::process::PidfdFlags::empty()) {
            Ok(fd) => fd,
            Err(rustix::io::Errno::SRCH) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let Some(env) = environment_of(pid) else {
            return Ok(None);
        };
        let held = Held { pid, fd };
        if carries(&env, &self.entry()) && !held.poll_exit(Duration::ZERO)? {
            Ok(Some(held))
        } else {
            Ok(None)
        }
    }
    /// `hold`, tried again until `within` ends, for a process that may not
    /// show its environment yet, as during its exec. A pidfd or poll error
    /// stops the wait and is returned.
    #[cfg(target_os = "linux")]
    pub fn hold_within(&self, pid: i32, within: Duration) -> io::Result<Option<Held>> {
        let end = Instant::now() + within;
        loop {
            let held = self.hold(pid)?;
            if held.is_some() || Instant::now() >= end {
                return Ok(held);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The variable that lets a local run skip a pidfd test when `pidfd_open`
/// is unsupported or blocked. CI ignores it.
pub const NO_PIDFD_OPT_OUT: &str = "SLOPVAC_ALLOW_NO_PIDFD";

/// What a pidfd test does when `pidfd_open` is unsupported or blocked, for
/// `reason`: `Ok` with the skip line, or `Err` with the failure. In CI (`ci`)
/// it always fails, so a skip can never pass as a pass in a CI log that
/// hides the output of a passing test. Outside CI it fails unless the user
/// opted out with [`NO_PIDFD_OPT_OUT`] (`allowed`).
pub fn no_pidfd_verdict(
    test: &str,
    reason: &str,
    ci: bool,
    allowed: bool,
) -> Result<String, String> {
    if ci {
        Err(format!(
            "{test}: pidfd_open is unsupported or blocked here ({reason}), and CI is set, \
             so a missing pidfd fails the test; {NO_PIDFD_OPT_OUT} has no effect in CI"
        ))
    } else if allowed {
        Ok(format!(
            "SKIPPED {test}: pidfd_open is unsupported or blocked here ({reason}); \
             {NO_PIDFD_OPT_OUT}=1 is set, so the test did not run"
        ))
    } else {
        Err(format!(
            "{test}: pidfd_open is unsupported or blocked here ({reason}); set \
             {NO_PIDFD_OPT_OUT}=1 to skip the test outside CI"
        ))
    }
}

/// Whether this test should not run because `pidfd_open` is unsupported or
/// blocked here, as under a seccomp filter. It probes on this test's own
/// process before the test starts a fixture. [`no_pidfd_verdict`] decides:
/// in CI (`CI` or `GITHUB_ACTIONS` set and not empty) the test fails, and
/// outside CI it skips only with `SLOPVAC_ALLOW_NO_PIDFD=1`, printing why.
/// Any other error fails the test. Without Linux, no test needs a pidfd.
#[cfg(target_os = "linux")]
#[expect(
    clippy::print_stderr,
    reason = "test support: the skip line goes to the test log"
)]
pub fn skip_without_pidfd(test: &str) -> bool {
    use rustix::io::Errno;
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    let me = rustix::process::getpid();
    match rustix::process::pidfd_open(me, rustix::process::PidfdFlags::empty()) {
        Ok(_) => false,
        Err(e) if e == Errno::NOSYS || e == Errno::PERM || e == Errno::ACCESS => {
            let ci = set("CI") || set("GITHUB_ACTIONS");
            let allowed = std::env::var_os(NO_PIDFD_OPT_OUT).is_some_and(|v| v == "1");
            match no_pidfd_verdict(test, &e.to_string(), ci, allowed) {
                Ok(line) => {
                    eprintln!("{line}");
                    true
                }
                Err(failure) => panic!("{failure}"),
            }
        }
        Err(e) => panic!("pidfd_open on this test process failed: {e}"),
    }
}

/// Whether this test should not run for lack of a pidfd: never off Linux.
#[cfg(not(target_os = "linux"))]
pub fn skip_without_pidfd(_test: &str) -> bool {
    false
}

/// Ends the processes of its marker when it drops, on every path. The test's
/// own checks run first; the owner is the cleanup of last resort.
#[must_use = "the owner ends the processes only when it drops"]
#[derive(Debug)]
pub struct Owner(Marker);

impl Drop for Owner {
    fn drop(&mut self) {
        // Best effort, and only here: on unwind the test has failed already,
        // and a second panic would abort the whole run.
        let _ = self.0.end_all(Duration::from_secs(10));
    }
}

/// A pidfd bound to one marked process (Linux).
#[cfg(target_os = "linux")]
#[derive(Debug)]
pub struct Held {
    pub pid: i32,
    fd: rustix::fd::OwnedFd,
}

#[cfg(target_os = "linux")]
impl Held {
    /// Whether the process exits within `within`. The pidfd polls readable
    /// once the process has exited, before any reap, so a zombie reads as
    /// exited. A poll that fails fails the test.
    pub fn exited_within(&self, within: Duration) -> bool {
        self.poll_exit(within)
            .unwrap_or_else(|e| panic!("cannot poll the pidfd of {}: {e}", self.pid))
    }

    /// `exited_within`, with a failed poll returned.
    fn poll_exit(&self, within: Duration) -> io::Result<bool> {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        let end = Instant::now() + within;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let timeout = Timespec {
                tv_sec: i64::try_from(left.as_secs()).unwrap_or(i64::MAX),
                tv_nsec: i64::from(left.subsec_nanos()),
            };
            let mut fds = [PollFd::new(&self.fd, PollFlags::IN)];
            match poll(&mut fds, Some(&timeout)) {
                Ok(0) => return Ok(false),
                Ok(_) => return Ok(fds[0].revents().intersects(PollFlags::IN | PollFlags::HUP)),
                Err(rustix::io::Errno::INTR) if Instant::now() < end => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
}

/// Whether the environment `env` holds `entry` as one whole entry.
fn carries(env: &[String], entry: &str) -> bool {
    env.iter().any(|e| e == entry)
}

/// Every process of this user whose environment can be read, with its
/// environment.
#[cfg(target_os = "linux")]
fn environments() -> io::Result<Vec<(i32, Vec<String>)>> {
    let mut out = Vec::new();
    for item in std::fs::read_dir("/proc")? {
        let name = item?.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.parse::<i32>().ok()) else {
            continue;
        };
        if let Some(env) = environment_of(pid) {
            out.push((pid, env));
        }
    }
    Ok(out)
}

/// The environment of `pid` from `/proc/<pid>/environ`, or `None` when it is
/// gone or not this user's.
#[cfg(target_os = "linux")]
fn environment_of(pid: i32) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    Some(
        raw.split(|&b| b == 0)
            .filter(|e| !e.is_empty())
            .map(|e| String::from_utf8_lossy(e).into_owned())
            .collect(),
    )
}

/// Every process of this user with the words of its command line and
/// environment, from `ps -E`.
#[cfg(not(target_os = "linux"))]
fn environments() -> io::Result<Vec<(i32, Vec<String>)>> {
    let uid = rustix::process::getuid().as_raw().to_string();
    let out = slopvac_fs::fork_fence::output(Command::new("/bin/ps").args([
        "-E",
        "-ww",
        "-U",
        &uid,
        "-o",
        "pid=,command=",
    ]))?;
    if !out.status.success() {
        return Err(io::Error::other(format!("ps exited with {}", out.status)));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut words = line.split_ascii_whitespace();
            let pid = words.next()?.parse().ok()?;
            Some((pid, words.map(str::to_owned).collect()))
        })
        .collect())
}

/// The words of the command line and environment of `pid`, from `ps -E`.
#[cfg(not(target_os = "linux"))]
fn environment_of(pid: i32) -> Option<Vec<String>> {
    let out = slopvac_fs::fork_fence::output(Command::new("/bin/ps").args([
        "-E",
        "-ww",
        "-o",
        "command=",
        "-p",
        &pid.to_string(),
    ]))
    .ok()?;
    out.status.success().then(|| {
        String::from_utf8_lossy(&out.stdout)
            .split_ascii_whitespace()
            .map(str::to_owned)
            .collect()
    })
}
