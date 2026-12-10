//! The signed default index: the first-party plugin index, published as an OCI
//! artifact and verified with the compiled plugins key only
//! (`docs/contract/plugin-index.md`, section 5.1).
//!
//! The artifact has the type [`ARTIFACT_TYPE_INDEX`], one content layer of the
//! type [`MEDIA_PLUGIN_INDEX`] that holds the canonical index document, and the
//! two signature layers of [`crate::sign`]. Its statement names the id
//! [`INDEX_ARTIFACT_ID`], the namespace [`FIRST_PARTY_NAMESPACE`] and a version
//! `1.0.<run_number>`.
//!
//! The only key source is [`IndexKey`], which holds the compiled plugins key.
//! Verification builds its own key policy from that key alone, so the release
//! key, a pinned key, a config value or a flag can never verify the default
//! index. Extra indexes are unsigned and never pass through this module.
//!
//! Both entry points take a [`VerifiedRevocations`], which only the shipped revocation source
//! makes from a list that the compiled release root signed. Without one, and while that list
//! names the plugins key, they refuse every index (section 5.1).

use std::collections::BTreeMap;

use thiserror::Error;

use crate::messages::pyenv::{self as messages, PyenvPhrase};
use crate::messages::trust::codes as trust_codes;
use crate::oci::{Client, Descriptor, Digest, Manifest, OciError, Reference};
use crate::revoke::VerifiedRevocations;
use crate::sign::{
    self, Expectation, FIRST_PARTY_NAMESPACE, KeyPolicy, MAX_MINISIG_BYTES, MAX_STATEMENT_BYTES,
    MEDIA_MINISIG, MEDIA_STATEMENT, PublicKey, SignError, Statement,
};

use super::model::{Index, IndexError, MAX_INDEX_BYTES};

/// The name of the default index, as results show it: `listed by slopvac`.
pub const DEFAULT_INDEX_NAME: &str = "slopvac";
/// Where the default index is published.
pub const DEFAULT_INDEX_SOURCE: &str = "oci://ghcr.io/slopvac/plugin-index";
/// The id that the statement of the default index names.
pub const INDEX_ARTIFACT_ID: &str = "plugin-index";
/// `artifactType` of the default index artifact. No plugin has this type.
pub const ARTIFACT_TYPE_INDEX: &str = "application/vnd.slopvac.plugin-index.v1";
/// Media type of the layer that holds the index document.
pub const MEDIA_PLUGIN_INDEX: &str = "application/vnd.slopvac.plugin-index.v1+json";

