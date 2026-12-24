//! Work counters for the tests that bound the cost of tagging.
//!
//! Each counter is per thread, so tests that run in parallel do not see one another. The
//! counters exist only with the `work-counters` feature. Without it, the update functions
//! are empty and the compiler removes the calls.

#[cfg(feature = "work-counters")]
mod enabled {
    use std::cell::Cell;

    thread_local! {
        static SECTION: Cell<usize> = const { Cell::new(0) };
        static TEXT: Cell<usize> = const { Cell::new(0) };
        static HEADING: Cell<usize> = const { Cell::new(0) };
        static ADMONITION: Cell<usize> = const { Cell::new(0) };
        static LOOKUP: Cell<usize> = const { Cell::new(0) };
        static BUILD: Cell<usize> = const { Cell::new(0) };
        static MATERIALISED: Cell<usize> = const { Cell::new(0) };
        static NEGATION: Cell<usize> = const { Cell::new(0) };
        static EVIDENCE: Cell<usize> = const { Cell::new(0) };
        static SENTENCE: Cell<usize> = const { Cell::new(0) };
        static GROUP_VISIT: Cell<usize> = const { Cell::new(0) };
        static GROUP_CHECK: Cell<usize> = const { Cell::new(0) };
        static MEMBERSHIP: Cell<usize> = const { Cell::new(0) };
    }

    pub(crate) fn membership(n: usize) {
        MEMBERSHIP.with(|c| c.set(c.get() + n));
    }

    /// Word stems stored or compared to decide whether a sentence is about the guarantee
    /// before it, since the last call.
    #[must_use]
    pub fn take_membership_steps() -> usize {
        MEMBERSHIP.with(|c| c.replace(0))
    }

    pub(crate) fn group_visit(n: usize) {
        GROUP_VISIT.with(|c| c.set(c.get() + n));
    }

    /// Split tags that covering lookups reached in their walks since the last call, whether
    /// the lookup could charge them.
    #[must_use]
    pub fn take_group_visits() -> usize {
        GROUP_VISIT.with(|c| c.replace(0))
    }

    pub(crate) fn group_check(n: usize) {
        GROUP_CHECK.with(|c| c.set(c.get() + n));
    }

    /// Split tags whose pieces covering lookups checked against their ranges since the last
    /// call.
    #[must_use]
    pub fn take_group_checks() -> usize {
        GROUP_CHECK.with(|c| c.replace(0))
    }

    pub(crate) fn sentence(n: usize) {
        SENTENCE.with(|c| c.set(c.get() + n));
    }

    /// Sentence records the fallback splitter built since the last call.
    #[must_use]
    pub fn take_sentences_built() -> usize {
        SENTENCE.with(|c| c.replace(0))
    }

    pub(crate) fn evidence(n: usize) {
        EVIDENCE.with(|c| c.set(c.get() + n));
    }

    /// Bytes of evidence text that tags pushed through a tag sink held in allocations of
    /// their own since the last call. Tags that share the evidence of the tag pushed just
    /// before them add nothing.
    #[must_use]
    pub fn take_evidence_bytes() -> usize {
        EVIDENCE.with(|c| c.replace(0))
    }

    pub(crate) fn negation(n: usize) {
        NEGATION.with(|c| c.set(c.get() + n));
    }

    /// Bytes of text before an enforcement verb examined to decide whether it is negated,
    /// since the last call.
    #[must_use]
    pub fn take_negation_steps() -> usize {
        NEGATION.with(|c| c.replace(0))
    }

    pub(crate) fn materialised(n: usize) {
        MATERIALISED.with(|c| c.set(c.get() + n));
    }

    /// Tags and pieces of tags built through a tag sink since the last call.
    #[must_use]
    pub fn take_materialised_tags() -> usize {
        MATERIALISED.with(|c| c.replace(0))
    }

