//! Where a finding sits inside a container document: a segment of extracted text.

use std::borrow::Cow;
use std::fmt;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Longest locator, in code points.
const LOCATOR_MAX_CHARS: usize = 3072;
/// Longest label, in code points.
const LABEL_MAX_CHARS: usize = 256;
/// Longest segment id, in characters.
const SEGMENT_ID_MAX_CHARS: usize = 64;

/// A character the contract never allows in a locator or label: a control, a line or
/// paragraph separator, a bidirectional mark (U+061C, U+200E, U+200F) or a bidirectional
/// override or isolate (U+202A to U+202E, U+2066 to U+2069).
fn forbidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{61C}' | '\u{200E}' | '\u{200F}' | '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Why an origin cannot exist.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum OriginError {
    /// A locator is empty, too long, has a forbidden character or a bad `%` escape.
    #[error("{}", crate::messages::origin_locator(.0))]
    Locator(&'static str),
    /// A label is empty, too long or has a forbidden character.
    #[error("{}", crate::messages::origin_label(.0))]
    Label(&'static str),
    /// A segment id is not 1 to 64 characters of `[A-Za-z0-9._-]` starting with a letter or digit.
    #[error("{}", crate::messages::ModelText::SegmentId)]
    SegmentId,
    /// A range starts after it ends.
    #[error("{}", crate::messages::ModelText::SegmentRange { start: *.start, end: *.end })]
    Range {
        /// Start offset.
        start: usize,
        /// End offset.
        end: usize,
    },
}

/// Result of an origin check or constructor.
pub type Result<T> = std::result::Result<T, OriginError>;

fn check_locator(s: &str) -> Result<()> {
    if s.is_empty() {
        return Err(OriginError::Locator(
            crate::messages::ModelPhrase::Empty.as_static(),
        ));
    }
    if s.chars().count() > LOCATOR_MAX_CHARS {
        return Err(OriginError::Locator(
            crate::messages::ModelPhrase::TooLong.as_static(),
        ));
    }
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if forbidden(c) {
            return Err(OriginError::Locator(
                crate::messages::ModelPhrase::LocatorCharacter.as_static(),
            ));
        }
        if c == '%' {
            let ok = (0..2).all(|_| {
                chars
                    .next()
                    .is_some_and(|h| h.is_ascii_digit() || ('A'..='F').contains(&h))
            });
            if !ok {
                return Err(OriginError::Locator(
                    crate::messages::ModelPhrase::LocatorEscape.as_static(),
                ));
            }
        }
    }
    Ok(())
}

fn check_label(s: &str) -> Result<()> {
    if s.is_empty() {
        Err(OriginError::Label(
            crate::messages::ModelPhrase::Empty.as_static(),
        ))
    } else if s.chars().count() > LABEL_MAX_CHARS {
        Err(OriginError::Label(
            crate::messages::ModelPhrase::TooLong.as_static(),
        ))
    } else if s.chars().any(forbidden) {
        Err(OriginError::Label(
            crate::messages::ModelPhrase::LabelCharacter.as_static(),
        ))
    } else {
        Ok(())
    }
}

fn check_segment(s: &str) -> Result<()> {
    let mut chars = s.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphanumeric());
    if first_ok
        && s.len() <= SEGMENT_ID_MAX_CHARS
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        Ok(())
    } else {
        Err(OriginError::SegmentId)
    }
}

/// Range of UTF-8 bytes in a segment's text, `[start, end)`, local to that segment.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(try_from = "SegmentRangeRepr")]
#[schemars(with = "SegmentRangeRepr")]
pub struct SegmentRange {
    start: usize,
    end: usize,
}

/// Wire shape of [`SegmentRange`].
#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "SegmentRange", extend("additionalProperties" = false))]
struct SegmentRangeRepr {
    #[serde(deserialize_with = "crate::whole::whole")]
    start: usize,
    #[serde(deserialize_with = "crate::whole::whole")]
    end: usize,
}

impl TryFrom<SegmentRangeRepr> for SegmentRange {
    type Error = OriginError;
    fn try_from(r: SegmentRangeRepr) -> Result<Self> {
        Self::new(r.start, r.end)
    }
}

impl SegmentRange {
    /// Build a range, rejecting `start > end`.
    pub const fn new(start: usize, end: usize) -> Result<Self> {
        if start > end {
            Err(OriginError::Range { start, end })
        } else {
            Ok(Self { start, end })
        }
    }

    /// First byte.
    #[must_use]
    pub const fn start(&self) -> usize {
        self.start
    }

    /// First byte after the range.
    #[must_use]
    pub const fn end(&self) -> usize {
        self.end
    }
}

macro_rules! checked_string {
    ($(#[$meta:meta])* $name:ident, $check:path, $schema:expr) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            /// Validate and wrap the text.
            pub fn new(value: impl Into<String>) -> Result<Self> {
                let value = value.into();
                $check(&value)?;
                Ok(Self(value))
            }

            /// The text.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = OriginError;
            fn try_from(value: String) -> Result<Self> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl JsonSchema for $name {
            fn schema_name() -> Cow<'static, str> {
                stringify!($name).into()
            }
            fn inline_schema() -> bool {
                true
            }
            fn json_schema(_: &mut SchemaGenerator) -> Schema {
                $schema
            }
        }
    };
}

