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
use crate::messages::trust::codes as trust_codes;
use crate::oci::{Client, OciError, Reference, Target};
use crate::revoke::{RevocationNotice, VerifiedRevocations};
use crate::sync::Network;

use super::cache::{CachedIndex, IndexCache, IndexCacheError};
use super::model::{Index, MAX_INDEX_BYTES};
use super::signed::{
    DEFAULT_INDEX_NAME, DEFAULT_INDEX_SOURCE, IndexFloor, IndexKey, MEDIA_PLUGIN_INDEX,
    SignedIndexError, VerifiedIndex, fetch_and_verify_index, verify_index,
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
    /// No verified revocation list in force is at hand, so the plugins key of the default
    /// index could not be checked.
    RevocationsUnavailable,
    /// The revocation list in force revokes the plugins key of the default index.
    KeyRevoked,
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
            Self::RevocationsUnavailable => codes::INDEX_REVOCATIONS_UNAVAILABLE,
            Self::KeyRevoked => codes::INDEX_KEY_REVOKED,
            Self::Rollback => codes::INDEX_ROLLBACK,
            Self::OfflineNoCache => codes::OFFLINE_NETWORK_NEEDED,
        }
    }
}

/// What one read gave: a document, fresh or cached, or none, the notice when the read was
/// not a fresh fetch that passed every check, and a warning that does not make it incomplete.
#[derive(Debug, Clone)]
pub struct IndexRead {
    name: String,
    index: Option<Index>,
    cached_at: Option<String>,
    notice: Option<IndexNotice>,
    warning: Option<RevocationNotice>,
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

