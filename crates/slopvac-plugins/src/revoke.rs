//! The signed revocation list and its cache (threat model section 5.3, K5, K6).
//!
//! A publisher whose key is stolen cannot sign its own revocation, so the
//! first-party root key signs one list for everyone. It names publisher key
//! ids and artifact manifest digests. A key or digest on the list fails `sync`
//! with exit 2 and refuses to spawn; trust records for it are inert, and
//! [`RevocationList::flag`] marks them in `plugins status`.
//!
//! # Format
//!
//! The list is strict canonical JSON (sorted keys, no white space, at most
//! 1 MiB), signed by a root key in minisign's prehashed mode:
//!
//! ```json
//! {"digests":["sha256:..."],"expires":"2026-12-12T00:00:00Z","issued":"2026-11-12T00:00:00Z","keys":["C0E5E326B2F9B470"],"schema_version":1,"type":"revocations"}
//! ```
//!
//! `keys` holds 16-digit uppercase key ids and `digests` holds manifest
//! digests, each sorted and without repeats, so one list has one encoding.
//! `issued` orders lists: a fetched list older than the cached one is a
//! rollback and is refused, and so is a different list with the same
//! `issued` (equivocation). `expires` is later than `issued` by at most
//! [`STALE_AFTER_DAYS`] days, so the root must sign a new list at least that
//! often.
//!
//! # Where it comes from
//!
//! The list is an OCI artifact of type [`ARTIFACT_TYPE_REVOCATIONS`] with
//! exactly two layers, the list ([`MEDIA_REVOCATIONS`]) and its `.minisig`
//! ([`crate::sign::MEDIA_MINISIG`]), at [`DEFAULT_SOURCE`]. `sync` fetches it
//! on every online run ([`Revocations::refresh`]), and so must the CLI's
//! `update` and `outdated`. Online, a list that cannot be fetched, or whose
//! signed `expires` has passed (a replayed old list), fails the command with
//! exit 2 and leaves the cache as it was; the user must go offline explicitly
//! to run on the cache.
//!
//! # Cache and offline use
//!
//! A verified list is cached in one private file in the per-user state
//! directory, with the time it was fetched. A refresh holds the cache lock
//! ([`Revocations::lock`]) while it re-reads the cache, compares and replaces
//! it, so two refreshes cannot commit a newer list and then an older one.
//!
//! Every read verifies the signature again, so an edit to the signed list
//! fails closed ([`RevocationError::CacheInvalid`]): spawn and offline sync
//! exit 2 until an online refresh replaces it. The fetch time beside the list
//! is not signed and is only shown to the user; freshness comes from the
//! signed `expires`. Offline runs and every spawn read the cache
//! ([`Revocations::cached`]). A cached list past its `expires` prints a notice
//! and does not block; a machine that never fetched a list runs with a notice
//! too (residual risk R3). A local process of the same user can still put back
//! an older signed list (R6).
//!
//! # Rollback floor
//!
//! Beside the cache, `revocations.floor` (at most 4 KiB) keeps the `issued`
//! time and the hash of the newest list a refresh accepted, so a damaged cache
//! cannot lower the bound. A floor that is a regular file but unreadable, over
//! its cap or malformed counts as damaged, and a refresh with a readable cache
//! rebuilds it. A floor that is not a regular file (a directory, FIFO, socket,
//! device or symlink) is never replaced or deleted: with a verified cache the
//! refresh fails with [`RevocationError::FloorNotRegular`], whose message tells
//! the user to remove `revocations.floor` only. When cache and floor are both
//! unusable, [`RevocationError::FloorDamaged`] refuses the refresh and its
//! message names both basenames, `revocations.json` and `revocations.floor`.
//! A well-formed floor with the same `issued` time as the fetched list but
//! another hash is equivocation. A floor newer than the cache is not.
//!
//! The floor write is the acceptance point. A refresh writes the floor, then
//! the cache. When the cache write fails, the refresh returns an error, but
//! the floor already names the new list as the rollback bound. A retry that
//! fetches that list (same `issued` and hash) or a newer one succeeds and
//! writes the cache. A retry that fetches an older list fails as rollback,
//! because a verified newer list exists.
//!
//! In that split state offline runs and every spawn keep working: they read
//! only the cache ([`Revocations::cached`]), which still holds the older
//! verified list, and they do not consult the floor. Revocations that only the
//! newer list names are not enforced until a retry writes the cache.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
#[cfg(feature = "test-support")]
use std::sync::Arc;
#[cfg(feature = "test-support")]
use std::sync::atomic::{AtomicUsize, Ordering};

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
use slopvac_fs::{InputKind, ReadOptions, WriteOptions, read_capped_regular, write_atomic};
use thiserror::Error;

