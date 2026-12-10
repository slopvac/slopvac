//! The messages `slopvac-extract` reports: why the validator rejected an extractor's output.
//!
//! [`ExtractText`] holds the sentences with parameters and [`ExtractPhrase`] the fixed
//! descriptions of a bad field. The binary registers both through [`message_entries`] and
//! [`phrase_entries`]. No message holds document text: they name only positions, budget
//! names and numbers.

use slopvac_messages::{Catalog, Entry};

/// A sentence about rejected extractor output.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum ExtractText {
    /// An `extracted` result with no segments.
    #[code("extract-invalid-no-segments")]
    #[text("the result is extracted but has no segments")]
    NoSegments,
    /// An `empty` or `no-source` result with segments.
    #[code("extract-invalid-segments-not-allowed")]
    #[text("the result is {outcome} but has segments")]
    SegmentsNotAllowed { outcome: String },
    /// A `no-source` result that lists skipped content.
    #[code("extract-invalid-unsupported-not-allowed")]
    #[text("the result is no-source but lists skipped content")]
    UnsupportedNotAllowed,
    /// A segment field breaks its rule.
    #[code("extract-invalid-segment-field")]
    #[text("segment {ordinal}: {fault}")]
    SegmentField {
        #[count]
        ordinal: usize,
        fault: String,
    },
    /// A skipped-content entry breaks a field rule.
    #[code("extract-invalid-unsupported-field")]
    #[text("skipped-content entry {ordinal}: {fault}")]
    UnsupportedField {
        #[count]
        ordinal: usize,
        fault: String,
    },
    /// Two segments share a part and a locator.
    #[code("extract-invalid-duplicate-segment")]
    #[text("segment {ordinal} has the same part and locator as segment {first}")]
    DuplicateSegment {
        #[count]
        ordinal: usize,
        #[count]
        first: usize,
    },
    /// Two segments in different parts share a locator.
    #[code("extract-invalid-duplicate-locator")]
    #[text("segment {ordinal} has the same locator as segment {first} in another part")]
    DuplicateLocator {
        #[count]
        ordinal: usize,
        #[count]
        first: usize,
    },
    /// A budget error names a listed budget with a limit the table does not give it.
    #[code("extract-invalid-budget-limit")]
    #[text("the {budget} budget error gives limit {limit}, which is not the value of that budget")]
    BudgetLimit {
        budget: String,
        #[count]
        limit: u64,
    },
    /// A decline reason outside the closed list.
    #[code("extract-invalid-decline-reason")]
    #[text("the reason for declining the document is not one the protocol lists")]
    DeclineReason,
    /// The output breached a budget.
    #[code("extract-budget-exceeded")]
    #[text("the output exceeds the {budget} budget of {limit}")]
    BudgetExceeded {
        budget: String,
        #[count]
        limit: u64,
    },
}

/// The fixed description of a field that breaks its rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Catalog)]
pub(crate) enum ExtractPhrase {
    /// An empty part.
    #[code("extract-fault-part-empty")]
    #[text("the part is empty")]
    PartEmpty,
    /// A part with a control or bidirectional control character.
    #[code("extract-fault-part-character")]
    #[text("the part holds a control or bidirectional control character")]
    PartCharacter,
    /// An empty locator.
    #[code("extract-fault-locator-empty")]
    #[text("the locator is empty")]
    LocatorEmpty,
    /// A locator with a control or bidirectional control character.
    #[code("extract-fault-locator-character")]
    #[text("the locator holds a control or bidirectional control character")]
    LocatorCharacter,
    /// A span whose start is after its end.
    #[code("extract-fault-span-reversed")]
    #[text("the span starts after it ends")]
    SpanReversed,
    /// A span that ends after the file.
    #[code("extract-fault-span-beyond-file")]
    #[text("the span ends after the last byte of the file")]
    SpanBeyondFile,
    /// Empty text.
    #[code("extract-fault-text-empty")]
    #[text("the text is empty")]
    TextEmpty,
    /// A context that is not a context tag.
    #[code("extract-fault-context")]
    #[text("the context is not a lower-case slug")]
    Context,
    /// A role that is not a slug.
    #[code("extract-fault-role")]
    #[text("the role is not a lower-case slug")]
    Role,
    /// A role longer than its cap.
    #[code("extract-fault-role-length")]
    #[text("the role is longer than 64 characters")]
    RoleLength,
    /// A kind outside the closed set.
    #[code("extract-fault-kind")]
    #[text("the kind is not resource or element")]
    Kind,
    /// An empty media type.
    #[code("extract-fault-media-type-empty")]
    #[text("the media type is empty")]
    MediaTypeEmpty,
    /// A media type longer than its cap.
    #[code("extract-fault-media-type-length")]
    #[text("the media type is longer than 1024 characters")]
    MediaTypeLength,
}

/// The entries of the sentence catalog.
#[must_use]
pub fn message_entries() -> &'static [Entry] {
    ExtractText::entries()
}

/// The entries of the field-fault phrases.
#[must_use]
pub fn phrase_entries() -> &'static [Entry] {
    ExtractPhrase::entries()
}
