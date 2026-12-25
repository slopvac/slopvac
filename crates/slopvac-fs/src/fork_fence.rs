//! The fence between writing an executable file and starting a process.
//!
//! A child process starts with a copy of every descriptor of its parent, and keeps the copies
//! until its `exec` closes the close-on-exec ones. While any process holds a descriptor open for
//! writing on a file, an `exec` of that file fails with `ETXTBSY` ("Text file busy"). So a spawn
//! on one thread while another thread writes an executable file can stop that file from
//! starting, even though the writer closed its descriptor before its own spawn.
//!
//! [`writing`] holds the fence shared while an executable file is open for writing, and
//! [`spawn`] holds it exclusively until the standard library's spawn returns. That spawn returns
//! only once the child has run `exec` or failed: it waits on a close-on-exec pipe, or
//! `posix_spawn` waits for the `exec` itself. By then the child has closed every copied
//! descriptor, which are all close-on-exec. So no spawn through this module can copy a
//! descriptor that [`writing`] covers. Writers do not wait for each other. A writer waits while
//! a spawn waits for the fence, so a stream of writes cannot hold a spawn off.
//!
//! The fence is process-wide, so it covers every crate of the process only when every spawn
//! goes through it. The workspace's `clippy.toml` disallows [`Command::spawn`],
//! [`Command::output`] and [`Command::status`] everywhere but here. [`output`] and [`status`]
//! hold the fence for the spawn only and wait for the child after they let it go, so no
//! caller holds the fence across a wait on a child.
//!
//! [`spawn_by`] gives up at a deadline. A caller with a time budget of its own spawns through
//! it with that budget's deadline, so a writer that holds the fence cannot stretch the budget:
//! the process-table walk of a teardown, the ACL lookup, the version probe, the RST converter,
//! git, `gh` and the Python environment's build steps.

use std::io;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// Who holds the fence. It guards no data of its own, so a poisoned lock is still a fence.
struct Holders {
    /// Executable files open for writing under [`writing`].
    writing: usize,
    /// Whether a spawn holds the fence.
    spawning: bool,
    /// Spawns waiting for the fence.
    waiting: usize,
    /// The threads of the spawns that wait, for a test that must tell its own spawn from the
    /// spawns of other tests in the same process.
    #[cfg(test)]
    waiters: Vec<std::thread::ThreadId>,
}

impl Holders {
    /// Count the calling thread's spawn as waiting.
    fn enter(&mut self) {
        self.waiting += 1;
        #[cfg(test)]
        self.waiters.push(std::thread::current().id());
    }

    /// Count the calling thread's spawn as no longer waiting.
    fn leave(&mut self) {
        self.waiting -= 1;
        #[cfg(test)]
        {
            let me = std::thread::current().id();
            if let Some(at) = self.waiters.iter().position(|t| *t == me) {
                self.waiters.swap_remove(at);
            }
        }
    }
}

static HOLDERS: Mutex<Holders> = Mutex::new(Holders {
    writing: 0,
    spawning: false,
    waiting: 0,
    #[cfg(test)]
    waiters: Vec::new(),
});

/// Signalled whenever the fence may have come free.
static FREED: Condvar = Condvar::new();

