use std::path::PathBuf;

use thiserror::Error;

use crate::error::PluginError;
use crate::extract::ExtractError;
use crate::lock::{LockDiff, PluginId};
use crate::messages::sync as messages;
use crate::oci::OciError;
use crate::pyenv::PyEnvError;
use crate::revoke::RevocationError;
use crate::sign::SignError;

/// Why the extracted manifest of a plugin gives no kind to check against the lock, for a
/// manifest that is UTF-8 or absent. None of these carries the manifest's text: the TOML error is
/// dropped, because it can quote the manifest. A manifest that is not UTF-8 is
/// [`SyncError::ManifestNotUtf8`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NoKind {
    /// The tree has no manifest at its root.
    Missing,
    /// The manifest is not TOML, or its `kind` is not a string.
    NotToml,
    /// The manifest names no `kind`.
    NotNamed,
    /// The manifest is over [`crate::MAX_PLUGIN_MANIFEST_BYTES`], the cap of the loader's reader.
    TooLarge,
}

/// Why a field of a plugin manifest cannot go in the lock. None of these carries the manifest's
/// text, and each renders as a fixed phrase of the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FieldFault {
    /// `slopvac_api` is missing, is not an integer or is outside the range a lock entry allows.
    ApiRange,
    /// `requires` has more ids than a lock entry allows.
    TooMany,
    /// `requires` is not an array of tables, or an entry has no id that is a plugin id.
    IdInvalid,
}

/// Why a cached file of a plugin could not be read. The cache holds the file, so none of these is
/// a missing file; a missing file is absence, and sync fetches it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CacheCause {
    /// The operating system refused the open or the read. Only the kind and the raw OS code are
    /// kept: the error itself can carry a path.
    Io {
        /// The kind of the failure.
        kind: std::io::ErrorKind,
        /// The raw OS error code, when the failure has one.
        os_code: Option<i32>,
    },
    /// The path is a link, a directory or another file that is not a regular file.
    NotRegular,
    /// The file is larger than a cache file may be.
    TooLarge {
        /// The limit in bytes.
        cap: u64,
    },
}

impl std::fmt::Display for CacheCause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&messages::cache_cause(self))
    }
}

/// A scrubbed cause: the kind and the OS code, never a path.
impl std::error::Error for CacheCause {}

impl SyncError {
    /// A [`SyncError::Source`] with no I/O cause.
    pub(crate) fn source_text(id: PluginId, why: String) -> Self {
        Self::Source {
            id,
            why,
            cause: None,
        }
    }

    /// A [`SyncError::Source`] that keeps `cause` as its typed source, scrubbed to its kind and
    /// raw OS code by `scrub_io`, as the trust and Python environment stores do: the error can carry a path,
    /// and the path may leave the root.
    pub(crate) fn source_io(id: PluginId, why: String, cause: &std::io::Error) -> Self {
        Self::Source {
            id,
            why,
            cause: Some(crate::error::scrub_io(cause)),
        }
    }
}

impl CacheCause {
    /// The cause of a failed open or read, scrubbed of whatever path the error carries.
    #[must_use]
    pub fn io(e: &std::io::Error) -> Self {
        Self::Io {
            kind: e.kind(),
            os_code: e.raw_os_error(),
        }
    }
}

