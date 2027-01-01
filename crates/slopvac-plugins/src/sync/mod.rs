//! `slopvac plugins sync`, `status` and the CI lock check (contract:
//! `docs/contract/plugins.md` section 7, threat model sections 5 and 6.5).
//!
//! This module is a library. The CLI (`slopvac-8l4.12`) picks the data
//! directory and the network mode, builds a [`Syncer`] and prints the result.
//!
//! # What sync does
//!
//! `sync` installs exactly the lock, nothing newer. For each entry it:
//!
//! 1. resolves the source: an OCI reference (fetched by the lock's manifest
//!    digest, never by tag), an `https://` archive, a `git+https://` repository
//!    pinned to a full commit, or a path in the project;
//! 2. checks the digest the lock pins before anything is trusted. For git the
//!    digest is the tree hash of the commit's files, computed from an export
//!    without a checkout by a `git` subprocess with a scrubbed environment (no
//!    hooks, filters, links or submodules);
//! 3. for OCI, verifies the minisign statement against the keys in
//!    [`KeyPolicy`] and checks that it is the signature the lock records (key
//!    id and `notBefore` floor). A first-party namespace holds only the
//!    compiled key (`crate::sign`), and any other key id fails closed (TM-22);
//! 4. extracts the layer into the store by tree hash ([`crate::extract`]).
//!
//! Before any plugin, sync gets the revocation list ([`crate::revoke`]): online
//! it fetches and caches it, offline it reads the cache. A locked digest or a
//! signing key on the list fails with [`SyncError::Revoked`] before anything
//! is extracted. A stale or missing cache only adds a notice to the report.
//!
//! Every plugin is resolved and verified before the first one is extracted, so a
//! bad plugin leaves the store unchanged (all-or-nothing for verification). The
//! lock file is never written here.
//!
//! # Cache and offline mode
//!
//! Content is cached under its own sha256 (see [`Store`]). A cached blob is
//! hashed again on every use, so the network is only needed for content the
//! cache lacks; a repeat sync makes no request for plugin content (it still
//! fetches the revocation list). Offline mode
//! ([`Network::Offline`]) uses nothing else and fails with
//! [`SyncError::OfflinePluginMissing`] (`offline-plugin-missing`), naming the plugin
//! and the digest. A cached tree that no longer matches its record is removed
//! (threat model E8): online it is installed again, offline sync exits 2.
//!
//! A git plugin has no archive to cache: the stored tree is the cache, found by
//! its hash (the digest) and hashed again on every use, so a warm cache needs
//! neither the network nor `git`.
//!
//! Sync never trusts a record to say which tree belongs to a digest: it
//! extracts again from the verified blob and records the resulting tree hash.
//! Whatever loads a plugin at run time recomputes the tree hash itself.
//!
//! Concurrent syncs into one store are safe for extraction (atomic renames) but
//! may both download a blob. Locking is not implemented.

mod cache;
mod error;
mod git;
mod verified;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use semver::{Version, VersionReq};

pub(crate) use cache::StagedArchive;
use cache::{Accepted, Download, Lookup};
pub use cache::{Store, StoreLock, TreeState};
pub use error::{CacheCause, FieldFault, NoKind, SyncError};
use verified::Cached;
pub use verified::{InPlace, OpenedDir, VerifiedTree, exec_source_of, in_place_dir, in_place_tree};

use crate::extract::{
    ExecSource, ExtractError, Limits, StagedExtraction, StagedTree, TreeHash, open_regular_at,
    stage_targz, tree_hash_capturing_in, verify_tree_capturing_in,
};
use crate::launch::Launcher;
use crate::lock::{
    LockedPlugin, Lockfile, OutdatedLockedPlugin, PluginId, PluginKind, ResolvedPlugin, SourceKind,
    diff, outdated as lock_outdated,
};
use crate::manifest_head::ManifestHead;
use crate::messages::cli::Reported;
use crate::messages::sync::{self as messages, SyncPhrase};
use crate::messages::trust::SignPhrase;
use crate::oci::{
    Client, Descriptor, Digest, MAX_MANIFEST_BYTES, MEDIA_MANIFEST, Manifest, OciError, Reference,
    Target,
};
use crate::pyenv::{
    EnvStore, InstallNetwork, Installer, MANIFEST_FILE, ManifestReader, PyEnvError, PythonRuntime,
};
use crate::revoke::{RevocationList, RevocationNotice, Revocations};
use crate::sign::{
    Expectation, KeyPolicy, MAX_MINISIG_BYTES, MAX_STATEMENT_BYTES, MEDIA_MINISIG, MEDIA_STATEMENT,
    SignError, signature_layers, verify,
};

/// `artifactType` of a data plugin artifact (threat model, section 5.1).
pub const ARTIFACT_TYPE_DATA: &str = "application/vnd.slopvac.plugin.data.v1";
/// `artifactType` of a code plugin artifact (threat model, section 5.1).
pub const ARTIFACT_TYPE_CODE: &str = "application/vnd.slopvac.plugin.code.v1";

/// The `artifactType` that names `kind`.
#[must_use]
pub fn artifact_type(kind: PluginKind) -> &'static str {
    match kind {
        PluginKind::Data => ARTIFACT_TYPE_DATA,
        PluginKind::Code => ARTIFACT_TYPE_CODE,
    }
}

/// The plugin kind that `artifact_type` names, or `None` for a type that names no kind.
#[must_use]
pub fn kind_of_artifact_type(artifact_type: &str) -> Option<PluginKind> {
    match artifact_type {
        ARTIFACT_TYPE_DATA => Some(PluginKind::Data),
        ARTIFACT_TYPE_CODE => Some(PluginKind::Code),
        _ => None,
    }
}

/// The plugin kind that the verified `artifact_type` of plugin `id` names. `plugins update`
/// locks that kind and `plugins publish` checks the manifest against it.
///
/// # Errors
/// [`SyncError::Sign`] with an artifact type mismatch for a type that names no kind.
pub(crate) fn verified_kind(id: &PluginId, artifact_type: &str) -> Result<PluginKind, SyncError> {
    kind_of_artifact_type(artifact_type).ok_or_else(|| SyncError::Sign {
        id: id.clone(),
        source: SignError::Mismatch(SignPhrase::ArtifactType.as_static().into()),
    })
}

/// Media type of the layer that holds the plugin as a `.tar.gz`.
pub const MEDIA_PLUGIN_LAYER: &str = "application/vnd.slopvac.plugin.layer.v1.tar+gzip";
/// Longest the git commands of one plugin may take together.
const GIT_TIMEOUT: Duration = Duration::from_secs(300);

/// The key that signed `plugin`, as the policy holds it now for the registry host and namespace
/// of its OCI source. `None` for an entry with no signature or a source that is not OCI.
///
/// Every load of a synced plugin calls this before it reads the plugin's tree: a verification at
/// sync time does not outlast the pin.
///
/// # Errors
/// [`SyncError::Fetch`] when the OCI source does not parse, as sync reports it, and
/// [`SyncError::Sign`] with [`crate::sign::SignError::KeyNotPinned`] or
/// [`crate::sign::SignError::KeyReplaced`] when the policy holds no key with the entry's key id
/// for the pair.
pub fn pinned_signer<'p>(
    plugin: &LockedPlugin,
    policy: &'p KeyPolicy,
) -> Result<Option<&'p crate::sign::PublicKey>, SyncError> {
    let Some(signature) = plugin.signature.as_ref() else {
        return Ok(None);
    };
    let SourceKind::Oci(text) = plugin.source.kind() else {
        return Ok(None);
    };
    let reference =
        Reference::parse(text.strip_prefix("oci://").unwrap_or(text)).map_err(|source| {
            SyncError::Fetch {
                id: plugin.id.clone(),
                source,
            }
        })?;
    let namespace = reference.repository.split('/').next().unwrap_or_default();
    policy
        .pinned_signer(&reference.registry, namespace, signature.key_id.as_str())
        .map(Some)
        .map_err(|source| SyncError::Sign {
            id: plugin.id.clone(),
            source,
        })
}

/// The key that signed `plugin`, for a load. An OCI entry whose lock records no signature is
/// refused first, whatever the policy holds: `sync` installs no unsigned OCI entry, so a load
/// reads none either. For an OCI entry whose registry host and namespace have a key in `policy`,
/// the cached statement and signature that sync stored must verify against that key, with the
/// checks of [`Syncer::verify_cached_signature`], and the key comes from the verified bytes. A
/// signed entry with no key for its pair is checked as [`pinned_signer`] checks it. `None` for a
/// source that is not OCI.
///
/// Every load of a synced plugin calls this before it reads the plugin's tree. It reads the
/// cache only, and never the network.
///
/// # Errors
/// [`SyncError::Unsigned`] when the lock of an OCI entry records no signature. As
/// [`pinned_signer`], and for a pair with a key: [`SyncError::Sign`] or
/// [`SyncError::SignatureDiffersFromLock`] when the cached signature is missing or does not
/// verify, or names another key than the lock, and the cache failures of
/// [`Syncer::verify_cached_signature`].
pub fn verified_signer<'p>(
    plugin: &LockedPlugin,
    store: &Store,
    policy: &'p KeyPolicy,
) -> Result<Option<&'p crate::sign::PublicKey>, SyncError> {
    let SourceKind::Oci(text) = plugin.source.kind() else {
        return Ok(None);
    };
    // Checked before the policy: an entry with no key for its pair is no less unsigned.
    if plugin.signature.is_none() {
        return Err(SyncError::Unsigned {
            id: plugin.id.clone(),
        });
    }
    let reference =
        Reference::parse(text.strip_prefix("oci://").unwrap_or(text)).map_err(|source| {
            SyncError::Fetch {
                id: plugin.id.clone(),
                source,
            }
        })?;
    let namespace = reference.repository.split('/').next().unwrap_or_default();
    if !policy.holds_keys_for(&reference.registry, namespace) {
        return pinned_signer(plugin, policy);
    }
    // The key id the lock names must be pinned for the pair, before any cached file is read.
    pinned_signer(plugin, policy)?;
    let gate = Gate {
        store,
        network: Network::Offline,
        policy,
    };
    let sign = |source| SyncError::Sign {
        id: plugin.id.clone(),
        source,
    };
    let key_id = match gate.verify_cached_signature(plugin) {
        Ok(key_id) => key_id,
        // A pair with a user pin that does not hold the signer's key id had its key replaced.
        // The namespace is the entry's own: the statement's is not verified. A statement whose
        // key id the pair holds names another namespace, so it is a statement for another
        // artifact. A pair with no user pin, the first-party namespace, was not replaced: its
        // key selection refused the claimed key id.
        Err(SyncError::Sign {
            source: SignError::KeyNotPinned { key_id, .. },
            ..
        }) => {
            return Err(sign(
                if policy
                    .signing_key(&reference.registry, namespace, &key_id)
                    .is_some()
                {
                    SignError::Mismatch(SignPhrase::Identity.as_static().into())
                } else if policy.is_first_party(namespace) {
                    SignError::FirstPartyKeyRefused
                } else {
                    SignError::KeyReplaced {
                        key_id,
                        namespace: namespace.to_owned(),
                    }
                },
            ));
        }
        Err(e) => return Err(missing_signature_file(e)),
    };
    Ok(key_id.and_then(|key_id| policy.signing_key(&reference.registry, namespace, &key_id)))
}

