//! The output of a binary extractor before validation: segments, skipped content and the
//! per-document failures (plugin-protocol.md sections 5.5.3 and 5.5.4).

use crate::codes;
use crate::outcome::Disposition;
use slopvac_plugin::Span;
use slopvac_plugin::binary::{BudgetName, SegmentFields, UnsupportedFields};
use slopvac_plugin::binary::{DeclineReason, ReadOutcome};

/// A byte range `[start, end)` into the decoded file: provenance only. The validator checks
/// that `start <= end <= byte_length`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ByteSpan {
    start: u64,
    end: u64,
}

impl ByteSpan {
    /// A span as the extractor reported it.
    #[must_use]
    pub const fn new(start: u64, end: u64) -> Self {
        Self { start, end }
    }

    /// The first byte.
    #[must_use]
    pub const fn start(&self) -> u64 {
        self.start
    }

    /// The first byte after the range.
    #[must_use]
    pub const fn end(&self) -> u64 {
        self.end
    }
}

/// One segment as an extractor returned it. Every field is checked by [`crate::validate()`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Segment {
    /// The container member that holds the text.
    pub part: String,
    /// The place of the text inside the part.
    pub locator: String,
    /// Physical provenance.
    pub span: ByteSpan,
    /// The extracted prose.
    pub text: String,
    /// The context tag.
    pub context: String,
    /// The structural role.
    pub role: String,
    /// What the locator names, as sent: `resource` or `element`. `None` when the extractor
    /// sends no kind.
    pub kind: Option<String>,
}

impl Segment {
    /// A segment from its six required fields, with no kind.
    #[must_use]
    pub fn new(
        part: impl Into<String>,
        locator: impl Into<String>,
        span: ByteSpan,
        text: impl Into<String>,
        context: impl Into<String>,
        role: impl Into<String>,
    ) -> Self {
        Self {
            part: part.into(),
            locator: locator.into(),
            span,
            text: text.into(),
            context: context.into(),
            role: role.into(),
            kind: None,
        }
    }

    /// The same segment with `kind` as what its locator names.
    #[must_use]
    pub fn with_kind(mut self, kind: impl Into<String>) -> Self {
        self.kind = Some(kind.into());
        self
    }
}

/// Content an extractor skipped inside a document it read. The host reports each entry as an
/// `info` notice `extract-unsupported`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Unsupported {
    /// The container member.
    pub part: String,
    /// The place inside the part, when the extractor names one.
    pub locator: Option<String>,
    /// The content type the container declares for it, when it declares one.
    pub media_type: Option<String>,
}

impl Unsupported {
    /// An entry that names only its part.
    #[must_use]
    pub fn new(part: impl Into<String>) -> Self {
        Self {
            part: part.into(),
            locator: None,
            media_type: None,
        }
    }

    /// Name the place inside the part.
    #[must_use]
    pub fn with_locator(mut self, locator: impl Into<String>) -> Self {
        self.locator = Some(locator.into());
        self
    }

    /// Name the declared content type.
    #[must_use]
    pub fn with_media_type(mut self, media_type: impl Into<String>) -> Self {
        self.media_type = Some(media_type.into());
        self
    }

    /// What one entry adds to the report: an `info` notice `extract-unsupported`.
    #[must_use]
    pub const fn disposition(&self) -> Disposition {
        Disposition::InfoNotice(codes::EXTRACT_UNSUPPORTED)
    }
}

/// What an extractor returned for a document it read, before validation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Extraction {
    /// The outcome.
    pub outcome: ReadOutcome,
    /// The segments in reading order.
    pub segments: Vec<Segment>,
    /// The skipped content.
    pub unsupported: Vec<Unsupported>,
}

impl Extraction {
    /// A result from its parts. The validator checks that they fit the outcome.
    #[must_use]
    pub const fn new(
        outcome: ReadOutcome,
        segments: Vec<Segment>,
        unsupported: Vec<Unsupported>,
    ) -> Self {
        Self {
            outcome,
            segments,
            unsupported,
        }
    }
}

/// A per-document failure: the extractor returns no segments (all or nothing).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Failure {
    /// `binary-input-declined` (-32008).
    Declined(DeclineReason),
    /// `binary-encrypted` (-32011).
    Encrypted,
    /// `extract-malformed` (-32009).
    Malformed,
    /// `extract-budget` (-32010) with `data.budget` and `data.limit`.
    Budget {
        /// The budget that was breached.
        budget: BudgetName,
        /// Its value, in the unit of the budget.
        limit: u64,
    },
}

impl Failure {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Declined(_) => codes::BINARY_INPUT_DECLINED,
            Self::Encrypted => codes::BINARY_ENCRYPTED,
            Self::Malformed => codes::EXTRACT_MALFORMED,
            Self::Budget { .. } => codes::EXTRACT_BUDGET,
        }
    }

    /// The JSON-RPC error number on the wire.
    #[must_use]
    pub const fn rpc_code(&self) -> i64 {
        match self {
            Self::Declined(_) => codes::RPC_BINARY_INPUT_DECLINED,
            Self::Encrypted => codes::RPC_BINARY_ENCRYPTED,
            Self::Malformed => codes::RPC_EXTRACT_MALFORMED,
            Self::Budget { .. } => codes::RPC_EXTRACT_BUDGET,
        }
    }

    /// What the failure adds to the report: an `unchecked` entry with its code.
    #[must_use]
    pub const fn disposition(&self) -> Disposition {
        Disposition::Incomplete(self.code())
    }
}

/// An extractor's answer for one document.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Reply {
    /// The extractor read the document.
    Read(Extraction),
    /// The extractor failed the document.
    Failed(Failure),
}

/// Who produced the output, which decides the code of a validation failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Extractor {
    /// A first-party extractor run through the native adapter: `extract-output-invalid`.
    BuiltIn,
    /// A third-party plugin run through the wire adapter: `plugin-output-invalid`.
    Plugin,
}

impl SegmentFields for Segment {
    fn part(&self) -> &str {
        &self.part
    }
    fn locator(&self) -> &str {
        &self.locator
    }
    fn span(&self) -> Span {
        Span::new(self.span.start, self.span.end)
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

impl UnsupportedFields for Unsupported {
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
