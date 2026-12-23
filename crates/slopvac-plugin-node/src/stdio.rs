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
//! handlers. When the driver is done, the reader hands the exit status to the JavaScript
//! thread, which ends the process with `process.exit` (P10 to P13). That is the normal path:
//! a native thread that calls `exit` while the JavaScript runtime runs races the runtime's own
//! teardown, which aborted the process or lost the status. A handler that awaits does not
//! delay the exit.
//!
//! A handler that blocks the JavaScript thread would hold the exit until it returns, past the
//! host's kill. So a deadline thread, started before the hand-over, ends the process with the
//! same status through `_exit` once [`EXIT_GRACE`] has passed. `_exit` runs no exit handler
//! and no destructor, so it never races the runtime's teardown for the status. It can cut a
//! late teardown short, which then loses only what that teardown had left to do: the driver
//! has already written and flushed every frame.

use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::sync::{Mutex, PoisonError};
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

/// Serve `plugin` on a reader thread. When the driver is done, the reader starts a deadline
/// thread and passes the exit status to `exit`, which hands it to the JavaScript thread. If the
/// process still runs after [`EXIT_GRACE`], the deadline thread calls `hard_exit` with the same
/// status. It takes the streams first if [`take`] has not. A second serve fails: the frame
/// descriptor is gone.
pub(crate) fn serve(
    plugin: Plugin,
    exit: impl FnOnce(i32) + Send + 'static,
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
            // The deadline runs apart from the hand-over, so nothing that waits for the
            // JavaScript thread can hold it. A deadline thread that cannot start leaves the
            // normal path as it was.
            let _ = std::thread::Builder::new()
                .name("slopvac-exit-deadline".to_owned())
                .spawn(move || {
                    std::thread::sleep(EXIT_GRACE);
                    hard_exit(code)
                });
            exit(code);
            // The JavaScript thread or the deadline ends the process; this thread only waits.
            loop {
                std::thread::park();
            }
        })?;
    Ok(())
}