/// `e` from [`Syncer::verify_cached_signature`], with a cached statement or signature file that
/// is absent reported as a missing signature ([`SignError::MissingSignature`]). A missing
/// manifest stays what it is: sync installed nothing. Any other error is returned unchanged.
pub(crate) fn missing_signature_file(e: SyncError) -> SyncError {
    match e {
        SyncError::OfflinePluginMissing { id, what, .. }
            if what == SyncPhrase::WhatStatement.as_static()
                || what == SyncPhrase::WhatSignature.as_static() =>
        {
            SyncError::Sign {
                id,
                source: SignError::MissingSignature,
            }
        }
        e => e,
    }
}

/// Refuse `plugin` at load when the cached revocation list names its locked artifact or the key
/// that signed it (threat model K5). Every load of a synced plugin calls this before it reads the
/// plugin's tree, for data and code plugins alike.
///
/// It reads the cache only and never the network. A machine that never fetched the list has
/// nothing cached, and every entry passes (threat model R3).
///
/// `in_place` says that the load opened the path source of `plugin` as a project directory that it
/// reads in place, whose lock digest the list does not match ([`LockedPlugin::revocable_digest`]).
/// A caller that has not resolved the tree yet passes `true` and calls this again with the
/// answer once it has, so a path entry read from an archive is matched before the archive is
/// used.
///
/// # Errors
/// The refusal as [`Reported`] text with its own code: `plugin-revoked` when the list names the
/// entry, and `revocation-cache-invalid` when the cached list does not verify or cannot be read,
/// which stops the load. That failure renders as its code alone, because its detail names the
/// state directory (policies section 1.7).
pub fn refuse_revoked(
    plugin: &LockedPlugin,
    in_place: bool,
    revocations: &Revocations,
) -> Result<(), Reported> {
    revocations
        .cached()
        .map_err(SyncError::from)
        .and_then(|current| refuse_listed(plugin, in_place, &current.list))
        .map_err(|e| crate::cause::load_revocation(&e))
}

/// The `plugin-revoked` refusal of `plugin`, for a caller whose own check found the plugin revoked
/// after the load's list check passed: a refresh cached a list in between, or the store holds a
/// local revocation. The refusal names the locked artifact and reads no list.
#[must_use]
pub fn revoked_refusal(plugin: &LockedPlugin) -> Reported {
    let refusal = SyncError::Revoked {
        id: plugin.id.clone(),
        what: messages::revoked_artifact(&plugin.digest),
    };
    crate::cause::load_revocation(&refusal)
}

/// The refusal for a revocation failure that a caller met after the load's list check: the
/// code of the failure, such as `revocation-cache-invalid`, and no path.
#[must_use]
pub fn revocation_failure(error: &crate::revoke::RevocationError) -> Reported {
    crate::cause::revocation(error)
}

/// [`SyncError::Revoked`] when `revoked` names the locked artifact of `plugin` or the key id its
/// lock entry records. `in_place` is as for [`refuse_revoked`].
fn refuse_listed(
    plugin: &LockedPlugin,
    in_place: bool,
    revoked: &RevocationList,
) -> Result<(), SyncError> {
    refuse_listed_artifact(plugin, revoked, in_place)?;
    match plugin.signature.as_ref() {
        Some(signature) if revoked.revokes_key(signature.key_id.as_str()) => {
            Err(SyncError::Revoked {
                id: plugin.id.clone(),
                what: messages::revoked_key(&signature.key_id.as_str().to_ascii_uppercase()),
            })
        }
        _ => Ok(()),
    }
}

/// [`SyncError::Revoked`] when `revoked` names the locked artifact of `plugin`. Every digest is
/// matched but that of a path source opened as a project directory read in place, which
/// `in_place` says ([`LockedPlugin::revocable_digest`]): such a directory has no artifact the list
/// can name, and a path source read from an archive has.
pub(crate) fn refuse_listed_artifact(
    plugin: &LockedPlugin,
    revoked: &RevocationList,
    in_place: bool,
) -> Result<(), SyncError> {
    if plugin
        .revocable_digest(in_place)
        .is_some_and(|digest| revoked.revokes_digest(digest.as_str()))
    {
        return Err(SyncError::Revoked {
            id: plugin.id.clone(),
            what: messages::revoked_artifact(&plugin.digest),
        });
    }
    Ok(())
}

/// [`SyncPhrase::ManifestNotImage`] unless `manifest` is an image manifest. A manifest that
/// names no media type passes, as the OCI image spec allows.
pub(crate) fn image_manifest(manifest: &Manifest) -> Result<(), &'static str> {
    if manifest
        .media_type
        .as_deref()
        .is_some_and(|m| m != MEDIA_MANIFEST)
    {
        return Err(SyncPhrase::ManifestNotImage.as_static());
    }
    Ok(())
}

/// The checks that sync makes on the manifest of a plugin artifact before it fetches the
/// layer: an image manifest, through [`image_manifest`], with one plugin layer within `limits`,
/// through [`payload_layer`]. Returns that layer, or the sentence that says why there is none.
/// Sync and `plugins publish` both check a manifest this way, so publish refuses what sync
/// would refuse.
pub(crate) fn artifact_payload<'m>(
    manifest: &'m Manifest,
    limits: &Limits,
) -> Result<&'m Descriptor, &'static str> {
    image_manifest(manifest)?;
    payload_layer(manifest, limits)
}

/// The one layer of a plugin manifest that holds the plugin, or the sentence that says why it has
/// none. The signature layers do not count.
pub(crate) fn payload_layer<'m>(
    manifest: &'m Manifest,
    limits: &Limits,
) -> Result<&'m Descriptor, &'static str> {
    let mut payload = manifest
        .layers
        .iter()
        .filter(|l| l.media_type != MEDIA_STATEMENT && l.media_type != MEDIA_MINISIG);
    let (Some(layer), None) = (payload.next(), payload.next()) else {
        return Err(SyncPhrase::OneLayer.as_static());
    };
    if layer.media_type != MEDIA_PLUGIN_LAYER {
        return Err(SyncPhrase::LayerNotArchive.as_static());
    }
    if layer.size > limits.compressed_bytes {
        return Err(SyncPhrase::LayerTooLarge.as_static());
    }
    Ok(layer)
}

/// A private copy of the plugin layer `layer` of plugin `id`: the cached blob when the store holds
/// it, else the blob pulled from `reference` through the client that `client` gives, committed
/// to the store under its digest and copied from there. `plugins sync` gets the layer this way.
/// `plugins update` uses [`update_layer`], which keeps a damaged cached copy in place. The
/// caller holds the store lock, and calls this only after the signature and revocation checks
/// of the manifest that names `layer` have passed, so the store never holds a layer that no
/// verified manifest names. The copy is made through the staging handle of `lock`.
pub(crate) fn cached_layer<'c>(
    store: &Store,
    lock: &StoreLock,
    id: &PluginId,
    reference: &Reference,
    layer: &Descriptor,
    client: impl FnOnce() -> Result<&'c Client, SyncError>,
) -> Result<StagedArchive, SyncError> {
    if let Some(staged) = store.blob(lock, id, &layer.digest, layer.size)? {
        return Ok(staged);
    }
    let tmp = pull_layer(lock, id, reference, layer, client()?)?;
    store.commit_blob(lock, tmp, &layer.digest)?;
    store.stage_written(lock, id, &layer.digest, layer.size)
}

/// The plugin layer `layer` for `plugins update`, which removes nothing from the store. An intact
/// cached copy is used, and an absent layer is fetched and cached as [`cached_layer`] does. A
/// cached file that is over the cap or has another digest stays where it is: the layer is
/// fetched to a private download file that is used once and not cached. Only `plugins sync`
/// repairs the cache.
pub(crate) fn update_layer(
    store: &Store,
    lock: &StoreLock,
    id: &PluginId,
    reference: &Reference,
    layer: &Descriptor,
    client: &Client,
) -> Result<StagedArchive, SyncError> {
    match store.lookup_blob(lock, id, &layer.digest, layer.size)? {
        Lookup::Intact(staged) => Ok(staged),
        Lookup::Absent => {
            let tmp = pull_layer(lock, id, reference, layer, client)?;
            store.commit_blob(lock, tmp, &layer.digest)?;
            store.stage_written(lock, id, &layer.digest, layer.size)
        }
        Lookup::Damaged => {
            let tmp = pull_layer(lock, id, reference, layer, client)?;
            store.stage_download(lock, id, tmp, &layer.digest, layer.size)
        }
    }
}

/// Fetch `layer` into a new private download file in the store's staging area.
fn pull_layer(
    lock: &StoreLock,
    id: &PluginId,
    reference: &Reference,
    layer: &Descriptor,
    client: &Client,
) -> Result<Download, SyncError> {
    let mut tmp = Store::blob_tempfile(lock)?;
    client
        .pull_blob(reference, layer, tmp.as_file_mut())
        .map_err(|source| SyncError::Fetch {
            id: id.clone(),
            source,
        })?;
    Ok(tmp)
}

/// The cached files of an OCI entry and the signature gate over them, which sync and every load
/// share. It needs only the store, the key policy and the network.
#[derive(Clone, Copy)]
struct Gate<'a> {
    store: &'a Store,
    network: Network<'a>,
    policy: &'a KeyPolicy,
}

