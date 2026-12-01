//! Reading the selected indexes (`docs/contract/plugin-index.md`, sections 5, 8 and 9).
//!
//! [`IndexReader::read`] fetches one index, checks it, and replaces its cache on success. A
//! fetch that fails any check leaves the cache alone, and the read falls back to the cached
//! document with an [`IndexNotice`] that names the failure. Offline, a read opens no
//! connection and uses the cache only.
//!
//! The default index is an OCI artifact that must verify against the compiled plugins key
//! ([`fetch_and_verify_index`]). An extra index is unsigned: an `oci://` source serves the
//! document as its one layer of [`MEDIA_PLUGIN_INDEX`], and any other layer, a signature
//! included, is ignored. An `https://` source serves the document itself. Every fetch goes
//! through the OCI client and its deadlines.

use crate::messages::pyenv::codes;
use crate::oci::{Client, Reference, Target};
use crate::revoke::VerifiedRevocations;
use crate::sync::Network;

use super::cache::{CachedIndex, IndexCache, IndexCacheError};
use super::model::{Index, MAX_INDEX_BYTES};
use super::signed::{
    DEFAULT_INDEX_NAME, DEFAULT_INDEX_SOURCE, IndexFloor, IndexKey, MEDIA_PLUGIN_INDEX,
    SignedIndexError, fetch_and_verify_index,
};

/// The tag that an `oci://` index source without a tag or digest names.
const DEFAULT_TAG: &str = "latest";

/// One index that a search reads: its name, its source and whether it is the signed default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexSpec {
    name: String,
    source: String,
    signed: bool,
}

impl IndexSpec {
    /// The default first-party index, `slopvac`, at its published source.
    #[must_use]
    pub fn default_index() -> Self {
        Self {
            name: DEFAULT_INDEX_NAME.to_owned(),
            source: DEFAULT_INDEX_SOURCE.to_owned(),
            signed: true,
        }
    }

    /// The default index served from `source`, for tests that run a registry.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn default_index_at_for_tests(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            ..Self::default_index()
        }
    }

    /// An extra, unsigned index from the project config. The config checks the name and the
    /// source before a spec is built.
    #[must_use]
    pub fn extra(name: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            source: source.into(),
            signed: false,
        }
    }

    /// The name that results show, `listed by <name>`.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The source. It may carry a credential in its query, so no message repeats it.
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Whether this is the signed default index.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.signed
    }
}

/// Why a read could not use a fresh document (`plugin-index.md`, section 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum IndexNotice {
    /// The fetch failed, or the document failed the reader's checks.
    FetchFailed,
    /// The default index failed the signature check, or no plugins key can verify it.
    SignatureInvalid,
    /// The default index is below the cached floor.
    Rollback,
    /// Offline, and the index has no cache.
    OfflineNoCache,
}

impl IndexNotice {
    /// The stable code of the notice.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::FetchFailed => codes::INDEX_FETCH_FAILED,
            Self::SignatureInvalid => codes::INDEX_SIGNATURE_INVALID,
            Self::Rollback => codes::INDEX_ROLLBACK,
            Self::OfflineNoCache => codes::OFFLINE_NETWORK_NEEDED,
        }
    }
}

/// What one read gave: a document, fresh or cached, or none, and the notice when the read was
/// not a fresh fetch that passed every check.
#[derive(Debug, Clone)]
pub struct IndexRead {
    name: String,
    index: Option<Index>,
    cached_at: Option<String>,
    notice: Option<IndexNotice>,
}

impl IndexRead {
    /// The name of the index.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The document that the results come from, or `None` when the index adds no results.
    #[must_use]
    pub fn index(&self) -> Option<&Index> {
        self.index.as_ref()
    }

    /// The time of the cached fetch when the document comes from the cache.
    #[must_use]
    pub fn cached_at(&self) -> Option<&str> {
        self.cached_at.as_deref()
    }

    /// Why the read is incomplete. Offline with a cache, a read is cached and complete.
    #[must_use]
    pub fn notice(&self) -> Option<IndexNotice> {
        self.notice
    }
}

/// Reads indexes through one cache, with the compiled plugins key and the caller's clock.
#[derive(Debug, Clone, Copy)]
pub struct IndexReader<'a> {
    cache: &'a IndexCache,
    key: Option<&'a IndexKey>,
    revocations: Option<&'a VerifiedRevocations>,
    now: &'a str,
}

impl<'a> IndexReader<'a> {
    /// `key` is the compiled plugins key, or `None` when the build has no usable one; then no
    /// default index verifies. `revocations` is what
    /// [`crate::revoke::Revocations::verified_cached`] gives: without it, or while it names the
    /// plugins key, no default index verifies either. `now` is the clock as
    /// `YYYY-MM-DDTHH:MM:SSZ`, the time a fetch is recorded with.
    #[must_use]
    pub fn new(
        cache: &'a IndexCache,
        key: Option<&'a IndexKey>,
        revocations: Option<&'a VerifiedRevocations>,
        now: &'a str,
    ) -> Self {
        Self {
            cache,
            key,
            revocations,
            now,
        }
    }