use crate::extract::TreeHash;
use crate::messages::trust::{self as messages, RevokePhrase, codes};
use crate::oci::{Client, Digest, OciError, Reference};
use crate::redacted::ExternalPath;
use crate::sign::{
    MAX_MINISIG_BYTES, MEDIA_MINISIG, PublicKey, RELEASE_KEY_FILE, SignError, is_key_id,
    parse_canonical, release_key_from, utc_seconds, verify_bytes,
};
use crate::trust::{Revocation, TrustRecord};

/// `artifactType` of the revocation-list artifact.
pub const ARTIFACT_TYPE_REVOCATIONS: &str = "application/vnd.slopvac.revocations.v1";
/// Media type of the layer that holds the list.
pub const MEDIA_REVOCATIONS: &str = "application/vnd.slopvac.revocations.v1+json";
/// The `type` field of a list.
pub const LIST_TYPE: &str = "revocations";
/// Where the list is published. The release process must publish a signed
/// list here before the CLI ships.
pub const DEFAULT_SOURCE: &str = "ghcr.io/slopvac/slopvac-revocations:latest";
/// Largest list the verifier reads.
pub const MAX_LIST_BYTES: usize = 1 << 20;
/// The longest a list is valid (`expires` minus `issued`). An offline cache
/// past its `expires` prints a notice (threat model R3).
pub const STALE_AFTER_DAYS: i64 = 30;

const DAY: i64 = 86_400;
/// The file name of the cached list in the per-user state directory.
pub const CACHE_FILE: &str = "revocations.json";
const FLOOR_FILE: &str = "revocations.floor";
const LOCK_FILE: &str = "revocations.lock";
const MAX_CACHE_BYTES: u64 = 3 << 20;
const MAX_FLOOR_BYTES: u64 = 4096;

/// Why the list could not be used. Every variant makes the command exit 2.
#[derive(Debug, Error)]
pub enum RevocationError {
    /// No root key is configured, so no list can verify. Fails closed.
    #[error("{}", messages::revoke_no_root_key())]
    NoRootKey,
    /// The compiled root key does not parse. Fails closed like [`Self::NoRootKey`].
    #[error("{}", messages::revoke_root_key_unusable(.0))]
    RootKey(String),
    /// The list is larger than [`MAX_LIST_BYTES`].
    #[error("{}", messages::revoke_too_large(MAX_LIST_BYTES))]
    TooLarge,
    /// The list is not a valid version 1 list.
    #[error("{}", messages::revoke_invalid(.0))]
    Invalid(String),
    /// No root key signed these bytes.
    #[error("{}", messages::revoke_bad_signature())]
    BadSignature,
    /// The registry or the network failed, or withheld the list.
    #[error("{}", messages::revoke_unavailable(&.0.to_string()))]
    Fetch(#[from] OciError),
    /// The fetched list is past its signed `expires`: the source serves an
    /// old list. Treated like a withheld list.
    #[error("{}", messages::revoke_expired(.expires))]
    Expired {
        /// The list's `expires`.
        expires: String,
    },
    /// The artifact does not have the shape of a list artifact.
    #[error("{}", messages::revoke_layout(.0))]
    Layout(String),
    /// The fetched list is older than the cached one.
    #[error("{}", messages::revoke_rollback(.cached, .fetched))]
    Rollback {
        /// `issued` of the cached list.
        cached: String,
        /// `issued` of the fetched list.
        fetched: String,
    },
    /// The fetched list has the cached list's `issued` time but other
    /// content: two signed lists claim one moment, and the cache is kept.
    #[error("{}", messages::revoke_equivocation(.issued))]
    Equivocation {
        /// The shared `issued` time.
        issued: String,
    },
    /// The cache file does not hold a list the root signed.
    #[error("{}", messages::revoke_cache_damaged(.path, .why))]
    CacheInvalid {
        /// The cache file. `Debug` shows it as `<external>/<file name>`.
        path: ExternalPath,
        /// What is wrong.
        why: String,
    },
    /// The cache is missing or unusable and the rollback floor beside it
    /// cannot bound a refresh, so none is accepted. The message names both
    /// files by basename, `revocations.json` and `revocations.floor`, and tells
    /// the user to remove both.
    #[error("{}", messages::revoke_floor(RevokePhrase::FloorDamaged))]
    FloorDamaged,
    /// The cache verifies but the rollback floor is not a regular file, and
    /// slopvac never replaces or deletes such a file. The message tells the
    /// user to remove `revocations.floor` only.
    #[error("{}", messages::revoke_floor(RevokePhrase::FloorNotRegular))]
    FloorNotRegular,
    /// A file operation on the cache failed.
    #[error("{}", messages::revoke_cache_io(.what, &.source.to_string()))]
    Io {
        /// The operation.
        what: String,
        /// The cause.
        #[source]
        source: io::Error,
    },
    /// The caller's clock is not a `YYYY-MM-DDTHH:MM:SSZ` time.
    ///
    /// The variant keeps no copy of the string: it came from the caller and can hold a path or a
    /// secret, so no message and no `Debug` output repeats it.
    #[error("{}", messages::revoke_clock())]
    Clock,
}

impl RevocationError {
    /// The stable error code (policies.md section 3.5).
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoRootKey
            | Self::RootKey(_)
            | Self::TooLarge
            | Self::Invalid(_)
            | Self::BadSignature
            | Self::Layout(_) => codes::LIST_INVALID,
            // A refused credential helper is a login problem, not an
            // unavailable list.
            Self::Fetch(e) => e.code().unwrap_or(codes::LIST_UNAVAILABLE),
            Self::Expired { .. } => codes::LIST_EXPIRED,
            Self::Rollback { .. } => codes::LIST_ROLLBACK,
            Self::Equivocation { .. } => codes::LIST_EQUIVOCATION,
            Self::CacheInvalid { .. }
            | Self::FloorDamaged
            | Self::FloorNotRegular
            | Self::Io { .. } => codes::CACHE_INVALID,
            Self::Clock => codes::CLOCK_INVALID,
        }
    }
}