impl<'a> Gate<'a> {
    fn client(&self, plugin: &LockedPlugin, what: &str) -> Result<&'a Client, SyncError> {
        match self.network {
            Network::Online(client) => Ok(client),
            Network::Offline => Err(SyncError::OfflinePluginMissing {
                id: plugin.id.clone(),
                digest: plugin.digest.to_string(),
                what: what.to_owned(),
            }),
        }
    }

    /// The reference, the manifest and the namespace of an OCI entry: the manifest comes by the
    /// locked digest, from the cache when it holds it. An unsigned entry costs no request.
    fn oci_manifest(
        &self,
        plugin: &LockedPlugin,
        text: &str,
        lock: Option<&StoreLock>,
    ) -> Result<(Reference, Manifest, String), SyncError> {
        let id = &plugin.id;
        let layout = |why: &str| SyncError::Layout {
            id: id.clone(),
            why: why.to_owned(),
        };
        let fetch = |source| SyncError::Fetch {
            id: id.clone(),
            source,
        };
        // Checked first so an unsigned entry costs no request.
        if plugin.signature.is_none() {
            return Err(SyncError::Unsigned { id: id.clone() });
        }
        let locked = Syncer::locked_digest(plugin)?;
        let parsed =
            Reference::parse(text.strip_prefix("oci://").unwrap_or(text)).map_err(fetch)?;
        if let Target::Digest(named) = &parsed.target
            && *named != locked
        {
            return Err(SyncError::DigestMismatch {
                id: id.clone(),
                expected: locked.to_string(),
                actual: named.to_string(),
                relock: None,
            });
        }
        let reference = parsed.with_target(Target::Digest(locked.clone()));
        let namespace = reference
            .repository
            .split('/')
            .next()
            .unwrap_or_default()
            .to_owned();

        let body = self.manifest_bytes(plugin, &reference, &locked, lock)?;
        let manifest: Manifest =
            serde_json::from_slice(&body).map_err(|e| layout(&messages::manifest_parse(&e)))?;
        image_manifest(&manifest).map_err(layout)?;

        Ok((reference, manifest, namespace))
    }

    /// [`Syncer::verify_cached_signature`].
    fn verify_cached_signature(&self, plugin: &LockedPlugin) -> Result<Option<String>, SyncError> {
        let SourceKind::Oci(text) = plugin.source.kind() else {
            return Ok(None);
        };
        let (reference, manifest, namespace) = self.oci_manifest(plugin, text, None)?;
        self.verify_signature(plugin, &reference, &manifest, &namespace, None)
            .map(Some)
    }

    /// The signature gate: the statement is signed by a policy key, names this
    /// artifact and is the one the lock records. Returns the signing key id.
    fn verify_signature(
        &self,
        plugin: &LockedPlugin,
        reference: &Reference,
        manifest: &Manifest,
        namespace: &str,
        lock: Option<&StoreLock>,
    ) -> Result<String, SyncError> {
        let id = &plugin.id;
        let lock_signature = plugin
            .signature
            .as_ref()
            .ok_or_else(|| SyncError::Unsigned { id: id.clone() })?;
        let (statement, minisig) =
            signature_layers(manifest).map_err(|source| SyncError::Sign {
                id: id.clone(),
                source,
            })?;
        let statement_bytes = self.small_blob(
            plugin,
            reference,
            statement,
            MAX_STATEMENT_BYTES as u64,
            SyncPhrase::WhatStatement.as_static(),
            lock,
        )?;
        let minisig_bytes = self.small_blob(
            plugin,
            reference,
            minisig,
            MAX_MINISIG_BYTES as u64,
            SyncPhrase::WhatSignature.as_static(),
            lock,
        )?;
        // A signature that is not text was read and is invalid: `signature-invalid`, not a
        // damaged store.
        let minisig_text = String::from_utf8(minisig_bytes).map_err(|_| SyncError::Sign {
            id: id.clone(),
            source: SignError::BadSignature,
        })?;
        let version = plugin.version.to_string();
        // The signed type carries the kind, so an artifact of another kind than the lock fails
        // here, before anything is extracted.
        let expect = Expectation {
            id: id.as_str(),
            registry: &reference.registry,
            namespace,
            version: &version,
            artifact_types: &[artifact_type(plugin.kind)],
            floor: Some((&version, lock_signature.not_before.as_str())),
            allow_downgrade: false,
        };
        let verified = verify(
            manifest,
            &statement_bytes,
            &minisig_text,
            self.policy,
            &expect,
        )
        .map_err(|source| SyncError::Sign {
            id: id.clone(),
            source,
        })?;
        let differs = |why: String| SyncError::SignatureDiffersFromLock {
            id: id.clone(),
            why,
        };
        if verified.key().key_id() != lock_signature.key_id.as_str() {
            return Err(differs(messages::signed_key(
                &verified.key().key_id(),
                &lock_signature.key_id,
            )));
        }
        if verified.statement().not_before != lock_signature.not_before.as_str() {
            return Err(differs(messages::signed_not_before(
                &verified.statement().not_before,
                &lock_signature.not_before,
            )));
        }

        Ok(verified.key().key_id())
    }

    /// The cached bytes of a small blob, or `None` when it is absent or, under the store `lock`,
    /// was removed because it was wrong. Only sync, which holds the lock, repairs: a blob that is
    /// over `max` or not what its name says is removed, so the caller fetches it again, and the
    /// repair is recorded. Inspection (no lock) deletes nothing: a wrong digest is
    /// [`SyncError::DigestMismatch`], and any other failure is [`SyncError::CacheUnreadable`].
    fn cached_small(
        &self,
        plugin: &LockedPlugin,
        digest: &Digest,
        max: u64,
        lock: Option<&StoreLock>,
    ) -> Result<Option<Vec<u8>>, SyncError> {
        match (self.store.read_cached(lock, digest, max), lock) {
            (Ok(Cached::Bytes(bytes)), _) => Ok(Some(bytes)),
            (Ok(Cached::Absent), _) => Ok(None),
            // Slopvac never writes a cached file over its cap, so an oversize file is as wrong
            // as one with the wrong digest.
            (Ok(Cached::Mismatch(_)) | Err(CacheCause::TooLarge { .. }), Some(lock)) => self
                .store
                .evict_blob(lock, &plugin.id, digest)
                .map(|()| None),
            (Ok(Cached::Mismatch(actual)), None) => Err(SyncError::DigestMismatch {
                id: plugin.id.clone(),
                expected: digest.to_string(),
                actual: actual.to_string(),
                relock: None,
            }),
            (Err(cause), _) => Err(self.store.unreadable(&plugin.id, digest, cause)),
        }
    }

    fn manifest_bytes(
        &self,
        plugin: &LockedPlugin,
        reference: &Reference,
        locked: &Digest,
        lock: Option<&StoreLock>,
    ) -> Result<Vec<u8>, SyncError> {
        if let Some(bytes) = self.cached_small(plugin, locked, MAX_MANIFEST_BYTES as u64, lock)? {
            return Ok(bytes);
        }
        let Some(lock) = lock else {
            return Err(Syncer::missing(
                plugin,
                SyncPhrase::WhatManifest.as_static(),
            ));
        };
        let client = self.client(plugin, SyncPhrase::WhatManifest.as_static())?;
        let fetched = client
            .fetch_manifest(reference)
            .map_err(|source| SyncError::Fetch {
                id: plugin.id.clone(),
                source,
            })?;
        self.store.put_blob(lock, locked, &fetched.body)?;
        Ok(fetched.body)
    }

    fn small_blob(
        &self,
        plugin: &LockedPlugin,
        reference: &Reference,
        desc: &Descriptor,
        max: u64,
        what: &str,
        lock: Option<&StoreLock>,
    ) -> Result<Vec<u8>, SyncError> {
        if let Some(bytes) = self.cached_small(plugin, &desc.digest, max, lock)? {
            return Ok(bytes);
        }
        let Some(lock) = lock else {
            return Err(Syncer::missing(plugin, what));
        };
        let client = self.client(plugin, what)?;
        let bytes = client
            .fetch_blob_bytes(reference, desc, max)
            .map_err(|source| SyncError::Fetch {
                id: plugin.id.clone(),
                source,
            })?;
        self.store.put_blob(lock, &desc.digest, &bytes)?;
        Ok(bytes)
    }
}

/// Whether sync may use the network.
#[derive(Clone, Copy)]
pub enum Network<'a> {
    /// Offline mode: use the cache only.
    Offline,
    /// Fetch what the cache lacks through this client.
    Online(&'a Client),
}

/// What sync did with one plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Extracted for the first time (or after the record was lost).
    Installed,
    /// Already installed; nothing changed.
    Unchanged,
    /// A modified tree was removed and extracted again.
    Reinstalled,
    /// A directory in the project, used where it is. Its tree hash matches the lock.
    InPlace,
}

/// The result for one plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginOutcome {
    /// Plugin id.
    pub id: PluginId,
    /// Locked version.
    pub version: Version,
    /// What happened.
    pub change: Change,
    /// The tree to load the plugin from.
    pub tree: PathBuf,
    /// A modified tree too large to delete was moved here and keeps using storage.
    pub quarantined: Option<PathBuf>,
    /// A cached file of this plugin was not what it must be (over its size cap, or hashing to
    /// another digest), was removed and was fetched again. Only sync repairs the cache.
    pub repaired: bool,
    /// Store key of the managed Python environment for this plugin, when its
    /// manifest selects `runtime = "python"` and the syncer builds environments
    /// ([`Syncer::with_python`]).
    pub python_env: Option<String>,
}

/// What sync did, sorted by plugin id.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SyncReport {
    /// One entry per locked plugin.
    pub plugins: Vec<PluginOutcome>,
    /// Revocation-list notices (stale or missing cache). They do not fail the sync.
    pub notices: Vec<RevocationNotice>,
}

enum Acquired {
    /// A private copy of an archive, verified while it was copied. The install extracts from
    /// the copy and opens nothing by path.
    Archive(StagedArchive),
    /// The tree that `plugins add` extracted from this archive when it checked it, hashed and
    /// equal to the lock, not yet in the store. The install publishes it and extracts nothing.
    Prepared(Box<StagedExtraction>),
    /// A tree fetched from a pinned git commit, hashed and equal to the lock,
    /// not yet in the store.
    Staged(Box<StagedTree>, Accepted),
    /// A tree already in the store whose hash is the locked digest, and its manifest as the
    /// pass that checked the hash read it.
    Stored(PathBuf, Option<Vec<u8>>),
    /// A verified directory in the project, and its manifest as the pass that checked the hash
    /// read it.
    InPlace(PathBuf, Option<Vec<u8>>, TreeHash),
}

/// Where and how sync builds managed Python environments (threat model
/// section 6.6). Offline mode builds offline too: uv downloads nothing and
/// uses only interpreters that are already installed.
#[derive(Debug, Clone, Copy)]
pub struct PythonBuild<'a> {
    /// The store the environments go into.
    pub envs: &'a EnvStore,
    /// Absolute path of the `uv` binary, or `None` when the caller found none. A plugin whose
    /// manifest selects `runtime = "python"` then fails the sync: it never installs without its
    /// environment.
    pub uv: Option<&'a Path>,
    /// Where uv keeps managed interpreters (`UV_PYTHON_INSTALL_DIR`).
    pub python_install_dir: &'a Path,
    /// Selects each plugin's runtime from the manifest bytes that the pass that accepted its
    /// tree read.
    pub manifests: &'a dyn ManifestReader,
}

/// Installs a lock into a [`Store`].
pub struct Syncer<'a> {
    store: &'a Store,
    network: Network<'a>,
    policy: &'a KeyPolicy,
    project_root: &'a Path,
    revocations: &'a Revocations,
    limits: Limits,
    git: GitSettings,
    python: Option<PythonBuild<'a>>,
}

/// How git sources are fetched. Production uses the defaults; tests may allow
/// a local repository in place of the locked HTTPS URL.
struct GitSettings {
    timeout: Duration,
    memory: u64,
    launcher: Launcher,
    /// `(locked URL prefix, replacement prefix)`, tests only.
    rewrite: Option<(String, String)>,
}

/// A sync that [`Syncer::prepare`] verified and that publishes nothing until [`Self::publish`].
/// It holds the store lock, so no other sync changes the store in between.
pub(crate) struct Prepared<'s, 'a, 'l> {
    syncer: &'s Syncer<'a>,
    store_lock: StoreLock,
    acquired: Vec<(&'l LockedPlugin, Acquired)>,
    states: Vec<(TreeState, Option<PathBuf>)>,
    notices: Vec<RevocationNotice>,
}

/// Where [`Prepared::publish`] is in the publication of one entry, for its caller's step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PublishStep {
    /// The entry is about to be installed: nothing of it is published yet.
    Installing,
    /// The entry is installed and its Python environment built: its publication is complete.
    Installed,
}

