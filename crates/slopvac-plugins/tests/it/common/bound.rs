//! A guard that ends fixture processes on unwind through pidfds (Linux), so
//! a failed probe or check never skips a test's cleanup, and the guard never
//! signals a process that took a fixture's id after its reap.

use std::path::Path;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fd::OwnedFd;
use rustix::io::Errno;
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};

use super::pids_n;

/// Why the guard holds no pidfd for a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unguarded {
    /// Its id named no process when the pidfd was opened.
    Gone,
    /// The pidfd did not open, with this error.
    Open(Errno),
    /// `/proc/<pid>/stat` gave no parent.
    Proc(std::io::ErrorKind),
    /// Its parent is none of the live processes the guard holds.
    Parent(u32),
    /// Its pidfd showed an exit right after the parent check.
    Exited,
}

impl Unguarded {
    /// Whether the process had ended, so nothing was left to guard.
    fn ended(self) -> bool {
        matches!(self, Self::Gone | Self::Exited)
    }
}

#[derive(Debug)]
struct Held {
    pid: u32,
    fd: OwnedFd,
    /// A fixture process the guard ends, not an anchor that it only checks
    /// parents against.
    end: bool,
}

/// Ends the fixture processes it holds when it drops during a panic, through
/// their pidfds. A process is held only when its parent is a live process
/// that the guard already holds. The first anchor is held only when its
/// parent is this test process, whose id cannot be reused while it runs.
///
/// The rule follows `revalidated` in `src/process.rs`: only the parent that
/// `/proc` shows binds a pidfd to the process that was meant. Here the
/// parent is not stopped, so the pidfd and the parent's pidfd must both show
/// no exit after the read. A process that fails the rule is recorded with
/// its reason, and the guard never signals it.
#[derive(Debug)]
#[must_use = "the guard ends the processes only while it is held"]
pub struct EndBound {
    held: Vec<Held>,
    /// Fixture processes left unguarded, with the reason.
    unguarded: Vec<(i32, Unguarded)>,
    /// Anchors left unguarded, with the reason. Shown by `Debug`.
    anchors_unguarded: Vec<(i32, Unguarded)>,
}

impl EndBound {
    /// Bind `anchors` in order (the first one a child of this test, each
    /// later one a child of an earlier one), then `pids`, each a child of
    /// any process held so far. Only `pids` are ended.
    pub fn of(anchors: &[i32], pids: &[i32]) -> Self {
        let mut g = Self {
            held: Vec::new(),
            unguarded: Vec::new(),
            anchors_unguarded: Vec::new(),
        };
        for (i, &a) in anchors.iter().enumerate() {
            if let Err(why) = g.bind(a, i == 0, false) {
                g.anchors_unguarded.push((a, why));
            }
        }
        for &p in pids {
            if let Err(why) = g.bind(p, false, true) {
                g.unguarded.push((p, why));
            }
        }
        g
    }

    /// Bind the launcher and the plugin that the fixture recorded beside
    /// `pidfile` as anchors, then the fixture's `pids`.
    pub fn fixture(pidfile: &Path, pids: &[i32]) -> Self {
        let launcher = pids_n(&beside(pidfile, ".leader"), 1)[0];
        let plugin = pids_n(&beside(pidfile, ".plugin"), 1)[0];
        Self::of(&[launcher, plugin], pids)
    }

    /// The fixture processes that were left unguarded while they still ran,
    /// or whose end the guard could not see.
    pub fn unexplained(&self) -> Vec<(i32, Unguarded)> {
        self.unguarded
            .iter()
            .copied()
            .filter(|(_, why)| !why.ended())
            .collect()
    }

    /// Kill the fixture processes the guard holds, now. The pidfd of a
    /// process that was reaped refuses with `ESRCH` and reaches no other
    /// process. Any other error fails the test.
    pub fn end(&self) {
        for h in self.held.iter().filter(|h| h.end) {
            match pidfd_send_signal(&h.fd, Signal::KILL) {
                Ok(()) | Err(Errno::SRCH) => {}
                Err(e) => panic!("cannot end process {}: {e}", h.pid),
            }
        }
    }

    fn bind(&mut self, raw: i32, root: bool, end: bool) -> Result<(), Unguarded> {
        let Some(pid) = Pid::from_raw(raw) else {
            panic!("cannot bind process {raw}: not a process id");
        };
        let fd = pidfd_open(pid, PidfdFlags::empty()).map_err(|e| {
            if e == Errno::SRCH {
                Unguarded::Gone
            } else {
                Unguarded::Open(e)
            }
        })?;
        let id = raw.unsigned_abs();
        let parent = proc_ppid(id).map_err(|e| Unguarded::Proc(e.kind()))?;
        let anchored = if root {
            parent == std::process::id()
        } else {
            self.held.iter().any(|h| h.pid == parent && !exited(&h.fd))
        };
        if !anchored {
            return Err(Unguarded::Parent(parent));
        }
        if exited(&fd) {
            return Err(Unguarded::Exited);
        }
        self.held.push(Held { pid: id, fd, end });
        Ok(())
    }
}

impl Drop for EndBound {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        for h in self.held.iter().filter(|h| h.end) {
            // Best effort: this runs on unwind, where the test has failed
            // already and a second panic would abort the whole run. `ESRCH`
            // is the expected answer for a process that was reaped.
            let _ = pidfd_send_signal(&h.fd, Signal::KILL);
        }
    }
}

/// `<pidfile><suffix>`, a file the fixture writes next to its pid file.
fn beside(pidfile: &Path, suffix: &str) -> std::path::PathBuf {
    let mut p = pidfile.as_os_str().to_owned();
    p.push(suffix);
    p.into()
}

/// Whether the process a pidfd names has exited: the pidfd polls readable
/// then, as `exited` in `src/process.rs` reads it. A poll that fails shows
/// no exit.
fn exited(fd: &OwnedFd) -> bool {
    let mut fds = [PollFd::new(fd, PollFlags::IN)];
    let now = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    matches!(poll(&mut fds, Some(&now)), Ok(n) if n > 0)
        && fds[0].revents().intersects(PollFlags::IN | PollFlags::HUP)
}

/// The parent of `pid` from `/proc/<pid>/stat`, read as `proc_ppid` in
/// `src/process.rs` reads it: the name ends at the last `)`, and the parent
/// is the second field after it.
fn proc_ppid(pid: u32) -> std::io::Result<u32> {
    let stat = std::fs::read(format!("/proc/{pid}/stat"))?;
    let bad = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    let end = stat.iter().rposition(|&b| b == b')').ok_or_else(bad)?;
    let rest = std::str::from_utf8(&stat[end + 1..]).map_err(|_| bad())?;
    rest.split_ascii_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(bad)
}
