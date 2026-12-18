//! The shared validator that every binary extractor's output passes through, whichever
//! adapter ran it (plugin-protocol.md section 5.5, rules of sections 5.5.3 to 5.5.5).
//!
//! The validator checks the budgets first, then the shape of the result, then every field,
//! and only then builds the output, so a rejected document allocates nothing new.

use std::collections::HashMap;
use std::fmt;

use slopvac_messages::Catalog;
use slopvac_model::{
    ContextTag, Origin, OriginKind, OriginLabel, OriginLocator, SegmentId, SegmentRange, is_slug,
};

use crate::budget::{
    BudgetName, MAX_ESCAPED_LOCATOR_CHARS, MAX_LOCATOR_CHARS, MAX_MEDIA_TYPE_CHARS, MAX_PART_CHARS,
    MAX_ROLE_CHARS, MAX_SEGMENTS, MAX_TEXT_BYTES,
};
use crate::codes;
use crate::detect::name_promises_source;
use crate::locator::{escape_locator, escaped_len};
use crate::messages::{ExtractPhrase, ExtractText};
use crate::outcome::Disposition;
use crate::segment::{
    ByteSpan, Extraction, Extractor, Failure, ReadOutcome, Reply, Segment, Unsupported,
};

/// The longest label, in code points (lint-report.md, section Locator).
const LABEL_MAX_CHARS: usize = 256;

/// The 3.0 roles (plugin-protocol.md section 5.5.3). The set is extensible, so the validator
/// accepts any lower-case slug and keeps a role outside this list.
pub const KNOWN_ROLES: &[&str] = &[
    "body",
    "heading",
    "list-item",
    "table-cell",
    "caption",
    "text-box",
    "header",
    "footer",
    "footnote",
    "endnote",
    "comment",
    "notes",
    "cell",
    "label",
];

/// A field of a segment or skipped-content entry that breaks its rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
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
    /// The kind is not `resource` or `element`.
    Kind,
    /// The media type is empty.
    MediaTypeEmpty,
    /// The media type is longer than [`MAX_MEDIA_TYPE_CHARS`].
    MediaTypeLength,
}

impl FieldFault {
    /// The stable code of the phrase that describes this fault, such as
    /// `extract-fault-role-length`.
    #[must_use]
    pub fn code(self) -> &'static str {
        Catalog::code(&self.phrase())
    }
    const fn phrase(self) -> ExtractPhrase {
        match self {
            Self::PartEmpty => ExtractPhrase::PartEmpty,
            Self::PartCharacter => ExtractPhrase::PartCharacter,
            Self::LocatorEmpty => ExtractPhrase::LocatorEmpty,
            Self::LocatorCharacter => ExtractPhrase::LocatorCharacter,
            Self::SpanReversed => ExtractPhrase::SpanReversed,
            Self::SpanBeyondFile => ExtractPhrase::SpanBeyondFile,
            Self::TextEmpty => ExtractPhrase::TextEmpty,
            Self::Context => ExtractPhrase::Context,
            Self::Role => ExtractPhrase::Role,
            Self::RoleLength => ExtractPhrase::RoleLength,
            Self::Kind => ExtractPhrase::Kind,
            Self::MediaTypeEmpty => ExtractPhrase::MediaTypeEmpty,
            Self::MediaTypeLength => ExtractPhrase::MediaTypeLength,
        }
    }
}

/// Why the validator rejected output. An ordinal is the 1-based position in the result's
/// list, in reading order.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum InvalidReason {
    /// An `extracted` result has no segments.
    NoSegments,
    /// An `empty` or `no-source` result has segments.
    SegmentsNotAllowed(ReadOutcome),
    /// A `no-source` result lists skipped content.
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
    /// Two segments in different parts share a locator, which the report's
    /// `origin.locator` carries alone.
    DuplicateLocator {
        /// The later segment.
        ordinal: usize,
        /// The earlier one.
        first: usize,
    },
    /// A budget failure names a listed budget with a limit that is not its value.
    BudgetLimit {
        /// The budget.
        budget: BudgetName,
        /// The limit it gave.
        limit: u64,
    },
    /// A decline reason outside the closed list.
    DeclineReason,
}