impl Prepared<'_, '_, '_> {
    /// The second part of [`Syncer::sync_noting`]: install each acquired entry, build its
    /// Python environment, and report what changed. `step` runs for each entry once every check
    /// of its install has passed and right before the install publishes anything, and again
    /// right after its publication completes, so a caller can keep a record in step with what
    /// is published, entry by entry. An entry that its install refuses (a manifest that does
    /// not match the lock, an archive that does not extract) gets no [`PublishStep::Installing`].
    ///
    /// # Errors
    /// The first [`SyncError`] of an install or an environment build, or the first error of
    /// `step`, which stops the publication there.
    pub(crate) fn publish<E: From<SyncError>>(
        self,
        mut step: impl FnMut(&LockedPlugin, PublishStep) -> Result<(), E>,
    ) -> Result<SyncReport, E> {
        let Self {
            syncer,
            store_lock,
            acquired,
            states,
            notices,
        } = self;
        let mut report = SyncReport {
            notices,
            ..SyncReport::default()
        };
        for ((plugin, how), (before, aside)) in acquired.into_iter().zip(states) {
            // The execute-bit source follows the acquisition that sync accepted: a path source is
            // read in place only when sync accepted it in place, so a swap after that cannot
            // change what the environment build verifies.
            let exec = exec_source_of(plugin.source.kind(), matches!(how, Acquired::InPlace(..)));
            let (mut outcome, accepted) =
                syncer.install(&store_lock, plugin, how, &before, || {
                    step(plugin, PublishStep::Installing)
                })?;
            // The install went through the handles of the locked root: a store path that no
            // longer names it does not hold the tree, so the sync fails instead of reporting it.
            syncer.store.check_unmoved(&store_lock)?;
            outcome.python_env = match syncer.python_env(plugin, &outcome.tree, &accepted, exec) {
                Ok(key) => key,
                Err(e) => {
                    syncer.withdraw(&store_lock, &outcome)?;
                    return Err(e.into());
                }
            };
            outcome.repaired = syncer.store.take_repaired(&plugin.id);
            // A modified tree too large to delete was moved aside; keep reporting it.
            outcome.quarantined = outcome.quarantined.or(aside);
            step(plugin, PublishStep::Installed)?;
            report.plugins.push(outcome);
        }
        syncer.store.check_unmoved(&store_lock)?;
        Ok(report)
    }
}

impl<'a> Syncer<'a> {
    /// `project_root` anchors `path` sources. `policy` carries the keys: the
    /// compiled first-party keys and the keys the user pinned. `revocations`
    /// says where the revocation list comes from and is cached.
    #[must_use]
    pub fn new(
        store: &'a Store,
        network: Network<'a>,
        policy: &'a KeyPolicy,
        project_root: &'a Path,
        revocations: &'a Revocations,
    ) -> Self {
        Self {
            store,
            network,
            policy,
            project_root,
            revocations,
            limits: Limits::default(),
            git: GitSettings {
                timeout: GIT_TIMEOUT,
                memory: git::GIT_MEMORY_BYTES,
                launcher: Launcher::CurrentExe,
                rewrite: None,
            },
            python: None,
        }
    }

    /// Test seam: fetch a git source whose locked URL starts with `from` from
    /// the URL that starts with `to` instead, and allow `file://` there.
    ///
    /// Production code never calls this: locks accept only `git+https://`
    /// sources, and nothing in a lock or in configuration can switch a local
    /// transport on.
    #[doc(hidden)]
    #[must_use]
    pub fn with_git_rewrite_for_tests(mut self, from: &str, to: &str) -> Self {
        self.git.rewrite = Some((from.to_owned(), to.to_owned()));
        self
    }

    /// The program that runs `git` under resource limits. The default is the
    /// running executable, which must call [`crate::launch::intercept`] first
    /// thing in `main`; a test points this at the package's launcher binary.
    #[must_use]
    pub fn with_launcher(mut self, launcher: Launcher) -> Self {
        self.git.launcher = launcher;
        self
    }

