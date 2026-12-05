//! The in-flight budget for binary requests (plugin-protocol.md section 5.5.6, step 2).
//!
//! Before the host reads or encodes a file for `binary-extractor/extract`, it reserves the raw
//! bytes, the base64 text and the JSON frame from one budget of 64 MiB that every plugin of the
//! host shares. A reservation waits until it fits, and one larger than the whole budget fails at
//! once. The host gives the bytes back when the frame is written or the request fails: the
//! writer drops the [`Reservation`] after the write, and the call drops it when it returns
//! first, after a write that missed the hook timer has torn the connection down.
//!
//! The host is synchronous, with threads and crossbeam channels and no async runtime, so the
//! budget is a byte count under a [`Mutex`] with a [`Condvar`] from the standard library. An
//! async semaphore such as `tokio::sync::Semaphore::acquire_many` would pull in a runtime that
//! no other part of the host uses.

use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
#[cfg(any(test, feature = "test-support"))]
use std::time::Duration;

use slopvac_extract::MAX_IN_FLIGHT_BYTES;

/// The one budget of the process. Every plugin draws on it, whatever config started it: a
/// production build has no way to make another budget or to hand one to a plugin. Only the
/// `test-support` seams of [`HostConfig`](crate::HostConfig) replace it.
static HOST: LazyLock<Arc<InFlightBudget>> =
    LazyLock::new(|| Arc::new(InFlightBudget::with_capacity(MAX_IN_FLIGHT_BYTES)));

/// The bytes that binary requests hold in flight, shared by every plugin that holds a clone.
#[derive(Debug)]
pub struct InFlightBudget {
    capacity: u64,
    state: Mutex<State>,
    /// Signalled when bytes come back, and in a test build when a request starts to wait.
    changed: Condvar,
}

#[derive(Debug, Default)]
struct State {
    held: u64,
    #[cfg(any(test, feature = "test-support"))]
    counters: Counters,
}

/// What the test seams read. A production build keeps only the bytes held.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Default)]
struct Counters {
    peak: u64,
    waiting: usize,
    waited: u64,
}

/// Why a reservation was not made: it is larger than the whole budget, so it never fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OverCapacity;

impl InFlightBudget {
    fn with_capacity(capacity: u64) -> Self {
        Self {
            capacity,
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
        }
    }

    /// Test seam: a budget of `capacity` bytes, separate from [`InFlightBudget::host`]. A
    /// smaller budget lets a test fill it without allocating 64 MiB.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    #[must_use]
    pub fn new(capacity: u64) -> Self {
        Self::with_capacity(capacity)
    }

    /// The host-wide budget of 64 MiB (67108864 bytes) from section 5.5.5.
    #[must_use]
    pub fn host() -> Arc<Self> {
        Arc::clone(&HOST)
    }

    /// The size of the budget in bytes.
    #[must_use]
    pub fn capacity(&self) -> u64 {
        self.capacity
    }

    /// Test seam: the bytes reserved now.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    #[must_use]
    pub fn held(&self) -> u64 {
        self.lock().held
    }

    /// Test seam: the most bytes reserved at one time.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    #[must_use]
    pub fn peak(&self) -> u64 {
        self.lock().counters.peak
    }

    /// Test seam: how many reservations had to wait for bytes to come back.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    #[must_use]
    pub fn waited(&self) -> u64 {
        self.lock().counters.waited
    }

    /// Test seam: block until at least `n` requests wait for room, or `timeout` passes.
    /// Returns whether they did.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    #[must_use]
    pub fn wait_for_waiters(&self, n: usize, timeout: Duration) -> bool {
        let state = self.lock();
        let (state, _) = self
            .changed
            .wait_timeout_while(state, timeout, |s| s.counters.waiting < n)
            .unwrap_or_else(PoisonError::into_inner);
        state.counters.waiting >= n
    }

