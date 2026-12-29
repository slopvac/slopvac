//! A work counter for tests that bound the cost of mapping projected text to source.
//!
//! The counter exists only with the `test-counters` feature, so ordinary builds carry no
//! shared atomic.

#[cfg(feature = "test-counters")]
static SCAN_WORK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The units of work done so far in this process to map projected text to source: one for
/// each token looked at, and one for each byte of projected text counted to turn a byte
/// offset into a code point offset. A test that lints documents of doubling size and reads
/// the difference shows whether the mapping does work in proportion to the text or to its
/// square.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn scan_work() -> usize {
    SCAN_WORK.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(feature = "test-counters")]
pub(crate) fn count_scan(units: usize) {
    SCAN_WORK.fetch_add(units, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(not(feature = "test-counters"))]
pub(crate) fn count_scan(_units: usize) {}

#[cfg(feature = "test-counters")]
static CDATA_WORK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The CDATA ranges looked at so far in this process to find whether text of an HTML fix
/// view sits in CDATA. A test that builds views of doubling size and reads the difference
/// shows whether the lookup does work in proportion to the text or to its square.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn cdata_work() -> usize {
    CDATA_WORK.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(feature = "test-counters")]
pub(crate) fn count_cdata(units: usize) {
    CDATA_WORK.fetch_add(units, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(not(feature = "test-counters"))]
pub(crate) fn count_cdata(_units: usize) {}

#[cfg(feature = "test-counters")]
static MARKER_WORK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The lines and code block ranges looked at so far in this process to find standalone marker
/// lines. A test that scans documents of doubling size and reads the difference shows whether
/// the scan does work in proportion to the text or to its square.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn marker_work() -> usize {
    MARKER_WORK.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(feature = "test-counters")]
pub(crate) fn count_marker(units: usize) {
    MARKER_WORK.fetch_add(units, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(not(feature = "test-counters"))]
pub(crate) fn count_marker(_units: usize) {}

#[cfg(feature = "test-counters")]
static PROJECTION_INDEXES_BUILT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// The indexes of projection tokens that [`crate::ByteMapper`] built so far in this process.
/// A test that lints many matches in one projection reads the difference to see whether the
/// matches share one index or build one each.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn projection_indexes_built() -> usize {
    PROJECTION_INDEXES_BUILT.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(feature = "test-counters")]
pub(crate) fn count_projection_index_built() {
    PROJECTION_INDEXES_BUILT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(not(feature = "test-counters"))]
pub(crate) const fn count_projection_index_built() {}
