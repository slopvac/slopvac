//! The detection probe: the two markers that tell ZIP-based formats apart.
//!
//! Detection needs to know two things about a ZIP package: the value of an ODF or EPUB
//! `mimetype` entry, and whether an OPC `[Content_Types].xml` part exists and which main
//! part it names. [`probe_markers`] opens the package with every check of
//! [`Package::open`], then reads only those two entries under the same limits. It
//! decompresses no other entry.

use crate::central::STORED;
use crate::error::Result;
use crate::limits::Limits;
use crate::package::Package;
use crate::xml::{Document, Node, parse_xml};

/// The name of the ODF and EPUB marker entry.
const MIMETYPE: &[u8] = b"mimetype";
/// The name of the OPC content types part.
const CONTENT_TYPES: &[u8] = b"[Content_Types].xml";
/// The namespace of the OPC content types part.
const CONTENT_TYPES_NS: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
/// The suffix that marks the content type of a package's main part.
const MAIN_SUFFIX: &str = ".main+xml";
/// The `mimetype` value of an EPUB package. It decides the format before
/// `[Content_Types].xml`, so the probe reads no further.
const EPUB_MIMETYPE: &str = "application/epub+zip";

/// The detection markers of one ZIP package.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ZipMarkers {
    mimetype: Option<String>,
    content_types: bool,
    main_content_type: Option<String>,
}

impl ZipMarkers {
    /// The value of the `mimetype` entry.
    ///
    /// `Some` only when an entry is named exactly `mimetype`, is stored (method 0), declares
    /// at most [`Limits::entry_bytes`] and holds UTF-8. A deflated, oversized or non-UTF-8
    /// `mimetype` entry is not a marker and gives `None`. The value is returned as stored,
    /// without trimming.
    #[must_use]
    pub fn mimetype(&self) -> Option<&str> {
        self.mimetype.as_deref()
    }

    /// Whether the package holds an entry named exactly `[Content_Types].xml`.
    #[must_use]
    pub const fn has_content_types(&self) -> bool {
        self.content_types
    }

    /// The content type of the package's main part.
    ///
    /// The rule: take the `ContentType` of every `Override` element in the OPC content
    /// types namespace whose value ends in `.main+xml`, in any ASCII case. Exactly one
    /// distinct value gives `Some`; no value, or several distinct values, give `None`. Values
    /// that differ only in ASCII case are one value, in the spelling that comes first. Always
    /// `None` when [`ZipMarkers::has_content_types`] is false, and when
    /// [`ZipMarkers::mimetype`] is `application/epub+zip`: that marker decides the format
    /// first, so the probe does not read the part.
    #[must_use]
    pub fn main_content_type(&self) -> Option<&str> {
        self.main_content_type.as_deref()
    }
}

/// Read the detection markers of the ZIP package in `bytes` under `limits`.
///
/// The package is opened with [`Package::open`], so every bound and structural check of
/// that function applies and refuses the same way. Then only the `mimetype` entry (when it
/// is a marker, see [`ZipMarkers::mimetype`]) and `[Content_Types].xml` are read, each under
/// the entry, container and ratio limits. `[Content_Types].xml` is parsed with
/// [`parse_xml`], so a DOCTYPE that it refuses, a breached XML limit or a part that does not
/// parse is refused.
/// A stored `mimetype` of `application/epub+zip` ends the probe before that part is read,
/// so a broken part never hides the EPUB marker.
/// Each part read checks [`Limits::deadline`] first, as [`Package::read`] does, so a
/// passed deadline refuses the probe with the `deadline` budget.
pub fn probe_markers(bytes: &[u8], limits: &Limits) -> Result<ZipMarkers> {
    let mut package = Package::open(bytes, limits)?;
    let mimetype = match package.shape(MIMETYPE) {
        Some((STORED, declared)) if declared <= limits.entry_bytes => package
            .read(MIMETYPE)?
            .and_then(|value| String::from_utf8(value).ok()),
        _ => None,
    };
    if mimetype.as_deref() == Some(EPUB_MIMETYPE) {
        return Ok(ZipMarkers {
            mimetype,
            content_types: package.shape(CONTENT_TYPES).is_some(),
            main_content_type: None,
        });
    }
    let Some(part) = package.read(CONTENT_TYPES)? else {
        return Ok(ZipMarkers {
            mimetype,
            ..ZipMarkers::default()
        });
    };
    let document = parse_xml(&part, limits)?;
    Ok(ZipMarkers {
        mimetype,
        content_types: true,
        main_content_type: main_content_type(&document),
    })
}

/// The one distinct main part content type that `document` names, if exactly one exists.
/// Values that differ only in ASCII case are one type, as the format resolver compares them,
/// and the first spelling is kept.
fn main_content_type(document: &Document<'_>) -> Option<String> {
    let mut found: Option<&str> = None;
    let overrides = document
        .root()
        .children()
        .filter_map(|node| match node {
            Node::Element(element) if element.has_name(Some(CONTENT_TYPES_NS), "Override") => {
                element.attribute(None, "ContentType")
            }
            _ => None,
        })
        .filter(|value| has_main_suffix(value));
    for value in overrides {
        match found {
            None => found = Some(value),
            Some(seen) if seen.eq_ignore_ascii_case(value) => {}
            Some(_) => return None,
        }
    }
    found.map(str::to_owned)
}

/// Whether `value` ends in [`MAIN_SUFFIX`] in any ASCII case. The format resolver compares
/// content types without ASCII case, so the probe must not drop a value by case first.
fn has_main_suffix(value: &str) -> bool {
    value
        .len()
        .checked_sub(MAIN_SUFFIX.len())
        .and_then(|start| value.as_bytes().get(start..))
        .is_some_and(|tail| tail.eq_ignore_ascii_case(MAIN_SUFFIX.as_bytes()))
}