impl From<SignError> for RevocationError {
    fn from(e: SignError) -> Self {
        match e {
            SignError::BadSignature => Self::BadSignature,
            SignError::StatementTooLarge => Self::TooLarge,
            // The raw reason: `Invalid` escapes it once, on display.
            SignError::NotCanonical(m) => Self::Invalid(messages::sign_not_canonical_raw(&m)),
            SignError::InvalidStatement(m) => {
                Self::Invalid(messages::sign_invalid_statement_raw(&m))
            }
            SignError::StatementFields(cause) => {
                Self::Invalid(messages::sign_invalid_statement_raw(&cause.to_string()))
            }
            other => Self::Invalid(other.to_string()),
        }
    }
}

/// The reason in `e` before escaping, for a variant that escapes it once.
fn raw_reason(e: RevocationError) -> String {
    match e {
        RevocationError::Invalid(m) => messages::revoke_invalid_raw(&m),
        RevocationError::Layout(m) => messages::revoke_layout_raw(&m),
        other => other.to_string(),
    }
}

fn io_err(what: &str) -> impl FnOnce(io::Error) -> RevocationError + '_ {
    move |source| RevocationError::Io {
        what: what.to_owned(),
        source,
    }
}

/// What a revoked trust record is revoked by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Revoked {
    /// The publisher key with this key id.
    Key(String),
    /// The artifact with this manifest digest.
    Digest(String),
}

impl std::fmt::Display for Revoked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Key(id) => f.write_str(&messages::revoke_flag_key(id)),
            Self::Digest(d) => f.write_str(&messages::revoke_flag_artifact(d)),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListDoc {
    schema_version: u32,
    #[serde(rename = "type")]
    kind: String,
    issued: String,
    expires: String,
    keys: Vec<String>,
    digests: Vec<String>,
}

/// A verified revocation list. The default is the empty list of a machine
/// that never fetched one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RevocationList {
    issued: Option<String>,
    expires: Option<String>,
    keys: Vec<String>,
    digests: Vec<String>,
}

fn strictly_sorted(v: &[String]) -> bool {
    v.windows(2).all(|w| w[0] < w[1])
}

impl RevocationList {
    /// Verify `statement` and its `.minisig` text against the root keys.
    ///
    /// # Errors
    /// [`RevocationError::NoRootKey`] with no roots,
    /// [`RevocationError::TooLarge`] over [`MAX_LIST_BYTES`],
    /// [`RevocationError::BadSignature`] unless a root signed exactly these
    /// bytes (prehashed), [`RevocationError::Invalid`] for anything that is not
    /// a canonical version 1 list valid for at most [`STALE_AFTER_DAYS`] days.
    pub fn verify(
        statement: &[u8],
        minisig: &str,
        roots: &[PublicKey],
    ) -> Result<Self, RevocationError> {
        if roots.is_empty() {
            return Err(RevocationError::NoRootKey);
        }
        if statement.len() > MAX_LIST_BYTES {
            return Err(RevocationError::TooLarge);
        }
        if !roots
            .iter()
            .any(|k| verify_bytes(k, statement, minisig).is_ok())
        {
            return Err(RevocationError::BadSignature);
        }
        let doc: ListDoc = parse_canonical(statement, MAX_LIST_BYTES)?;
        let invalid = |why: &str| Err(RevocationError::Invalid(why.to_owned()));
        if doc.schema_version != 1 || doc.kind != LIST_TYPE {
            return invalid(RevokePhrase::NotVersionOne.as_static());
        }
        let (Some(issued), Some(expires)) = (utc_seconds(&doc.issued), utc_seconds(&doc.expires))
        else {
            return invalid(RevokePhrase::Time.as_static());
        };
        if expires <= issued || expires - issued > STALE_AFTER_DAYS * DAY {
            return invalid(RevokePhrase::Window.as_static());
        }
        if !doc.keys.iter().all(|k| is_key_id(k)) {
            return invalid(RevokePhrase::KeyId.as_static());
        }
        if doc.digests.iter().any(|d| Digest::parse(d).is_err()) {
            return invalid(RevokePhrase::Digest.as_static());
        }
        if !strictly_sorted(&doc.keys) || !strictly_sorted(&doc.digests) {
            return invalid(RevokePhrase::Unsorted.as_static());
        }
        Ok(Self {
            issued: Some(doc.issued),
            expires: Some(doc.expires),
            keys: doc.keys,
            digests: doc.digests,
        })
    }

