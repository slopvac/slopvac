//! The kind of a failure to parse the OCI source of a lock entry, with no text from it.

use slopvac_messages::{Catalog, Entry};
use slopvac_plugins::oci::OciError;

/// Why the OCI source of a signed entry does not parse, as a kind only. The text of an
/// [`OciError`] can name the registry and the source, so none of it is kept (the approved
/// departures in `docs/engineering.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SourceCause {
    /// The source is not a valid OCI reference.
    #[error("{}", SourcePhrase::SourceInvalid.as_static())]
    Invalid,
    /// The parse failed in another way.
    #[error("{}", SourcePhrase::SourceUnusable.as_static())]
    Other,
}

impl SourceCause {
    /// The kind of `e`.
    #[must_use]
    pub fn of(e: &OciError) -> Self {
        match e {
            OciError::Invalid(_) => Self::Invalid,
            _ => Self::Other,
        }
    }
}

/// Fixed phrases of a source parse failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Catalog)]
pub(crate) enum SourcePhrase {
    /// An OCI source that is not a valid reference.
    #[code("plugin-loader-phrase-source-invalid")]
    #[text("the OCI source is not a valid reference")]
    SourceInvalid,
    /// An OCI source whose parse failed in another way.
    #[code("plugin-loader-phrase-source-unusable")]
    #[text("the OCI source cannot be used")]
    SourceUnusable,
}

/// The entries of the source phrase catalog.
#[must_use]
pub fn source_phrase_entries() -> &'static [Entry] {
    SourcePhrase::entries()
}
