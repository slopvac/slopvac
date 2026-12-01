//! `plugins publish`: read back the layout that `plugins build` wrote, add the publisher's
//! signature, check it as sync checks a fetched artifact, and push the artifact to the
//! repository that the build named (threat model, section 5.1, and TM-42).
//!
//! Signing stays outside slopvac: the publisher signs `statement.json` with minisign and
//! hands the signature to [`Layout::sign`].

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use crate::author::{ANNOTATION_DESTINATION, ANNOTATION_REF_NAME, STATEMENT_FILE};
use crate::lock::PackId;
use crate::messages::sync as messages;
use crate::oci::{
    Client, Descriptor, Digest, Index, MAX_BLOB_BYTES, MAX_MANIFEST_BYTES, MEDIA_MANIFEST,
    Manifest, OciError, Reference, Target,
};
use crate::revoke::Revocations;
use crate::sign::{
    self, ANNOTATION_ID, Expectation, KeyPolicy, MAX_STATEMENT_BYTES, MEDIA_MINISIG,
    MEDIA_STATEMENT,
};
use crate::sync::{ARTIFACT_TYPE_CODE, ARTIFACT_TYPE_DATA, SyncError};

/// The scheme of the destination that the build records.
const OCI_SCHEME: &str = "oci://";

/// What is wrong with a layout, as a fixed reason that names no path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LayoutFault {
    /// `index.json` does not parse, or does not hold exactly one manifest entry.
    Index,
    /// The index entry has no destination or tag annotation, or the destination does not
    /// parse as a repository.
    Annotations,
    /// The manifest blob does not parse, or names no plugin id.
    Manifest,
    /// A blob is missing, over its cap or not what its digest says.
    Blob,
    /// `statement.json` is over its cap.
    Statement,
}

/// Why a layout could not be read.
#[derive(Debug)]
#[non_exhaustive]
pub enum LayoutError {
    /// A file of the layout could not be read.
    Io(io::Error),
    /// A file of the layout breaks the form that `plugins build` writes.
    Invalid(LayoutFault),
}

/// An unsigned artifact as `plugins build` left it, read back from its layout.
#[derive(Debug, Clone)]
pub struct Layout {
    id: PackId,
    manifest: Manifest,
    blobs: BTreeMap<Digest, Vec<u8>>,
    statement: Vec<u8>,
    version: String,
    repository: Reference,
}

/// A signed artifact, ready to push.
#[derive(Debug, Clone)]
pub struct Signed {
    manifest: Manifest,
    bytes: Vec<u8>,
    digest: Digest,
    blobs: Vec<(Descriptor, Vec<u8>)>,
}

impl Signed {
    /// The digest of the signed manifest, which the tag points at after the push.
    #[must_use]
    pub fn digest(&self) -> &Digest {
        &self.digest
    }
}

/// What a push did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pushed {
    /// The artifact went up and the tag now names it.
    Published,
    /// The tag already named this artifact, so nothing was sent.
    Unchanged,
}

/// Why a push stopped.
#[derive(Debug)]
pub enum PushError {
    /// The tag names another artifact. A version is published once.
    VersionExists {
        /// The digest that the tag names.
        existing: Digest,
    },
    /// The registry refused the credentials with 401 or 403.
    WriteDenied,
    /// Any other registry failure.
    Oci(OciError),
}

impl From<OciError> for PushError {
    fn from(e: OciError) -> Self {
        match e {
            OciError::Denied(_) => Self::WriteDenied,
            other => Self::Oci(other),
        }
    }
}

/// Read `path` if it is a regular file of at most `max` bytes.
fn read_capped(path: &Path, max: u64, over: LayoutFault) -> Result<Vec<u8>, LayoutError> {
    let meta = fs::metadata(path).map_err(LayoutError::Io)?;
    if !meta.is_file() || meta.len() > max {
        return Err(LayoutError::Invalid(over));
    }
    fs::read(path).map_err(LayoutError::Io)
}