/// Why the default index was refused. Each variant leaves the cache as it was.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SignedIndexError {
    /// The build has no usable plugins key, so no default index verifies.
    #[error("{}", messages::signed_index_refused(PyenvPhrase::SignedNoKey.as_static()))]
    NoKey(#[source] SignError),
    /// The artifact does not have the shape of an index artifact.
    #[error("{}", messages::signed_index_layout(.0))]
    Layout(&'static str),
    /// No revocation list verified against the compiled release root is at hand, so slopvac
    /// cannot rule out a revoked plugins key. Code `revocation-cache-invalid`.
    #[error("{}", messages::signed_index_refused(PyenvPhrase::SignedRevocationsUnavailable.as_static()))]
    RevocationsUnavailable,
    /// The revocation list names the plugins key, so no default index verifies.
    #[error("{}", messages::signed_index_refused(PyenvPhrase::SignedKeyRevoked.as_static()))]
    KeyRevoked,
    /// The statement, its signature, its key or its binding to the manifest failed.
    #[error("{}", messages::signed_index_refused(&signature_text(.0)))]
    Signature(#[source] SignError),
    /// The signed version or `notBefore` is below the floor of an accepted index.
    #[error("{}", messages::signed_index_rollback(&.0.to_string()))]
    Rollback(#[source] SignError),
    /// The document in the content layer fails the checks of the index reader.
    #[error(transparent)]
    Document(#[from] IndexError),
    /// The registry or the network failed.
    #[error(transparent)]
    Fetch(#[from] OciError),
}

impl SignedIndexError {
    /// The published code of the failure, when it has one of its own.
    #[must_use]
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::RevocationsUnavailable => Some(trust_codes::CACHE_INVALID),
            Self::Fetch(e) => e.code(),
            _ => None,
        }
    }
}

/// The text of a refused signature. A key that is not the plugins key gets one fixed
/// sentence: the pinning hint of [`SignError::KeyNotPinned`] does not apply here.
fn signature_text(e: &SignError) -> String {
    match e {
        SignError::KeyNotPinned { .. } | SignError::FirstPartyKeyRefused => {
            PyenvPhrase::SignedNotPluginsKey.as_static().to_owned()
        }
        other => other.to_string(),
    }
}

/// The one key that verifies the default index: the plugins key compiled into the binary.
#[derive(Debug, Clone)]
pub struct IndexKey {
    key: PublicKey,
}

impl IndexKey {
    /// The compiled plugins key, [`sign::plugins_key`]. The release key is never used.
    ///
    /// # Errors
    /// [`SignedIndexError::NoKey`] when the compiled key does not parse.
    pub fn compiled() -> Result<Self, SignedIndexError> {
        sign::plugins_key()
            .map(|key| Self { key })
            .map_err(SignedIndexError::NoKey)
    }

    /// The key in the minisign public key file `text`, as the compiled key is read.
    ///
    /// # Errors
    /// [`SignedIndexError::NoKey`] when `text` is not a public key file.
    #[doc(hidden)]
    #[cfg(feature = "test-support")]
    pub fn from_pub_file(text: &str) -> Result<Self, SignedIndexError> {
        PublicKey::from_pub_file(text)
            .map(|key| Self { key })
            .map_err(SignedIndexError::NoKey)
    }

    /// A test key in place of the compiled plugins key.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn for_tests(key: PublicKey) -> Self {
        Self { key }
    }

    /// The key id, as the revocation list names keys.
    #[must_use]
    pub fn key_id(&self) -> String {
        self.key.key_id()
    }

    /// A key policy that holds this key for the first-party namespace and nothing else.
    fn policy(&self) -> KeyPolicy {
        KeyPolicy {
            first_party: vec![self.key.clone()],
            first_party_namespaces: vec![FIRST_PARTY_NAMESPACE.to_owned()],
            pinned: BTreeMap::new(),
        }
    }
}

/// The version and `notBefore` of an accepted default index. A later index below either is a
/// rollback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexFloor {
    version: String,
    not_before: String,
}

impl IndexFloor {
    /// A floor from a cached, accepted index.
    #[must_use]
    pub fn new(version: impl Into<String>, not_before: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            not_before: not_before.into(),
        }
    }

    /// The signed version.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    /// The signed `notBefore`.
    #[must_use]
    pub fn not_before(&self) -> &str {
        &self.not_before
    }

    /// Whether this floor is below `floor`: a lower version or an earlier `notBefore`, as
    /// [`sign::verify`] judges a rollback. A value that does not parse counts as below.
    #[must_use]
    pub fn is_below(&self, floor: &Self) -> bool {
        let version = |f: &Self| semver::Version::parse(&f.version).ok();
        let time = |f: &Self| sign::utc_seconds(&f.not_before);
        match (version(self), version(floor), time(self), time(floor)) {
            (Some(v), Some(fv), Some(t), Some(ft)) => v < fv || t < ft,
            _ => true,
        }
    }

    /// Whether both values have the form that an accepted index gives.
    pub(super) fn is_well_formed(&self) -> bool {
        is_index_version(&self.version) && sign::utc_seconds(&self.not_before).is_some()
    }
}

