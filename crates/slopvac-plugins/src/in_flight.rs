//! The in-flight budget for binary requests (plugin-protocol.md section 5.5.6, step 2).
//!
//! Before the host reads or encodes a file for `binary-extractor/extract`, it reserves the raw
//! bytes, the base64 text and the JSON frame from one budget of 64 MiB that every plugin of the
//! host shares. A reservation waits until it fits, and one larger than the whole budget fails at
//! once. The host gives the bytes back when the frame is written or the request fails: the
//! [`Reservation`] travels with the frame to the writer, which drops it after the write.
//!
//! The host is synchronous, with threads and crossbeam channels and no async runtime, so the
//! budget is a byte count under a [`Mutex`] with a [`Condvar`] from the standard library. An
//! async semaphore such as `tokio::sync::Semaphore::acquire_many` would pull in a runtime that
//! no other part of the host uses.

use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use slopvac_extract::MAX_IN_FLIGHT_BYTES;

/// The one budget of the process. [`HostConfig::default`](crate::HostConfig) hands it to every
/// config, so plugins started from separate configs still share it.
static HOST: LazyLock<Arc<InFlightBudget>> =
    LazyLock::new(|| Arc::new(InFlightBudget::new(MAX_IN_FLIGHT_BYTES)));

/// The bytes that binary requests hold in flight, shared by every plugin that holds a clone.
#[derive(Debug)]
pub struct InFlightBudget {
    capacity: u64,
    state: Mutex<State>,
    /// Signalled when bytes come back and when a request starts to wait.
    changed: Condvar,
}

#[derive(Debug, Default)]
struct State {
    held: u64,
    peak: u64,
    waiting: usize,
    waited: u64,
}

/// Why a reservation was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    /// The reservation is larger than the whole budget, so it never fits.
    OverCapacity,
    /// The deadline passed before the reservation fitted.
    Deadline,
}

impl InFlightBudget {
    /// A budget of `capacity` bytes. Production uses [`InFlightBudget::host`]; a smaller
    /// budget lets a test fill it without allocating 64 MiB.
    #[must_use]
    pub fn new(capacity: u64) -> Self {
        Self {
            capacity,
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
        }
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

    /// The bytes reserved now.
    #[must_use]
    pub fn held(&self) -> u64 {
        self.lock().held
    }

    /// The most bytes reserved at one time.
    #[must_use]
    pub fn peak(&self) -> u64 {
        self.lock().peak
    }

    /// How many reservations had to wait for bytes to come back.
    #[must_use]
    pub fn waited(&self) -> u64 {
        self.lock().waited
    }

    /// Test seam: block until at least `n` requests wait for room, or `timeout` passes.
    /// Returns whether they did.
    #[doc(hidden)]
    #[must_use]
    pub fn wait_for_waiters(&self, n: usize, timeout: Duration) -> bool {
        let state = self.lock();
        let (state, _) = self
            .changed
            .wait_timeout_while(state, timeout, |s| s.waiting < n)
            .unwrap_or_else(PoisonError::into_inner);
        state.waiting >= n
    }

    /// Reserve `bytes`, waiting until they fit or `deadline` passes.
    ///
    /// # Errors
    /// [`Refused::OverCapacity`] at once when `bytes` is larger than the whole budget, and
    /// [`Refused::Deadline`] when the deadline passes first.
    pub(crate) fn reserve(
        self: &Arc<Self>,
        bytes: u64,
        deadline: Instant,
    ) -> Result<Reservation, Refused> {
        if bytes > self.capacity {
            return Err(Refused::OverCapacity);
        }
        let fits = |s: &State| s.held.saturating_add(bytes) <= self.capacity;
        let mut state = self.lock();
        if !fits(&state) {
            state.waiting += 1;
            state.waited += 1;
            self.changed.notify_all();
            while !fits(&state) {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    state.waiting -= 1;
                    return Err(Refused::Deadline);
                }
                state = self
                    .changed
                    .wait_timeout(state, left)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            state.waiting -= 1;
        }
        state.held += bytes;
        state.peak = state.peak.max(state.held);
        Ok(Reservation {
            budget: Arc::clone(self),
            bytes,
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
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

    fn later() -> Instant {
        Instant::now() + LONG
    }

    #[test]
    fn a_reservation_over_the_whole_budget_fails_at_once() {
        let budget = Arc::new(InFlightBudget::new(10));
        assert_eq!(
            budget.reserve(11, later()).unwrap_err(),
            Refused::OverCapacity
        );
        assert_eq!(budget.held(), 0);
        assert_eq!(budget.waited(), 0);
    }

    #[test]
    fn a_reservation_that_does_not_fit_waits_for_the_bytes_to_come_back() {
        let budget = Arc::new(InFlightBudget::new(10));
        let first = budget.reserve(6, later()).unwrap();
        thread::scope(|s| {
            let second = s.spawn(|| budget.reserve(6, later()).map(|r| r.bytes));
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
    fn a_reservation_that_never_fits_in_time_gives_up_at_the_deadline() {
        let budget = Arc::new(InFlightBudget::new(10));
        let _held = budget.reserve(10, later()).unwrap();
        let refused = budget.reserve(1, Instant::now()).unwrap_err();
        assert_eq!(refused, Refused::Deadline);
        assert_eq!(budget.held(), 10);
        assert!(!budget.wait_for_waiters(1, Duration::ZERO), "nobody waits");
    }

    #[test]
    fn reservations_that_fit_together_do_not_wait() {
        let budget = Arc::new(InFlightBudget::new(10));
        let a = budget.reserve(4, later()).unwrap();
        let b = budget.reserve(6, later()).unwrap();
        assert_eq!(budget.held(), 10);
        drop((a, b));
        assert_eq!(budget.held(), 0);
        assert_eq!(budget.peak(), 10);
        assert_eq!(budget.waited(), 0);
    }
}