    /// A warning to show with the results, which leaves the read complete: offline, the
    /// default index shown was verified with a revocation list past its signed `expires`
    /// ([`RevocationNotice::Stale`], code `revocation-list-stale`).
    #[must_use]
    pub fn warning(&self) -> Option<&RevocationNotice> {
        self.warning.as_ref()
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
    /// plugins key, no default index verifies either. Online, a list past its signed `expires`
    /// at `now` verifies no default index; offline, it is used, and a read that shows the
    /// default index carries [`IndexRead::warning`] (threat model, section 5.3). A `now` that
    /// is not a time in the form `YYYY-MM-DDTHH:MM:SSZ` verifies no default index, online or
    /// offline. `now` is also the time a fetch is recorded with.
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
    /// cache only offline. A cached default index is verified again on every read, against the
    /// plugins key and the revocation list; one that fails is not shown. A fresh default index
    /// is shown only once the cache holds it and its floor.
    #[must_use]
    pub fn read(&self, spec: &IndexSpec, network: &Network<'_>) -> IndexRead {
        let online = matches!(network, Network::Online(_));
        let (this, stale) = if spec.signed {
            self.in_force(online)
        } else {
            (*self, None)
        };
        let client = match network {
            Network::Offline => {
                let checked =
                    this.checked(spec, this.cache.read(&spec.name, &spec.source, spec.signed));
                let notice = checked.refused.or_else(|| {
                    checked
                        .cached
                        .is_none()
                        .then_some(IndexNotice::OfflineNoCache)
                });
                let shown = checked.cached.is_some();
                let mut read = from_cache(spec, checked.cached, notice);
                read.warning = stale.filter(|_| shown);
                return read;
            }
            Network::Online(client) => *client,
        };
        let fetched = if spec.signed {
            // The floor is the one of the statement that verified, not the stored copy.
            let floor = this
                .checked(spec, this.cache.read(&spec.name, &spec.source, true))
                .floor;
            this.fetch_default(client, spec, floor.as_ref())
                .map(|v| Fetched::Default(Box::new(v)))
        } else {
            fetch_extra(client, &spec.source).map(Fetched::Extra)
        };
        match fetched {
            Ok(fetched) => this.accept(spec, fetched),
            Err(notice) => this.fallback(spec, notice),
        }
    }

    /// This reader with the revocation list that is in force for a read of the default index,
    /// and the warning that a shown index carries. Online, a list past its `expires` is a
    /// replayed old one and verifies nothing. Offline, it is used, with the warning
    /// `revocation-list-stale`. A malformed clock confirms no list, so nothing verifies.
    fn in_force(&self, online: bool) -> (Self, Option<RevocationNotice>) {
        let refuse = Self {
            revocations: None,
            ..*self
        };
        let Some(list) = self.revocations else {
            return (*self, None);
        };
        match list.expired_at(self.now) {
            Some(false) => (*self, None),
            None => {
                tracing::debug!(
                    code = trust_codes::CLOCK_INVALID,
                    "clock malformed; no default plugin index verifies"
                );
                (refuse, None)
            }
            Some(true) if online => {
                tracing::debug!(
                    code = trust_codes::LIST_STALE,
                    "revocation list expired; no default plugin index verifies"
                );
                (refuse, None)
            }
            Some(true) => {
                tracing::warn!(
                    code = trust_codes::LIST_STALE,
                    expires = list.list().expires().unwrap_or_default(),
                    "default plugin index verified offline with an expired revocation list"
                );
                (*self, Some(list.stale_notice()))
            }
        }
    }

    /// The cache as it is now, under its lock, verified again, with `notice`. The cache read
    /// before the fetch is never shown: another search may have raised the floor since. When
    /// the lock cannot be taken, no cache is shown.
    fn fallback(&self, spec: &IndexSpec, notice: IndexNotice) -> IndexRead {
        let latest = self
            .cache
            .read_latest(&spec.name, &spec.source, spec.signed)
            .inspect_err(|e| tracing::debug!(code = e.code(), "plugin index cache not read"))
            .ok()
            .flatten();
        let checked = self.checked(spec, latest);
        from_cache(spec, checked.cached, Some(notice))
    }

    /// `cached` when it is an extra index, or a default index whose evidence verifies again
    /// with the plugins key and the revocation list, with the floor of its verified statement.
    /// Otherwise no cache, and the notice why.
    fn checked(&self, spec: &IndexSpec, cached: Option<CachedIndex>) -> Checked {
        let Some(cached) = cached else {
            return Checked::default();
        };
        if !spec.signed {
            return Checked {
                cached: Some(cached),
                ..Checked::default()
            };
        }
        let refused = |notice| Checked {
            refused: Some(notice),
            ..Checked::default()
        };
        let (Some(key), Some(reference), Some(evidence)) =
            (self.key, oci_reference(&spec.source), cached.evidence())
        else {
            return refused(IndexNotice::SignatureInvalid);
        };
        match verify_index(
            &evidence.artifact(),
            key,
            &reference.registry,
            None,
            self.revocations,
        ) {
            Ok(verified) => Checked {
                floor: Some(verified.floor().clone()),
                cached: Some(cached),
                refused: None,
            },
            Err(e) => refused(classify(&e)),
        }
    }

    /// Cache a document that passed every check and return it as fresh. A default index whose
    /// cache write fails is not shown: a later, older index would pass against the floor that
    /// stayed. The read falls back to the cache with `index-fetch-failed`.
    fn accept(&self, spec: &IndexSpec, fetched: Fetched) -> IndexRead {
        let (written, index) = match fetched {
            Fetched::Default(v) => (
                self.cache
                    .write_default(&spec.name, &spec.source, self.now, v.evidence()),
                v.index().clone(),
            ),
            Fetched::Extra(index) => (
                self.cache.write(&spec.name, &spec.source, self.now, &index),
                index,
            ),
        };
        match written {
            Ok(()) => {}
            // Another search accepted a newer default index meanwhile: this one is a rollback.
            Err(IndexCacheError::BelowFloor) => return self.fallback(spec, IndexNotice::Rollback),
            Err(e) if spec.signed => {
                tracing::warn!(code = e.code(), "default plugin index cache not written");
                return self.fallback(spec, IndexNotice::FetchFailed);
            }
            // The results are complete; only the next fallback is older.
            Err(e) => tracing::warn!(error = %e, "plugin index cache not written"),
        }
        IndexRead {
            name: spec.name.clone(),
            index: Some(index),
            cached_at: None,
            notice: None,
            warning: None,
        }
    }

    fn fetch_default(
        &self,
        client: &Client,
        spec: &IndexSpec,
        floor: Option<&IndexFloor>,
    ) -> Result<VerifiedIndex, IndexNotice> {
        let key = self.key.ok_or(IndexNotice::SignatureInvalid)?;
        let reference = oci_reference(&spec.source).ok_or(IndexNotice::FetchFailed)?;
        // The login goes first. Only a denial at the token request, and no other failure,
        // earns one anonymous retry; if that fails too, the original failure is reported.
        let first = fetch_and_verify_index(client, &reference, key, floor, self.revocations);
        let denied = matches!(
            &first,
            Err(SignedIndexError::Fetch(OciError::LoginDenied(_)))
        );
        if !denied {
            return first.map_err(|e| classify(&e));
        }
        let public = client.without_login();
        fetch_and_verify_index(&public, &reference, key, floor, self.revocations)
            .or(first)
            .map_err(|e| classify(&e))
    }
}

/// A fetched index that passed its checks.
enum Fetched {
    Default(Box<VerifiedIndex>),
    Extra(Index),
}

/// What [`IndexReader::checked`] gives: the cache to show, the floor of its verified
/// statement for a default index, and the notice when a cached default index was refused.
#[derive(Default)]
struct Checked {
    cached: Option<CachedIndex>,
    floor: Option<IndexFloor>,
    refused: Option<IndexNotice>,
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
        warning: None,
    }
}