/// The parts of a default index artifact that verification reads.
#[derive(Debug, Clone, Copy)]
pub struct IndexArtifact<'a> {
    /// The artifact manifest.
    pub manifest: &'a Manifest,
    /// The bytes of the statement layer.
    pub statement: &'a [u8],
    /// The text of the `.minisig` layer.
    pub minisig: &'a str,
    /// The bytes of the index document layer.
    pub document: &'a [u8],
}

/// A default index that passed every check.
#[derive(Debug, Clone)]
pub struct VerifiedIndex {
    index: Index,
    evidence: IndexEvidence,
}

/// The signed parts of a verified default index: its manifest, statement, `.minisig` and
/// document as fetched, and the floor that the statement sets. The cache keeps them, so that
/// every read of a cached default index verifies it again (plugin-index.md, section 8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEvidence {
    pub(super) floor: IndexFloor,
    pub(super) manifest: Manifest,
    pub(super) statement: String,
    pub(super) minisig: String,
    pub(super) document: String,
}

impl IndexEvidence {
    /// The floor of the verified statement.
    #[must_use]
    pub fn floor(&self) -> &IndexFloor {
        &self.floor
    }

    /// The evidence as an artifact, to verify again.
    pub(super) fn artifact(&self) -> IndexArtifact<'_> {
        IndexArtifact {
            manifest: &self.manifest,
            statement: self.statement.as_bytes(),
            minisig: &self.minisig,
            document: self.document.as_bytes(),
        }
    }

    /// Test seam: evidence that carries `index` and `floor` and verifies under no key. The
    /// cache stores it as it stores real evidence; a reader refuses it.
    #[doc(hidden)]
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn for_tests(index: &Index, floor: IndexFloor) -> Self {
        Self::for_tests_with_document(&index.to_json(), floor)
    }

    /// Test seam: as [`IndexEvidence::for_tests`], with `document` as the fetched bytes. The
    /// statement is unsigned and sets `floor`, as a fetched statement sets the floor that the
    /// cache keeps.
    #[doc(hidden)]
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn for_tests_with_document(document: &str, floor: IndexFloor) -> Self {
        let manifest = Manifest {
            schema_version: 2,
            media_type: None,
            artifact_type: None,
            config: Descriptor::for_bytes("application/vnd.oci.empty.v1+json", b"{}"),
            layers: vec![],
            subject: None,
            annotations: BTreeMap::new(),
        };
        let statement = Statement::for_manifest(
            FIRST_PARTY_NAMESPACE,
            INDEX_ARTIFACT_ID,
            floor.version(),
            "0000000000000000",
            floor.not_before(),
            &manifest,
        )
        .canonical_bytes();
        Self {
            floor,
            manifest,
            statement: String::from_utf8(statement).unwrap_or_default(),
            minisig: String::new(),
            document: document.to_owned(),
        }
    }
}

/// The floor that `statement` sets, read without verifying it, or `None` when it is not a
/// statement with a floor of the form an accepted index gives. The cache takes the floor from
/// here; the reader verifies the statement before it shows the record.
pub(super) fn statement_floor(statement: &str) -> Option<IndexFloor> {
    sign::parse_canonical::<Statement>(statement.as_bytes(), MAX_STATEMENT_BYTES)
        .ok()
        .map(|s| IndexFloor::new(s.version, s.not_before))
        .filter(IndexFloor::is_well_formed)
}

impl VerifiedIndex {
    /// The index document.
    #[must_use]
    pub fn index(&self) -> &Index {
        &self.index
    }

    /// The new floor: the signed version and `notBefore` of this index.
    #[must_use]
    pub fn floor(&self) -> &IndexFloor {
        &self.evidence.floor
    }

    /// The signed parts, for the cache.
    #[must_use]
    pub fn evidence(&self) -> &IndexEvidence {
        &self.evidence
    }
}

