//! A test seam for the directory sync of an atomic write.
//!
//! A real directory sync cannot be made to fail from a test, so a test plans the failure here.
//! The plan is thread-local and counted, so tests that run in parallel do not see each other's.
//! Only this crate's tests and the `test-support` feature compile it; a release build has no
//! hook.

use std::cell::Cell;

thread_local! {
    /// `(syncs that succeed first, syncs that then fail, OS code)` for this thread.
    static SYNC_FAILURE: Cell<Option<(usize, usize, i32)>> = const { Cell::new(None) };
}

/// Fail `times` directory syncs of this thread with the OS error `code`, after `skip` syncs
/// that succeed. A write syncs the directory that gained a directory, if any, and then the
/// directory that holds the destination, after the rename.
pub fn fail_directory_sync(skip: usize, times: usize, code: i32) {
    SYNC_FAILURE.set((times > 0).then_some((skip, times, code)));
}

/// Drop a planned failure that did not happen.
pub fn clear_directory_sync() {
    SYNC_FAILURE.set(None);
}

/// Called by `sync_dir`: fail with the planned OS code once the countdown reaches zero.
pub(crate) fn inject_sync_failure() -> std::io::Result<()> {
    SYNC_FAILURE.with(|plan| match plan.get() {
        Some((0, times, code)) => {
            plan.set(if times > 1 {
                Some((0, times - 1, code))
            } else {
                None
            });
            Err(std::io::Error::from_raw_os_error(code))
        }
        Some((skip, times, code)) => {
            plan.set(Some((skip - 1, times, code)));
            Ok(())
        }
        None => Ok(()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zero_count_plan_clears_the_plan_and_fails_nothing() {
        fail_directory_sync(0, 0, 28);
        assert!(inject_sync_failure().is_ok());
        fail_directory_sync(0, 1, 28);
        fail_directory_sync(0, 0, 28);
        assert!(inject_sync_failure().is_ok());
    }

    #[test]
    fn a_plan_of_one_fails_once() {
        fail_directory_sync(0, 1, 28);
        assert!(inject_sync_failure().is_err());
        assert!(inject_sync_failure().is_ok());
    }
}
