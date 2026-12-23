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
//! thread, which ends the process with `process.exit` (P10 to P13). The reader never ends the
//! process itself: a native thread that calls `exit` while the JavaScript runtime runs races
//! the runtime's own teardown, which aborted the process or lost the status. A handler that
//! awaits does not delay the exit; one that blocks the JavaScript thread delays it until it
//! returns.

use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::sync::{Mutex, PoisonError};

use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use slopvac_plugin::Plugin;

fn blocking(fd: impl AsFd) -> io::Result<()> {
    let flags = fcntl_getfl(&fd)?;
    if flags.contains(OFlags::NONBLOCK) {
        fcntl_setfl(&fd, flags - OFlags::NONBLOCK)?;
    }
    Ok(())
}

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

/// Serve `plugin` on a reader thread, which passes the exit status to `exit` when the driver
/// is done and then waits for the process to end. It takes the streams first if [`take`] has
/// not. A second serve fails: the frame descriptor is gone.
pub(crate) fn serve(plugin: Plugin, exit: impl FnOnce(i32) + Send + 'static) -> io::Result<()> {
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
            exit(code);
            // The JavaScript thread ends the process; this thread only waits for it.
            loop {
                std::thread::park();
            }
        })?;
    Ok(())
}
