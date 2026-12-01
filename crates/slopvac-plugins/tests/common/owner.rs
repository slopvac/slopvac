//! A per-test owner of fixture processes, found by an environment marker.
//!
//! A test makes a [`Marker`], sets it on the plugin spec or command it starts,
//! and holds an [`Owner`]. Every process started from that spec inherits the
//! variable [`OWNER_VAR`] with the marker's value, so the owner finds the
//! test's processes without a saved process id and without the guard that a
//! test may be checking. The owner ends them when it drops, on unwind too.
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
//!   A process could take the id between that check and the signal, a window
//!   of one `ps` run. `ps -E` shows no environment for a platform binary such
//!   as `/bin/sleep`, so a marked macOS fixture must run a binary outside the
//!   system, such as the test's `python3`. `ps` prints the command line and
//!   the environment as one list of words, so a command-line word equal to
//!   the marker's entry would match too; no fixture passes one.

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
        spec.env.push((OWNER_VAR.into(), self.value.clone()));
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

    /// Wait up to `within` until no live process carries the marker, and
    /// signal none. Returns the ids still live at the end.
    pub fn wait_none(&self, within: Duration) -> Vec<i32> {
        let end = Instant::now() + within;
        loop {
            let left = self.live();
            if left.is_empty() || Instant::now() >= end {
                return left;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Kill every live process that carries the marker, again and again for
    /// up to `within`, so a process forked meanwhile dies too. Returns the ids
    /// still live at the end. A failed read counts as none left, so a drop
    /// may call it.
    pub fn end_all(&self, within: Duration) -> Vec<i32> {
        let end = Instant::now() + within;
        loop {
            let left = self.scan().unwrap_or_default();
            if left.is_empty() || Instant::now() >= end {
                return left;
            }
            for pid in left {
                self.kill(pid);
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

    /// Kill `pid` if it still carries the marker. Best effort.
    #[cfg(target_os = "linux")]
    fn kill(&self, pid: i32) {
        if let Some(held) = self.hold(pid) {
            let _ = rustix::process::pidfd_send_signal(&held.fd, Signal::KILL);
        }
    }

    /// Kill `pid` if it still carries the marker. Best effort.
    #[cfg(not(target_os = "linux"))]
    fn kill(&self, pid: i32) {
        let Some(target) = Pid::from_raw(pid) else {
            return;
        };
        if environment_of(pid).is_some_and(|env| carries(&env, &self.entry())) {
            let _ = rustix::process::kill_process(target, Signal::KILL);
        }
    }

    /// A pidfd bound to `pid`, if `pid` is a live process that carries the
    /// marker: the environment is read after the pidfd opens, and the pidfd
    /// shows no exit after that read.
    #[cfg(target_os = "linux")]
    pub fn hold(&self, pid: i32) -> Option<Held> {
        let target = Pid::from_raw(pid)?;
        let fd = rustix::process::pidfd_open(target, rustix::process::PidfdFlags::empty()).ok()?;
        let env = environment_of(pid)?;
        let held = Held { pid, fd };
        (carries(&env, &self.entry()) && !held.exited_within(Duration::ZERO)).then_some(held)
    }
}

/// Ends the processes of its marker when it drops, on every path. The test's
/// own checks run first; the owner is the cleanup of last resort.
#[must_use = "the owner ends the processes only when it drops"]
#[derive(Debug)]
pub struct Owner(Marker);

impl Drop for Owner {
    fn drop(&mut self) {
        // Best effort: on unwind the test has failed already.
        // PLANTED BREAK: the owner does no cleanup.
        let _ = &self.0;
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
    /// exited. A poll that fails shows no exit.
    pub fn exited_within(&self, within: Duration) -> bool {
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
                Ok(n) if n > 0 => {
                    return fds[0].revents().intersects(PollFlags::IN | PollFlags::HUP);
                }
                Err(rustix::io::Errno::INTR) if Instant::now() < end => {}
                _ => return false,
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
    let out = Command::new("/bin/ps")
        .args(["-E", "-ww", "-U", &uid, "-o", "pid=,command="])
        .output()?;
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
    let out = Command::new("/bin/ps")
        .args(["-E", "-ww", "-o", "command=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    out.status.success().then(|| {
        String::from_utf8_lossy(&out.stdout)
            .split_ascii_whitespace()
            .map(str::to_owned)
            .collect()
    })
}
