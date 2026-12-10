//! The numeric limits of the hardened readers, in one place.
//!
//! Each default comes from the threat model, section 5.6 ("Limits for binary containers"),
//! and each limit has the `data.budget` name that a refusal reports ([`Budget`]).
//!
//! [`Budget`]: crate::Budget

use slopvac_extract::Deadline;

/// 1 MiB, the unit of the byte limits below.
const MIB: u64 = 1024 * 1024;

/// The largest input file, in bytes (`input`): 256 MiB.
pub const INPUT_BYTES: u64 = 256 * MIB;

/// The most entries a ZIP central directory may declare (`zip-entries`): 10,000.
pub const ZIP_ENTRIES: u64 = 10_000;

/// The largest ZIP central directory, in bytes (`zip-directory`): 16 MiB.
pub const ZIP_DIRECTORY_BYTES: u64 = 16 * MIB;

/// The most bytes read from one ZIP entry (`entry`): 64 MiB.
pub const ENTRY_BYTES: u64 = 64 * MIB;

/// The most bytes read from all entries of one container (`container`): 256 MiB.
pub const CONTAINER_BYTES: u64 = 256 * MIB;

/// The largest ratio of bytes read to compressed bytes for one entry (`zip-ratio`): 100.
pub const ZIP_RATIO: u64 = 100;

/// The bytes an entry may yield before the ratio applies: 100 KiB.
pub const ZIP_RATIO_GRACE_BYTES: u64 = 100 * 1024;

/// The largest XML part, in bytes (`xml-bytes`): 64 MiB.
pub const XML_BYTES: u64 = 64 * MIB;

/// The deepest element nesting in an XML part (`xml-depth`): 256 levels.
pub const XML_DEPTH: u32 = 256;

/// The most attributes on one XML element (`xml-attributes`): 1,024.
pub const XML_ATTRIBUTES: u32 = 1024;

/// The most namespace declarations in one XML part (`xml-namespaces`): 1,024.
pub const XML_NAMESPACES: u32 = 1024;

/// The most XML nodes in all parts of one container together (`xml-nodes`): 1,000,000.
/// [`crate::parse_xml`] applies it to the one part it parses.
pub const XML_NODES: u32 = 1_000_000;

/// The limits one read runs under.
///
/// [`Limits::default`] gives the contract values, the constants of this module, and no
/// deadline. A caller may lower a limit, for example a test that keeps its fixtures small.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The largest input file, in bytes (`input`).
    pub input_bytes: u64,
    /// The most entries a ZIP central directory may declare (`zip-entries`).
    pub zip_entries: u64,
    /// The largest ZIP central directory, in bytes (`zip-directory`).
    pub zip_directory_bytes: u64,
    /// The most bytes read from one ZIP entry (`entry`).
    pub entry_bytes: u64,
    /// The most bytes read from all entries of one container (`container`).
    pub container_bytes: u64,
    /// The largest ratio of bytes read to compressed bytes for one entry (`zip-ratio`).
    pub zip_ratio: u64,
    /// The bytes an entry may yield before [`Limits::zip_ratio`] applies.
    pub zip_ratio_grace_bytes: u64,
    /// The largest XML part, in bytes (`xml-bytes`).
    pub xml_bytes: u64,
    /// The deepest element nesting in an XML part (`xml-depth`).
    pub xml_depth: u32,
    /// The most attributes on one XML element (`xml-attributes`).
    pub xml_attributes: u32,
    /// The most namespace declarations in one XML part (`xml-namespaces`).
    pub xml_namespaces: u32,
    /// The most XML nodes in all parts of one container together (`xml-nodes`).
    pub xml_nodes: u32,
    /// The deadline checked before each entry is read (`deadline`), or none.
    /// [`crate::extract()`] starts one of 30 s; [`Limits::default`] has none.
    pub deadline: Option<Deadline>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            input_bytes: INPUT_BYTES,
            zip_entries: ZIP_ENTRIES,
            zip_directory_bytes: ZIP_DIRECTORY_BYTES,
            entry_bytes: ENTRY_BYTES,
            container_bytes: CONTAINER_BYTES,
            zip_ratio: ZIP_RATIO,
            zip_ratio_grace_bytes: ZIP_RATIO_GRACE_BYTES,
            xml_bytes: XML_BYTES,
            xml_depth: XML_DEPTH,
            xml_attributes: XML_ATTRIBUTES,
            xml_namespaces: XML_NAMESPACES,
            xml_nodes: XML_NODES,
            deadline: None,
        }
    }
}
