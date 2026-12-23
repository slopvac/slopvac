//! The reader of one `binary-extractor/extract` result entry (plugin-protocol.md sections 5.5.3
//! and 5.5.4): its shape, the outcome of a read document, and the four per-document error codes.
//! The rules beyond the shape belong to [`check_extraction`](super::check_extraction).

use serde::{Deserialize, Deserializer};
use serde_json::Value;
use thiserror::Error;

use super::budget::BudgetName;
use super::check::{ReadOutcome, SegmentFields, UnsupportedFields};
use crate::codes::{BINARY_ENCRYPTED, BINARY_INPUT_DECLINED, EXTRACT_BUDGET, EXTRACT_MALFORMED};
use crate::hooks::from;
use crate::reply::{ReplyError, Span, WireError, parse_error_object};

/// The `slopvac_code` of a host notice, which a plugin never sends as an error (section 5.5.4).
const EXTRACT_UNSUPPORTED: &str = "extract-unsupported";

/// The keys of a result entry for a document the extractor read.
const READ_KEYS: [&str; 3] = ["outcome", "segments", "unsupported"];

/// Why an extractor declines a whole document (`binary-input-declined`, -32008). The enum is
/// closed: a new reason is a contract change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DeclineReason {
    /// The extractor does not know the format id.
    UnknownFormat,
    /// The extractor reads the format, but not this variant of it.
    VariantUnsupported,
}

impl DeclineReason {
    /// Every reason, in the order of the protocol.
    pub const ALL: &'static [Self] = &[Self::UnknownFormat, Self::VariantUnsupported];

    /// The wire spelling of `data.reason`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnknownFormat => "unknown-format",
            Self::VariantUnsupported => "variant-unsupported",
        }
    }

    /// The reason with this wire spelling. `None` is a protocol violation, which
    /// the reader reports as invalid output.
    #[must_use]
    pub fn from_wire(value: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|r| r.as_str() == value)
    }
}

/// A segment as the wire carries it (`BinarySegment`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct WireSegment {
    /// The container member that holds the text.
    pub part: String,
    /// The place of the text inside the part.
    pub locator: String,
    /// Physical provenance.
    #[serde(deserialize_with = "wire_span")]
    pub span: Span,
    /// The extracted prose.
    pub text: String,
    /// The context tag.
    pub context: String,
    /// The structural role.
    pub role: String,
    /// What the locator names, as sent. A present key holds a string.
    #[serde(default, deserialize_with = "present_string")]
    pub kind: Option<String>,
}

/// Skipped content as the wire carries it (`BinaryUnsupported`). `locator` and `media_type` may
/// be left out, but a present key must hold a string: `null` is malformed output.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct WireUnsupported {
    /// The container member.
    pub part: String,
    /// The place inside the part.
    #[serde(default, deserialize_with = "present_string")]
    pub locator: Option<String>,
    /// The declared content type.
    #[serde(default, deserialize_with = "present_string")]
    pub media_type: Option<String>,
}

/// A key that is present holds a string. Only a missing key, through `#[serde(default)]`,
/// gives `None`.
fn present_string<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

/// A byte range as the wire carries it (`BinarySpan`). Its own type, with `start` first, keeps
/// serde's shape messages for a binary span the host has always rendered.
#[derive(Deserialize)]
struct WireSpan {
    start: u64,
    end: u64,
}

/// A segment's `span`, read through [`WireSpan`].
fn wire_span<'de, D: Deserializer<'de>>(d: D) -> Result<Span, D::Error> {
    WireSpan::deserialize(d).map(|s| Span::new(s.start, s.end))
}

/// The outcome of a document the extractor read, as the wire spells it.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum WireOutcome {
    Extracted,
    Empty,
    NoSource,
}

#[derive(Deserialize)]
struct RawRead {
    outcome: WireOutcome,
    #[serde(default)]
    segments: Vec<WireSegment>,
    #[serde(default, deserialize_with = "present_nonempty")]
    unsupported: Vec<WireUnsupported>,
}

/// A present `unsupported` key holds at least one entry (`minItems: 1` in the published
/// `BinaryExtractResult`). Only a missing key, through `#[serde(default)]`, gives an empty list.
fn present_nonempty<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<WireUnsupported>, D::Error> {
    let entries = Vec::<WireUnsupported>::deserialize(d)?;
    if entries.is_empty() {
        return Err(serde::de::Error::invalid_length(0, &"at least one entry"));
    }
    Ok(entries)
}

/// What an extractor read from a document, before [`check_extraction`](super::check_extraction).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WireRead {
    /// The outcome.
    pub outcome: ReadOutcome,
    /// The segments in reading order.
    pub segments: Vec<WireSegment>,
    /// The skipped content.
    pub unsupported: Vec<WireUnsupported>,
}