/// Why a sync, status or check failed. Every variant makes the command exit 2
/// (policies.md, section 3.5): the run could not establish that the installed
/// plugins are the locked plugins.
#[derive(Debug, Error)]
pub enum SyncError {
    /// Offline mode and the cache lacks content the lock needs.
    #[error("{}", messages::offline_missing(id, digest, what))]
    OfflinePluginMissing {
        /// Plugin id.
        id: PluginId,
        /// The digest the lock pins.
        digest: String,
        /// What is missing.
        what: String,
    },
    /// The lock entry cannot be resolved as written.
    #[error("{}", messages::source_failed(id, why))]
    Source {
        /// Plugin id.
        id: PluginId,
        /// What is wrong.
        why: String,
        /// The I/O failure behind `why`, when there is one, scrubbed to its kind and raw OS code
        /// because the original can name a path outside the project root. The rendered text
        /// does not change.
        #[source]
        cause: Option<std::io::Error>,
    },
    /// A path source goes through a symbolic link, so it may lead out of the project. The
    /// path is the source as the lock writes it, relative to the project root.
    #[error("{}", messages::source_failed(id, &messages::path_link(rel)))]
    PathLink {
        /// Plugin id.
        id: PluginId,
        /// The path source, relative to the project root.
        rel: String,
    },
    /// Fetching or exporting a pinned git commit failed, or the commit holds
    /// something a plugin may not (a link or a submodule).
    #[error("{}", messages::git_source(id, why))]
    Git {
        /// Plugin id.
        id: PluginId,
        /// What went wrong.
        why: String,
    },
    /// A git source needs the plugin launcher and the running program did not
    /// install it ([`PluginError::LauncherNotInstalled`], code
    /// `launcher-not-installed`). No git process ran and nothing was installed.
    #[error("{}", messages::plugin_cause(id, source))]
    Launcher {
        /// Plugin id.
        id: PluginId,
        /// The cause.
        #[source]
        source: PluginError,
    },
    /// A git source passed a limit: the download size, the number of files or
    /// the expanded size.
    #[error("{}", messages::git_source_limit(id, why))]
    GitLimit {
        /// Plugin id.
        id: PluginId,
        /// Which limit.
        why: String,
    },
    /// The registry or the network failed.
    #[error("{}", messages::fetch_cause(id, source))]
    Fetch {
        /// Plugin id.
        id: PluginId,
        /// The cause.
        #[source]
        source: OciError,
    },
    /// The signature check failed for the artifact.
    #[error("{}", messages::sign_failed(id, source))]
    Sign {
        /// Plugin id.
        id: PluginId,
        /// The cause.
        #[source]
        source: SignError,
    },
    /// An OCI entry has no `[plugins.signature]` table. Data plugins must be signed.
    #[error("{}", messages::unsigned(id))]
    Unsigned {
        /// Plugin id.
        id: PluginId,
    },
    /// The signed statement is valid but is not the one the lock records.
    #[error("{}", messages::sign_differs(id, why))]
    SignatureDiffersFromLock {
        /// Plugin id.
        id: PluginId,
        /// What differs.
        why: String,
    },
    /// Fetched or read content does not hash to the locked digest.
    #[error("{}", messages::digest_mismatch(id, expected, actual, relock.as_deref()))]
    DigestMismatch {
        /// Plugin id.
        id: PluginId,
        /// Locked digest.
        expected: String,
        /// Computed digest.
        actual: String,
        /// The path source of a plugin in the project's own directory, whose owner can lock the
        /// changed content again. The message then names the command that does it. `None` for
        /// content that came from a registry, an archive or a commit, which only a changed source
        /// explains.
        relock: Option<String>,
    },
    /// The manifest does not have the shape of a plugin artifact.
    #[error("{}", messages::layout(id, why))]
    Layout {
        /// Plugin id.
        id: PluginId,
        /// What is wrong.
        why: String,
    },
    /// An installed tree changed and sync is offline, so it cannot be fetched
    /// again. The tree was removed.
    #[error("{}", messages::cache_tampered(id, path))]
    CacheTampered {
        /// Plugin id.
        id: PluginId,
        /// The tree.
        path: PathBuf,
    },
    /// A cached file of a plugin exists but cannot be read. The code is
    /// `plugin-store-unreadable`, as for a load that cannot read the cached files.
    #[error("{}", messages::cache_unreadable(id, path, cause))]
    CacheUnreadable {
        /// Plugin id.
        id: PluginId,
        /// The file, already redacted: `<external>/<file name>`, never an absolute path.
        path: PathBuf,
        /// Why it cannot be read.
        #[source]
        cause: CacheCause,
    },
    /// The manifest of a plugin differs from what it is checked against in `field`: at sync, the
    /// lock entry (the kind, `slopvac_api` or `requires`); at update, the version and the
    /// artifact type that update verified (the id, the version or the kind). The code is
    /// `plugin-manifest-mismatch`, as for a load whose manifest differs from the lock.
    #[error("{}", messages::manifest_mismatch(id, field))]
    ManifestMismatch {
        /// Plugin id.
        id: PluginId,
        /// The field that differs.
        field: &'static str,
    },
    /// A field of the manifest of a new version cannot go in the lock. The code is `sync-failed`.
    #[error("{}", messages::manifest_field(id, field, *fault))]
    ManifestField {
        /// Plugin id.
        id: PluginId,
        /// The field: `slopvac_api` or `requires`.
        field: &'static str,
        /// What is wrong with it.
        fault: FieldFault,
    },
    /// A new version of a plugin targets an extension API that this slopvac does not implement,
    /// so update keeps the old entry. The code is `plugin-api-unsupported`, as for a load of
    /// such a plugin.
    #[error("{}", messages::api_unsupported(id, version, *api, *locked))]
    ApiUnsupported {
        /// Plugin id.
        id: PluginId,
        /// The new version.
        version: crate::lock::Version,
        /// The extension API that the new version targets.
        api: u64,
        /// The extension API of the lock entry, which stays, or `None` when `plugins add` found
        /// no entry to keep.
        locked: Option<u64>,
    },
    /// The manifest of a version that `plugins publish` was asked to push declares a
    /// `slopvac_api` past the cap that no host implements, so nothing is pushed. The code is
    /// `plugin-api-unsupported`, as for `plugins add` and `plugins update`.
    #[error("{}", messages::api_unsupported_publish(id, version, *api))]
    ApiUnsupportedPublish {
        /// Plugin id.
        id: PluginId,
        /// The version to publish.
        version: crate::lock::Version,
        /// The extension API that the manifest declares.
        api: u64,
    },
    /// The extracted manifest is missing, is not TOML or names no kind, so it cannot match the
    /// lock. The code is `plugin-manifest-mismatch`, as for a manifest of another kind. It shares
    /// its text with [`Self::ManifestNotUtf8`]; the two are split so that a source, when there is
    /// one, sits in one field. This variant has none: the TOML error can quote the manifest.
    #[error("{}", match reason {
        NoKind::TooLarge => messages::manifest_too_large(id, crate::MAX_PLUGIN_MANIFEST_BYTES),
        _ => messages::manifest_no_kind(id),
    })]
    ManifestNoKind {
        /// Plugin id.
        id: PluginId,
        /// Why the manifest gives no kind.
        reason: NoKind,
    },
    /// The extracted manifest is not UTF-8, so it names no kind and cannot match the lock. The
    /// code is `plugin-manifest-mismatch`. It shares its text with [`Self::ManifestNoKind`]; the
    /// two are split so that the `Utf8Error`, which holds offsets only, is the one source field.
    #[error("{}", messages::manifest_no_kind(id))]
    ManifestNotUtf8 {
        /// Plugin id.
        id: PluginId,
        /// Where the bytes stop being UTF-8.
        #[source]
        source: std::str::Utf8Error,
    },
    /// Safe extraction refused the archive, or a file operation failed.
    #[error("{}", messages::plugin_cause(id, source))]
    Extract {
        /// Plugin id.
        id: PluginId,
        /// The cause.
        #[source]
        source: ExtractError,
    },
    /// The managed Python environment of a plugin plugin could not be built.
    #[error("{}", messages::plugin_env(id, source))]
    PythonEnv {
        /// Plugin id.
        id: PluginId,
        /// The cause.
        #[source]
        source: PyEnvError,
    },
    /// The data directory could not be prepared or written.
    #[error("{}", messages::data_dir(.0))]
    Store(String),
    /// The plugin store under the data directory could not be prepared: one of its directories
    /// is a link, is not a directory or belongs to another user, or could not be created or
    /// opened. The text names the directory, as [`Self::Store`] does; the command line shows
    /// the path-free form that `kind` gives.
    #[error("{}", messages::data_dir(.detail))]
    StoreUnprepared {
        /// What went wrong, with the directory.
        detail: String,
        /// The kind of the failed operation, or `None` for a directory that is a link, is not a
        /// directory or belongs to another user.
        kind: Option<std::io::ErrorKind>,
    },
    /// The store root was replaced after sync took its lock. The path is redacted when the
    /// error is made, so no text of the error holds an absolute path.
    #[error("{}", messages::store_moved(path))]
    StoreMoved {
        /// The store root, as shown to the user.
        path: PathBuf,
    },
    /// The staging name of a verified download names another file when the download is
    /// committed, so the file it names is not the one that was hashed.
    #[error("{}", messages::download_replaced())]
    DownloadReplaced,
    /// The revocation list names the plugin's artifact or its signing key
    /// (threat model K5).
    #[error("{}", messages::revoked(id, what))]
    Revoked {
        /// Plugin id.
        id: PluginId,
        /// What is revoked.
        what: String,
    },
    /// The revocation list could not be fetched, verified or read from the cache.
    #[error(transparent)]
    Revocation(#[from] RevocationError),
    /// The resolved plugins differ from the lock.
    #[error("{}", messages::lock_mismatch(.0))]
    LockMismatch(Box<LockDiff>),
}