    pub(crate) fn build(n: usize) {
        BUILD.with(|c| c.set(c.get() + n));
    }

    /// Tags handed to the index structures since the last call: each structure built counts
    /// the tags it was built from.
    #[must_use]
    pub fn take_build_elements() -> usize {
        BUILD.with(|c| c.replace(0))
    }

    pub(crate) fn section(n: usize) {
        SECTION.with(|c| c.set(c.get() + n));
    }

    pub(crate) fn text(n: usize) {
        TEXT.with(|c| c.set(c.get() + n));
    }

    pub(crate) fn heading(n: usize) {
        HEADING.with(|c| c.set(c.get() + n));
    }

    pub(crate) fn admonition(n: usize) {
        ADMONITION.with(|c| c.set(c.get() + n));
    }

    pub(crate) fn lookup(n: usize) {
        LOOKUP.with(|c| c.set(c.get() + n));
    }

    /// Index steps taken to answer context lookups since the last call: binary-search
    /// probes and tree nodes visited.
    #[must_use]
    pub fn take_lookup_steps() -> usize {
        LOOKUP.with(|c| c.replace(0))
    }

    /// Bytes of admonition title matched against an admonition pattern since the last call.
    #[must_use]
    pub fn take_admonition_steps() -> usize {
        ADMONITION.with(|c| c.replace(0))
    }

    /// Bytes of heading text matched against a heading pattern since the last call.
    #[must_use]
    pub fn take_heading_steps() -> usize {
        HEADING.with(|c| c.replace(0))
    }

    /// Blocks examined to find section bounds since the last call.
    #[must_use]
    pub fn take_section_steps() -> usize {
        SECTION.with(|c| c.replace(0))
    }

    /// Positions examined while cleaning sentence text since the last call.
    #[must_use]
    pub fn take_text_steps() -> usize {
        TEXT.with(|c| c.replace(0))
    }
}

#[cfg(feature = "work-counters")]
pub(crate) use enabled::{
    admonition, build, evidence, group_check, group_visit, heading, lookup, materialised,
    membership, negation, section, sentence, text,
};
#[cfg(feature = "work-counters")]
pub use enabled::{
    take_admonition_steps, take_build_elements, take_evidence_bytes, take_group_checks,
    take_group_visits, take_heading_steps, take_lookup_steps, take_materialised_tags,
    take_membership_steps, take_negation_steps, take_section_steps, take_sentences_built,
    take_text_steps,
};

#[cfg(not(feature = "work-counters"))]
#[inline(always)]
pub(crate) fn section(_n: usize) {}

#[cfg(not(feature = "work-counters"))]
#[inline(always)]
pub(crate) fn text(_n: usize) {}

#[cfg(not(feature = "work-counters"))]
#[inline(always)]
pub(crate) fn heading(_n: usize) {}

#[cfg(not(feature = "work-counters"))]
#[inline(always)]
pub(crate) fn admonition(_n: usize) {}

#[cfg(not(feature = "work-counters"))]
#[inline(always)]
pub(crate) fn lookup(_n: usize) {}

#[cfg(not(feature = "work-counters"))]
#[inline(always)]
pub(crate) fn build(_n: usize) {}

#[cfg(not(feature = "work-counters"))]
#[inline(always)]
pub(crate) fn materialised(_n: usize) {}

#[cfg(not(feature = "work-counters"))]
#[inline(always)]
pub(crate) fn negation(_n: usize) {}

#[cfg(not(feature = "work-counters"))]
#[inline(always)]
pub(crate) fn sentence(_n: usize) {}

#[cfg(not(feature = "work-counters"))]
#[inline(always)]
pub(crate) fn group_visit(_n: usize) {}

#[cfg(not(feature = "work-counters"))]
#[inline(always)]
pub(crate) fn group_check(_n: usize) {}

#[cfg(not(feature = "work-counters"))]
#[inline(always)]
pub(crate) fn membership(_n: usize) {}