/// A per-document failure of section 5.5.4.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WireFailure {
    /// `binary-input-declined` (-32008).
    Declined(DeclineReason),
    /// `binary-encrypted` (-32011).
    Encrypted,
    /// `extract-malformed` (-32009).
    Malformed,
    /// `extract-budget` (-32010) with `data.budget` and `data.limit`.
    Budget {
        /// The breached budget.
        budget: BudgetName,
        /// Its value.
        limit: u64,
    },
}

/// One result entry, read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WireEntry {
    /// The extractor read the document.
    Read(WireRead),
    /// The extractor failed the document.
    Failed(WireFailure),
}

/// Why a result entry is refused, or the plugin's own error for it.
#[derive(Debug, Clone, PartialEq, Error)]
#[non_exhaustive]
pub enum EntryError {
    /// The entry or its error object breaks its shape.
    #[error(transparent)]
    Reply(ReplyError),
    /// The entry holds an error and a read outcome.
    #[error("entry with an error and an outcome")]
    Mixed,
    /// The error is `extract-unsupported`, which is a host notice.
    #[error("extract-unsupported as an error")]
    Notice,
    /// A `binary-input-declined` error without a listed `data.reason`.
    #[error("decline without a listed reason")]
    DeclineReason,
    /// An `extract-budget` error without `data.budget` and `data.limit`.
    #[error("budget error without its data")]
    BudgetData,
    /// A per-document error outside section 5.5.4, such as `message-too-large`.
    #[error("plugin error {}", .0.code)]
    Plugin(WireError),
}

impl From<ReplyError> for EntryError {
    fn from(e: ReplyError) -> Self {
        Self::Reply(e)
    }
}

/// Read one result entry of a `binary-extractor/extract` response.
///
/// # Errors
/// The [`EntryError`] that refuses the entry, or [`EntryError::Plugin`] for an error outside
/// the four of section 5.5.4.
pub fn decode_entry(entry: &Value) -> Result<WireEntry, EntryError> {
    let Some(error) = entry.get("error") else {
        let raw: RawRead = from(entry, "binary result")?;
        let outcome = match raw.outcome {
            WireOutcome::Extracted => ReadOutcome::Extracted,
            WireOutcome::Empty => ReadOutcome::Empty,
            WireOutcome::NoSource => ReadOutcome::NoSource,
        };
        return Ok(WireEntry::Read(WireRead {
            outcome,
            segments: raw.segments,
            unsupported: raw.unsupported,
        }));
    };
    if READ_KEYS.iter().any(|k| entry.get(k).is_some()) {
        return Err(EntryError::Mixed);
    }
    let error = parse_error_object(error).map_err(|e| e.under("/error"))?;
    // Section 5.5.4: `extract-unsupported` is a host notice, never a per-document error. The
    // label is refused before the number is mapped, whatever the number is.
    if error.slopvac_code == EXTRACT_UNSUPPORTED {
        return Err(EntryError::Notice);
    }
    let data = |key: &str| error.data.get(key);
    let failure = match error.code {
        n if n == BINARY_INPUT_DECLINED.number => data("reason")
            .and_then(Value::as_str)
            .and_then(DeclineReason::from_wire)
            .map(WireFailure::Declined)
            .ok_or(EntryError::DeclineReason)?,
        n if n == EXTRACT_MALFORMED.number => WireFailure::Malformed,
        n if n == BINARY_ENCRYPTED.number => WireFailure::Encrypted,
        n if n == EXTRACT_BUDGET.number => data("budget")
            .and_then(Value::as_str)
            .zip(data("limit").and_then(Value::as_u64))
            .map(|(budget, limit)| WireFailure::Budget {
                budget: BudgetName::parse(budget),
                limit,
            })
            .ok_or(EntryError::BudgetData)?,
        _ => return Err(EntryError::Plugin(error)),
    };
    Ok(WireEntry::Failed(failure))
}

impl SegmentFields for WireSegment {
    fn part(&self) -> &str {
        &self.part
    }
    fn locator(&self) -> &str {
        &self.locator
    }
    fn span(&self) -> Span {
        self.span
    }
    fn text(&self) -> &str {
        &self.text
    }
    fn context(&self) -> &str {
        &self.context
    }
    fn role(&self) -> &str {
        &self.role
    }
    fn kind(&self) -> Option<&str> {
        self.kind.as_deref()
    }
}

impl UnsupportedFields for WireUnsupported {
    fn part(&self) -> &str {
        &self.part
    }
    fn locator(&self) -> Option<&str> {
        self.locator.as_deref()
    }
    fn media_type(&self) -> Option<&str> {
        self.media_type.as_deref()
    }
}
