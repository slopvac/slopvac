//! The rules of a binary extractor's outcome (plugin-protocol.md sections 5.5.3 to 5.5.5):
//! the budgets first, then the shape of the outcome, then every field.

use std::collections::HashMap;

use thiserror::Error;

use super::budget::{
    BudgetName, MAX_ESCAPED_LOCATOR_CHARS, MAX_LOCATOR_CHARS, MAX_MEDIA_TYPE_CHARS, MAX_PART_CHARS,
    MAX_ROLE_CHARS, MAX_SEGMENTS, MAX_TEXT_BYTES,
};
use super::locator::escaped_len;
use crate::reply::{Span, is_kebab};

/// The values a segment `kind` may take: what its locator names (section 5.5.3).
pub const ORIGIN_KINDS: &[&str] = &["resource", "element"];

/// The outcome of an extractor that read the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ReadOutcome {
    /// The file holds prose: one or more segments.
    Extracted,
    /// A valid file with no prose: no segments.
    Empty,
    /// A valid container with no embedded source: no segments and no skipped content.
    NoSource,
}

impl ReadOutcome {
    /// The wire spelling of `outcome`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Extracted => "extracted",
            Self::Empty => "empty",
            Self::NoSource => "no-source",
        }
    }
}

/// The fields of one segment that [`check_extraction`] reads.
pub trait SegmentFields {
    /// The container member that holds the text.
    fn part(&self) -> &str;
    /// The place of the text inside the part.
    fn locator(&self) -> &str;
    /// Physical provenance, a byte range into the decoded file.
    fn span(&self) -> Span;
    /// The extracted prose.
    fn text(&self) -> &str;
    /// The context tag.
    fn context(&self) -> &str;
    /// The structural role.
    fn role(&self) -> &str;
    /// What the locator names, as sent, or `None` when the extractor sends no kind.
    fn kind(&self) -> Option<&str>;
}

/// The fields of one skipped-content entry that [`check_extraction`] reads.
pub trait UnsupportedFields {
    /// The container member.
    fn part(&self) -> &str;
    /// The place inside the part, when the extractor names one.
    fn locator(&self) -> Option<&str>;
    /// The content type the container declares for it, when it declares one.
    fn media_type(&self) -> Option<&str>;
}

/// A field of a segment or skipped-content entry that breaks its rule.
/// The list is closed so that a reader that renders a fault handles every one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FieldFault {
    /// The part is empty.
    PartEmpty,
    /// The part holds a control or bidirectional control character.
    PartCharacter,
    /// The locator is empty.
    LocatorEmpty,
    /// The locator holds a control or bidirectional control character.
    LocatorCharacter,
    /// The span starts after it ends.
    SpanReversed,
    /// The span ends after the last byte of the file.
    SpanBeyondFile,
    /// The text is empty.
    TextEmpty,
    /// The context is not a context tag.
    Context,
    /// The role is not a lower-case slug.
    Role,
    /// The role is longer than [`MAX_ROLE_CHARS`].
    RoleLength,
    /// The kind is not one of [`ORIGIN_KINDS`].
    Kind,
    /// The media type is empty.
    MediaTypeEmpty,
    /// The media type is longer than [`MAX_MEDIA_TYPE_CHARS`].
    MediaTypeLength,
}

/// Why an outcome breaks a rule of section 5.5.3 or 5.5.4. An ordinal is the 1-based position
/// in the outcome's list, in reading order. The list is closed so that a reader that renders a
/// reason handles every one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractionInvalid {
    /// An `extracted` outcome has no segments.
    NoSegments,
    /// An `empty` or `no-source` outcome has segments.
    SegmentsNotAllowed(ReadOutcome),
    /// A `no-source` outcome lists skipped content.
    UnsupportedNotAllowed,
    /// A segment field breaks its rule.
    Segment {
        /// The segment's position.
        ordinal: usize,
        /// The broken rule.
        fault: FieldFault,
    },
    /// A skipped-content field breaks its rule.
    Unsupported {
        /// The entry's position.
        ordinal: usize,
        /// The broken rule.
        fault: FieldFault,
    },
    /// Two segments share a part and a locator.
    DuplicateSegment {
        /// The later segment.
        ordinal: usize,
        /// The earlier one.
        first: usize,
    },
    /// Two segments in different parts share a locator, which the report's `origin.locator`
    /// carries alone.
    DuplicateLocator {
        /// The later segment.
        ordinal: usize,
        /// The earlier one.
        first: usize,
    },
}