    /// When the root issued the list; `None` for the empty default.
    #[must_use]
    pub fn issued(&self) -> Option<&str> {
        self.issued.as_deref()
    }

    /// When the list stops being fresh; `None` for the empty default.
    #[must_use]
    pub fn expires(&self) -> Option<&str> {
        self.expires.as_deref()
    }

    fn expired_at(&self, now: i64) -> bool {
        self.expires
            .as_deref()
            .and_then(utc_seconds)
            .is_some_and(|e| now > e)
    }

    /// Whether the key with this key id is revoked.
    #[must_use]
    pub fn revokes_key(&self, key_id: &str) -> bool {
        self.keys
            .binary_search_by(|k| k.as_str().cmp(&key_id.to_ascii_uppercase()))
            .is_ok()
    }

    /// Whether the artifact with this manifest digest is revoked.
    #[must_use]
    pub fn revokes_digest(&self, digest: &str) -> bool {
        self.digests
            .binary_search_by(|d| d.as_str().cmp(digest))
            .is_ok()
    }

    /// The entries in the form [`crate::trust::TrustGate::with_revoked`] takes.
    #[must_use]
    pub fn revocations(&self) -> Vec<Revocation> {
        let keys = self.keys.iter().cloned().map(Revocation::KeyId);
        let digests = self
            .digests
            .iter()
            .filter_map(|d| Digest::parse(d).ok())
            .map(Revocation::ManifestDigest);
        keys.chain(digests).collect()
    }

    /// Why a trust record is revoked, for `plugins status`. `None` when it is not.
    #[must_use]
    pub fn flag(&self, record: &TrustRecord) -> Option<Revoked> {
        if let Some(d) = record
            .manifest_digest
            .as_deref()
            .filter(|d| self.revokes_digest(d))
        {
            return Some(Revoked::Digest(d.to_owned()));
        }
        record
            .key_id
            .as_deref()
            .filter(|k| self.revokes_key(k))
            .map(|k| Revoked::Key(k.to_ascii_uppercase()))
    }
}

/// A notice about the list. It never blocks the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevocationNotice {
    /// No list was ever fetched on this machine.
    Missing,
    /// The cached list is past its signed `expires`.
    Stale {
        /// When the root issued it.
        issued: String,
        /// When it expired.
        expires: String,
    },
}

impl RevocationNotice {
    /// The stable notice code.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Missing => codes::LIST_MISSING,
            Self::Stale { .. } => codes::LIST_STALE,
        }
    }
}

impl std::fmt::Display for RevocationNotice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => f.write_str(&messages::revoke_notice_missing()),
            Self::Stale { issued, expires } => {
                f.write_str(&messages::revoke_notice_stale(issued, expires))
            }
        }
    }
}

/// The list in force for this run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Current {
    /// The verified list, or the empty list when none was ever fetched.
    pub list: RevocationList,
    /// When the list was fetched, if ever. Unsigned; for display only.
    pub fetched_at: Option<String>,
    /// Notices to print. They do not block.
    pub notices: Vec<RevocationNotice>,
}

/// A revocation list whose statement verified against the release root compiled into the
/// binary. Only [`Revocations::verified_cached`] makes one, and only on a source built by
/// [`Revocations::with_compiled_root`], so a cache miss, the unsigned default list and a list
/// verified against roots that the caller supplied never become one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedRevocations {
    list: RevocationList,
}

impl VerifiedRevocations {
    /// The verified list.
    #[must_use]
    pub fn list(&self) -> &RevocationList {
        &self.list
    }

    /// Whether the list is past its signed `expires` at `now`, as `YYYY-MM-DDTHH:MM:SSZ`, or
    /// `None` when `now` is not a time in that form, so no expiry can be confirmed or ruled out.
    #[must_use]
    pub fn expired_at(&self, now: &str) -> Option<bool> {
        utc_seconds(now).map(|now| self.list.expired_at(now))
    }

    /// The notice for this list once it is past its signed `expires`.
    #[must_use]
    pub fn stale_notice(&self) -> RevocationNotice {
        RevocationNotice::Stale {
            issued: self.list.issued().unwrap_or_default().to_owned(),
            expires: self.list.expires().unwrap_or_default().to_owned(),
        }
    }