/// Verify a default index artifact from `registry` with `key`, against `floor` when the cache
/// holds an accepted index. `revocations` is the list that
/// [`crate::revoke::Revocations::verified_cached`] gives, `None` when it gives none.
///
/// The checks run in this order: the key against `revocations`, the artifact type and layer set,
/// the size of the signature, the statement against the
/// plugins key and the manifest, the rollback floor, the version form, the document against its
/// layer, and the document itself.
///
/// # Errors
/// The first failing check, as a [`SignedIndexError`].
pub fn verify_index(
    artifact: &IndexArtifact<'_>,
    key: &IndexKey,
    registry: &str,
    floor: Option<&IndexFloor>,
    revocations: Option<&VerifiedRevocations>,
) -> Result<VerifiedIndex, SignedIndexError> {
    check_key(key, revocations)?;
    let layer = document_layer(artifact.manifest)?;
    if artifact.minisig.len() > MAX_MINISIG_BYTES {
        return Err(signature_too_large());
    }
    let floor = verify_statement(artifact, key, registry, floor)?;
    let index = read_document(layer, artifact.document)?;
    verified(index, floor, artifact)
}

/// Fetch the default index artifact at `reference` through `client` and verify it as
/// [`verify_index`] does. The key is checked against `revocations` before any request, and the
/// statement before the document is fetched.
///
/// # Errors
/// [`SignedIndexError::Fetch`] for registry failures, otherwise as [`verify_index`].
pub fn fetch_and_verify_index(
    client: &Client,
    reference: &Reference,
    key: &IndexKey,
    floor: Option<&IndexFloor>,
    revocations: Option<&VerifiedRevocations>,
) -> Result<VerifiedIndex, SignedIndexError> {
    check_key(key, revocations)?;
    let manifest = client.fetch_manifest(reference)?.manifest()?;
    let layer = document_layer(&manifest)?;
    let (statement_layer, minisig_layer) =
        sign::signature_layers(&manifest).map_err(SignedIndexError::Signature)?;
    if statement_layer.size > MAX_STATEMENT_BYTES as u64 {
        return Err(SignedIndexError::Signature(SignError::StatementTooLarge));
    }
    if minisig_layer.size > MAX_MINISIG_BYTES as u64 {
        return Err(signature_too_large());
    }
    let statement =
        client.fetch_blob_bytes(reference, statement_layer, MAX_STATEMENT_BYTES as u64)?;
    let minisig = client.fetch_blob_bytes(reference, minisig_layer, MAX_MINISIG_BYTES as u64)?;
    let minisig = String::from_utf8(minisig)
        .map_err(|_| SignedIndexError::Signature(SignError::BadSignature))?;
    let checked = IndexArtifact {
        manifest: &manifest,
        statement: &statement,
        minisig: &minisig,
        document: &[],
    };
    let floor = verify_statement(&checked, key, &reference.registry, floor)?;
    // An over-cap layer fails here as a fetch, before any byte of it is read.
    let document = client.fetch_blob_bytes(reference, layer, MAX_INDEX_BYTES as u64)?;
    let index = read_document(layer, &document)?;
    verified(
        index,
        floor,
        &IndexArtifact {
            document: &document,
            ..checked
        },
    )
}

/// A verified index with its evidence. A statement or document that passed verification is
/// JSON, so UTF-8; anything else is refused as a layout error.
fn verified(
    index: Index,
    floor: IndexFloor,
    artifact: &IndexArtifact<'_>,
) -> Result<VerifiedIndex, SignedIndexError> {
    let text = |b: &[u8]| {
        String::from_utf8(b.to_vec())
            .map_err(|_| SignedIndexError::Layout(PyenvPhrase::SignedContent.as_static()))
    };
    Ok(VerifiedIndex {
        index,
        evidence: IndexEvidence {
            floor,
            manifest: artifact.manifest.clone(),
            statement: text(artifact.statement)?,
            minisig: artifact.minisig.to_owned(),
            document: text(artifact.document)?,
        },
    })
}

