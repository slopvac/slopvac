//! The fixed output and request budgets of every binary extractor (plugin-protocol.md
//! section 5.5.5) and the names an `extract-budget` error carries in `data.budget`.

use std::fmt;

/// Segments per document, unsupported entries included.
pub const MAX_SEGMENTS: u64 = 1_000_000;
/// Code points of a `part` as the extractor sent it.
pub const MAX_PART_CHARS: u64 = 1024;
/// Code points of a `locator` as the extractor sent it.
pub const MAX_LOCATOR_CHARS: u64 = 1024;
/// Code points of a segment `role`. The schema's `maxLength` on `role` holds the same number.
pub const MAX_ROLE_CHARS: u64 = 64;
/// Code points of a `media_type`, parameters included. The schema's `maxLength` on every
/// `media_type` holds the same number.
pub const MAX_MEDIA_TYPE_CHARS: u64 = 1024;
/// Code points of a locator once the host has escaped it, the bound of `origin.locator`.
pub const MAX_ESCAPED_LOCATOR_CHARS: u64 = 3072;
/// UTF-8 bytes of extracted text per document, across all segments: 32 MiB.
pub const MAX_TEXT_BYTES: u64 = 33_554_432;
/// Bytes of binary request buffers in flight across all plugins: 64 MiB.
pub const MAX_IN_FLIGHT_BYTES: u64 = 67_108_864;
/// The largest `data.limit` the protocol allows for any budget name, 2^53 - 1.
pub const MAX_BUDGET_LIMIT: u64 = 9_007_199_254_740_991;

/// The name of a budget in `data.budget`.
///
/// The protocol lists five names. The list is extensible, and the threat model adds names
/// for its container limits, so a name outside the list is kept as [`BudgetName::Other`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BudgetName {
    /// Segments per document.
    Segments,
    /// Code points of a part name.
    Part,
    /// Code points of a locator, as sent or once escaped.
    Locator,
    /// Bytes of extracted text per document.
    Text,
    /// Bytes of request buffers in flight.
    InFlight,
    /// A name the protocol list does not hold, kept as it came.
    Other(OtherBudget),
}

/// A budget name outside the protocol list. Only [`BudgetName::parse`] makes one, so it
/// never holds a listed name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OtherBudget(String);

impl OtherBudget {
    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl BudgetName {
    /// The protocol's names, in the order of its table.
    pub const LISTED: &'static [Self] = &[
        Self::Segments,
        Self::Part,
        Self::Locator,
        Self::Text,
        Self::InFlight,
    ];

    /// Read a `data.budget` value, keeping a name outside the list.
    ///
    /// ```
    /// use slopvac_plugin::binary::BudgetName;
    /// assert_eq!(BudgetName::parse("text"), BudgetName::Text);
    /// assert_eq!(BudgetName::parse("zip-entries").as_str(), "zip-entries");
    /// ```
    #[must_use]
    pub fn parse(name: &str) -> Self {
        Self::LISTED
            .iter()
            .find(|b| b.as_str() == name)
            .cloned()
            .unwrap_or_else(|| Self::Other(OtherBudget(name.to_owned())))
    }

    /// The name as `data.budget` spells it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Segments => "segments",
            Self::Part => "part",
            Self::Locator => "locator",
            Self::Text => "text",
            Self::InFlight => "in-flight",
            Self::Other(other) => other.as_str(),
        }
    }

    /// The protocol's `data.limit` values for a listed name. A locator has two: as sent,
    /// then escaped. A name outside the list has none.
    #[must_use]
    pub fn limits(&self) -> &'static [u64] {
        match self {
            Self::Segments => &[MAX_SEGMENTS],
            Self::Part => &[MAX_PART_CHARS],
            Self::Locator => &[MAX_LOCATOR_CHARS, MAX_ESCAPED_LOCATOR_CHARS],
            Self::Text => &[MAX_TEXT_BYTES],
            Self::InFlight => &[MAX_IN_FLIGHT_BYTES],
            Self::Other(_) => &[],
        }
    }

    /// Whether `limit` is a valid `data.limit` for this name. Every name needs a value in the
    /// protocol's range, 0 to [`MAX_BUDGET_LIMIT`]. A listed name also needs one of its
    /// [`BudgetName::limits`].
    ///
    /// ```
    /// use slopvac_plugin::binary::{BudgetName, MAX_BUDGET_LIMIT};
    /// assert!(BudgetName::Text.accepts(33_554_432));
    /// assert!(!BudgetName::Text.accepts(5));
    /// assert!(BudgetName::parse("zip-entries").accepts(MAX_BUDGET_LIMIT));
    /// assert!(!BudgetName::parse("zip-entries").accepts(MAX_BUDGET_LIMIT + 1));
    /// ```
    #[must_use]
    pub fn accepts(&self, limit: u64) -> bool {
        limit <= MAX_BUDGET_LIMIT
            && (matches!(self, Self::Other(_)) || self.limits().contains(&limit))
    }
}

impl fmt::Display for BudgetName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