impl InvalidReason {
    fn message(&self) -> ExtractText {
        match self {
            Self::NoSegments => ExtractText::NoSegments,
            Self::SegmentsNotAllowed(outcome) => ExtractText::SegmentsNotAllowed {
                outcome: outcome.as_str().to_owned(),
            },
            Self::UnsupportedNotAllowed => ExtractText::UnsupportedNotAllowed,
            Self::Segment { ordinal, fault } => ExtractText::SegmentField {
                ordinal: *ordinal,
                fault: fault.phrase().to_string(),
            },
            Self::Unsupported { ordinal, fault } => ExtractText::UnsupportedField {
                ordinal: *ordinal,
                fault: fault.phrase().to_string(),
            },
            Self::DuplicateSegment { ordinal, first } => ExtractText::DuplicateSegment {
                ordinal: *ordinal,
                first: *first,
            },
            Self::DuplicateLocator { ordinal, first } => ExtractText::DuplicateLocator {
                ordinal: *ordinal,
                first: *first,
            },
            Self::BudgetLimit { budget, limit } => ExtractText::BudgetLimit {
                budget: budget.as_str().to_owned(),
                limit: *limit,
            },
            Self::DeclineReason => ExtractText::DeclineReason,
        }
    }
}

impl fmt::Display for InvalidReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.message(), f)
    }
}

fn budget_text(budget: &BudgetName, limit: u64) -> ExtractText {
    ExtractText::BudgetExceeded {
        budget: budget.as_str().to_owned(),
        limit,
    }
}

/// Why the validator failed a document.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ValidationError {
    /// The output breaks a rule: `extract-output-invalid` for a built-in extractor,
    /// `plugin-output-invalid` for a plugin.
    #[error("{reason}")]
    Invalid {
        /// Who produced the output.
        extractor: Extractor,
        /// The broken rule.
        reason: InvalidReason,
    },
    /// The output breaches a budget: `extract-budget` with `data.budget` and `data.limit`.
    #[error("{}", budget_text(budget, *limit))]
    Budget {
        /// The budget.
        budget: BudgetName,
        /// Its value.
        limit: u64,
    },
}

impl ValidationError {
    /// An invalid-output error, for a check an adapter makes while it reads the wire, such as
    /// an unknown decline reason.
    #[must_use]
    pub const fn invalid(extractor: Extractor, reason: InvalidReason) -> Self {
        Self::Invalid { extractor, reason }
    }

    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Invalid {
                extractor: Extractor::BuiltIn,
                ..
            } => codes::EXTRACT_OUTPUT_INVALID,
            Self::Invalid {
                extractor: Extractor::Plugin,
                ..
            } => codes::PLUGIN_OUTPUT_INVALID,
            Self::Budget { .. } => codes::EXTRACT_BUDGET,
        }
    }

    /// What the failure adds to the report: an `unchecked` entry with its code.
    #[must_use]
    pub const fn disposition(&self) -> Disposition {
        Disposition::Incomplete(self.code())
    }
}

/// Result of [`validate`].
pub type Result<T> = std::result::Result<T, ValidationError>;

/// A segment that passed the validator, with the report forms of its identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidSegment {
    part: String,
    locator: String,
    span: ByteSpan,
    text: String,
    context: ContextTag,
    role: String,
    kind: Option<OriginKind>,
    id: SegmentId,
    origin_locator: OriginLocator,
    label: OriginLabel,
}

impl ValidSegment {
    /// The container member.
    #[must_use]
    pub fn part(&self) -> &str {
        &self.part
    }

    /// The locator as the extractor sent it.
    #[must_use]
    pub fn locator(&self) -> &str {
        &self.locator
    }

    /// Physical provenance.
    #[must_use]
    pub const fn span(&self) -> ByteSpan {
        self.span
    }

    /// The text that rules match.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The context tag.
    #[must_use]
    pub const fn context(&self) -> &ContextTag {
        &self.context
    }

    /// The role, which may be one outside [`KNOWN_ROLES`].
    #[must_use]
    pub fn role(&self) -> &str {
        &self.role
    }

    /// What the locator names, or `None` when the extractor sent no kind.
    #[must_use]
    pub const fn kind(&self) -> Option<OriginKind> {
        self.kind
    }