    /// Test seam: a lower memory limit for `git`. A value above the current limit is ignored, so
    /// a test can never run git with more memory than production allows. Compiled only for
    /// this crate's tests and with the `test-support` feature.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_git_memory_for_tests(mut self, bytes: u64) -> Self {
        self.git.memory = self.git.memory.min(bytes);
        self
    }

    /// Test seam: a shorter time limit for the git commands of one plugin.
    #[doc(hidden)]
    #[must_use]
    pub fn with_git_timeout_for_tests(mut self, timeout: Duration) -> Self {
        self.git.timeout = timeout;
        self
    }

    /// Build the managed Python environment of every plugin whose manifest
    /// selects `runtime = "python"`, after the plugin is extracted and
    /// verified. An environment that still passes its quick check is kept.
    /// A failed build fails the sync ([`SyncError::PythonEnv`]).
    #[must_use]
    pub fn with_python(mut self, python: PythonBuild<'a>) -> Self {
        self.python = Some(python);
        self
    }

    /// Use other extraction limits.
    #[must_use]
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Install exactly `lock`.
    ///
    /// # Errors
    /// The first [`SyncError`]. Verification failures leave the store without
    /// new trees; see the module documentation.
    pub fn sync(&self, lock: &Lockfile) -> Result<SyncReport, SyncError> {
        self.sync_noting(lock, &mut Vec::new(), None)
    }

    /// [`Syncer::sync`], with the revocation notices copied into `raised` as soon as the sync
    /// collects them, so a caller still has them when the sync fails after that. A git entry
    /// whose tree `fetched` holds installs that tree instead of fetching it again, and an
    /// archive entry whose tree `fetched` holds installs that tree instead of extracting it
    /// again.
    pub(crate) fn sync_noting(
        &self,
        lock: &Lockfile,
        raised: &mut Vec<RevocationNotice>,
        fetched: Option<Fetched>,
    ) -> Result<SyncReport, SyncError> {
        self.prepare(lock, raised, fetched)?
            .publish(|_, _| Ok::<(), SyncError>(()))
    }

    /// The first part of [`Syncer::sync_noting`]: under the store lock, acquire every entry of
    /// `lock`, which verifies each signature, and inspect each tree. It publishes no tree, so
    /// a caller can record what the verification established, such as the provenance floors,
    /// before [`Prepared::publish`] exposes any install.
    pub(crate) fn prepare<'s, 'l>(
        &'s self,
        lock: &'l Lockfile,
        raised: &mut Vec<RevocationNotice>,
        mut fetched: Option<Fetched>,
    ) -> Result<Prepared<'s, 'a, 'l>, SyncError> {
        self.check_git_launcher(lock)?;
        let current = match self.network {
            Network::Online(client) => self.revocations.refresh(client)?,
            Network::Offline => self.revocations.cached()?,
        };
        raised.clone_from(&current.notices);
        let revoked = &current.list;
        // A path source is matched once acquire_path opens it: a directory read in place is
        // exempt, and an archive is matched before it is read.
        for plugin in lock.plugins() {
            refuse_listed_artifact(plugin, revoked, true)?;
        }
        let store_lock = self.store.lock()?;
        // A repair is reported by the run that made it. The marks are dropped under the store
        // lock, so no other sync on this store can have a repair in flight.
        self.store.clear_repaired();
        let mut acquired = Vec::with_capacity(lock.plugins().len());
        for plugin in lock.plugins() {
            acquired.push((
                plugin,
                self.acquire(&store_lock, plugin, revoked, &mut fetched)?,
            ));
        }

        let mut states = Vec::with_capacity(acquired.len());
        for (plugin, how) in &acquired {
            if matches!(
                how,
                Acquired::Archive(..) | Acquired::Prepared(..) | Acquired::Staged(..)
            ) {
                let state = self.store.inspect_locked(
                    &store_lock,
                    &plugin.digest,
                    exec_source_of(plugin.source.kind(), false),
                )?;
                let mut set_aside = None;
                if let TreeState::Tampered(dir) = &state {
                    let aside = cache::evict_tree(self.store, &store_lock, dir)?;
                    set_aside.clone_from(&aside);
                    if matches!(self.network, Network::Offline) {
                        return Err(SyncError::CacheTampered {
                            id: plugin.id.clone(),
                            path: aside.unwrap_or_else(|| dir.clone()),
                        });
                    }
                }
                states.push((state, set_aside));
            } else {
                states.push((TreeState::Absent, None));
            }
        }
        Ok(Prepared {
            syncer: self,
            store_lock,
            acquired,
            states,
            notices: current.notices,
        })
    }

    /// The kind, `slopvac_api` and the `requires` ids that the accepted manifest declares must be
    /// those of the lock entry; `requires` is compared as a set of ids. The install checks them
    /// before it publishes or records a tree, so no Python environment is built either. A
    /// manifest that is missing, is not TOML or names no kind cannot match, and is refused too,
    /// and so is a `slopvac_api` or `requires` that no lock entry can hold.
    fn check_manifest(plugin: &LockedPlugin, manifest: Option<&[u8]>) -> Result<(), SyncError> {
        let differs = |field| SyncError::ManifestMismatch {
            id: plugin.id.clone(),
            field,
        };
        let head = ManifestHead::parse(&plugin.id, manifest)?;
        if head.kind() != plugin.kind.as_str() {
            return Err(differs("kind"));
        }
        let (api, requires) = head.lock_fields(&plugin.id).map_err(|e| match e {
            SyncError::ManifestField { field, .. } => differs(field),
            other => other,
        })?;
        if api != plugin.slopvac_api {
            return Err(differs("slopvac_api"));
        }
        let locked: BTreeSet<&PluginId> = plugin.requires.iter().collect();
        if requires.iter().collect::<BTreeSet<_>>() != locked {
            return Err(differs("requires"));
        }
        Ok(())
    }

    /// Takes back the tree that this sync published for `outcome` when its environment could not
    /// be built, so a failed sync leaves no tree that it installed without its environment. The
    /// tree is deleted, or quarantined like any tree past the eviction bounds
    /// ([`cache::evict_tree`]). A tree that this sync did not publish, one used in place or one
    /// found intact, stays. A modified tree that the run replaced was already evicted the same
    /// way before the install, so the plugin is left uninstalled.
    fn withdraw(&self, lock: &StoreLock, outcome: &PluginOutcome) -> Result<(), SyncError> {
        if matches!(outcome.change, Change::Installed | Change::Reinstalled) {
            cache::evict_tree(self.store, lock, &outcome.tree)?;
        }
        Ok(())
    }

    fn python_env(
        &self,
        plugin: &LockedPlugin,
        tree: &Path,
        accepted: &Accepted,
        exec: ExecSource,
    ) -> Result<Option<String>, SyncError> {
        let Some(build) = self.python else {
            return Ok(None);
        };
        let fail = |source: PyEnvError| SyncError::PythonEnv {
            id: plugin.id.clone(),
            source: source.within(self.project_root),
        };
        // The hash and the manifest come from the pass that accepted the tree: the runtime is
        // selected from the bytes that were accepted, and no second pass reads the tree.
        let Accepted { hash, manifest } = accepted;
        let Some(manifest) = manifest else {
            return Ok(None);
        };
        let Some(runtime) = PythonRuntime::select(build.manifests, tree, manifest).map_err(fail)?
        else {
            return Ok(None);
        };
        // An environment that passes the quick check is kept as `ensure_as` would keep it, so a
        // plugin that sync built once keeps working without uv. Only a build needs the build
        // inputs, and both are checked before anything runs: the interpreter directory by where
        // it resolves and who can change it (Y6), and uv by its presence.
        let key = EnvStore::key(hash, &runtime.python);
        if build.envs.reusable(hash, &runtime.python).is_some() {
            return Ok(Some(key));
        }
        let python_install_dir =
            crate::pyenv::trusted_python_dir(build.python_install_dir, self.project_root)
                .map_err(fail)?;
        let uv = build.uv.ok_or_else(|| fail(PyEnvError::UvNotFound))?;
        let installer = Installer {
            uv: uv.to_path_buf(),
            python_install_dir,
            python: runtime.python,
            network: match self.network {
                Network::Offline => InstallNetwork::Offline,
                Network::Online(_) => InstallNetwork::Online,
            },
        };
        build
            .envs
            .build_as(&installer, tree, hash, exec)
            .map_err(fail)?;
        Ok(Some(key))
    }

    /// Install the entry `plugin` that sync acquired as `how`. `ready` runs once every check that
    /// can refuse the entry before anything of it is published has passed: the manifest against
    /// the lock, the locked digest, and for an archive its reopened copy and its extraction into
    /// the private staging area. It runs right before the install moves a tree into the store or
    /// records a digest, and an `Err` from it stops the install there. The checks of [`StagedExtraction::install`] and [`StagedTree::install`]
    /// (the snapshot, its second hash and its seal) run after `ready`, so a failure there keeps
    /// what `ready` did.
    fn install<E: From<SyncError>>(
        &self,
        lock: &StoreLock,
        plugin: &LockedPlugin,
        how: Acquired,
        before: &TreeState,
        ready: impl FnOnce() -> Result<(), E>,
    ) -> Result<(PluginOutcome, Accepted), E> {
        let outcome = |change, tree, quarantined| PluginOutcome {
            id: plugin.id.clone(),
            version: plugin.version.clone(),
            change,
            tree,
            quarantined,
            repaired: false,
            python_env: None,
        };
        let extract = |source| SyncError::Extract {
            id: plugin.id.clone(),
            source,
        };
        let done = match how {
            Acquired::InPlace(dir, manifest, hash) => {
                Self::check_manifest(plugin, manifest.as_deref())?;
                ready()?;
                return Ok((
                    outcome(Change::InPlace, dir, None),
                    Accepted { hash, manifest },
                ));
            }
            Acquired::Stored(dir, manifest) => {
                Self::check_manifest(plugin, manifest.as_deref())?;
                // The tree hash is the digest: link the digest to it again in case
                // the record was lost.
                let hash = Self::locked_tree_hash(plugin)?;
                ready()?;
                Store::record(lock, &plugin.digest, &hash)?;
                return Ok((
                    outcome(Change::Unchanged, dir, None),
                    Accepted { hash, manifest },
                ));
            }
            Acquired::Staged(staged, accepted) => {
                Self::check_manifest(plugin, accepted.manifest.as_deref())?;
                ready()?;
                // The tree is hashed again to seal it. That hash must be the accepted one, and
                // the manifest is the one the accepting pass read.
                let done = staged
                    .install(lock.trees_dir(), &self.store.trees(), &accepted.hash)
                    .map_err(extract)?;
                Store::record(lock, &plugin.digest, &done.hash)?;
                let change = match before {
                    TreeState::Tampered(_) => Change::Reinstalled,
                    _ => Change::Installed,
                };
                return Ok((outcome(change, done.root, done.quarantined), accepted));
            }
            Acquired::Prepared(staged) => {
                Self::check_manifest(plugin, staged.manifest())?;
                ready()?;
                staged
                    .install(lock.trees_dir(), &self.store.trees())
                    .map_err(extract)?
            }
            Acquired::Archive(archive) => {
                // The copy was verified when acquisition made it and closed. It is reopened and
                // checked again through the staging handle, extracted from that handle, and
                // dropped (removed) when this function returns.
                let file = archive.open()?;
                let staged = self.stage_archive(&file, lock).map_err(extract)?;
                if let Err(refused) = Self::check_manifest(plugin, staged.manifest()) {
                    staged.discard(lock.trees_dir()).map_err(extract)?;
                    return Err(refused.into());
                }
                ready()?;
                let done = staged
                    .install(lock.trees_dir(), &self.store.trees())
                    .map_err(extract)?;
                drop(file);
                drop(archive);
                done
            }
        };
        #[cfg(feature = "test-support")]
        self.store.observe(&done.root);
        Store::record(lock, &plugin.digest, &done.hash)?;
        let change = match before {
            TreeState::Intact(dir) if *dir == done.root => Change::Unchanged,
            TreeState::Tampered(_) => Change::Reinstalled,
            _ => Change::Installed,
        };
        Ok((
            outcome(change, done.root, done.quarantined),
            Accepted {
                hash: done.hash,
                manifest: done.manifest,
            },
        ))
    }

    fn acquire(
        &self,
        lock: &StoreLock,
        plugin: &LockedPlugin,
        revoked: &RevocationList,
        fetched: &mut Option<Fetched>,
    ) -> Result<Acquired, SyncError> {
        match plugin.source.kind() {
            SourceKind::Oci(text) => self.acquire_oci(lock, plugin, text, revoked),
            SourceKind::Archive(url) => self.acquire_archive(lock, plugin, url, fetched),
            SourceKind::Path(rel) => self.acquire_path(lock, plugin, rel, revoked, fetched),
            SourceKind::Git { url, commit } => self.acquire_git(lock, plugin, url, commit, fetched),
        }
    }

    fn client(&self, plugin: &LockedPlugin, what: &str) -> Result<&'a Client, SyncError> {
        self.gate().client(plugin, what)
    }

    /// The cache reads and the signature gate of this syncer.
    fn gate(&self) -> Gate<'a> {
        Gate {
            store: self.store,
            network: self.network,
            policy: self.policy,
        }
    }

    fn locked_digest(plugin: &LockedPlugin) -> Result<Digest, SyncError> {
        Digest::parse_raw(plugin.digest.as_str())
            .map_err(|why| SyncError::source_text(plugin.id.clone(), why))
    }

    /// Check the signature of a cached OCI entry again. The cache is not trusted (threat model
    /// E8), so `plugins trust` calls this before it records trust: a lock edited to name a
    /// planted artifact has no signature that sync ever checked.
    ///
    /// It reads the cache and nothing else, whatever the network mode of this syncer: no
    /// request, and no write into the cache. Each cached file is read once, checked against its
    /// digest in memory, and the check uses those bytes. Returns the key id of the signature
    /// that verified, or `None` for an entry from a source that has no signature (a directory,
    /// an archive or a git commit).
    ///
    /// # Errors
    /// [`SyncError::Unsigned`] when the lock records no signature for an OCI entry,
    /// [`SyncError::OfflinePluginMissing`] when the cache lacks the manifest or a signature file,
    /// and [`SyncError::Sign`] or [`SyncError::SignatureDiffersFromLock`] when the signature
    /// does not verify.
    pub fn verify_cached_signature(
        &self,
        plugin: &LockedPlugin,
    ) -> Result<Option<String>, SyncError> {
        self.gate().verify_cached_signature(plugin)
    }

    /// The failure for content that only the network could supply.
    fn missing(plugin: &LockedPlugin, what: &str) -> SyncError {
        SyncError::OfflinePluginMissing {
            id: plugin.id.clone(),
            digest: plugin.digest.to_string(),
            what: what.to_owned(),
        }
    }

    fn acquire_oci(
        &self,
        lock: &StoreLock,
        plugin: &LockedPlugin,
        text: &str,
        revoked: &RevocationList,
    ) -> Result<Acquired, SyncError> {
        let id = &plugin.id;
        let layout = |why: &str| SyncError::Layout {
            id: id.clone(),
            why: why.to_owned(),
        };
        let (reference, manifest, namespace) =
            self.gate().oci_manifest(plugin, text, Some(lock))?;

        let key_id =
            self.gate()
                .verify_signature(plugin, &reference, &manifest, &namespace, Some(lock))?;
        if revoked.revokes_key(&key_id) {
            return Err(SyncError::Revoked {
                id: id.clone(),
                what: messages::revoked_key(&key_id),
            });
        }

        let layer = artifact_payload(&manifest, &self.limits).map_err(layout)?;
        cached_layer(self.store, lock, id, &reference, layer, || {
            self.client(plugin, SyncPhrase::WhatArchive.as_static())
        })
        .map(Acquired::Archive)
    }

    fn locked_tree_hash(plugin: &LockedPlugin) -> Result<TreeHash, SyncError> {
        TreeHash::parse(plugin.digest.as_str())
            .map_err(|e| SyncError::source_text(plugin.id.clone(), e.to_string()))
    }

    /// The launcher path for a git fetch of plugin `id`.
    fn launcher_for(&self, id: &PluginId) -> Result<PathBuf, SyncError> {
        self.git.launcher.path().map_err(|e| match e {
            crate::launch::LaunchError::NotInstalled => SyncError::Launcher {
                id: id.clone(),
                source: crate::PluginError::LauncherNotInstalled,
            },
            e @ crate::launch::LaunchError::CurrentExe(_) => SyncError::Git {
                id: id.clone(),
                why: messages::launcher_missing(&e),
            },
        })
    }

    /// Refuse before any side effect when a git plugin must be fetched and the
    /// launcher cannot start.
    fn check_git_launcher(&self, lock: &Lockfile) -> Result<(), SyncError> {
        for plugin in lock.plugins() {
            if let SourceKind::Git { .. } = plugin.source.kind() {
                let expected = Self::locked_tree_hash(plugin)?;
                if fs::symlink_metadata(self.store.tree_dir(&expected)).is_err() {
                    self.launcher_for(&plugin.id)?;
                }
            }
        }
        Ok(())
    }

    /// A git source: the digest is the hash of the tree at the pinned commit.
    /// A stored tree with that hash is used as is (offline too); otherwise the tree that
    /// `fetched` holds, when its hash is the locked one, or else the commit is fetched, exported
    /// without a checkout and hashed. The tree reaches the store only in the install step, after
    /// every plugin verified.
    fn acquire_git(
        &self,
        lock: &StoreLock,
        plugin: &LockedPlugin,
        url: &str,
        commit: &str,
        fetched: &mut Option<Fetched>,
    ) -> Result<Acquired, SyncError> {
        let id = &plugin.id;
        let extract = |source| SyncError::Extract {
            id: id.clone(),
            source,
        };
        let expected = Self::locked_tree_hash(plugin)?;
        let dir = self.store.tree_dir(&expected);
        // The stored tree is opened and verified through the `trees` handle of the lock. A name
        // that is a link or not a directory is repaired as a tree that changed.
        let stored = match lock.open_tree(&expected) {
            Ok(Some(opened)) => Some(verify_tree_capturing_in(
                &opened,
                &dir,
                &expected,
                ExecSource::Modes,
            )),
            Err(e @ ExtractError::Refused(_)) => Some(Err(e)),
            Ok(None) => None,
            Err(source) => return Err(extract(source)),
        };
        if let Some(verified) = stored {
            #[cfg(feature = "test-support")]
            self.store.observe(&dir);
            match verified {
                Ok(manifest) => return Ok(Acquired::Stored(dir, manifest)),
                // A stored tree the walk refuses is repaired like one that changed.
                Err(ExtractError::Tampered { .. } | ExtractError::Refused(_)) => {
                    if matches!(self.network, Network::Offline) {
                        let aside = cache::evict_tree(self.store, lock, &dir)?;
                        return Err(SyncError::CacheTampered {
                            id: id.clone(),
                            path: aside.unwrap_or(dir),
                        });
                    }
                }
                Err(source) => return Err(extract(source)),
            }
        }
        let (staged, accepted) = if let Some(Fetched::Git(tree)) =
            fetched.take_if(|f| matches!(f, Fetched::Git(tree) if tree.accepted.hash == expected))
        {
            (*tree.staged, tree.accepted)
        } else {
            self.client(plugin, SyncPhrase::WhatGitTree.as_static())?;
            self.fetch_git(lock, id, url, commit)?
        };
        if accepted.hash != expected {
            return Err(SyncError::DigestMismatch {
                id: id.clone(),
                expected: expected.to_string(),
                actual: accepted.hash.to_string(),
                relock: None,
            });
        }
        #[cfg(feature = "test-support")]
        self.store.observe(staged.root());
        Ok(Acquired::Staged(Box::new(staged), accepted))
    }

    /// Fetch `commit` of the git repository `url` for plugin `id`, export it without a checkout
    /// into a staged tree and hash it, capturing its manifest. The caller holds the store lock.
    fn fetch_git(
        &self,
        lock: &StoreLock,
        id: &PluginId,
        url: &str,
        commit: &str,
    ) -> Result<(StagedTree, Accepted), SyncError> {
        let extract = |source| SyncError::Extract {
            id: id.clone(),
            source,
        };
        let (url, allow_local) = match &self.git.rewrite {
            Some((from, to)) if url.starts_with(from.as_str()) => {
                (format!("{to}{}", &url[from.len()..]), true)
            }
            _ => (url.to_owned(), false),
        };
        let git_failed = |why: String| SyncError::Git {
            id: id.clone(),
            why,
        };
        let launcher = self.launcher_for(id)?;
        let program = git::find_git(self.project_root)
            .ok_or_else(|| git_failed(SyncPhrase::GitNotFound.as_static().into()))?;
        let scratch = self.store.scratch_dir()?;
        let trees = self.store.trees();
        let staging = lock.tree_staging(&trees).map_err(extract)?;
        let mut staged =
            StagedTree::new_at(lock.trees_dir(), &trees, staging, self.limits).map_err(extract)?;
        let request = git::Request {
            git: &program,
            url: &url,
            commit,
            allow_local,
            timeout: self.git.timeout,
            limits: self.limits,
            confinement: Some(git::Confinement {
                launcher: &launcher,
                memory: self.git.memory,
            }),
        };
        git::export_commit(&request, scratch.path(), &mut staged).map_err(|e| match e {
            git::GitError::Failed(msg) => git_failed(msg),
            git::GitError::Limit(why) => SyncError::GitLimit {
                id: id.clone(),
                why,
            },
            git::GitError::Extract(source) => extract(source),
        })?;
        let (hash, manifest) = staged.hash_capturing().map_err(extract)?;
        // A sync stages every git tree before it installs the first, so a staged tree that waits
        // holds no descriptor.
        staged.park();
        Ok((staged, Accepted { hash, manifest }))
    }

    /// Extract `archive` into the staging area of the locked store ([`stage_targz`]), through the
    /// `trees` handle of `lock`.
    fn stage_archive(
        &self,
        archive: impl Read,
        lock: &StoreLock,
    ) -> Result<StagedExtraction, ExtractError> {
        #[cfg(feature = "test-support")]
        self.store.count_extraction();
        let trees = self.store.trees();
        let staging = lock.tree_staging(&trees)?;
        stage_targz(archive, lock.trees_dir(), &trees, staging, self.limits)
    }

    /// What the check of the archive with digest `locked` staged, when `fetched` holds it. The
    /// install publishes its tree and extracts nothing again.
    fn take_prepared(fetched: &mut Option<Fetched>, locked: &Digest) -> Option<FetchedArchive> {
        match fetched.take_if(|f| matches!(f, Fetched::Archive(a) if a.digest == *locked)) {
            Some(Fetched::Archive(archive)) => Some(archive),
            _ => None,
        }
    }

    /// The tree that the check staged, when `prepared` holds it, and the private copy `cached` of
    /// the cached archive otherwise.
    fn prepared_or(prepared: Option<FetchedArchive>, cached: StagedArchive) -> Acquired {
        match prepared {
            Some(prepared) => Acquired::Prepared(Box::new(prepared.staged)),
            None => Acquired::Archive(cached),
        }
    }

    fn acquire_archive(
        &self,
        lock: &StoreLock,
        plugin: &LockedPlugin,
        url: &str,
        fetched: &mut Option<Fetched>,
    ) -> Result<Acquired, SyncError> {
        let locked = Self::locked_digest(plugin)?;
        let prepared = Self::take_prepared(fetched, &locked);
        if let Some(staged) =
            self.store
                .blob(lock, &plugin.id, &locked, self.limits.compressed_bytes)?
        {
            return Ok(Self::prepared_or(prepared, staged));
        }
        // A cached archive that is missing, or that the lookup removed as damaged, is restored
        // from the copy that the check of `plugins add` kept while that still has the locked
        // digest, and downloaded again otherwise.
        let (tree, kept) = prepared.map_or((None, None), |p| (Some(p.staged), p.repair_copy));
        let kept = kept.and_then(|mut copy| {
            let intact = copy.digest().is_ok_and(|actual| actual == locked);
            intact.then_some(copy)
        });
        let mut tmp = if let Some(copy) = kept {
            // Cache cleanup can remove the copy's staging name, which the commit needs. Its
            // handle still holds the bytes, so they go into a new staging file.
            if copy
                .is_staged()
                .map_err(|e| SyncError::Store(messages::download_store(&e)))?
            {
                copy
            } else {
                Self::copy_download(lock, &copy)?
            }
        } else {
            let client = self.client(plugin, SyncPhrase::WhatRelease.as_static())?;
            self.download(lock, client, &plugin.id, url)?
        };
        let actual = tmp
            .digest()
            .map_err(|e| SyncError::Store(messages::hashing(&e)))?;
        if actual != locked {
            return Err(SyncError::DigestMismatch {
                id: plugin.id.clone(),
                expected: locked.to_string(),
                actual: actual.to_string(),
                relock: None,
            });
        }
        self.store.commit_blob(lock, tmp, &locked)?;
        if let Some(tree) = tree {
            return Ok(Acquired::Prepared(Box::new(tree)));
        }
        Ok(Acquired::Archive(self.store.stage_written(
            lock,
            &plugin.id,
            &locked,
            self.limits.compressed_bytes,
        )?))
    }

    fn acquire_path(
        &self,
        lock: &StoreLock,
        plugin: &LockedPlugin,
        rel: &str,
        revoked: &RevocationList,
        fetched: &mut Option<Fetched>,
    ) -> Result<Acquired, SyncError> {
        let id = &plugin.id;
        let io_source =
            |e: &io::Error| SyncError::source_io(id.clone(), messages::path_reading(rel, e), e);
        let mismatch = |actual: &str| SyncError::DigestMismatch {
            id: id.clone(),
            expected: plugin.digest.to_string(),
            actual: actual.to_owned(),
            // The project's own directory: its owner can lock it again.
            relock: Some(rel.to_owned()),
        };
        let (parent, name) = match confined(self.project_root, id, rel)? {
            Confined::Dir(path, dir) => {
                #[cfg(feature = "test-support")]
                self.store.resolved(&path);
                // The lock pins the path of a directory, not its content: what is in it now is
                // what loads. Only the trust check of a code plugin covers its content.
                let (hash, manifest) =
                    tree_hash_capturing_in(&dir, &path, MANIFEST_FILE, ExecSource::Modes).map_err(
                        |source| SyncError::Extract {
                            id: id.clone(),
                            source,
                        },
                    )?;
                #[cfg(feature = "test-support")]
                self.store.observe(&path);
                return Ok(Acquired::InPlace(path, manifest, hash));
            }
            Confined::Other { path, parent, name } => {
                // The test seam sees the path; every read below opens the file from `parent`.
                #[cfg(feature = "test-support")]
                self.store.resolved(&path);
                drop(path);
                (parent, name)
            }
        };
        // No directory is read in place, so the tree comes from an archive, the project file or
        // the cached one, and the list matches its digest before either is read.
        refuse_listed_artifact(plugin, revoked, false)?;
        let locked = Self::locked_digest(plugin)?;
        let prepared = Self::take_prepared(fetched, &locked);
        if let Some(staged) =
            self.store
                .blob(lock, &plugin.id, &locked, self.limits.compressed_bytes)?
        {
            // Still check the file in the project: it is what the lock names. It is opened from
            // the handle of its directory, which the resolve opened.
            let actual = open_regular_at(&parent, &name)
                .and_then(|mut file| cache_hash(&mut file))
                .map_err(|e| io_source(&e))?;
            if actual != locked {
                return Err(mismatch(actual.as_str()));
            }
            return Ok(Self::prepared_or(prepared, staged));
        }
        let mut tmp = self.copy_path(lock, id, rel, &parent, &name)?;
        let actual = tmp
            .digest()
            .map_err(|e| SyncError::Store(messages::hashing(&e)))?;
        if actual != locked {
            return Err(mismatch(actual.as_str()));
        }
        self.store.commit_blob(lock, tmp, &locked)?;
        if let Some(prepared) = prepared {
            return Ok(Acquired::Prepared(Box::new(prepared.staged)));
        }
        Ok(Acquired::Archive(self.store.stage_written(
            lock,
            &plugin.id,
            &locked,
            self.limits.compressed_bytes,
        )?))
    }

    /// Download the archive `url` of plugin `id` into a private file of the store, up to the
    /// download limit.
    fn download(
        &self,
        lock: &StoreLock,
        client: &Client,
        id: &PluginId,
        url: &str,
    ) -> Result<Download, SyncError> {
        let mut tmp = Store::blob_tempfile(lock)?;
        client
            .download(url, self.limits.compressed_bytes, tmp.as_file_mut())
            .map_err(|source| SyncError::Fetch {
                id: id.clone(),
                source,
            })?;
        Ok(tmp)
    }

    /// Copy the archive file `name` of the directory `parent`, the path source `rel` of plugin
    /// `id`, into a private file of the store, up to the download limit. The file is
    /// opened from the handle that resolved its directory, without following a link, so an
    /// ancestor swapped after the resolve cannot point the copy out of the project.
    fn copy_path(
        &self,
        lock: &StoreLock,
        id: &PluginId,
        rel: &str,
        parent: &cap_std::fs::Dir,
        name: &str,
    ) -> Result<Download, SyncError> {
        let source = |why: String| SyncError::source_text(id.clone(), why);
        let io_source =
            |e: &io::Error| SyncError::source_io(id.clone(), messages::path_reading(rel, e), e);
        let mut tmp = Store::blob_tempfile(lock)?;
        let mut file = open_regular_at(parent, name).map_err(|e| io_source(&e))?;
        let mut limited = (&mut file).take(self.limits.compressed_bytes + 1);
        let copied = io::copy(&mut limited, tmp.as_file_mut()).map_err(|e| io_source(&e))?;
        if copied > self.limits.compressed_bytes {
            return Err(source(messages::path_too_large(rel)));
        }
        Ok(tmp)
    }

    /// The content of the path source `rel` of plugin `id`, which no lock entry pins yet, read
    /// as [`Syncer::sync`] reads it: the tree hash of a directory, or the digest of an archive
    /// file, which the store keeps once the entry is accepted ([`Syncer::keep`]). With the
    /// manifest that the same pass read.
    pub(crate) fn path_content(&self, id: &PluginId, rel: &str) -> Result<Content, SyncError> {
        let (parent, name) = match confined(self.project_root, id, rel)? {
            Confined::Dir(path, dir) => {
                // The lock pins the path of a directory and no content: its digest is the
                // stand-in for the path, so the lock holds no digest line for it. The pass still
                // hashes the tree, which refuses one that sync could not read.
                let (_, manifest) =
                    tree_hash_capturing_in(&dir, &path, MANIFEST_FILE, ExecSource::Modes).map_err(
                        |source| SyncError::Extract {
                            id: id.clone(),
                            source,
                        },
                    )?;
                let stand_in = crate::lock::Digest::of_path_source(rel);
                return Content::new(id, stand_in.as_str(), manifest, Held::Nothing);
            }
            Confined::Other { parent, name, .. } => (parent, name),
        };
        let lock = self.store.lock()?;
        let tmp = self.copy_path(&lock, id, rel, &parent, &name)?;
        self.archive_content(&lock, id, tmp, ArchiveOrigin::Project)
    }

    /// The content of the `https://` archive `url` of plugin `id`, which no lock entry pins yet:
    /// its digest and its manifest. The store keeps the download once the entry is accepted
    /// ([`Syncer::keep`]), as sync keeps it.
    pub(crate) fn release_content(
        &self,
        client: &Client,
        id: &PluginId,
        url: &str,
    ) -> Result<Content, SyncError> {
        let lock = self.store.lock()?;
        let tmp = self.download(&lock, client, id, url)?;
        self.archive_content(&lock, id, tmp, ArchiveOrigin::Https)
    }

    /// The content of `commit` of the git repository `url` of plugin `id`, which no lock entry
    /// pins yet: the tree hash of its files and its manifest, from one fetch and hash pass. The
    /// staged tree is held for the install ([`Syncer::keep`]).
    pub(crate) fn git_content(
        &self,
        id: &PluginId,
        url: &str,
        commit: &str,
    ) -> Result<Content, SyncError> {
        let lock = self.store.lock()?;
        let (staged, accepted) = self.fetch_git(&lock, id, url, commit)?;
        let manifest = accepted.manifest.clone();
        let hash = accepted.hash.to_string();
        let tree = FetchedTree {
            staged: Box::new(staged),
            accepted,
        };
        Content::new(id, &hash, manifest, Held::Tree(tree))
    }

    /// The digest and manifest of the archive in `tmp`, a private file of the store that joins
    /// the store only once the entry is accepted ([`Syncer::keep`]). The archive is extracted
    /// once, into the staging area of the store, and the staged tree is held for the install: an
    /// archive whose files the store's file system cannot create is refused here, before add
    /// writes anything.
    fn archive_content(
        &self,
        lock: &StoreLock,
        id: &PluginId,
        mut tmp: Download,
        origin: ArchiveOrigin,
    ) -> Result<Content, SyncError> {
        let digest = tmp
            .digest()
            .map_err(|e| SyncError::Store(messages::hashing(&e)))?;
        let file = tmp
            .reopen()
            .map_err(|e| SyncError::Store(messages::hashing(&e)))?;
        // The tree stays staged for the install; an archive whose files the store's file system
        // cannot create is refused here.
        let staged = self
            .stage_archive(file, lock)
            .map_err(|source| SyncError::Extract {
                id: id.clone(),
                source,
            })?;
        let manifest = staged.manifest().map(<[u8]>::to_vec);
        Content::new(
            id,
            digest.as_str(),
            manifest,
            Held::Archive(tmp, digest.clone(), staged, origin),
        )
    }

    /// A private copy of the download `tmp`, for the install to restore the cached archive from
    /// without a second download. The install checks its digest before it uses it.
    fn copy_download(lock: &StoreLock, tmp: &Download) -> Result<Download, SyncError> {
        let mut copy = Store::blob_tempfile(lock)?;
        tmp.reopen()
            .and_then(|mut file| io::copy(&mut file, copy.as_file_mut()))
            .map_err(|e| SyncError::Store(messages::download_file(&e)))?;
        Ok(copy)
    }

    /// Keeps what `content` read, once its lock entry is accepted: an archive joins the store
    /// under its digest, and a git tree or the tree of an archive is returned for
    /// [`Syncer::sync_noting`] to install. The tree of an `https://` archive comes with a copy of
    /// the archive, so the install can restore a cached archive that went missing in between.
    pub(crate) fn keep(&self, content: Content) -> Result<Option<Fetched>, SyncError> {
        match content.held {
            Held::Nothing => Ok(None),
            Held::Tree(tree) => Ok(Some(Fetched::Git(tree))),
            Held::Archive(tmp, digest, staged, origin) => {
                let lock = self.store.lock()?;
                let repair_copy = match origin {
                    ArchiveOrigin::Project => None,
                    ArchiveOrigin::Https => {
                        #[cfg(feature = "test-support")]
                        if self.store.repair_copy_fault {
                            return Err(SyncError::Store("repair copy fault".to_owned()));
                        }
                        Some(Self::copy_download(&lock, &tmp)?)
                    }
                };
                self.store.commit_blob(&lock, tmp, &digest)?;
                Ok(Some(Fetched::Archive(FetchedArchive {
                    digest,
                    staged,
                    repair_copy,
                })))
            }
        }
    }
}

