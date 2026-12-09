//! The cooperative deadline of a first-party extractor.
//!
//! A first-party extractor runs in the host process, so the host cannot kill it. It checks a
//! [`Deadline`] between the parts of a container instead and stops when the deadline has
//! passed (plugin-protocol.md section 5.5.5, threat-model.md control C9). One large part can
//! run past the deadline; the size and ratio limits bound that part.
//!
//! The deadline reads time from a [`Clock`], so a test can move time without waiting.

use std::fmt;
use std::time::{Duration, Instant};

/// The time a first-party extractor gets for one document: the 30 s hook timeout of
/// plugin-protocol.md section 6.3, which section 5.5.5 applies to every binary extractor.
pub const EXTRACT_DEADLINE: Duration = Duration::from_secs(30);

/// The `data.budget` name of a passed deadline. Its `data.limit` is in milliseconds.
pub const DEADLINE_BUDGET: &str = "deadline";

/// A source of monotonic time.
pub trait Clock: fmt::Debug + Send + Sync {
    /// The current time.
    fn now(&self) -> Instant;
}

/// The system's monotonic clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// The time by which an extraction must stop, read from a [`Clock`].
#[derive(Clone, Copy)]
pub struct Deadline {
    clock: &'static dyn Clock,
    limit: Duration,
    /// `None` when the end does not fit an [`Instant`], so the deadline never passes.
    at: Option<Instant>,
}

impl Deadline {
    /// A deadline `limit` after the current time of `clock`.
    #[must_use]
    pub fn start(clock: &'static dyn Clock, limit: Duration) -> Self {
        Self {
            clock,
            limit,
            at: clock.now().checked_add(limit),
        }
    }

    /// Whether the current time of the clock has reached the deadline.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.at.is_some_and(|at| self.clock.now() >= at)
    }

    /// The time the deadline allows, in whole milliseconds: the `data.limit` of
    /// [`DEADLINE_BUDGET`].
    #[must_use]
    pub fn limit_ms(&self) -> u64 {
        u64::try_from(self.limit.as_millis()).unwrap_or(u64::MAX)
    }
}

impl fmt::Debug for Deadline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Deadline")
            .field("limit", &self.limit)
            .field("at", &self.at)
            .finish_non_exhaustive()
    }
}

/// Two deadlines are equal when they end at the same time with the same limit, whatever
/// clock each reads.
impl PartialEq for Deadline {
    fn eq(&self, other: &Self) -> bool {
        self.limit == other.limit && self.at == other.at
    }
}

impl Eq for Deadline {}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    use rstest::rstest;

    use super::{Clock, Deadline, EXTRACT_DEADLINE};

    /// A clock that stands at a fixed time for its first `still` readings, then jumps one
    /// hour ahead.
    #[derive(Debug)]
    struct Jumping {
        still: u32,
        reads: AtomicU32,
        base: OnceLock<Instant>,
    }

    impl Clock for Jumping {
        fn now(&self) -> Instant {
            let base = *self.base.get_or_init(Instant::now);
            if self.reads.fetch_add(1, Ordering::Relaxed) < self.still {
                base
            } else {
                base + Duration::from_secs(3600)
            }
        }
    }

    fn leak(still: u32) -> &'static Jumping {
        Box::leak(Box::new(Jumping {
            still,
            reads: AtomicU32::new(0),
            base: OnceLock::new(),
        }))
    }

    #[rstest]
    #[case::before_the_jump(2, false)]
    #[case::after_the_jump(1, true)]
    fn a_deadline_passes_once_the_clock_reaches_it(#[case] still: u32, #[case] passed: bool) {
        let deadline = Deadline::start(leak(still), EXTRACT_DEADLINE);
        assert_eq!(deadline.passed(), passed);
    }

    #[rstest]
    #[case::contract(EXTRACT_DEADLINE, 30_000)]
    #[case::sub_millisecond(Duration::from_micros(1_500), 1)]
    fn the_limit_is_in_whole_milliseconds(#[case] limit: Duration, #[case] ms: u64) {
        assert_eq!(Deadline::start(leak(0), limit).limit_ms(), ms);
    }
}