    /// The segment id: `s` and the 1-based position in reading order.
    #[must_use]
    pub const fn id(&self) -> &SegmentId {
        &self.id
    }

    /// The escaped locator the report's `origin.locator` carries.
    #[must_use]
    pub const fn origin_locator(&self) -> &OriginLocator {
        &self.origin_locator
    }

    /// The display label: the locator as sent, with U+2028 and U+2029 as spaces, cut to 256
    /// code points. It is for people only and never identifies the segment.
    #[must_use]
    pub const fn label(&self) -> &OriginLabel {
        &self.label
    }

    /// The origin of a match at `range` in this segment's text, or `None` when the range
    /// is not inside the text on character boundaries.
    #[must_use]
    pub fn origin(&self, range: SegmentRange) -> Option<Origin> {
        self.text.get(range.start()..range.end())?;
        let origin = Origin::new(
            self.origin_locator.clone(),
            self.label.clone(),
            self.id.clone(),
            range,
        );
        Some(match self.kind {
            Some(kind) => origin.with_kind(kind),
            None => origin,
        })
    }
}

/// A result that passed the validator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validated {
    outcome: ReadOutcome,
    segments: Vec<ValidSegment>,
    unsupported: Vec<Unsupported>,
}

impl Validated {
    /// The outcome.
    #[must_use]
    pub const fn outcome(&self) -> ReadOutcome {
        self.outcome
    }

    /// The segments, in reading order.
    #[must_use]
    pub fn segments(&self) -> &[ValidSegment] {
        &self.segments
    }

    /// The skipped content, one `info` notice `extract-unsupported` each.
    #[must_use]
    pub fn unsupported(&self) -> &[Unsupported] {
        &self.unsupported
    }
}

/// A document's validated outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outcome {
    /// The extractor read the document.
    Read(Validated),
    /// The extractor failed the document.
    Failed(Failure),
}

impl Outcome {
    /// What the document adds to the report. `name` decides a `no-source` outcome: a name
    /// that promises a source leaves the document unchecked, and any other name gives an
    /// `info` notice. Each skipped-content entry adds its own notice on top.
    #[must_use]
    pub fn disposition(&self, name: &str) -> Disposition {
        match self {
            Self::Read(validated) => match validated.outcome {
                ReadOutcome::Extracted | ReadOutcome::Empty => Disposition::Complete,
                ReadOutcome::NoSource if name_promises_source(name) => {
                    Disposition::Incomplete(codes::BINARY_NO_SOURCE)
                }
                ReadOutcome::NoSource => Disposition::InfoNotice(codes::BINARY_NO_SOURCE),
            },
            Self::Failed(failure) => failure.disposition(),
        }
    }
}

/// Validate an extractor's answer for one document of `byte_length` bytes.
///
/// ```
/// use slopvac_extract::{
///     ByteSpan, Extraction, Extractor, Outcome, ReadOutcome, Reply, Segment, validate,
/// };
///
/// let segment = Segment::new("word/document.xml", "w:p[1]", ByteSpan::new(0, 8), "Hello.", "prose", "body");
/// let reply = Reply::Read(Extraction::new(ReadOutcome::Extracted, vec![segment], vec![]));
/// let Ok(Outcome::Read(validated)) = validate(8, reply, Extractor::BuiltIn) else {
///     panic!("valid output");
/// };
/// assert_eq!(validated.segments()[0].id().as_str(), "s1");
///
/// let bad = Reply::Read(Extraction::new(ReadOutcome::Extracted, vec![], vec![]));
/// let error = validate(8, bad, Extractor::Plugin).unwrap_err();
/// assert_eq!(error.code(), "plugin-output-invalid");
/// ```
///
/// # Errors
///
/// [`ValidationError::Budget`] when the output breaches a budget of section 5.5.5, and
/// [`ValidationError::Invalid`] when it breaks a rule of section 5.5.3 or 5.5.4.
pub fn validate(byte_length: u64, reply: Reply, extractor: Extractor) -> Result<Outcome> {
    match reply {
        Reply::Failed(failure) => {
            check_failure(&failure, extractor)?;
            Ok(Outcome::Failed(failure))
        }
        Reply::Read(extraction) => {
            check_budgets(&extraction)?;
            check_shape(&extraction, extractor)?;
            check_fields(byte_length, &extraction, extractor)?;
            build(extraction, extractor).map(Outcome::Read)
        }
    }
}