/// What a source that no lock entry pins yet holds, as sync reads it: the digest that a lock
/// entry would pin, the manifest bytes that the same pass read, and what the pass fetched.
#[derive(Debug)]
pub(crate) struct Content {
    pub(crate) digest: crate::lock::Digest,
    pub(crate) manifest: Option<Vec<u8>>,
    held: Held,
}

/// What a read of a source fetched and holds until its lock entry is accepted.
#[derive(Debug)]
enum Held {
    /// Nothing: a directory in the project is used in place.
    Nothing,
    /// A git tree, staged and hashed.
    Tree(FetchedTree),
    /// An archive, still a private file of the store, and its digest, with the tree that the
    /// read extracted from it.
    Archive(Download, Digest, StagedExtraction, ArchiveOrigin),
}

/// Where the read of an archive took it from, which decides how the install can restore a cached
/// archive: a project archive is copied from the project again.
#[derive(Clone, Copy, Debug)]
enum ArchiveOrigin {
    Project,
    Https,
}

/// What `plugins add` fetched and staged, for the install to use instead of a second fetch or a
/// second extraction.
#[derive(Debug)]
pub(crate) enum Fetched {
    /// A git tree.
    Git(FetchedTree),
    /// The tree of an archive, with the digest of the archive it came from.
    Archive(FetchedArchive),
}