    /// Read every spec in order.
    #[must_use]
    pub fn read_all(&self, specs: &[IndexSpec], network: &Network<'_>) -> Vec<IndexRead> {
        specs.iter().map(|s| self.read(s, network)).collect()
    }

    /// Read one index: fetch it online and fall back to its cache on failure, or read the
    /// cache only offline.
    #[must_use]
    pub fn read(&self, spec: &IndexSpec, network: &Network<'_>) -> IndexRead {
        let cached = self.cache.read(&spec.name, &spec.source, spec.signed);
        let client = match network {
            Network::Offline => {
                let notice = cached.is_none().then_some(IndexNotice::OfflineNoCache);
                return from_cache(spec, cached, notice);
            }
            Network::Online(client) => *client,
        };
        let fetched = if spec.signed {
            self.fetch_default(client, spec, cached.as_ref().and_then(|c| c.floor()))
        } else {
            fetch_extra(client, &spec.source).map(|index| (index, None))
        };
        match fetched {
            Ok((index, floor)) => self.accept(spec, index, floor.as_ref(), cached),
            Err(notice) => from_cache(spec, cached, Some(notice)),
        }
    }

    /// Cache a document that passed every check and return it as fresh.
    fn accept(
        &self,
        spec: &IndexSpec,
        index: Index,
        floor: Option<&IndexFloor>,
        cached: Option<CachedIndex>,
    ) -> IndexRead {
        match self
            .cache
            .write(&spec.name, &spec.source, self.now, &index, floor)
        {
            Ok(()) => {}
            // Another search accepted a newer default index meanwhile: this one is a rollback.
            Err(IndexCacheError::BelowFloor) => {
                let latest = self.cache.read(&spec.name, &spec.source, true).or(cached);
                return from_cache(spec, latest, Some(IndexNotice::Rollback));
            }
            // The results are complete; only the next fallback is older.
            Err(e) => tracing::warn!(error = %e, "plugin index cache not written"),
        }
        IndexRead {
            name: spec.name.clone(),
            index: Some(index),
            cached_at: None,
            notice: None,
        }
    }

    fn fetch_default(
        &self,
        client: &Client,
        spec: &IndexSpec,
        floor: Option<&IndexFloor>,
    ) -> Result<(Index, Option<IndexFloor>), IndexNotice> {
        let key = self.key.ok_or(IndexNotice::SignatureInvalid)?;
        let reference = oci_reference(&spec.source).ok_or(IndexNotice::FetchFailed)?;
        let verified = fetch_and_verify_index(client, &reference, key, floor, self.revocations)
            .map_err(|e| classify(&e))?;
        let floor = verified.floor().clone();
        Ok((verified.index().clone(), Some(floor)))
    }
}

fn from_cache(
    spec: &IndexSpec,
    cached: Option<CachedIndex>,
    notice: Option<IndexNotice>,
) -> IndexRead {
    let (index, cached_at) = match cached {
        Some(c) => {
            let at = c.fetched_at().to_owned();
            (Some(c.into_index()), Some(at))
        }
        None => (None, None),
    };
    IndexRead {
        name: spec.name.clone(),
        index,
        cached_at,
        notice,
    }
}

/// The notice for a refused default index.
fn classify(e: &SignedIndexError) -> IndexNotice {
    tracing::debug!(error = %e, "default plugin index refused");
    match e {
        SignedIndexError::Rollback(_) => IndexNotice::Rollback,
        SignedIndexError::Document(_) | SignedIndexError::Fetch(_) => IndexNotice::FetchFailed,
        _ => IndexNotice::SignatureInvalid,
    }
}

/// Fetch and read an unsigned extra index.
fn fetch_extra(client: &Client, source: &str) -> Result<Index, IndexNotice> {
    let failed = |e: &dyn std::fmt::Display| {
        tracing::debug!(error = %e, "plugin index fetch failed");
        IndexNotice::FetchFailed
    };
    let bytes = if source.starts_with("https://") {
        let mut buf = Vec::new();
        client
            .download(source, MAX_INDEX_BYTES as u64, &mut buf)
            .map_err(|e| failed(&e))?;
        buf
    } else {
        let reference = oci_reference(source).ok_or(IndexNotice::FetchFailed)?;
        let manifest = client
            .fetch_manifest(&reference)
            .and_then(|f| f.manifest())
            .map_err(|e| failed(&e))?;
        let mut layers = manifest
            .layers
            .iter()
            .filter(|l| l.media_type == MEDIA_PLUGIN_INDEX);
        let (Some(layer), None) = (layers.next(), layers.next()) else {
            return Err(IndexNotice::FetchFailed);
        };
        client
            .fetch_blob_bytes(&reference, layer, MAX_INDEX_BYTES as u64)
            .map_err(|e| failed(&e))?
    };
    Index::parse(&bytes).map_err(|e| failed(&e))
}

/// The reference of an `oci://` source. A source without a tag or digest names `latest`.
fn oci_reference(source: &str) -> Option<Reference> {
    let rest = source.strip_prefix("oci://")?;
    let (registry, repository, target) = Reference::parse_parts(rest).ok()?;
    Some(Reference {
        registry,
        repository,
        target: target.unwrap_or_else(|| Target::Tag(DEFAULT_TAG.to_owned())),
    })
}
