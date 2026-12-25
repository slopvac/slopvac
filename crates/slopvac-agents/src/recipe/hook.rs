//! The stage hook: a test seam that runs at each named step of a recipe write or removal.
//!
//! It exists only in a build with the `test-support` feature, which only a dev-dependency turns
//! on, so a release build carries no hook and reads no variable for it. In such a build,
//! `SLOPVAC_TEST_SETUP_HOOK` names an executable that runs as `<hook> <point> <path>` in the
//! project root, right after the named step and, for a journal step, after the journal file is
//! synced. Exit status 99 ends the process at once, as a crash would. The hook runs without the
//! variable, so a nested run does not recurse.

use std::path::Path;

/// An in-process hook, called as `(point, path)`.
#[cfg(test)]
type InProcess = Box<dyn FnMut(&str, &str)>;

#[cfg(test)]
thread_local! {
    /// The in-process hook of this thread's unit tests.
    static IN_PROCESS: std::cell::RefCell<Option<InProcess>> =
        const { std::cell::RefCell::new(None) };
}

/// Run `hook` at every point of this thread's recipe steps until [`clear`]. For unit tests,
/// which cannot set the process environment.
#[cfg(test)]
pub(crate) fn set(hook: impl FnMut(&str, &str) + 'static) {
    IN_PROCESS.set(Some(Box::new(hook)));
}

/// Drop this thread's in-process hook.
#[cfg(test)]
pub(crate) fn clear() {
    IN_PROCESS.set(None);
}

/// Run the hook at `point` of `path`, in a build with the test seams.
#[cfg(any(test, feature = "test-support"))]
pub(super) fn point(root: &Path, point: &str, path: &str) {
    #[cfg(test)]
    IN_PROCESS.with_borrow_mut(|hook| {
        if let Some(hook) = hook {
            hook(point, path);
        }
    });
    #[cfg(feature = "test-support")]
    env_hook(root, point, path);
    #[cfg(not(feature = "test-support"))]
    let _ = root;
}

/// Run the executable that `SLOPVAC_TEST_SETUP_HOOK` names at `point` of `path`.
#[cfg(feature = "test-support")]
fn env_hook(root: &Path, point: &str, path: &str) {
    const VAR: &str = "SLOPVAC_TEST_SETUP_HOOK";
    let Some(hook) = std::env::var_os(VAR) else {
        return;
    };
    let status = slopvac_fs::fork_fence::status(
        std::process::Command::new(hook)
            .arg(point)
            .arg(path)
            .current_dir(root)
            .env_remove(VAR),
    );
    if status.is_ok_and(|s| s.code() == Some(99)) {
        #[expect(
            clippy::exit,
            reason = "the test seam stops the process as a crash would"
        )]
        std::process::exit(99);
    }
}

/// No hook: a build without the test seams runs every step without a pause.
#[cfg(not(any(test, feature = "test-support")))]
#[inline]
pub(super) fn point(_root: &Path, _point: &str, _path: &str) {}