/// The notice for a refused default index. Only a fixed reason is logged: the error text
/// can quote the document or the registry's answer.
fn classify(e: &SignedIndexError) -> IndexNotice {
    let reason = match e {
        SignedIndexError::Rollback(_) => "rollback",
        SignedIndexError::Document(_) => "document",
        SignedIndexError::Fetch(_) => "fetch",
        SignedIndexError::KeyRevoked => "key revoked",
        SignedIndexError::RevocationsUnavailable => "no verified revocation list",
        _ => "signature",
    };
    tracing::debug!(reason, code = e.code(), "default plugin index refused");
    match e {
        SignedIndexError::Rollback(_) => IndexNotice::Rollback,
        SignedIndexError::Document(_) | SignedIndexError::Fetch(_) => IndexNotice::FetchFailed,
        SignedIndexError::RevocationsUnavailable => IndexNotice::RevocationsUnavailable,
        SignedIndexError::KeyRevoked => IndexNotice::KeyRevoked,
        _ => IndexNotice::SignatureInvalid,
    }
}

/// Fetch and read an unsigned extra index.
fn fetch_extra(client: &Client, source: &str) -> Result<Index, IndexNotice> {
    // Only a fixed reason and the stable code are logged: error text can quote the document.
    let failed = |reason: &'static str, code: Option<&'static str>| {
        tracing::debug!(reason, code, "plugin index fetch failed");
        IndexNotice::FetchFailed
    };
    let bytes = if source.starts_with("https://") {
        let mut buf = Vec::new();
        client
            .download(source, MAX_INDEX_BYTES as u64, &mut buf)
            .map_err(|e| failed("download", e.code()))?;
        buf
    } else {
        let reference = oci_reference(source).ok_or(IndexNotice::FetchFailed)?;
        let manifest = client
            .fetch_manifest(&reference)
            .and_then(|f| f.manifest())
            .map_err(|e| failed("manifest", e.code()))?;
        let mut layers = manifest
            .layers
            .iter()
            .filter(|l| l.media_type == MEDIA_PLUGIN_INDEX);
        let (Some(layer), None) = (layers.next(), layers.next()) else {
            return Err(IndexNotice::FetchFailed);
        };
        client
            .fetch_blob_bytes(&reference, layer, MAX_INDEX_BYTES as u64)
            .map_err(|e| failed("layer", e.code()))?
    };
    Index::parse(&bytes).map_err(|_| failed("document", None))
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