/// Why [`check_extraction`] refused an outcome.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ExtractionError {
    /// The outcome breaches a budget of section 5.5.5: the document fails with
    /// `extract-budget`, `data.budget` and `data.limit`.
    #[error("budget {budget} breached")]
    Budget {
        /// The budget.
        budget: BudgetName,
        /// Its value.
        limit: u64,
    },
    /// The outcome breaks a rule of section 5.5.3 or 5.5.4.
    #[error("invalid binary outcome")]
    Invalid(ExtractionInvalid),
}

/// Check an extractor's outcome for one document of `byte_length` bytes: the budgets first,
/// then the shape of the outcome, then every field, so the breach a reader reports does not
/// depend on who checks.
///
/// # Errors
/// The [`ExtractionError`] of the first rule the outcome breaks.
pub fn check_extraction<S: SegmentFields, U: UnsupportedFields>(
    byte_length: u64,
    outcome: ReadOutcome,
    segments: &[S],
    unsupported: &[U],
) -> Result<(), ExtractionError> {
    check_budgets(segments, unsupported)?;
    check_shape(outcome, segments.len(), unsupported.len())?;
    check_fields(byte_length, segments, unsupported)
}

/// Whether `s` holds more than `limit` code points, without counting past `limit + 1`.
fn over(s: &str, limit: u64) -> bool {
    usize::try_from(limit).is_ok_and(|n| s.chars().nth(n).is_some())
}

const fn breach(budget: BudgetName, limit: u64) -> ExtractionError {
    ExtractionError::Budget { budget, limit }
}

/// The segment budget, which counts segments and unsupported entries together (section 5.5.5).
/// Counts rather than slices, so a test can reach the cap without a million entries.
fn check_count(segments: usize, unsupported: usize) -> Result<(), ExtractionError> {
    let count = u64::try_from(segments)
        .ok()
        .zip(u64::try_from(unsupported).ok())
        .and_then(|(a, b)| a.checked_add(b));
    if count.is_none_or(|n| n > MAX_SEGMENTS) {
        return Err(breach(BudgetName::Segments, MAX_SEGMENTS));
    }
    Ok(())
}

fn check_budgets<S: SegmentFields, U: UnsupportedFields>(
    segments: &[S],
    unsupported: &[U],
) -> Result<(), ExtractionError> {
    check_count(segments.len(), unsupported.len())?;
    let mut text: u64 = 0;
    for segment in segments {
        check_names(segment.part(), Some(segment.locator()))?;
        text = u64::try_from(segment.text().len())
            .ok()
            .and_then(|n| text.checked_add(n))
            .filter(|n| *n <= MAX_TEXT_BYTES)
            .ok_or_else(|| breach(BudgetName::Text, MAX_TEXT_BYTES))?;
    }
    for entry in unsupported {
        check_names(entry.part(), entry.locator())?;
    }
    Ok(())
}

/// The part and locator budgets that segments and unsupported entries share.
fn check_names(part: &str, locator: Option<&str>) -> Result<(), ExtractionError> {
    if over(part, MAX_PART_CHARS) {
        return Err(breach(BudgetName::Part, MAX_PART_CHARS));
    }
    locator.map_or(Ok(()), check_locator)
}

/// The two locator limits of section 5.5.5, in order: as sent, then escaped.
fn check_locator(locator: &str) -> Result<(), ExtractionError> {
    if over(locator, MAX_LOCATOR_CHARS) {
        return Err(breach(BudgetName::Locator, MAX_LOCATOR_CHARS));
    }
    let escaped = u64::try_from(escaped_len(locator));
    if escaped.map_or(true, |n| n > MAX_ESCAPED_LOCATOR_CHARS) {
        return Err(breach(BudgetName::Locator, MAX_ESCAPED_LOCATOR_CHARS));
    }
    Ok(())
}

fn check_shape(
    outcome: ReadOutcome,
    segments: usize,
    unsupported: usize,
) -> Result<(), ExtractionError> {
    let reason = match outcome {
        ReadOutcome::Extracted if segments == 0 => ExtractionInvalid::NoSegments,
        ReadOutcome::Empty | ReadOutcome::NoSource if segments != 0 => {
            ExtractionInvalid::SegmentsNotAllowed(outcome)
        }
        ReadOutcome::NoSource if unsupported != 0 => ExtractionInvalid::UnsupportedNotAllowed,
        _ => return Ok(()),
    };
    Err(ExtractionError::Invalid(reason))
}