impl SyncError {
    /// The exit code. Slopvac uses no other failing code for an incomplete run.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        2
    }

    /// The stable error code of the contract (policies.md, section 1.3), where
    /// one exists.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::OfflinePluginMissing { .. } => "offline-plugin-missing",
            Self::LockMismatch(_) => "lock-mismatch",
            Self::CacheTampered { .. } => "cache-tampered",
            Self::CacheUnreadable { .. } => "plugin-store-unreadable",
            Self::ManifestMismatch { .. }
            | Self::ManifestNoKind { .. }
            | Self::ManifestNotUtf8 { .. } => "plugin-manifest-mismatch",
            Self::ApiUnsupported { .. } | Self::ApiUnsupportedPublish { .. } => {
                "plugin-api-unsupported"
            }
            Self::DigestMismatch { .. } => "digest-mismatch",
            // A credential helper refused while fetching a signature blob is a
            // login problem, not a bad signature.
            Self::Sign {
                source: SignError::Fetch(e),
                ..
            } if e.code().is_some() => e.code().unwrap_or("signature-invalid"),
            Self::Unsigned { .. } => "sync-unsigned",
            Self::Sign { .. } | Self::SignatureDiffersFromLock { .. } => "signature-invalid",
            Self::Revoked { .. } => "plugin-revoked",
            Self::Revocation(e) => e.code(),
            Self::Fetch { source, .. } => source.code().unwrap_or("sync-fetch"),
            Self::Launcher { .. } => "launcher-not-installed",
            Self::PythonEnv {
                source: PyEnvError::UvNotFound,
                ..
            } => "plugins-pyenv-uv-not-found",
            Self::PythonEnv {
                source: PyEnvError::PythonDirUntrusted(_),
                ..
            } => "plugins-pyenv-python-dir-untrusted",
            _ => "sync-failed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal() -> OciError {
        OciError::HelperUntrusted {
            program: "docker-credential-x".into(),
            dir: "tools".into(),
        }
    }

    fn sign_fetch(e: OciError) -> SyncError {
        SyncError::Sign {
            id: "demo".parse().unwrap(),
            source: SignError::Fetch(e),
        }
    }

    #[test]
    fn a_helper_refusal_while_fetching_a_signature_keeps_its_code() {
        assert_eq!(sign_fetch(refusal()).code(), "credential-helper-untrusted");
    }

    #[test]
    fn another_failure_while_fetching_a_signature_is_still_a_signature_failure() {
        let err = sign_fetch(OciError::NotFound("sig".into()));
        assert_eq!(err.code(), "signature-invalid");
    }

    #[test]
    fn a_helper_refusal_while_fetching_a_plugin_keeps_its_code() {
        let err = SyncError::Fetch {
            id: "demo".parse().unwrap(),
            source: refusal(),
        };
        assert_eq!(err.code(), "credential-helper-untrusted");
    }
}
