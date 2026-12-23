//! The descriptors and the process exit. The driver takes descriptor 1 for frames and points
//! it at standard error ([`slopvac_plugin::take_stdout`]), so `console.log`,
//! `process.stdout.write` and a child that inherits stdio all reach standard error (P14).
//!
//! The JavaScript runtime may have put descriptor 0 or 1 in non-blocking mode, as Node does
//! for a pipe once `process.stdout` or `process.stdin` is touched. The driver's reader and
//! writer block, so the binding clears `O_NONBLOCK` on the input and on the private frame
//! descriptor first. Both are the host's pipes, which nothing else in the process uses.
//!
//! The package takes the streams when it loads ([`take`]), before any plugin code runs, so
//! even a top-level `console.log` of the plugin module reaches standard error.
//!
//! The reader runs on a thread of its own, so the JavaScript thread stays free to run
//! handlers. When the driver is done, the reader records the exit status and wakes the
//! JavaScript thread, which calls the addon's native exit ([`exit`]) (P10 to P13). That is the
//! normal path. The native exit is `_exit` with the recorded status: it runs no exit handler,
//! no `process.on("exit")` listener and no destructor, so no JavaScript code can change the
//! status and nothing races the runtime's teardown for it. A handler that awaits does not delay
//! the exit.
//!
//! A handler that blocks the JavaScript thread would hold the exit until it returns, past the
//! host's kill. So a deadline thread, started before the wake-up, ends the process the same way
//! with the same status once [`EXIT_GRACE`] has passed. Both paths claim the exit through one
//! atomic, so exactly one of them calls `_exit`, and the claim never waits for the other path
//! or for any teardown.
//!
//! Before the driver returns the status, its `exit` handling waits a bounded time for queued
//! frames to be written. A host that stops reading can outlast that wait, so a frame can be
//! left unwritten, and an end of input or a fatal input error drops the queued frames at once.
//! Output that the runtime still buffers for standard error is lost to `_exit`.

use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use slopvac_plugin::Plugin;

fn blocking(fd: impl AsFd) -> io::Result<()> {
    let flags = fcntl_getfl(&fd)?;
    if flags.contains(OFlags::NONBLOCK) {
        fcntl_setfl(&fd, flags - OFlags::NONBLOCK)?;
    }
    Ok(())
}

/// How long the JavaScript thread has to take the exit before the deadline thread ends the
/// process itself. It is well under the host's two-second kill (plugin-protocol.md, section 3).
pub(crate) const EXIT_GRACE: Duration = Duration::from_millis(500);

/// The frame descriptor between [`take`] and [`serve`]. `None` before the first take and
/// after the serve.
static FRAMES: Mutex<Option<File>> = Mutex::new(None);
/// The driver's exit status, recorded once the driver is done. No exit is claimed before it.
static STATUS: OnceLock<i32> = OnceLock::new();
/// Whether a path has claimed the exit. Only the path that sets it ends the process.
static EXITING: AtomicBool = AtomicBool::new(false);

/// Claim the exit: the driver's status when the driver is done and no other path has claimed
/// it, else `None`. It never waits.
fn claim() -> Option<i32> {
    let status = *STATUS.get()?;
    (!EXITING.swap(true, Ordering::SeqCst)).then_some(status)
}

/// End the process through `hard_exit` with the driver's status, when the driver is done and
/// the deadline thread has not claimed the exit. Otherwise it returns at once: before the
/// driver is done there is no status, and after a claim the claiming path ends the process.
pub(crate) fn exit(hard_exit: fn(i32) -> !) {
    if let Some(status) = claim() {
        hard_exit(status)
    }
}

/// Whether the streams were taken, so a second take or serve does not take stderr's
/// duplicate for frames.
static TAKEN: Mutex<bool> = Mutex::new(false);

/// Take descriptor 1 for frames, once. Later calls do nothing.
pub(crate) fn take() -> io::Result<()> {
    let mut taken = TAKEN.lock().unwrap_or_else(PoisonError::into_inner);
    if *taken {
        return Ok(());
    }
    let frames = slopvac_plugin::take_stdout()?;
    *taken = true;
    *FRAMES.lock().unwrap_or_else(PoisonError::into_inner) = Some(frames);
    Ok(())
}

/// Serve `plugin` on a reader thread. When the driver is done, the reader records the exit
/// status, starts a deadline thread and calls `wake`, which asks the JavaScript thread to call
/// [`exit`]. If no path has claimed the exit after [`EXIT_GRACE`], the deadline thread claims
/// it and calls `hard_exit` with the same status. It takes the streams first if [`take`] has
/// not. A second serve fails: the frame descriptor is gone.
pub(crate) fn serve(
    plugin: Plugin,
    wake: impl FnOnce(i32) + Send + 'static,
    hard_exit: fn(i32) -> !,
) -> io::Result<()> {
    take()?;
    let frames = FRAMES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .ok_or_else(|| io::Error::from(io::ErrorKind::AlreadyExists))?;
    blocking(&frames)?;
    blocking(io::stdin())?;
    std::thread::Builder::new()
        .name("slopvac-reader".to_owned())
        .spawn(move || {
            let code = plugin.serve(io::stdin().lock(), frames);
            // One serve runs per process, so the status is recorded once.
            let _ = STATUS.set(code);
            // The deadline runs apart from the wake-up, so nothing that waits for the
            // JavaScript thread can hold it. A deadline thread that cannot start leaves the
            // normal path as it was.
            let _ = std::thread::Builder::new()
                .name("slopvac-exit-deadline".to_owned())
                .spawn(move || {
                    std::thread::sleep(EXIT_GRACE);
                    exit(hard_exit);
                    // The JavaScript thread claimed the exit and ends the process.
                });
            wake(code);
            // The JavaScript thread or the deadline ends the process; this thread only waits.
            loop {
                std::thread::park();
            }
        })?;
    Ok(())
}
