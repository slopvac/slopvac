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
    /// The time the deadline started. The deadline compares the time elapsed since then with
    /// `limit`, so no end instant has to fit an [`Instant`].
    started: Instant,
}

impl Deadline {
    /// A deadline `limit` after the current time of `clock`.
    #[must_use]
    pub fn start(clock: &'static dyn Clock, limit: Duration) -> Self {
        Self {
            clock,
            limit,
            started: clock.now(),
        }
    }

    /// Whether the time elapsed on the clock since the start has reached the limit.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.clock.now().saturating_duration_since(self.started) >= self.limit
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
            .field("started", &self.started)
            .finish_non_exhaustive()
    }
}

/// Two deadlines are equal when they start at the same time with the same limit, whatever
/// clock each reads.
impl PartialEq for Deadline {
    fn eq(&self, other: &Self) -> bool {
        self.limit == other.limit && self.started == other.started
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

    /// The clock jumps one hour after the start. A limit of exactly one hour has passed, and
    /// the largest limit, whose end no [`Instant`] can hold, compares by elapsed time and has
    /// not passed.
    #[rstest]
    #[case::at_the_limit(Duration::from_secs(3600), true)]
    #[case::just_past_the_jump(Duration::from_secs(3600) + Duration::from_nanos(1), false)]
    #[case::the_largest_limit(Duration::MAX, false)]
    fn a_deadline_compares_the_elapsed_time_with_its_limit(
        #[case] limit: Duration,
        #[case] passed: bool,
    ) {
        assert_eq!(Deadline::start(leak(1), limit).passed(), passed);
    }

    #[rstest]
    #[case::contract(EXTRACT_DEADLINE, 30_000)]
    #[case::sub_millisecond(Duration::from_micros(1_500), 1)]
    fn the_limit_is_in_whole_milliseconds(#[case] limit: Duration, #[case] ms: u64) {
        assert_eq!(Deadline::start(leak(0), limit).limit_ms(), ms);
    }
}