fn check_failure(failure: &Failure, extractor: Extractor) -> Result<()> {
    match failure {
        Failure::Budget { budget, limit } if !budget.accepts(*limit) => {
            Err(ValidationError::invalid(
                extractor,
                InvalidReason::BudgetLimit {
                    budget: budget.clone(),
                    limit: *limit,
                },
            ))
        }
        _ => Ok(()),
    }
}

/// Whether `s` holds more than `limit` code points, without counting past `limit + 1`.
fn over(s: &str, limit: u64) -> bool {
    usize::try_from(limit).is_ok_and(|n| s.chars().nth(n).is_some())
}

const fn breach(budget: BudgetName, limit: u64) -> ValidationError {
    ValidationError::Budget { budget, limit }
}

fn check_budgets(extraction: &Extraction) -> Result<()> {
    let count = u64::try_from(extraction.segments.len())
        .ok()
        .zip(u64::try_from(extraction.unsupported.len()).ok())
        .and_then(|(a, b)| a.checked_add(b));
    if count.is_none_or(|n| n > MAX_SEGMENTS) {
        return Err(breach(BudgetName::Segments, MAX_SEGMENTS));
    }
    let mut text: u64 = 0;
    for segment in &extraction.segments {
        check_names(&segment.part, Some(&segment.locator))?;
        text = u64::try_from(segment.text.len())
            .ok()
            .and_then(|n| text.checked_add(n))
            .filter(|n| *n <= MAX_TEXT_BYTES)
            .ok_or_else(|| breach(BudgetName::Text, MAX_TEXT_BYTES))?;
    }
    for entry in &extraction.unsupported {
        check_names(&entry.part, entry.locator.as_deref())?;
    }
    Ok(())
}

/// The part and locator budgets that segments and unsupported entries share.
fn check_names(part: &str, locator: Option<&str>) -> Result<()> {
    if over(part, MAX_PART_CHARS) {
        return Err(breach(BudgetName::Part, MAX_PART_CHARS));
    }
    locator.map_or(Ok(()), check_locator)
}

/// The two locator limits of section 5.5.5, in order: as sent, then escaped.
fn check_locator(locator: &str) -> Result<()> {
    if over(locator, MAX_LOCATOR_CHARS) {
        return Err(breach(BudgetName::Locator, MAX_LOCATOR_CHARS));
    }
    let escaped = u64::try_from(escaped_len(locator));
    if escaped.map_or(true, |n| n > MAX_ESCAPED_LOCATOR_CHARS) {
        return Err(breach(BudgetName::Locator, MAX_ESCAPED_LOCATOR_CHARS));
    }
    Ok(())
}