checked_string!(
    /// Percent-escaped locator of a segment, unique within its document.
    OriginLocator,
    check_locator,
    json_schema!({
        "type": "string",
        "minLength": 1,
        "maxLength": 3072,
        "pattern": "^(?:[^%\\u0000-\\u001F\\u007F-\\u009F\\u061C\\u200E\\u200F\\u2028\\u2029\\u202A-\\u202E\\u2066-\\u2069]|%[0-9A-F]{2})+(?![\\s\\S])"
    })
);
checked_string!(
    /// Human-readable name of a segment, for display only.
    OriginLabel,
    check_label,
    json_schema!({
        "type": "string",
        "minLength": 1,
        "maxLength": 256,
        "pattern": "^[^\\u0000-\\u001F\\u007F-\\u009F\\u061C\\u200E\\u200F\\u2028\\u2029\\u202A-\\u202E\\u2066-\\u2069]+(?![\\s\\S])"
    })
);
checked_string!(
    /// Identifier of a segment, unique within its document.
    SegmentId,
    check_segment,
    json_schema!({
        "type": "string",
        "pattern": "^[A-Za-z0-9][A-Za-z0-9._-]{0,63}(?![\\s\\S])"
    })
);

/// What the locator of an origin names: resource for a container part, element for an XML
/// element. The set is closed. SARIF writes it as logicalLocations[].kind, and resource for
/// an origin without one (positions.md, Binary hosts).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
#[non_exhaustive]
pub enum OriginKind {
    /// A part of the container, or a place inside one.
    Resource,
    /// An XML element.
    Element,
}

impl OriginKind {
    /// Every kind, in the order the schema lists them.
    pub const ALL: &'static [Self] = &[Self::Resource, Self::Element];

    /// The wire name of each kind, in the order of [`Self::ALL`].
    const NAMES: &'static [&'static str] = &[Self::Resource.as_str(), Self::Element.as_str()];

    /// The name the kind has on the wire.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Resource => "resource",
            Self::Element => "element",
        }
    }

    /// The kind whose wire name is `value`, or `None` for a name outside the closed set.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|kind| kind.as_str() == value)
    }
}

// The decoder reads a string only, so it refuses a tagged object such as `{"element": null}`,
// as the schema does. A derived decoder would take that form.
impl<'de> Deserialize<'de> for OriginKind {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).ok_or_else(|| serde::de::Error::unknown_variant(&value, Self::NAMES))
    }
}

/// Where a finding sits in a container document such as a Word file or a diagram.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "OriginWire", into = "OriginWire")]
#[schemars(with = "OriginWire")]
pub struct Origin {
    locator: OriginLocator,
    label: OriginLabel,
    segment: SegmentId,
    range: SegmentRange,
    kind: Option<OriginKind>,
}

/// Wire shape of [`Origin`].
#[derive(Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "Origin", extend("additionalProperties" = false, "patternProperties" = {"^x-": true}))]
struct OriginWire {
    /// Percent-escaped locator, unique per segment within the document. Opaque: a consumer compares it byte for byte and never parses it.
    locator: OriginLocator,
    /// Display name of the segment.
    label: OriginLabel,
    /// Segment id, unique within the document.
    segment: SegmentId,
    /// Extracted match range in UTF-8 bytes, local to the segment's text.
    range: SegmentRange,
    /// What the locator names. Absent when the extractor gives no kind.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::values::present"
    )]
    #[schemars(transform = crate::schema::absent_not_null)]
    kind: Option<OriginKind>,
}

impl TryFrom<OriginWire> for Origin {
    type Error = OriginError;
    fn try_from(w: OriginWire) -> Result<Self> {
        Ok(Self {
            locator: w.locator,
            label: w.label,
            segment: w.segment,
            range: w.range,
            kind: w.kind,
        })
    }
}

impl From<Origin> for OriginWire {
    fn from(o: Origin) -> Self {
        Self {
            locator: o.locator,
            label: o.label,
            segment: o.segment,
            range: o.range,
            kind: o.kind,
        }
    }
}

impl Origin {
    /// Build an origin from already validated parts, with no kind.
    #[must_use]
    pub const fn new(
        locator: OriginLocator,
        label: OriginLabel,
        segment: SegmentId,
        range: SegmentRange,
    ) -> Self {
        Self {
            locator,
            label,
            segment,
            range,
            kind: None,
        }
    }

    /// The same origin with `kind` as what its locator names.
    #[must_use]
    pub const fn with_kind(mut self, kind: OriginKind) -> Self {
        self.kind = Some(kind);
        self
    }

    /// Percent-escaped locator.
    #[must_use]
    pub const fn locator(&self) -> &OriginLocator {
        &self.locator
    }

    /// Display label.
    #[must_use]
    pub const fn label(&self) -> &OriginLabel {
        &self.label
    }

    /// Segment id.
    #[must_use]
    pub const fn segment(&self) -> &SegmentId {
        &self.segment
    }

    /// Match range local to the segment.
    #[must_use]
    pub const fn range(&self) -> SegmentRange {
        self.range
    }

    /// What the locator names, or `None` when the extractor gave no kind.
    #[must_use]
    pub const fn kind(&self) -> Option<OriginKind> {
        self.kind
    }
}
