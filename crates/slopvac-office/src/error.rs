//! The refusals of the hardened readers.
//!
//! The variants map onto the outcomes of the binary extraction contract
//! (plugin-protocol.md, section 5.5): [`ReadError::Budget`] is `extract-budget` with the
//! name in `data.budget`, [`ReadError::Malformed`] is `extract-malformed` with the check in
//! `data.check`, and [`ReadError::Encrypted`] is `binary-encrypted`. A caller reads the
//! contract strings from [`ReadError::budget_name`] and [`ReadError::check`], never from
//! the message.

use thiserror::Error;

/// The result type of this crate.
pub type Result<T> = std::result::Result<T, ReadError>;

/// A limit that a read crossed. [`Budget::name`] is its `data.budget` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Budget {
    /// The input file is too large.
    Input,
    /// The central directory declares too many entries.
    ZipEntries,
    /// The central directory is too large.
    ZipDirectory,
    /// One entry yields too many bytes.
    Entry,
    /// The entries of one container yield too many bytes together.
    Container,
    /// An entry yields too many bytes for its compressed size.
    ZipRatio,
    /// An XML part is too large.
    XmlBytes,
    /// An XML element has too many attributes.
    XmlAttributes,
    /// An XML part declares too many namespaces.
    XmlNamespaces,
    /// An XML part nests its elements too deep.
    XmlDepth,
    /// An XML part has too many nodes.
    XmlNodes,
    /// The deadline passed between two entries. Its limit is in milliseconds.
    Deadline,
}

impl Budget {
    /// The `data.budget` name of this limit, as threat-model.md section 5.6 lists it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::ZipEntries => "zip-entries",
            Self::ZipDirectory => "zip-directory",
            Self::Entry => "entry",
            Self::Container => "container",
            Self::ZipRatio => "zip-ratio",
            Self::XmlBytes => "xml-bytes",
            Self::XmlAttributes => "xml-attributes",
            Self::XmlNamespaces => "xml-namespaces",
            Self::XmlDepth => "xml-depth",
            Self::XmlNodes => "xml-nodes",
            Self::Deadline => slopvac_extract::DEADLINE_BUDGET,
        }
    }
}

/// A structural check that failed. [`Check::name`] is its `data.check` value.
///
/// The first five values are the ones threat-model.md section 5.6 lists. The rest cover the
/// other structural failures. The contract does not list them yet, so they are this crate's
/// own names, and [`Check::is_contract`] tells the two groups apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Check {
    /// Two entries share a name, compared without ASCII case.
    DuplicateName,
    /// Two entries share bytes, or an entry reaches into the central directory.
    OverlappingEntries,
    /// A local header differs from its central directory header.
    LocalCentralMismatch,
    /// The `zip` crate's header consistency check failed for another reason.
    HeaderConsistency,
    /// An entry name holds a `..` component, an absolute path, a drive letter, a backslash
    /// or a NUL byte.
    UnsafePath,
    /// The ZIP structure is broken: no end-of-central-directory record, a truncated
    /// header, a damaged compressed stream or a checksum that does not match.
    ZipStructure,
    /// An XML part does not parse, or is not UTF-8.
    XmlSyntax,
    /// An XML part has a document type declaration.
    XmlDtd,
    /// An Office Open XML package breaks a packaging rule: its content types or
    /// relationships cannot be read, a relationship to a part it reads has a target that is
    /// missing or outside the package, or such a part has the wrong content type or root.
    Package,
}

impl Check {
    /// The `data.check` name of this check.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::DuplicateName => "duplicate-name",
            Self::OverlappingEntries => "overlapping-entries",
            Self::LocalCentralMismatch => "local-central-mismatch",
            Self::HeaderConsistency => "header-consistency",
            Self::UnsafePath => "unsafe-path",
            Self::ZipStructure => "zip-structure",
            Self::XmlSyntax => "xml-syntax",
            Self::XmlDtd => "xml-dtd",
            Self::Package => "package-structure",
        }
    }

    /// Whether threat-model.md section 5.6 lists this check.
    #[must_use]
    pub const fn is_contract(self) -> bool {
        matches!(
            self,
            Self::DuplicateName
                | Self::OverlappingEntries
                | Self::LocalCentralMismatch
                | Self::HeaderConsistency
                | Self::UnsafePath
        )
    }
}

/// Why a container or a part was refused. The message never quotes the input.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum ReadError {
    /// A limit was crossed (`extract-budget`).
    #[error("the {} limit of {limit} was exceeded", budget.name())]
    Budget {
        /// The limit that was crossed.
        budget: Budget,
        /// The value of that limit.
        limit: u64,
    },
    /// The input failed a structural check (`extract-malformed`).
    #[error("the input failed the {} check", check.name())]
    Malformed {
        /// The check that failed.
        check: Check,
    },
    /// An entry is encrypted (`binary-encrypted`).
    #[error("the container holds an encrypted entry")]
    Encrypted,
    /// An entry uses a compression method other than stored (0) or deflate (8).
    #[error("the container uses compression method {method}, which is not supported")]
    UnsupportedMethod {
        /// The method number from the central directory.
        method: u16,
    },
}

impl ReadError {
    /// A budget refusal.
    pub(crate) const fn budget(budget: Budget, limit: u64) -> Self {
        Self::Budget { budget, limit }
    }

    /// A structural refusal.
    pub(crate) const fn malformed(check: Check) -> Self {
        Self::Malformed { check }
    }

    /// The `data.budget` name, for a budget refusal.
    #[must_use]
    pub const fn budget_name(&self) -> Option<&'static str> {
        match self {
            Self::Budget { budget, .. } => Some(budget.name()),
            _ => None,
        }
    }

    /// The `data.limit` value, for a budget refusal.
    #[must_use]
    pub const fn limit(&self) -> Option<u64> {
        match self {
            Self::Budget { limit, .. } => Some(*limit),
            _ => None,
        }
    }

    /// The `data.check` name, for a structural refusal.
    #[must_use]
    pub const fn check(&self) -> Option<&'static str> {
        match self {
            Self::Malformed { check } => Some(check.name()),
            _ => None,
        }
    }
}
