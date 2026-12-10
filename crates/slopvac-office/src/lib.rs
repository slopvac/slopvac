//! Hardened ZIP and XML readers for Office and ODF containers.
//!
//! The Office and ODF extractors read untrusted containers. This crate gives them two
//! readers that enforce the limits of threat-model.md section 5.6 before the expensive
//! work starts:
//!
//! - [`Package`] opens a ZIP container. It reads the end-of-central-directory record itself
//!   and bounds the entry count and the central directory size before the `zip` crate
//!   allocates, rejects ambiguous or unsafe structure, and bounds every entry read by size,
//!   container total and compression ratio. It never opens an archive nested in an entry.
//! - [`parse_xml`] parses one XML part into a [`Document`] in a single pass over a
//!   `quick-xml` event stream. It bounds the part size, depth, attributes per element,
//!   namespace declarations and stored nodes as it goes, reserves nothing from raw byte
//!   counts, and never reads an external DTD. It skips one well-formed DOCTYPE in the
//!   prolog that has no internal subset and refuses every other DOCTYPE.
//! - [`probe_markers`] opens a package like [`Package::open`] and reads only the two
//!   entries that detection needs: `mimetype` and `[Content_Types].xml`.
//!
//! [`extract()`] runs the extractors on those readers. It reads the Office Open XML formats
//! (docx, pptx and xlsx, with their macro and template forms) and the `OpenDocument`
//! formats odt, odp and ods, with their template forms, and [`FORMATS`] lists every format
//! it reads.
//!
//! [`Limits`] holds the limits, and its default is the contract values. Every refusal is a
//! [`ReadError`] that carries the contract's `data.budget` or `data.check` name.
#![warn(clippy::indexing_slicing, clippy::string_slice)]

mod a1;
mod central;
mod eocd;
mod error;
mod extract;
mod le;
mod limits;
mod odf;
mod ooxml;
mod package;
mod part;
mod probe;
mod view;
mod xml;

pub use error::{Budget, Check, ReadError, Result};
pub use extract::{FORMATS, extract, extract_until, extract_with};
pub use limits::{
    CONTAINER_BYTES, ENTRY_BYTES, INPUT_BYTES, Limits, XML_ATTRIBUTES, XML_BYTES, XML_DEPTH,
    XML_NAMESPACES, XML_NODES, ZIP_DIRECTORY_BYTES, ZIP_ENTRIES, ZIP_RATIO, ZIP_RATIO_GRACE_BYTES,
};
pub use package::Package;
pub use probe::{ZipMarkers, probe_markers};
pub use xml::{Attribute, Children, Document, Element, Node, Text, XML_NAMESPACE, parse_xml};