/// How many spawns gave up on the fence at their deadline.
#[cfg(any(test, feature = "test-support"))]
static TIMED_OUT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many spawns have given up on the fence at their deadline so far, for a test that must
/// show a spawn met a held fence.
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn timed_out() -> usize {
    TIMED_OUT.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
thread_local! {
    /// How many spawns of this thread have given up on the fence at their deadline.
    static TIMED_OUT_HERE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many spawns of the calling thread have given up on the fence at their deadline so far.
/// Unlike [`timed_out`], spawns of other tests in the same process do not count.
#[cfg(all(test, unix))]
pub(crate) fn timed_out_here() -> usize {
    TIMED_OUT_HERE.with(std::cell::Cell::get)
}

fn holders() -> MutexGuard<'static, Holders> {
    HOLDERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a spawn of `thread` waits for the fence now. A spawn whose deadline has passed
/// counts itself and gives up without letting go of the lock, so a spawn seen here waits.
#[cfg(all(test, unix))]
pub(crate) fn is_waiting(thread: std::thread::ThreadId) -> bool {
    holders().waiters.contains(&thread)
}

/// The fence held shared while an executable file is open for writing.
#[must_use = "the fence is held only while this value lives"]
pub struct Writing(());

impl Drop for Writing {
    fn drop(&mut self) {
        let mut h = holders();
        h.writing -= 1;
        if h.writing == 0 {
            FREED.notify_all();
        }
    }
}

/// Hold this while an executable file is open for writing, and drop it once the file is closed.
pub fn writing() -> Writing {
    let h = holders();
    let mut h = FREED
        .wait_while(h, |h| h.spawning || h.waiting > 0)
        .unwrap_or_else(PoisonError::into_inner);
    h.writing += 1;
    Writing(())
}

/// The fence held exclusively for one spawn.
struct Spawning(());

impl Drop for Spawning {
    fn drop(&mut self) {
        holders().spawning = false;
        FREED.notify_all();
    }
}

/// Take the fence exclusively, or return `None` once `deadline` has passed.
///
/// The deadline is checked each time the fence is found free, right before it is granted, so a
/// spawn never starts after its deadline: not with an idle fence, and not for a waiter that
/// wakes to a free fence after the deadline passed. `now` reads the clock, under the lock.
fn exclusive(deadline: Option<Instant>, now: impl Fn() -> Instant) -> Option<Spawning> {
    let mut h = holders();
    h.enter();
    let busy = |h: &Holders| h.spawning || h.writing > 0;
    let free = loop {
        let left = deadline.map(|d| d.saturating_duration_since(now()));
        if left.is_some_and(|d| d.is_zero()) {
            break false;
        }
        if !busy(&h) {
            break true;
        }
        h = match left {
            None => FREED.wait(h).unwrap_or_else(PoisonError::into_inner),
            Some(left) => {
                FREED
                    .wait_timeout(h, left)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
        };
    };
    h.leave();
    if !free {
        // A writer may be waiting only for this spawn to stop waiting.
        FREED.notify_all();
        #[cfg(any(test, feature = "test-support"))]
        TIMED_OUT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        #[cfg(test)]
        TIMED_OUT_HERE.with(|n| n.set(n.get() + 1));
        return None;
    }
    h.spawning = true;
    Some(Spawning(()))
}

/// Spawn `cmd` while no executable file is open for writing under [`writing`].
///
/// # Errors
/// The error of [`Command::spawn`].
pub fn spawn(cmd: &mut Command) -> io::Result<Child> {
    let _fenced = exclusive(None, Instant::now);
    #[expect(clippy::disallowed_methods, reason = "the one fenced spawn")]
    cmd.spawn()
}

/// Like [`spawn`], but give up once `deadline` passes before the fence is granted.
///
/// # Errors
/// [`io::ErrorKind::TimedOut`] when `deadline` passed before the fence was free, else the error
/// of [`Command::spawn`].
pub fn spawn_by(cmd: &mut Command, deadline: Instant) -> io::Result<Child> {
    spawn_by_at(cmd, deadline, Instant::now)
}

/// [`spawn_by`] with the clock that `now` reads.
fn spawn_by_at(
    cmd: &mut Command,
    deadline: Instant,
    now: impl Fn() -> Instant,
) -> io::Result<Child> {
    let Some(_fenced) = exclusive(Some(deadline), now) else {
        return Err(io::ErrorKind::TimedOut.into());
    };
    #[expect(clippy::disallowed_methods, reason = "the one fenced spawn")]
    cmd.spawn()
}

/// Run `cmd` to its end, as [`Command::status`] does: the child inherits the standard streams
/// that `cmd` does not set. The fence is held for the spawn only, not while the child runs.
///
/// # Errors
/// The error of the spawn, or of the wait for the child.
pub fn status(cmd: &mut Command) -> io::Result<ExitStatus> {
    spawn(cmd)?.wait()
}

/// Run `cmd` to its end and collect its output, with the standard streams that
/// [`Command::output`] gives by default: no input, and both output streams to pipes. The
/// fence is held for the spawn only, not while the child runs. A caller that needs other
/// streams sets them and uses [`spawn`] with [`Child::wait_with_output`].
///
/// # Errors
/// The error of the spawn, or of the wait for the child.
pub fn output(cmd: &mut Command) -> io::Result<Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn(cmd)?.wait_with_output()
}

/// The fenced forms of [`Command::spawn`], [`Command::output`] and [`Command::status`], for a
/// call chain that builds the command in place.
pub trait FencedCommand {
    /// [`spawn`] this command.
    ///
    /// # Errors
    /// The error of [`spawn`].
    fn spawn_fenced(&mut self) -> io::Result<Child>;
    /// Run this command through [`output`], which sets all three standard streams.
    ///
    /// # Errors
    /// The error of [`output`].
    fn output_fenced(&mut self) -> io::Result<Output>;
    /// Run this command through [`status`].
    ///
    /// # Errors
    /// The error of [`status`].
    fn status_fenced(&mut self) -> io::Result<ExitStatus>;
}

impl FencedCommand for Command {
    fn spawn_fenced(&mut self) -> io::Result<Child> {
        spawn(self)
    }
    fn output_fenced(&mut self) -> io::Result<Output> {
        output(self)
    }
    fn status_fenced(&mut self) -> io::Result<ExitStatus> {
        status(self)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, Instant};

    use super::{spawn_by, spawn_by_at, writing};

    /// A program that does not exist: a spawn that ran would fail with `NotFound`, so a
    /// `TimedOut` shows the spawn never started.
    const MISSING: &str = "/nonexistent/slopvac-fork-fence-helper";

    /// The kind of the spawn's error, or `None` when the spawn succeeded.
    fn kind(got: std::io::Result<std::process::Child>) -> Option<std::io::ErrorKind> {
        got.err().map(|e| e.kind())
    }

    /// A spawn already past its deadline does not start, even when the fence is idle.
    #[test]
    fn a_spawn_past_its_deadline_does_not_start_on_an_idle_fence() {
        let deadline = Instant::now();
        while Instant::now() <= deadline {
            std::thread::yield_now();
        }
        let got = spawn_by(&mut Command::new(MISSING), deadline);
        assert_eq!(kind(got), Some(std::io::ErrorKind::TimedOut));
        // The fence came free again: a spawn within its deadline still starts.
        let got = spawn_by(
            &mut Command::new(MISSING),
            Instant::now() + Duration::from_secs(3600),
        );
        assert_eq!(kind(got), Some(std::io::ErrorKind::NotFound));
    }

    /// A waiter that wakes to a free fence after its deadline passed does not start. The
    /// waiter reads a clock of the test's own, which reports the deadline as passed only once
    /// the test says so. The waiter reads the clock under the fence's lock and then lets go
    /// of the lock only by waiting, so once the test holds the lock after a read, the waiter
    /// waits. Under that lock the test moves the clock past the deadline and frees the fence,
    /// so the waiter's next look finds the fence free after its deadline.
    #[test]
    fn a_waiter_that_wakes_to_a_free_fence_after_its_deadline_does_not_start() {
        let writer = writing();
        let start = Instant::now();
        let deadline = start + Duration::from_secs(1);
        let passed = Arc::new(AtomicBool::new(false));
        let (read, reads) = mpsc::channel();
        let clock = {
            let passed = Arc::clone(&passed);
            move || {
                let _ = read.send(()); // The test stops listening once the waiter waits.
                if passed.load(Ordering::SeqCst) {
                    deadline + Duration::from_secs(1)
                } else {
                    start
                }
            }
        };
        let waiter = std::thread::spawn(move || {
            kind(spawn_by_at(&mut Command::new(MISSING), deadline, clock))
        });
        reads.recv().unwrap();
        let mut h = super::holders();
        passed.store(true, Ordering::SeqCst);
        // Free the fence as dropping `writer` would, without letting go of the lock.
        std::mem::forget(writer);
        h.writing -= 1;
        super::FREED.notify_all();
        drop(h);
        assert_eq!(waiter.join().unwrap(), Some(std::io::ErrorKind::TimedOut));
    }

    /// A spawn that gave up on a held fence no longer counts as waiting, so it no longer holds
    /// writers off. The test looks at its own spawn only: a spawn of another test in the same
    /// process may wait on the fence that this test holds.
    #[test]
    fn a_spawn_that_gives_up_stops_waiting() {
        let first = writing();
        let got = spawn_by(
            &mut Command::new("/bin/true"),
            Instant::now() + Duration::from_millis(50),
        );
        assert_eq!(
            got.map(|_| ()).unwrap_err().kind(),
            std::io::ErrorKind::TimedOut
        );
        assert!(!super::is_waiting(std::thread::current().id()));
        drop(first);
    }
}