    /// Test seam: a list verified against the test root `root` in place of the compiled release
    /// root. Production code never calls this.
    ///
    /// # Errors
    /// The verification errors of [`RevocationList::verify`].
    #[doc(hidden)]
    #[cfg(feature = "test-support")]
    pub fn for_tests(
        statement: &[u8],
        minisig: &str,
        root: &PublicKey,
    ) -> Result<Self, RevocationError> {
        RevocationList::verify(statement, minisig, std::slice::from_ref(root))
            .map(|list| Self { list })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CacheDoc {
    schema_version: u32,
    fetched_at: String,
    statement: String,
    minisig: String,
}

/// The rollback floor kept beside the cache, so a damaged cache cannot lower it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FloorDoc {
    schema_version: u32,
    issued: String,
    sha256: String,
}

/// What the floor file holds.
enum FloorState {
    /// No floor file.
    Absent,
    /// A well-formed floor.
    Valid(FloorDoc),
    /// A regular file that is unreadable, over its cap, malformed or has a bad hash. A refresh
    /// with a readable cache rebuilds it.
    Damaged,
    /// A directory, FIFO, socket, device or symlink. Never replaced or deleted.
    NotRegular,
}

/// The exclusive cache lock. Dropping it releases the lock.
#[derive(Debug)]
pub struct CacheLock {
    _file: File,
}

/// Where the list comes from, where it is cached, which keys verify it and
/// what time it is.
#[derive(Debug, Clone)]
pub struct Revocations {
    dir: PathBuf,
    roots: Vec<PublicKey>,
    source: Reference,
    now: String,
    now_at: i64,
    /// Whether `roots` is the compiled release root, as [`Revocations::with_compiled_root`]
    /// sets it.
    compiled_root: bool,
    #[cfg(feature = "test-support")]
    touched: Option<Arc<AtomicUsize>>,
}

impl Revocations {
    /// `dir` is the per-user state directory. `roots` are the first-party root
    /// keys; with none, every list fails closed. `now` is the caller's clock as
    /// `YYYY-MM-DDTHH:MM:SSZ`.
    ///
    /// # Errors
    /// [`RevocationError::Clock`] for a malformed `now`.
    pub fn new(
        dir: impl Into<PathBuf>,
        roots: Vec<PublicKey>,
        source: Reference,
        now: &str,
    ) -> Result<Self, RevocationError> {
        let now_at = utc_seconds(now).ok_or(RevocationError::Clock)?;
        Ok(Self {
            dir: dir.into(),
            roots,
            source,
            now: now.to_owned(),
            now_at,
            compiled_root: false,
            #[cfg(feature = "test-support")]
            touched: None,
        })
    }

    /// Test seam: count each use of this source, taken before the cache or the network is
    /// touched. A test proves that a path never consults the revocation source by asserting
    /// zero.
    #[doc(hidden)]
    #[must_use]
    #[cfg(feature = "test-support")]
    pub fn with_access_counter_for_tests(mut self, counter: Arc<AtomicUsize>) -> Self {
        self.touched = Some(counter);
        self
    }