fn check_shape(extraction: &Extraction, extractor: Extractor) -> Result<()> {
    let reason = match extraction.outcome {
        ReadOutcome::Extracted if extraction.segments.is_empty() => InvalidReason::NoSegments,
        ReadOutcome::Empty | ReadOutcome::NoSource if !extraction.segments.is_empty() => {
            InvalidReason::SegmentsNotAllowed(extraction.outcome)
        }
        ReadOutcome::NoSource if !extraction.unsupported.is_empty() => {
            InvalidReason::UnsupportedNotAllowed
        }
        _ => return Ok(()),
    };
    Err(ValidationError::invalid(extractor, reason))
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

fn segment_fault(byte_length: u64, segment: &Segment) -> Option<FieldFault> {
    name_fault(
        &segment.part,
        FieldFault::PartEmpty,
        FieldFault::PartCharacter,
    )
    .or_else(|| {
        name_fault(
            &segment.locator,
            FieldFault::LocatorEmpty,
            FieldFault::LocatorCharacter,
        )
    })
    .or_else(|| {
        let span = segment.span;
        if span.start() > span.end() {
            Some(FieldFault::SpanReversed)
        } else if span.end() > byte_length {
            Some(FieldFault::SpanBeyondFile)
        } else {
            None
        }
    })
    .or_else(|| segment.text.is_empty().then_some(FieldFault::TextEmpty))
    .or_else(|| (!is_slug(&segment.context)).then_some(FieldFault::Context))
    .or_else(|| (!is_slug(&segment.role)).then_some(FieldFault::Role))
    .or_else(|| over(&segment.role, MAX_ROLE_CHARS).then_some(FieldFault::RoleLength))
    .or_else(|| {
        let unknown = segment
            .kind
            .as_deref()
            .is_some_and(|k| OriginKind::parse(k).is_none());
        unknown.then_some(FieldFault::Kind)
    })
}

fn unsupported_fault(entry: &Unsupported) -> Option<FieldFault> {
    name_fault(
        &entry.part,
        FieldFault::PartEmpty,
        FieldFault::PartCharacter,
    )
    .or_else(|| {
        entry
            .locator
            .as_deref()
            .and_then(|l| name_fault(l, FieldFault::LocatorEmpty, FieldFault::LocatorCharacter))
    })
    .or_else(|| {
        entry.media_type.as_deref().and_then(|m| {
            if m.is_empty() {
                Some(FieldFault::MediaTypeEmpty)
            } else {
                over(m, MAX_MEDIA_TYPE_CHARS).then_some(FieldFault::MediaTypeLength)
            }
        })
    })
}

fn check_fields(byte_length: u64, extraction: &Extraction, extractor: Extractor) -> Result<()> {
    let invalid = |reason| ValidationError::invalid(extractor, reason);
    let mut seen: HashMap<&str, (usize, &str)> = HashMap::with_capacity(extraction.segments.len());
    for (ordinal, segment) in (1..).zip(&extraction.segments) {
        if let Some(fault) = segment_fault(byte_length, segment) {
            return Err(invalid(InvalidReason::Segment { ordinal, fault }));
        }
        // The locator alone must be unique, because the report's origin.locator carries it
        // alone. A repeat in the same part is the duplicate pair of section 5.5.3.
        let entry = (ordinal, segment.part.as_str());
        if let Some((first, part)) = seen.insert(segment.locator.as_str(), entry) {
            let reason = if part == segment.part {
                InvalidReason::DuplicateSegment { ordinal, first }
            } else {
                InvalidReason::DuplicateLocator { ordinal, first }
            };
            return Err(invalid(reason));
        }
    }
    for (ordinal, entry) in (1..).zip(&extraction.unsupported) {
        if let Some(fault) = unsupported_fault(entry) {
            return Err(invalid(InvalidReason::Unsupported { ordinal, fault }));
        }
    }
    Ok(())
}

/// The display label of a locator: U+2028 and U+2029 become spaces, and the result is cut
/// to 256 code points.
fn label_text(locator: &str) -> String {
    locator
        .chars()
        .map(|c| {
            if matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .take(LABEL_MAX_CHARS)
        .collect()
}

fn build(extraction: Extraction, extractor: Extractor) -> Result<Validated> {
    let Extraction {
        outcome,
        segments,
        unsupported,
    } = extraction;
    let mut valid = Vec::with_capacity(segments.len());
    for (ordinal, segment) in (1_usize..).zip(segments) {
        // The checks above make each constructor succeed; a refusal still fails the
        // document instead of panicking.
        let fault =
            |fault| ValidationError::invalid(extractor, InvalidReason::Segment { ordinal, fault });
        let origin_locator = OriginLocator::new(escape_locator(&segment.locator))
            .map_err(|_| fault(FieldFault::LocatorCharacter))?;
        let label = OriginLabel::new(label_text(&segment.locator))
            .map_err(|_| fault(FieldFault::LocatorCharacter))?;
        let id = SegmentId::new(format!("s{ordinal}"))
            .map_err(|_| breach(BudgetName::Segments, MAX_SEGMENTS))?;
        let context = ContextTag::new(segment.context).map_err(|_| fault(FieldFault::Context))?;
        let kind = segment
            .kind
            .as_deref()
            .map(|k| OriginKind::parse(k).ok_or_else(|| fault(FieldFault::Kind)))
            .transpose()?;
        valid.push(ValidSegment {
            part: segment.part,
            locator: segment.locator,
            span: segment.span,
            text: segment.text,
            context,
            role: segment.role,
            kind,
            id,
            origin_locator,
            label,
        });
    }
    Ok(Validated {
        outcome,
        segments: valid,
        unsupported,
    })
}