/// Read a blob of the layout and check it against `descriptor`.
fn read_blob(layout: &Path, descriptor: &Descriptor, max: u64) -> Result<Vec<u8>, LayoutError> {
    let path = layout.join("blobs/sha256").join(descriptor.digest.hex());
    let bytes = match read_capped(&path, max, LayoutFault::Blob) {
        Err(LayoutError::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
            return Err(LayoutError::Invalid(LayoutFault::Blob));
        }
        other => other?,
    };
    if Digest::of(&bytes) != descriptor.digest || bytes.len() as u64 != descriptor.size {
        return Err(LayoutError::Invalid(LayoutFault::Blob));
    }
    Ok(bytes)
}

/// Read the layout that `plugins build` wrote into `layout`.
///
/// # Errors
/// [`LayoutError::Io`] when a file cannot be read, such as a layout that does not exist, and
/// [`LayoutError::Invalid`] when a file breaks the form that the build writes.
pub fn read_layout(layout: &Path) -> Result<Layout, LayoutError> {
    let cap = MAX_MANIFEST_BYTES as u64;
    let index = read_capped(&layout.join("index.json"), cap, LayoutFault::Index)?;
    let index: Index =
        serde_json::from_slice(&index).map_err(|_| LayoutError::Invalid(LayoutFault::Index))?;
    let [entry] = index.manifests.as_slice() else {
        return Err(LayoutError::Invalid(LayoutFault::Index));
    };
    if entry.media_type != MEDIA_MANIFEST {
        return Err(LayoutError::Invalid(LayoutFault::Index));
    }
    let annotation = |key: &str| {
        entry
            .annotations
            .get(key)
            .cloned()
            .ok_or(LayoutError::Invalid(LayoutFault::Annotations))
    };
    let version = annotation(ANNOTATION_REF_NAME)?;
    let destination = annotation(ANNOTATION_DESTINATION)?;
    let repository = destination
        .strip_prefix(OCI_SCHEME)
        .and_then(|rest| Reference::parse_parts(rest).ok())
        .and_then(|(registry, repository, target)| {
            target.is_none().then(|| Reference {
                registry,
                repository,
                target: Target::Tag(version.clone()),
            })
        })
        .ok_or(LayoutError::Invalid(LayoutFault::Annotations))?;
    let bytes = read_blob(layout, entry, cap)?;
    let manifest: Manifest =
        serde_json::from_slice(&bytes).map_err(|_| LayoutError::Invalid(LayoutFault::Manifest))?;
    let id: PackId = manifest
        .annotations
        .get(ANNOTATION_ID)
        .and_then(|id| id.parse().ok())
        .ok_or(LayoutError::Invalid(LayoutFault::Manifest))?;
    let mut blobs = BTreeMap::new();
    for descriptor in std::iter::once(&manifest.config).chain(&manifest.layers) {
        blobs.insert(
            descriptor.digest.clone(),
            read_blob(layout, descriptor, MAX_BLOB_BYTES)?,
        );
    }
    let statement = read_capped(
        &layout.join(STATEMENT_FILE),
        MAX_STATEMENT_BYTES as u64,
        LayoutFault::Statement,
    )?;
    Ok(Layout {
        id,
        manifest,
        blobs,
        statement,
        version,
        repository,
    })
}

impl Layout {
    /// The repository and tag that the build named.
    #[must_use]
    pub fn reference(&self) -> &Reference {
        &self.repository
    }

    /// The plugin id from the manifest.
    #[must_use]
    pub fn id(&self) -> &str {
        self.id.as_str()
    }