/// Refuse every index without a verified revocation list, or while it names the plugins key.
fn check_key(
    key: &IndexKey,
    revocations: Option<&VerifiedRevocations>,
) -> Result<(), SignedIndexError> {
    let list = revocations.ok_or(SignedIndexError::RevocationsUnavailable)?;
    if list.list().revokes_key(&key.key_id()) {
        Err(SignedIndexError::KeyRevoked)
    } else {
        Ok(())
    }
}

/// A `.minisig` over the cap of threat-model.md, section 5.1.
fn signature_too_large() -> SignedIndexError {
    SignedIndexError::Layout(PyenvPhrase::SignedSignatureTooLarge.as_static())
}

/// The one document layer of an index artifact, after the artifact type check.
fn document_layer(manifest: &Manifest) -> Result<&Descriptor, SignedIndexError> {
    if manifest.artifact_type.as_deref() != Some(ARTIFACT_TYPE_INDEX) {
        return Err(SignedIndexError::Layout(
            PyenvPhrase::SignedArtifactType.as_static(),
        ));
    }
    let mut content = manifest
        .layers
        .iter()
        .filter(|l| l.media_type != MEDIA_STATEMENT && l.media_type != MEDIA_MINISIG);
    match (content.next(), content.next()) {
        (Some(layer), None) if layer.media_type == MEDIA_PLUGIN_INDEX => Ok(layer),
        _ => Err(SignedIndexError::Layout(
            PyenvPhrase::SignedLayers.as_static(),
        )),
    }
}

/// Verify the statement with the plugins key alone and return the floor it sets.
fn verify_statement(
    artifact: &IndexArtifact<'_>,
    key: &IndexKey,
    registry: &str,
    floor: Option<&IndexFloor>,
) -> Result<IndexFloor, SignedIndexError> {
    // The version is not known before the statement is read, so it is taken from the
    // statement and checked once the signature holds. A statement that does not parse
    // fails the same way inside `sign::verify`.
    let claimed = sign::parse_canonical::<Statement>(artifact.statement, MAX_STATEMENT_BYTES)
        .map(|s| s.version)
        .unwrap_or_default();
    let expect = Expectation {
        id: INDEX_ARTIFACT_ID,
        registry,
        namespace: FIRST_PARTY_NAMESPACE,
        version: &claimed,
        artifact_types: &[ARTIFACT_TYPE_INDEX],
        floor: floor.map(|f| (f.version(), f.not_before())),
        allow_downgrade: false,
    };
    let verified = sign::verify(
        artifact.manifest,
        artifact.statement,
        artifact.minisig,
        &key.policy(),
        &expect,
    )
    .map_err(|e| match e {
        SignError::Rollback(_) => SignedIndexError::Rollback(e),
        SignError::Fetch(f) => SignedIndexError::Fetch(f),
        other => SignedIndexError::Signature(other),
    })?;
    let statement = verified.statement();
    if !is_index_version(&statement.version) {
        return Err(SignedIndexError::Layout(
            PyenvPhrase::SignedVersionForm.as_static(),
        ));
    }
    Ok(IndexFloor::new(
        statement.version.clone(),
        statement.not_before.clone(),
    ))
}

/// Whether `version` has the form `1.0.<number>`.
fn is_index_version(version: &str) -> bool {
    semver::Version::parse(version)
        .is_ok_and(|v| v.major == 1 && v.minor == 0 && v.pre.is_empty() && v.build.is_empty())
}

/// Check `bytes` against the signed layer, then read them as an index document.
fn read_document(layer: &Descriptor, bytes: &[u8]) -> Result<Index, SignedIndexError> {
    if bytes.len() as u64 != layer.size || Digest::of(bytes) != layer.digest {
        return Err(SignedIndexError::Layout(
            PyenvPhrase::SignedContent.as_static(),
        ));
    }
    Ok(Index::parse(bytes)?)
}
