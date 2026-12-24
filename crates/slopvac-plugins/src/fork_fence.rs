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
//! Writers do not wait for each other.
//!
//! A spawn that does not go through [`spawn`], such as one in another crate of the same process,
//! is outside the fence. For such a fork, the launcher tries the start of a busy file again for
//! a short while.

use std::io;
use std::process::{Child, Command};
use std::sync::{PoisonError, RwLock, RwLockReadGuard};

/// Shared while an executable file is open for writing, exclusive during a spawn. It guards no
/// data, so a poisoned fence is still a fence.
static FENCE: RwLock<()> = RwLock::new(());

/// Hold this while an executable file is open for writing, and drop it once the file is closed.
pub(crate) fn writing() -> RwLockReadGuard<'static, ()> {
    FENCE.read().unwrap_or_else(PoisonError::into_inner)
}

/// Spawn `cmd` while no executable file is open for writing under [`writing`].
///
/// # Errors
/// The error of [`Command::spawn`].
pub(crate) fn spawn(cmd: &mut Command) -> io::Result<Child> {
    let _fenced = FENCE.write().unwrap_or_else(PoisonError::into_inner);
    cmd.spawn()
}
