//! The fence between writing an executable file and starting a process.
//!
//! A child process starts with a copy of every descriptor of its parent, and keeps the copies
//! until its `exec` closes the close-on-exec ones. While any process holds a descriptor open for
//! writing on a file, an `exec` of that file fails with `ETXTBSY` ("Text file busy"). So a spawn
//! on one thread while another thread writes an executable of a run copy can stop the plugin of
//! that copy from starting, even though the writer closed its descriptor before its own spawn.
//!
//! [`writing`] holds the fence shared while an executable file is open for writing, and [`spawn`]
//! holds it exclusively until the standard library's spawn returns. That spawn returns only once
//! the child has run `exec` or failed: it waits on a close-on-exec pipe, or `posix_spawn` waits
//! for the `exec` itself. By then the child has closed every copied descriptor, which are all
//! close-on-exec. So no spawn through [`spawn`] can copy a descriptor that [`writing`] covers.
//! Writers do not wait for each other. A writer waits while a spawn waits for the fence, so a
//! stream of writes cannot hold a spawn off.
//!
//! [`spawn_by`] gives up at a deadline, for a caller with a time budget of its own, such as the
//! process-table walk of a teardown.
//!
//! A spawn that does not go through [`spawn`], such as one in another crate of the same process,
//! is outside the fence. For such a fork, the launcher tries the start of a busy file again for
//! a short while.

use std::io;
use std::process::{Child, Command};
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

/// How many spawns gave up on the fence at their deadline, for tests that must show a spawn
/// met a held fence.
#[cfg(test)]
pub(crate) static TIMED_OUT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

fn holders() -> MutexGuard<'static, Holders> {
    HOLDERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The fence held shared while an executable file is open for writing.
pub(crate) struct Writing(());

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
pub(crate) fn writing() -> Writing {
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
fn exclusive(deadline: Option<Instant>) -> Option<Spawning> {
    let mut h = holders();
    h.waiting += 1;
    let busy = |h: &Holders| h.spawning || h.writing > 0;
    let mut free = true;
    while busy(&h) {
        let Some(deadline) = deadline else {
            h = FREED.wait(h).unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        let Some(left) = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
        else {
            free = false;
            break;
        };
        h = FREED
            .wait_timeout(h, left)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
    h.waiting -= 1;
    if !free {
        // A writer may be waiting only for this spawn to stop waiting.
        FREED.notify_all();
        #[cfg(test)]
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
pub(crate) fn spawn(cmd: &mut Command) -> io::Result<Child> {
    let _fenced = exclusive(None);
    cmd.spawn()
}

/// Like [`spawn`], but give up once `deadline` passes while the fence is held.
///
/// # Errors
/// [`io::ErrorKind::TimedOut`] when the fence stayed held until `deadline`, else the error of
/// [`Command::spawn`].
pub(crate) fn spawn_by(cmd: &mut Command, deadline: Instant) -> io::Result<Child> {
    let Some(_fenced) = exclusive(Some(deadline)) else {
        return Err(io::ErrorKind::TimedOut.into());
    };
    cmd.spawn()
}

#[cfg(all(test, unix))]
mod tests {
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::{spawn_by, writing};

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