    #[cfg(feature = "test-support")]
    fn touch(&self) {
        if let Some(counter) = &self.touched {
            counter.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// The shipped configuration: the compiled first-party release key is the
    /// only root. Tests and tools that need another root use [`Revocations::new`].
    ///
    /// # Errors
    /// [`RevocationError::RootKey`] when the compiled key does not parse, so no
    /// list can verify, and [`RevocationError::Clock`] for a malformed `now`.
    pub fn with_compiled_root(
        dir: impl Into<PathBuf>,
        source: Reference,
        now: &str,
    ) -> Result<Self, RevocationError> {
        Self::with_root_text(RELEASE_KEY_FILE, dir, source, now)
    }

    /// Test seam: a source whose one root is `root`, taken as the compiled release root, so
    /// [`Revocations::verified_cached`] confirms a list that a test root signed.
    ///
    /// # Errors
    /// [`RevocationError::Clock`] for a malformed `now`.
    #[doc(hidden)]
    #[cfg(feature = "test-support")]
    pub fn with_root_for_tests(
        dir: impl Into<PathBuf>,
        root: PublicKey,
        source: Reference,
        now: &str,
    ) -> Result<Self, RevocationError> {
        let mut revocations = Self::new(dir, vec![root], source, now)?;
        revocations.compiled_root = true;
        Ok(revocations)
    }

    fn with_root_text(
        key_file: &str,
        dir: impl Into<PathBuf>,
        source: Reference,
        now: &str,
    ) -> Result<Self, RevocationError> {
        let root =
            release_key_from(key_file).map_err(|e| RevocationError::RootKey(e.to_string()))?;
        let mut revocations = Self::new(dir, vec![root], source, now)?;
        revocations.compiled_root = true;
        Ok(revocations)
    }

    /// The root keys that verify a list.
    #[must_use]
    pub fn roots(&self) -> &[PublicKey] {
        &self.roots
    }

    /// The cache file.
    #[must_use]
    pub fn cache_file(&self) -> PathBuf {
        self.dir.join(CACHE_FILE)
    }

    /// Take the exclusive cache lock, waiting for another holder. A refresh
    /// takes it itself; this is public for callers that need the cache to
    /// stay put across several steps.
    ///
    /// # Errors
    /// [`RevocationError::Io`] when the lock file cannot be created or locked.
    pub fn lock(&self) -> Result<CacheLock, RevocationError> {
        #[cfg(feature = "test-support")]
        self.touch();
        create_private_dir(&self.dir).map_err(io_err(RevokePhrase::CreateDir.as_static()))?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join(LOCK_FILE))
            .map_err(io_err(RevokePhrase::OpenLock.as_static()))?;
        file.lock()
            .map_err(io_err(RevokePhrase::LockCache.as_static()))?;
        Ok(CacheLock { _file: file })
    }

    /// The cached list, for offline runs and every spawn. Never uses the network.
    ///
    /// # Errors
    /// [`RevocationError::CacheInvalid`] when the cache exists but does not
    /// hold a list a root key signed.
    pub fn cached(&self) -> Result<Current, RevocationError> {
        #[cfg(feature = "test-support")]
        self.touch();
        let cache = self.read_cache()?;
        Ok(self.current(cache))
    }

    /// [`Revocations::cached`] from the cache file that the caller already opened and checked,
    /// so the bytes come from that descriptor and the path is never opened again. Never uses
    /// the network.
    ///
    /// # Errors
    /// [`RevocationError::CacheInvalid`] when the file cannot be read or does not hold a list
    /// a root key signed.
    pub fn cached_from(&self, file: File) -> Result<Current, RevocationError> {
        #[cfg(feature = "test-support")]
        self.touch();
        let cache = self.read_cache_from(file)?;
        Ok(self.current(Some(cache)))
    }

    fn current(&self, cache: Option<(RevocationList, String)>) -> Current {
        let Some((list, fetched_at)) = cache else {
            return Current {
                list: RevocationList::default(),
                fetched_at: None,
                notices: vec![RevocationNotice::Missing],
            };
        };
        let notices = if list.expired_at(self.now_at) {
            vec![RevocationNotice::Stale {
                issued: list.issued().unwrap_or_default().to_owned(),
                expires: list.expires().unwrap_or_default().to_owned(),
            }]
        } else {
            vec![]
        };
        Current {
            list,
            fetched_at: Some(fetched_at),
            notices,
        }
    }

    /// The cached list as a [`VerifiedRevocations`]: `Some` only when this source has the
    /// compiled release root and its cache holds a list that root signed. A cache miss, a
    /// damaged cache and a source built with other roots give `None`. Never uses the network.
    #[must_use]
    pub fn verified_cached(&self) -> Option<VerifiedRevocations> {
        if !self.compiled_root {
            return None;
        }
        #[cfg(feature = "test-support")]
        self.touch();
        match self.read_cache() {
            Ok(Some((list, _))) => Some(VerifiedRevocations { list }),
            _ => None,
        }
    }

    /// Fetch, verify and cache the list. A damaged cache is replaced.
    ///
    /// # Errors
    /// [`RevocationError::Fetch`] when the registry fails or withholds the
    /// list, [`RevocationError::Expired`] for a list past its signed
    /// `expires`, the verification errors of [`RevocationList::verify`],
    /// [`RevocationError::Rollback`] for a list older than the cache,
    /// [`RevocationError::Equivocation`] for a different list with the
    /// cache's `issued` time, and
    /// [`RevocationError::FloorDamaged`] when neither the cache nor the floor
    /// can bound the rollback, [`RevocationError::FloorNotRegular`] for a
    /// floor that is not a regular file, and cache write failures. The cache
    /// is unchanged on any error, except that a directory-sync error can
    /// follow a successful rename: the new list is then in place but the call
    /// reports the error, and a retry succeeds once the I/O failure clears.
    /// The floor may already name the new list (see the module docs).
    pub fn refresh(&self, client: &Client) -> Result<Current, RevocationError> {
        #[cfg(feature = "test-support")]
        self.touch();
        let (statement, minisig) = self.fetch(client)?;
        let list = RevocationList::verify(&statement, &minisig, &self.roots)?;
        if list.expired_at(self.now_at) {
            return Err(RevocationError::Expired {
                expires: list.expires().unwrap_or_default().to_owned(),
            });
        }
        let statement = String::from_utf8(statement)
            .map_err(|_| RevocationError::Invalid(RevokePhrase::NotUtf8.as_static().into()))?;

        // Re-read, compare and replace as one step under the lock.
        let _lock = self.lock()?;
        let cache = self.read_cache();
        let floor = self.read_floor();
        // A damaged cache keeps its floor in the sidecar; with no readable
        // floor either, nothing bounds the rollback, so refuse.
        let no_floor = !matches!(floor, FloorState::Valid(_));
        let unbounded = match &cache {
            Err(_) => no_floor,
            Ok(None) => !matches!(floor, FloorState::Absent | FloorState::Valid(_)),
            Ok(Some(_)) => false,
        };
        if unbounded {
            return Err(RevocationError::FloorDamaged);
        }
        // The cache is readable, so a damaged floor would be rebuilt. A floor
        // that is not a regular file cannot be: the write refuses it.
        if matches!(floor, FloorState::NotRegular) {
            return Err(RevocationError::FloorNotRegular);
        }
        let new_hash = Digest::of(statement.as_bytes()).hex().to_owned();
        if let FloorState::Valid(f) = &floor
            && let Some(new) = list.issued()
        {
            let (old_at, new_at) = (utc_seconds(&f.issued), utc_seconds(new));
            if new_at < old_at {
                return Err(RevocationError::Rollback {
                    cached: f.issued.clone(),
                    fetched: new.to_owned(),
                });
            }
            if new_at == old_at && f.sha256 != new_hash {
                return Err(RevocationError::Equivocation {
                    issued: new.to_owned(),
                });
            }
        }
        if let Ok(Some((cached, _))) = cache
            && let (Some(old), Some(new)) = (cached.issued(), list.issued())
        {
            let (old_at, new_at) = (utc_seconds(old), utc_seconds(new));
            if new_at < old_at {
                return Err(RevocationError::Rollback {
                    cached: old.to_owned(),
                    fetched: new.to_owned(),
                });
            }
            // One canonical encoding per list, so equal fields mean equal bytes.
            if new_at == old_at && cached != list {
                return Err(RevocationError::Equivocation {
                    issued: new.to_owned(),
                });
            }
        }
        if let Some(issued) = list.issued() {
            self.write_atomic(
                FLOOR_FILE,
                &FloorDoc {
                    schema_version: 1,
                    issued: issued.to_owned(),
                    sha256: new_hash,
                },
            )?;
        }
        self.write_cache(&CacheDoc {
            schema_version: 1,
            fetched_at: self.now.clone(),
            statement,
            minisig,
        })?;
        Ok(Current {
            list,
            fetched_at: Some(self.now.clone()),
            notices: vec![],
        })
    }

    fn fetch(&self, client: &Client) -> Result<(Vec<u8>, String), RevocationError> {
        let layout = |why: &str| RevocationError::Layout(why.to_owned());
        let manifest = client.fetch_manifest(&self.source)?.manifest()?;
        if manifest.artifact_type.as_deref() != Some(ARTIFACT_TYPE_REVOCATIONS) {
            return Err(layout(RevokePhrase::ArtifactType.as_static()));
        }
        let [a, b] = manifest.layers.as_slice() else {
            return Err(layout(RevokePhrase::LayerCount.as_static()));
        };
        let (list, sig) = match (a.media_type.as_str(), b.media_type.as_str()) {
            (MEDIA_REVOCATIONS, MEDIA_MINISIG) => (a, b),
            (MEDIA_MINISIG, MEDIA_REVOCATIONS) => (b, a),
            _ => return Err(layout(RevokePhrase::LayerTypes.as_static())),
        };
        if list.size > MAX_LIST_BYTES as u64 {
            return Err(RevocationError::TooLarge);
        }
        let statement = client.fetch_blob_bytes(&self.source, list, MAX_LIST_BYTES as u64)?;
        let sig = client.fetch_blob_bytes(&self.source, sig, MAX_MINISIG_BYTES as u64)?;
        let sig = String::from_utf8(sig).map_err(|_| RevocationError::BadSignature)?;
        Ok((statement, sig))
    }

    fn read_cache(&self) -> Result<Option<(RevocationList, String)>, RevocationError> {
        // A dangling link is not a machine that never fetched a list.
        let file = match crate::extract::open_state_file(&self.cache_file()) {
            Ok(Some(f)) => f,
            Ok(None) => return Ok(None),
            Err(e) => return Err(self.cache_invalid(e.to_string())),
        };
        self.read_cache_from(file).map(Some)
    }

    fn cache_invalid(&self, why: String) -> RevocationError {
        RevocationError::CacheInvalid {
            path: self.cache_file().as_path().into(),
            why,
        }
    }

    /// The list in the cache file `file`, which the caller opened. The path is not opened.
    fn read_cache_from(&self, file: File) -> Result<(RevocationList, String), RevocationError> {
        let invalid = |why: String| self.cache_invalid(why);
        let mut raw = Vec::new();
        file.take(MAX_CACHE_BYTES + 1)
            .read_to_end(&mut raw)
            .map_err(|e| invalid(e.to_string()))?;
        if raw.len() as u64 > MAX_CACHE_BYTES {
            return Err(invalid(RevokePhrase::CacheTooLarge.as_static().into()));
        }
        let doc: CacheDoc = serde_json::from_slice(&raw)
            .map_err(|_| invalid(RevokePhrase::CacheSchema.as_static().into()))?;
        if doc.schema_version != 1 || utc_seconds(&doc.fetched_at).is_none() {
            return Err(invalid(RevokePhrase::CacheSchema.as_static().into()));
        }
        let list = RevocationList::verify(doc.statement.as_bytes(), &doc.minisig, &self.roots)
            .map_err(|e| invalid(raw_reason(e)))?;
        Ok((list, doc.fetched_at))
    }

    fn floor_file(&self) -> PathBuf {
        self.dir.join(FLOOR_FILE)
    }

    /// The floor sidecar. Each way a floor can be unusable is logged by a
    /// fixed reason that names no path. A floor that is well formed but
    /// disagrees with the cache is not repaired here: the refresh refuses it
    /// as equivocation or rollback by comparing it.
    fn read_floor(&self) -> FloorState {
        let raw = match read_capped_regular(&self.floor_file(), MAX_FLOOR_BYTES, ReadOptions::new())
        {
            Ok(raw) => raw,
            Err(e) => {
                return match e.input_kind() {
                    Some(InputKind::NotFound) => FloorState::Absent,
                    Some(InputKind::NotRegular | InputKind::Symlink) => {
                        tracing::debug!(error = %e, reason = "not a regular file", "revocation floor rejected");
                        FloorState::NotRegular
                    }
                    Some(InputKind::TooLarge) => {
                        tracing::debug!(error = %e, reason = "larger than its cap", "revocation floor rejected");
                        FloorState::Damaged
                    }
                    _ => {
                        tracing::debug!(error = %e, reason = "not read", "revocation floor rejected");
                        FloorState::Damaged
                    }
                };
            }
        };
        let Ok(doc) = serde_json::from_slice::<FloorDoc>(&raw) else {
            tracing::debug!(reason = "malformed", "revocation floor rejected");
            return FloorState::Damaged;
        };
        if doc.schema_version != 1 || utc_seconds(&doc.issued).is_none() {
            tracing::debug!(reason = "malformed", "revocation floor rejected");
            return FloorState::Damaged;
        }
        if TreeHash::from_hex(&doc.sha256).is_none() {
            tracing::debug!(reason = "bad hash", "revocation floor rejected");
            return FloorState::Damaged;
        }
        FloorState::Valid(doc)
    }

    fn write_cache(&self, doc: &CacheDoc) -> Result<(), RevocationError> {
        self.write_atomic(CACHE_FILE, doc)
    }

    fn write_atomic<T: Serialize>(&self, name: &str, doc: &T) -> Result<(), RevocationError> {
        create_private_dir(&self.dir).map_err(io_err(RevokePhrase::CreateDir.as_static()))?;
        let bytes = serde_json::to_vec(doc).map_err(|e| RevocationError::Io {
            what: RevokePhrase::EncodeCache.as_static().into(),
            source: io::Error::other(e),
        })?;
        let dir = Dir::open_ambient_dir(&self.dir, ambient_authority())
            .map_err(io_err(RevokePhrase::CreateDir.as_static()))?;
        // File and directory are synced, so a crash cannot undo the rename
        // after the refresh reported success. The error text carries no path.
        write_atomic(
            &dir,
            Path::new(name),
            &bytes,
            WriteOptions::new().forced_mode(0o600),
        )
        .map_err(|e| RevocationError::Io {
            what: RevokePhrase::ReplaceCache.as_static().into(),
            source: io::Error::other(e),
        })?;
        Ok(())
    }
}

#[cfg(unix)]
pub(crate) fn create_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
pub(crate) fn create_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_malformed_compiled_root_builds_no_revocations() {
        let source = Reference::parse("127.0.0.1:9/slopvac/revocations:latest").unwrap();
        for text in [
            "",
            "untrusted comment: x\n",
            "untrusted comment: x\nnot-a-key\n",
        ] {
            let r =
                Revocations::with_root_text(text, "unused", source.clone(), "2026-11-01T00:00:00Z");
            assert!(matches!(r, Err(RevocationError::RootKey(_))), "{text:?}");
        }
    }
}

#[cfg(test)]
mod refusal_code_tests {
    use super::*;

    #[test]
    fn a_helper_refusal_during_the_list_fetch_keeps_its_code() {
        let refusal = OciError::HelperUntrusted {
            program: "docker-credential-x".into(),
            dir: "tools".into(),
        };
        assert_eq!(
            RevocationError::Fetch(refusal).code(),
            "credential-helper-untrusted"
        );
    }

    #[test]
    fn another_fetch_failure_stays_revocation_list_unavailable() {
        let err = RevocationError::Fetch(OciError::NotFound("list".into()));
        assert_eq!(err.code(), "revocation-list-unavailable");
    }
}