/// A character that 5.5.3 forbids in a part or locator: a control (U+0000 to U+001F,
/// U+007F to U+009F) or a bidirectional control (U+061C, U+200E, U+200F, U+202A to U+202E,
/// U+2066 to U+2069).
const fn forbidden(c: char) -> bool {
    matches!(
        c,
        '\u{0}'..='\u{1F}' | '\u{7F}'..='\u{9F}' | '\u{61C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn name_fault(value: &str, empty: FieldFault, character: FieldFault) -> Option<FieldFault> {
    if value.is_empty() {
        Some(empty)
    } else if value.chars().any(forbidden) {
        Some(character)
    } else {
        None
    }
}

fn segment_fault(byte_length: u64, segment: &impl SegmentFields) -> Option<FieldFault> {
    name_fault(
        segment.part(),
        FieldFault::PartEmpty,
        FieldFault::PartCharacter,
    )
    .or_else(|| {
        name_fault(
            segment.locator(),
            FieldFault::LocatorEmpty,
            FieldFault::LocatorCharacter,
        )
    })
    .or_else(|| {
        let span = segment.span();
        if span.start > span.end {
            Some(FieldFault::SpanReversed)
        } else if span.end > byte_length {
            Some(FieldFault::SpanBeyondFile)
        } else {
            None
        }
    })
    .or_else(|| segment.text().is_empty().then_some(FieldFault::TextEmpty))
    .or_else(|| (!is_kebab(segment.context())).then_some(FieldFault::Context))
    .or_else(|| (!is_kebab(segment.role())).then_some(FieldFault::Role))
    .or_else(|| over(segment.role(), MAX_ROLE_CHARS).then_some(FieldFault::RoleLength))
    .or_else(|| {
        let unknown = segment.kind().is_some_and(|k| !ORIGIN_KINDS.contains(&k));
        unknown.then_some(FieldFault::Kind)
    })
}

fn unsupported_fault(entry: &impl UnsupportedFields) -> Option<FieldFault> {
    name_fault(
        entry.part(),
        FieldFault::PartEmpty,
        FieldFault::PartCharacter,
    )
    .or_else(|| {
        entry
            .locator()
            .and_then(|l| name_fault(l, FieldFault::LocatorEmpty, FieldFault::LocatorCharacter))
    })
    .or_else(|| {
        entry.media_type().and_then(|m| {
            if m.is_empty() {
                Some(FieldFault::MediaTypeEmpty)
            } else {
                over(m, MAX_MEDIA_TYPE_CHARS).then_some(FieldFault::MediaTypeLength)
            }
        })
    })
}

fn check_fields<S: SegmentFields, U: UnsupportedFields>(
    byte_length: u64,
    segments: &[S],
    unsupported: &[U],
) -> Result<(), ExtractionError> {
    let invalid = |reason| Err(ExtractionError::Invalid(reason));
    let mut seen: HashMap<&str, (usize, &str)> = HashMap::with_capacity(segments.len());
    for (ordinal, segment) in (1..).zip(segments) {
        if let Some(fault) = segment_fault(byte_length, segment) {
            return invalid(ExtractionInvalid::Segment { ordinal, fault });
        }
        // The locator alone must be unique, because the report's origin.locator carries it
        // alone. A repeat in the same part is the duplicate pair of section 5.5.3.
        if let Some((first, part)) = seen.insert(segment.locator(), (ordinal, segment.part())) {
            return invalid(if part == segment.part() {
                ExtractionInvalid::DuplicateSegment { ordinal, first }
            } else {
                ExtractionInvalid::DuplicateLocator { ordinal, first }
            });
        }
    }
    for (ordinal, entry) in (1..).zip(unsupported) {
        if let Some(fault) = unsupported_fault(entry) {
            return invalid(ExtractionInvalid::Unsupported { ordinal, fault });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{BudgetName, ExtractionError, MAX_SEGMENTS, check_count};

    /// The cap as a count, spelled out so a change of `MAX_SEGMENTS` fails the test below.
    const CAP: usize = 1_000_000;

    #[test]
    fn the_count_cap_is_a_million() {
        assert_eq!(MAX_SEGMENTS, CAP as u64);
    }

    /// Unsupported entries count toward the segment budget (section 5.5.5). The count is
    /// pinned on the numbers, since a million entries would take this test past a second.
    #[rstest::rstest]
    #[case::one_under_the_cap(1, CAP - 1, false)]
    #[case::exactly_the_cap(1, CAP, true)]
    #[case::the_cap_in_segments(CAP, 0, false)]
    #[case::cap_plus_one_in_segments(CAP + 1, 0, true)]
    #[case::cap_plus_one_in_unsupported(0, CAP + 1, true)]
    #[case::overflow(usize::MAX, 1, true)]
    fn segments_and_unsupported_entries_share_the_count(
        #[case] segments: usize,
        #[case] skipped: usize,
        #[case] breach: bool,
    ) {
        let want = breach.then_some((BudgetName::Segments, MAX_SEGMENTS));
        let got = match check_count(segments, skipped) {
            Ok(()) => None,
            Err(ExtractionError::Budget { budget, limit }) => Some((budget, limit)),
            Err(other) => panic!("{other:?}"),
        };
        assert_eq!(got, want);
    }
}
