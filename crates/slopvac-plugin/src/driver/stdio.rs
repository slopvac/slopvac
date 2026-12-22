//! Who owns descriptor 1: the driver, at the descriptor level (sdk-core-model design,
//! section 2). Frames go to a private duplicate of the original standard output, and
//! descriptor 1 points at standard error, so no byte that a handler, a library or a child
//! process writes to stdout reaches the frame stream (P14).

use std::io;

/// Take standard output for frames, as [`Plugin::run`](crate::Plugin::run) does before it
/// serves. A binding that calls [`Plugin::serve`](crate::Plugin::serve) itself passes the
/// returned file as its output.
///
/// It flushes Rust's stdout buffer, duplicates descriptor 1 with close-on-exec, so a child
/// process never inherits the frame stream, and points descriptor 1 at standard error. From
/// then on every write to descriptor 1, by this process or a child that inherits it, reaches
/// standard error. Call it once, before any handler runs.
///
/// # Errors
/// The `dup` or `dup2` failure.
#[cfg(unix)]
pub fn take_stdout() -> io::Result<std::fs::File> {
    use std::io::Write;
    use std::os::fd::AsFd;

    io::stdout().flush()?;
    let frames = io::stdout().as_fd().try_clone_to_owned()?;
    rustix::stdio::dup2_stdout(io::stderr().as_fd())?;
    Ok(std::fs::File::from(frames))
}

/// Without `dup2` the descriptor stays shared: a handler that writes to stdout corrupts the
/// stream. Native Windows is out of scope for 3.0.
#[cfg(not(unix))]
pub(super) fn take_stdout() -> io::Result<io::Stdout> {
    Ok(io::stdout())
}
