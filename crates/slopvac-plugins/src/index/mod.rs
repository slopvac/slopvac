//! The plugin index: a public listing of plugins that `slopvac plugins search`
//! reads. The publish job calls [`build_index`] and publishes the result of
//! [`Index::to_json`].
//!
//! The index is untrusted input. It has a size cap, strict parsing and
//! terminal-safe output, and its publisher keys are display-only: nothing in
//! this module converts a [`PublisherKey`] into a verification key or a key
//! policy (threat model sections 5.2, K1 and N11). The default index is signed,
//! and [`verify_index`] checks it with the compiled plugins key alone.
//! [`IndexReader`] fetches the indexes a search selects, with a per-index
//! [`IndexCache`], and [`merge_search`] combines their results. [`listings_for_id`] gives the
//! listings of one id, from which `plugins add` takes a source.

mod build;
mod cache;
mod fetch;
mod merge;
mod model;
mod read;
mod search;
mod signed;

pub use build::{Listing, build_index};
pub use cache::{CachedIndex, IndexCache, IndexCacheError};
pub use fetch::{IndexNotice, IndexRead, IndexReader, IndexSpec};
pub use merge::{MergedHit, listings_for_id, merge_search};
pub use model::{
    Index, IndexEntry, IndexError, MAX_API, MAX_DESCRIPTION_CHARS, MAX_ENTRIES, MAX_ID_CHARS,
    MAX_INDEX_BYTES, MAX_NAME_CHARS, MAX_SOURCE_CHARS, MAX_VERSION_NUMBER, PluginKind,
    PublisherKey,
};
pub use search::{SearchHit, search};
pub use signed::{
    ARTIFACT_TYPE_INDEX, DEFAULT_INDEX_NAME, DEFAULT_INDEX_SOURCE, INDEX_ARTIFACT_ID,
    IndexArtifact, IndexEvidence, IndexFloor, IndexKey, MEDIA_PLUGIN_INDEX, SignedIndexError,
    VerifiedIndex, fetch_and_verify_index, verify_index,
};
