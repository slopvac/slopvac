//! Builds the index document from plugin manifests.

use semver::Version;

use super::model::{Index, IndexEntry, IndexError, PluginKind, PublisherKey};

/// What the scheduled job learned about one plugin: fields of its manifest plus
/// the source it found the plugin at and the key that signs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// Plugin id from the manifest.
    pub id: String,
    /// Publisher namespace the job found the plugin under.
    pub namespace: String,
    /// Display name. The manifest has none, so `None` falls back to the id.
    pub name: Option<String>,
    /// Manifest description.
    pub description: String,
    /// Manifest version.
    pub version: Version,
    /// Manifest kind.
    pub kind: PluginKind,
    /// Manifest `slopvac_api`.
    pub slopvac_api: u64,
    /// Where the plugin can be fetched.
    pub source: String,
    /// The key that signs the plugin, for display.
    pub publisher_key: PublisherKey,
}

impl From<Listing> for IndexEntry {
    fn from(l: Listing) -> Self {
        Self {
            name: l.name.unwrap_or_else(|| l.id.clone()),
            id: l.id,
            namespace: l.namespace,
            description: l.description,
            version: l.version,
            kind: l.kind,
            slopvac_api: l.slopvac_api,
            source: l.source,
            publisher_key: l.publisher_key,
        }
    }
}

/// Builds the index from listings in any order. The result is sorted by
/// namespace and id, so the same set of listings gives the same bytes from
/// [`Index::to_json`]. Fails on the first invalid listing or repeated
/// namespace and id pair; the error pointer is the listing's position. Also
/// fails when the canonical document would exceed
/// [`MAX_INDEX_BYTES`](super::MAX_INDEX_BYTES), so every
/// index that this function returns is one that a reader accepts.
pub fn build_index(listings: impl IntoIterator<Item = Listing>) -> Result<Index, IndexError> {
    // `Index::new` holds the size invariant for every index, built or parsed.
    Index::new(listings.into_iter().map(IndexEntry::from).collect())
}
