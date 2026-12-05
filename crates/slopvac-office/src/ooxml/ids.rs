//! The set of identifiers that the locators of one part have used, with the work counter
//! that the tests use to bound its probes.

use std::collections::HashSet;

#[cfg(test)]
thread_local! {
    /// The id probes and comparisons made so far, for the tests that bound them.
    pub(crate) static WORK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Count one id probe or comparison. A no-op outside tests.
#[cfg_attr(
    not(test),
    expect(
        clippy::missing_const_for_fn,
        reason = "the test build updates a thread-local counter"
    )
)]
fn work() {
    #[cfg(test)]
    WORK.with(|w| w.set(w.get().saturating_add(1)));
}

/// An id that a locator of the part used. Each comparison of two ids counts as [`work`].
#[derive(Debug)]
struct Id(String);

impl PartialEq for Id {
    fn eq(&self, other: &Self) -> bool {
        work();
        self.0 == other.0
    }
}

impl Eq for Id {}

impl std::hash::Hash for Id {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

/// The ids that one part's locators have used. Claiming an id is one hash probe, so the
/// work over a part grows with its size and no id is compared with every earlier one.
#[derive(Debug, Default)]
pub(crate) struct IdSet(HashSet<Id>);

impl IdSet {
    /// Claim `id`: true when no earlier claim of this set used it.
    pub(crate) fn claim(&mut self, id: &str) -> bool {
        work();
        self.0.insert(Id(id.to_owned()))
    }
}