/// The tree that the check of an archive staged, the digest of that archive, and, for an
/// `https://` archive, a private copy of it.
#[derive(Debug)]
pub(crate) struct FetchedArchive {
    digest: Digest,
    staged: StagedExtraction,
    repair_copy: Option<Download>,
}

/// A git tree that `plugins add` fetched, staged and hashed, for the install to use instead of
/// a second fetch.
#[derive(Debug)]
pub(crate) struct FetchedTree {
    staged: Box<StagedTree>,
    accepted: Accepted,
}

impl Content {
    /// Whether the source is a project directory that is used in place, which the revocation
    /// list cannot name by digest (plugins.md, section 7): the read opened a directory and
    /// fetched nothing.
    pub(crate) fn in_place(&self) -> bool {
        matches!(self.held, Held::Nothing)
    }

    fn new(
        id: &PluginId,
        digest: &str,
        manifest: Option<Vec<u8>>,
        held: Held,
    ) -> Result<Self, SyncError> {
        let digest = digest.parse().map_err(|e: crate::lock::ValueError| {
            SyncError::source_text(id.clone(), e.to_string())
        })?;
        Ok(Self {
            digest,
            manifest,
            held,
        })
    }
}

fn cache_hash(file: &mut File) -> io::Result<Digest> {
    cache::hash_reader(file)
}

/// How one locked plugin stands in the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginState {
    /// Not installed (or its record is gone).
    NotInstalled,
    /// The store records this tree for the locked digest and the tree still
    /// hashes to its record. Status does not re-derive the tree from the
    /// artifact, so an edited record would pass; `sync` always re-derives.
    Recorded(PathBuf),
    /// Installed, but the tree differs from its record. `sync` repairs it.
    Tampered(PathBuf),
    /// A project directory that a load reads in place. The lock pins its path, not its content.
    InPlace(PathBuf),
}

/// A project directory that [`status_each`] read in place: the handle that the inspection opened
/// and what its one pass over that handle gave. `plugins status` takes the trust state of the
/// plugin from these values and never resolves the path again, so the install state and the
/// trust state describe one tree.
#[derive(Debug)]
pub struct InspectedDir {
    /// The path that the walk from the project root took.
    pub dir: PathBuf,
    /// The handle that the walk opened, which the pass read the tree through.
    pub opened: OpenedDir,
    /// The tree hash that the pass computed.
    pub hash: TreeHash,
    /// The bytes of `slopvac-plugin.toml` that the pass read, or `None` when the tree has none.
    pub manifest: Option<Vec<u8>>,
}

/// How the managed Python environment of a plugin stands. `status` leaves it at
/// [`PythonState::NotChecked`]; [`status_with_python`] fills it in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PythonState {
    /// Not looked at: the caller passed no environment store, the plugin is not
    /// a Python plugin, or its tree is not intact.
    NotChecked,
    /// The environment exists and passes the full check, which hashes every
    /// file and the interpreter (threat model Y5). Carries its store key.
    Verified(String),
    /// The plugin needs an environment and none is built. `sync` builds it.
    Missing,
    /// The environment fails the full check. Spawning is refused until it is
    /// rebuilt and trusted again.
    Failed(String),
    /// The manifest cannot be used, so no environment can be selected: the
    /// message says why. A data plugin, which has no environment, can be in it.
    ManifestUnusable(String),
}

/// The state of one locked plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginStatus {
    /// Plugin id.
    pub id: PluginId,
    /// Locked version.
    pub version: Version,
    /// State in the store.
    pub state: PluginState,
    /// State of its managed Python environment.
    pub python: PythonState,
}

impl PluginStatus {
    /// True when the plugin has an intact recorded tree or a matching project
    /// directory. This is a report, not a proof: the CI gate is `sync` or
    /// [`check_lock`].
    #[must_use]
    pub fn is_recorded(&self) -> bool {
        matches!(
            self.state,
            PluginState::Recorded(_) | PluginState::InPlace(_)
        )
    }
}

/// What is installed against `lock`, sorted by id. Reads trees; never writes. An in-place
/// directory is resolved from `project_root` through handles, as sync resolves it.
///
/// # Errors
/// [`SyncError::PathLink`] when an in-place path source has a link, and [`SyncError::Source`]
/// when it cannot be read or leaves the root. [`SyncError::Extract`] with the typed cause when a tree cannot be read or hashed: a walk
/// that is refused, a manifest over the capture limit or a failed read. A tree whose finished hash
/// differs from the lock or its record is reported in the state, not as an error.
pub fn status(
    store: &Store,
    project_root: &Path,
    lock: &Lockfile,
) -> Result<Vec<PluginStatus>, SyncError> {
    status_in(store, None, project_root, lock)
}

/// [`status`], plus the full check of each managed Python environment
/// (`slopvac plugins status` and `doctor`, threat model section 6.6). For an
/// intact plugin whose manifest selects `runtime = "python"`, as `manifests`
/// reads it from the bytes that accepted the tree, this loads the environment
/// from `envs` and hashes every file in it and the interpreter.
/// The hashing is the cost that the spawn gate avoids (Y5). Environments
/// that no plugin uses are listed by [`EnvStore::list`].
///
/// # Errors
/// As [`status`]: [`SyncError::Extract`] with the typed cause when a tree cannot be read or
/// hashed.
pub fn status_with_python(
    store: &Store,
    envs: &EnvStore,
    manifests: &dyn ManifestReader,
    project_root: &Path,
    lock: &Lockfile,
) -> Result<Vec<PluginStatus>, SyncError> {
    status_in(store, Some((envs, manifests)), project_root, lock)
}