    /// Reserve `bytes`, waiting without a bound until they fit (section 5.5.6, step 2). The
    /// hook timer of section 6.3 starts after this returns, so the wait is not counted. A
    /// holder gives its bytes back once its frame is written or its request fails, and that
    /// request runs under its own hook timer, so every wait ends.
    ///
    /// The check and the wait happen under one lock, and a [`Reservation`] gives its bytes
    /// back under the same lock before it wakes every waiter, so no wakeup is lost.
    ///
    /// # Errors
    /// [`OverCapacity`] at once when `bytes` is larger than the whole budget.
    pub(crate) fn reserve(self: &Arc<Self>, bytes: u64) -> Result<Reservation, OverCapacity> {
        if bytes > self.capacity {
            return Err(OverCapacity);
        }
        let fits = |s: &State| s.held.saturating_add(bytes) <= self.capacity;
        let mut state = self.lock();
        if !fits(&state) {
            #[cfg(any(test, feature = "test-support"))]
            {
                state.counters.waiting += 1;
                state.counters.waited += 1;
                self.changed.notify_all();
            }
            state = self
                .changed
                .wait_while(state, |s| !fits(s))
                .unwrap_or_else(PoisonError::into_inner);
            #[cfg(any(test, feature = "test-support"))]
            {
                state.counters.waiting -= 1;
            }
        }
        state.held += bytes;
        #[cfg(any(test, feature = "test-support"))]
        {
            state.counters.peak = state.counters.peak.max(state.held);
        }
        Ok(Reservation {
            budget: Arc::clone(self),
            bytes,
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Test seam: hold the budget's lock, as a request that reserves or gives bytes back does,
    /// until the returned guard drops.
    #[cfg(test)]
    pub(crate) fn hold_lock(&self) -> impl Sized + '_ {
        self.lock()
    }
}

/// Bytes held in an [`InFlightBudget`]. Dropping it gives them back and wakes the requests that
/// wait.
#[derive(Debug)]
pub(crate) struct Reservation {
    budget: Arc<InFlightBudget>,
    bytes: u64,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut state = self.budget.lock();
        state.held -= self.bytes;
        drop(state);
        self.budget.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::expect_used,
        clippy::unwrap_used,
        clippy::panic,
        reason = "test code: a panic is a failed test"
    )]

    use std::thread;

    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn a_reservation_over_the_whole_budget_fails_at_once() {
        let budget = Arc::new(InFlightBudget::new(10));
        assert_eq!(budget.reserve(11).unwrap_err(), OverCapacity);
        assert_eq!(budget.held(), 0);
        assert_eq!(budget.waited(), 0);
    }

    #[test]
    fn a_reservation_that_does_not_fit_waits_for_the_bytes_to_come_back() {
        let budget = Arc::new(InFlightBudget::new(10));
        let first = budget.reserve(6).unwrap();
        thread::scope(|s| {
            let second = s.spawn(|| budget.reserve(6).map(|r| r.bytes));
            assert!(budget.wait_for_waiters(1, LONG), "the second request waits");
            assert_eq!(budget.held(), 6);
            drop(first);
            assert_eq!(second.join().unwrap(), Ok(6));
        });
        assert_eq!(budget.held(), 0);
        assert_eq!(budget.peak(), 6);
        assert_eq!(budget.waited(), 1);
    }

    #[test]
    fn one_release_wakes_every_waiter_that_now_fits() {
        // A wakeup that reached one waiter only would leave the others asleep with room free.
        let budget = Arc::new(InFlightBudget::new(9));
        let full = budget.reserve(9).unwrap();
        thread::scope(|s| {
            let waiters: Vec<_> = (0..3)
                .map(|_| s.spawn(|| budget.reserve(3).map(|r| r.bytes)))
                .collect();
            assert!(budget.wait_for_waiters(3, LONG), "all three wait");
            drop(full);
            for waiter in waiters {
                assert_eq!(waiter.join().unwrap(), Ok(3));
            }
        });
        assert_eq!(budget.held(), 0);
        assert_eq!(budget.peak(), 9);
        assert_eq!(budget.waited(), 3);
    }

    #[test]
    fn reservations_that_fit_together_do_not_wait() {
        let budget = Arc::new(InFlightBudget::new(10));
        let a = budget.reserve(4).unwrap();
        let b = budget.reserve(6).unwrap();
        assert_eq!(budget.held(), 10);
        drop((a, b));
        assert_eq!(budget.held(), 0);
        assert_eq!(budget.peak(), 10);
        assert_eq!(budget.waited(), 0);
    }
}
