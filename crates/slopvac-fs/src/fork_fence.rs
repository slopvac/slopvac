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
}

static HOLDERS: Mutex<Holders> = Mutex::new(Holders {
    writing: 0,
    spawning: false,
    waiting: 0,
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

fn holders() -> MutexGuard<'static, Holders> {
    HOLDERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many spawns wait for the fence now. A spawn whose deadline has passed counts itself and
/// gives up without letting go of the lock, so a count seen here is a spawn that waits.
#[cfg(all(test, unix))]
pub(crate) fn waiting() -> usize {
    holders().waiting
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
/// wakes to a free fence after the deadline passed.
fn exclusive(deadline: Option<Instant>) -> Option<Spawning> {
    let mut h = holders();
    h.waiting += 1;
    let busy = |h: &Holders| h.spawning || h.writing > 0;
    let free = loop {
        let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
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
    h.waiting -= 1;
    if !free {
        // A writer may be waiting only for this spawn to stop waiting.
        FREED.notify_all();
        #[cfg(any(test, feature = "test-support"))]
        TIMED_OUT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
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
    let _fenced = exclusive(None);
    #[expect(clippy::disallowed_methods, reason = "the one fenced spawn")]
    cmd.spawn()
}

/// Like [`spawn`], but give up once `deadline` passes before the fence is granted.
///
/// # Errors
/// [`io::ErrorKind::TimedOut`] when `deadline` passed before the fence was free, else the error
/// of [`Command::spawn`].
pub fn spawn_by(cmd: &mut Command, deadline: Instant) -> io::Result<Child> {
    let Some(_fenced) = exclusive(Some(deadline)) else {
        return Err(io::ErrorKind::TimedOut.into());
    };
    #[expect(clippy::disallowed_methods, reason = "the one fenced spawn")]
    cmd.spawn()
}

/// Spawn `cmd` without the fence, for the Windows `taskkill` that ends a process tree.
///
/// A cleanup that waits on the fence can give up while a writer holds it and leave a tree
/// running, whose descendants keep a reader of the tree's output blocked. The fence keeps the
/// Unix `ETXTBSY` race apart from executable writes; Windows has no `fork` and its child
/// inherits only handles marked inheritable, which the standard library's files are not, so
/// this spawn copies no write of an executable. Unix builds have it only with `test-support`,
/// for the test that runs a cleanup through it while a writer holds the fence.
///
/// # Errors
/// The error of [`Command::spawn`].
#[cfg(any(not(unix), feature = "test-support"))]
pub fn spawn_cleanup(cmd: &mut Command) -> io::Result<Child> {
    #[expect(
        clippy::disallowed_methods,
        reason = "a tree cleanup must not wait on a writer; see the doc comment"
    )]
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
    use std::time::{Duration, Instant};

    use super::{spawn_by, writing};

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

    /// A waiter that wakes to a free fence after its deadline passed does not start. The test
    /// holds the fence's lock from before the deadline until after it, and frees the fence under
    /// that lock, so the waiter's first look after the deadline finds the fence free.
    #[test]
    fn a_waiter_that_wakes_to_a_free_fence_after_its_deadline_does_not_start() {
        let writer = writing();
        let deadline = Instant::now() + Duration::from_millis(50);
        let waiter =
            std::thread::spawn(move || kind(spawn_by(&mut Command::new(MISSING), deadline)));
        let mut h = loop {
            let h = super::holders();
            if h.waiting > 0 {
                break h;
            }
            drop(h);
            std::thread::yield_now();
        };
        // The waiter counted itself under the lock and released it only by waiting, so it
        // waits now. Keep the lock until its deadline has passed.
        while Instant::now() <= deadline {
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
        }
        // Free the fence as dropping `writer` would, without letting go of the lock.
        std::mem::forget(writer);
        h.writing -= 1;
        super::FREED.notify_all();
        drop(h);
        assert_eq!(waiter.join().unwrap(), Some(std::io::ErrorKind::TimedOut));
    }

    /// A spawn that gave up on a held fence no longer holds writers off: a new write starts
    /// while the first writer still holds the fence. If the spawn stayed counted as waiting,
    /// this test would hang until the runner's timeout ends it.
    #[test]
    fn a_spawn_that_gives_up_lets_later_writes_in() {
        let first = writing();
        let got = spawn_by(
            &mut Command::new("/bin/true"),
            Instant::now() + Duration::from_millis(50),
        );
        assert_eq!(
            got.map(|_| ()).unwrap_err().kind(),
            std::io::ErrorKind::TimedOut
        );
        let second = std::thread::spawn(|| drop(writing()));
        second.join().unwrap();
        drop(first);
    }
}