    /// The version that the artifact is tagged with.
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    /// The artifact with the statement and `minisig` as its two last layers, in the order
    /// that sync reads them.
    #[must_use]
    pub fn sign(&self, minisig: &str) -> Signed {
        let statement = Descriptor::for_bytes(MEDIA_STATEMENT, &self.statement);
        let signature = Descriptor::for_bytes(MEDIA_MINISIG, minisig.as_bytes());
        let mut manifest = self.manifest.clone();
        manifest.layers.push(statement.clone());
        manifest.layers.push(signature.clone());
        // Serialising the manifest type cannot fail.
        let bytes = serde_json::to_vec(&manifest).unwrap_or_default();
        let mut blobs = vec![(
            self.manifest.config.clone(),
            self.blobs
                .get(&self.manifest.config.digest)
                .cloned()
                .unwrap_or_default(),
        )];
        for layer in &self.manifest.layers {
            let data = self.blobs.get(&layer.digest).cloned().unwrap_or_default();
            blobs.push((layer.clone(), data));
        }
        blobs.push((statement, self.statement.clone()));
        blobs.push((signature, minisig.as_bytes().to_vec()));
        Signed {
            digest: Digest::of(&bytes),
            manifest,
            bytes,
            blobs,
        }
    }

    /// Check `signed` as sync checks a fetched artifact of this repository: the signature over
    /// the statement, by a key that `policy` holds for the registry host and namespace, the
    /// statement against the manifest, and the cached revocation list. Nothing is fetched.
    ///
    /// # Errors
    /// The refusal that sync gives: [`SyncError::Sign`] for a signature that does not verify
    /// or a key that is not pinned, [`SyncError::Revoked`] for a revoked key or artifact, and
    /// [`SyncError::Revocation`] for a cached list that cannot be used.
    pub fn verify(
        &self,
        signed: &Signed,
        minisig: &str,
        policy: &KeyPolicy,
        revocations: &Revocations,
    ) -> Result<(), SyncError> {
        let id = self.id.clone();
        let namespace = self
            .repository
            .repository
            .split_once('/')
            .map_or(self.repository.repository.as_str(), |(n, _)| n);
        let expect = Expectation {
            id: self.id(),
            registry: &self.repository.registry,
            namespace,
            version: &self.version,
            artifact_types: &[ARTIFACT_TYPE_DATA, ARTIFACT_TYPE_CODE],
            floor: None,
            allow_downgrade: false,
        };
        let verified = sign::verify(&signed.manifest, &self.statement, minisig, policy, &expect)
            .map_err(|source| SyncError::Sign {
                id: id.clone(),
                source,
            })?;
        let list = revocations.cached()?.list;
        let key_id = verified.key().key_id();
        if list.revokes_key(&key_id) {
            return Err(SyncError::Revoked {
                id,
                what: messages::revoked_key(&key_id),
            });
        }
        if list.revokes_digest(&signed.digest.to_string()) {
            return Err(SyncError::Revoked {
                id,
                what: messages::revoked_artifact(&signed.digest),
            });
        }
        Ok(())
    }
}

/// Push `signed` to `reference`: every blob, the manifest by its digest, and then the tag.
/// A tag that names this artifact already sends nothing more. A tag that names another
/// artifact stops the push before any upload, so a published version never changes.
///
/// # Errors
/// [`PushError::VersionExists`], [`PushError::WriteDenied`] for 401 or 403 at any step, and
/// [`PushError::Oci`] for any other registry failure.
pub fn push(client: &Client, reference: &Reference, signed: &Signed) -> Result<Pushed, PushError> {
    match client.fetch_manifest(reference) {
        Ok(found) if found.digest == signed.digest => return Ok(Pushed::Unchanged),
        Ok(found) => {
            return Err(PushError::VersionExists {
                existing: found.digest,
            });
        }
        Err(OciError::NotFound(_)) => {}
        Err(e) => return Err(e.into()),
    }
    for (descriptor, bytes) in &signed.blobs {
        client.push_blob(reference, &descriptor.media_type, bytes)?;
    }
    let by_digest = Reference {
        target: Target::Digest(signed.digest.clone()),
        ..reference.clone()
    };
    client.push_manifest(&by_digest, MEDIA_MANIFEST, &signed.bytes)?;
    client.push_manifest(reference, MEDIA_MANIFEST, &signed.bytes)?;
    Ok(Pushed::Published)
}