/// The state of the environment of an accepted tree. The hash and the manifest are those of the
/// pass that accepted the tree; nothing here reads the tree again.
fn python_state(
    envs: &EnvStore,
    manifests: &dyn ManifestReader,
    (tree, project): (&Path, &Path),
    accepted: &Accepted,
) -> PythonState {
    let Accepted { hash, manifest } = accepted;
    let Some(manifest) = manifest else {
        return PythonState::NotChecked;
    };
    let runtime = match PythonRuntime::select(manifests, tree, manifest) {
        Ok(None) => return PythonState::NotChecked,
        Ok(Some(r)) => r,
        Err(e) => return PythonState::ManifestUnusable(e.within(project).to_string()),
    };
    match envs.load(hash, &runtime.python) {
        Ok(None) => PythonState::Missing,
        Ok(Some(env)) => match env.verify_full() {
            Ok(()) => PythonState::Verified(EnvStore::key(hash, &runtime.python)),
            Err(e) => PythonState::Failed(e.to_string()),
        },
        Err(e) => PythonState::Failed(e.to_string()),
    }
}

fn status_in(
    store: &Store,
    envs: Option<(&EnvStore, &dyn ManifestReader)>,
    project_root: &Path,
    lock: &Lockfile,
) -> Result<Vec<PluginStatus>, SyncError> {
    // Each handle is dropped once its entry is read, so a lock of many directories holds one.
    status_each(store, envs, project_root, lock)
        .map(|read| read.map(|(status, _)| status))
        .collect()
}

/// The state of each plugin of `lock`, as [`status`] or, with `envs`, [`status_with_python`]
/// reads it, one entry at a time, with the [`InspectedDir`] of a directory read in place. An
/// entry is read when the iterator reaches it, so a caller that drops each item before the next
/// holds one directory handle at a time.
///
/// # Errors
/// Each item as [`status`].
pub fn status_each<'a>(
    store: &'a Store,
    envs: Option<(&'a EnvStore, &'a dyn ManifestReader)>,
    project_root: &'a Path,
    lock: &'a Lockfile,
) -> impl Iterator<Item = Result<(PluginStatus, Option<InspectedDir>), SyncError>> + 'a {
    lock.plugins().iter().map(move |plugin| {
        let mut accepted = None;
        // An in-place directory is resolved from the project root through handles, as sync
        // resolves it, and hashed from the last one, so a linked ancestor is refused.
        let in_place = match plugin.source.kind() {
            SourceKind::Path(rel) => verified::in_place_tree(project_root, &plugin.id, rel)?,
            _ => None,
        };
        let mut inspected = None;
        let state = match in_place {
            Some((dir, opened)) => {
                #[cfg(feature = "test-support")]
                store.resolved(&dir);
                let passed =
                    tree_hash_capturing_in(&opened, &dir, MANIFEST_FILE, ExecSource::Modes);
                #[cfg(feature = "test-support")]
                store.observe(&dir);
                // The lock pins no content for a directory, so it has no change to report. A
                // pass that could not finish keeps its typed cause.
                let (hash, manifest) = passed.map_err(|source| SyncError::Extract {
                    id: plugin.id.clone(),
                    source,
                })?;
                inspected = Some(InspectedDir {
                    dir: dir.clone(),
                    opened: OpenedDir::new(opened),
                    hash: hash.clone(),
                    manifest: manifest.clone(),
                });
                accepted = Some(Accepted { hash, manifest });
                PluginState::InPlace(dir)
            }
            None => match store
                .inspect_accepted(
                    None,
                    &plugin.digest,
                    exec_source_of(plugin.source.kind(), false),
                )
                .map_err(|source| SyncError::Extract {
                    id: plugin.id.clone(),
                    source,
                })? {
                (TreeState::Absent, _) => PluginState::NotInstalled,
                (TreeState::Intact(dir), seen) => {
                    accepted = seen;
                    PluginState::Recorded(dir)
                }
                (TreeState::Tampered(dir), _) => PluginState::Tampered(dir),
            },
        };
        let python = match (&state, envs, &accepted) {
            (
                PluginState::Recorded(dir) | PluginState::InPlace(dir),
                Some((envs, manifests)),
                Some(seen),
            ) => python_state(envs, manifests, (dir, project_root), seen),
            _ => PythonState::NotChecked,
        };
        let status = PluginStatus {
            id: plugin.id.clone(),
            version: plugin.version.clone(),
            state,
            python,
        };
        Ok((status, inspected))
    })
}

/// The CI check: the resolved plugins must be exactly the lock (policies.md N7).
/// Pure; the lock file is not touched.
///
/// # Errors
/// [`SyncError::LockMismatch`] with the differences.
pub fn check_lock(lock: &Lockfile, resolved: &[ResolvedPlugin]) -> Result<(), SyncError> {
    let delta = diff(lock, resolved);
    if delta.is_empty() {
        Ok(())
    } else {
        Err(SyncError::LockMismatch(Box::new(delta)))
    }
}

/// One line per locked plugin that has a newer version available, for the
/// plugin-update notice. Pure.
///
/// A version inside the config range is `update`d; a newer one outside it
/// needs a range change first.
#[must_use]
pub fn update_notices(
    lock: &Lockfile,
    ranges: &BTreeMap<PluginId, VersionReq>,
    available: &BTreeMap<PluginId, Vec<Version>>,
) -> Vec<String> {
    coded_update_notices(lock, ranges, available)
        .into_iter()
        .map(|(_, text)| text)
        .collect()
}

/// [`update_notices`], each line with the code of its message.
pub(crate) fn coded_update_notices(
    lock: &Lockfile,
    ranges: &BTreeMap<PluginId, VersionReq>,
    available: &BTreeMap<PluginId, Vec<Version>>,
) -> Vec<(&'static str, String)> {
    lock_outdated(lock, ranges, available)
        .iter()
        .flat_map(|o| {
            let outside = o.newest.as_ref().filter(|v| Some(*v) != o.update.as_ref());
            plugin_notices(o, outside)
        })
        .collect()
}

/// The notices of the outdated plugin `o`: its update, then `outside`, a newer version that its
/// range does not allow, each with the code of its message.
pub(crate) fn plugin_notices(
    o: &OutdatedLockedPlugin,
    outside: Option<&Version>,
) -> Vec<(&'static str, String)> {
    let mut lines = Vec::new();
    if let Some(v) = &o.update {
        lines.push(messages::notice_update(&o.id, v, &o.locked));
    }
    if let Some(v) = outside {
        lines.push(messages::notice_outside(&o.id, v));
    }
    lines
}

/// The semver tags of a repository, ascending. Tags that are not versions are
/// ignored. The caller must be online; this is the input of [`update_notices`].
///
/// # Errors
/// The registry error.
pub fn available_versions(
    client: &Client,
    repository: &Reference,
) -> Result<Vec<Version>, OciError> {
    let mut versions: Vec<Version> = client
        .list_tags(repository)?
        .iter()
        .filter_map(|t| Version::parse(t).ok())
        .filter(|v| v.build.is_empty())
        .collect();
    versions.sort();
    versions.dedup();
    Ok(versions)
}

/// What the path source `rel` of a plugin names under the project root, resolved through
/// directory handles.
pub(super) enum Confined {
    /// A directory: its path, and its handle, which every read of the tree starts from.
    Dir(PathBuf, cap_std::fs::Dir),
    /// Something other than a directory, such as an archive file: its path, the handle of the
    /// directory that holds it, and its name in that directory. A read opens it from the handle.
    Other {
        path: PathBuf,
        parent: cap_std::fs::Dir,
        name: String,
    },
}

/// Resolve the project path `rel` of plugin `id` under `project_root`. The root is opened once,
/// and each directory of `rel` is opened from the handle of the one above it without following
/// a link, so no segment may be a symbolic link and the result stays inside the root. A
/// directory that `rel` names is returned with its handle: a tree hashed from that handle is the
/// one that was checked, even when an ancestor is renamed or replaced afterwards.
///
/// # Errors
/// [`SyncError::PathLink`] when a segment is a link, and [`SyncError::Source`] when a segment
/// cannot be read or the path leaves the root.
pub(super) fn confined(
    project_root: &Path,
    id: &PluginId,
    rel: &str,
) -> Result<Confined, SyncError> {
    let source = |why: String| SyncError::source_text(id.clone(), why);
    let link = || SyncError::PathLink {
        id: id.clone(),
        rel: rel.to_owned(),
    };
    let io_source = |e: &io::Error| SyncError::source_io(id.clone(), messages::path_io(rel, e), e);
    // Each directory on the way is opened search-only where the platform allows it, so it needs
    // the search permission a lookup by path needs, and no read permission.
    let mut dir = crate::extract::open_search_root(project_root).map_err(|e| io_source(&e))?;
    let mut path = project_root.to_path_buf();
    // A terminal `/.` or `/` names a directory, as the lookup by path requires, so the last
    // segment must be one even though the walk skips empty and `.` segments.
    let names_dir = rel.contains('/') && matches!(rel.rsplit('/').next(), Some("" | "."));
    let mut parts = rel
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .peekable();
    while let Some(part) = parts.next() {
        if part == ".." {
            // The lock refuses `..`; the handle walk refuses it too, as a path out of the root.
            return Err(source(messages::path_outside(rel)));
        }
        path.push(part);
        let meta = dir.symlink_metadata(part).map_err(|e| io_source(&e))?;
        if meta.file_type().is_symlink() {
            return Err(link());
        }
        if !meta.is_dir() {
            if parts.peek().is_none() && !names_dir {
                return Ok(Confined::Other {
                    path,
                    parent: dir,
                    name: part.to_owned(),
                });
            }
            // A file on the way: refused with the native `ENOTDIR` that a lookup by path gives,
            // built here without a second lookup, so nothing below this segment is followed.
            return Err(io_source(&not_a_directory()));
        }
        dir = crate::extract::open_search_dir_at(&dir, part).map_err(|e| {
            if e.kind() == io::ErrorKind::InvalidInput {
                // Replaced by a link, or by something other than a directory, since the check.
                link()
            } else {
                io_source(&e)
            }
        })?;
    }
    Ok(Confined::Dir(path, dir))
}

/// The error a lookup by path gives when a segment on the way is not a directory: `ENOTDIR`
/// with its OS code where the platform has one.
fn not_a_directory() -> io::Error {
    #[cfg(unix)]
    {
        io::Error::from(rustix::io::Errno::NOTDIR)
    }
    #[cfg(not(unix))]
    {
        io::Error::from(io::ErrorKind::NotADirectory)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The test seam can lower the git memory cap but never raise it, from the default or
    /// from a cap that a test already lowered. It goes through the real setter.
    #[rstest::rstest]
    #[case::lower_than_default(None, 1 << 20, 1 << 20)]
    #[case::above_default(None, u64::MAX, git::GIT_MEMORY_BYTES)]
    #[case::above_a_lowered_cap(Some(1 << 20), 2 << 20, 1 << 20)]
    #[case::below_a_lowered_cap(Some(2 << 20), 1 << 20, 1 << 20)]
    fn the_test_memory_seam_only_lowers_the_cap(
        #[case] lowered: Option<u64>,
        #[case] asked: u64,
        #[case] want: u64,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("store"));
        let policy = KeyPolicy::default();
        let revocations = Revocations::new(
            dir.path().join("state"),
            Vec::new(),
            crate::oci::Reference::parse("ghcr.io/slopvac/test:1").unwrap(),
            "2026-01-01T00:00:00Z",
        )
        .unwrap();
        let mut syncer = Syncer::new(&store, Network::Offline, &policy, dir.path(), &revocations);
        if let Some(bytes) = lowered {
            syncer = syncer.with_git_memory_for_tests(bytes);
        }

        let syncer = syncer.with_git_memory_for_tests(asked);

        assert_eq!(syncer.git.memory, want);
    }
}
