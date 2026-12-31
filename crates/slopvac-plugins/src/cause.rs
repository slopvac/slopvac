//! Failures of library operations as the text and code that `slopvac plugins` reports.
//!
//! Each function keeps the sentence of the variants whose fields are typed and path free, shows
//! a typed path under the project root (`<external>/<file name>` outside it), and renders any
//! other variant as the withheld text: its free text can name a local path, and the code still
//! tells the user which failure it was.

use std::path::Path;

use slopvac_fs::display_under_root;
use slopvac_messages::{Catalog, Entry, render};

use crate::index::PublisherKey;
use crate::lock::LockDiff;
use crate::messages::cli::{Reported, RunError};
use crate::messages::host::HostMessage;
use crate::messages::sync::{
    cache_tampered, cache_unreadable, candidate_manifest_mismatch, config_drift, sign_failed,
    store_moved, update_busy,
};
use crate::messages::trust::{
    RevokePhrase, TrustPhrase, key_not_pinned_first_use, program_refused, store_damaged,
    trust_env_invalid,
};
use crate::pyenv::PyEnvError;
use crate::revoke::RevocationError;
use crate::sign::{KeyPolicy, SignError, is_key_id, is_reserved_namespace};
use crate::sync::SyncError;
use crate::trust::{TrustError, is_fixed_store_reason};
use crate::update::UpdateError;

/// The CI refusal when the configured plugin ids and the lock disagree. It keeps the
/// `lock-mismatch` code and says that the config was compared, not the resolver output.
pub(crate) fn config_lock_drift(drift: LockDiff) -> Reported {
    let text = config_drift(&drift);
    Reported::new(SyncError::LockMismatch(Box::new(drift)).code(), text)
}

/// The one sentence that stands in for withheld detail. It is private, so the only way to render
/// it is [`withheld`], which always puts the code of the failure beside it.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
enum WithheldText {
    /// Stands in for failure text that can name a local path.
    #[code("plugins-detail-withheld")]
    #[text("{code}: details are withheld because they can name paths outside the project")]
    Withheld { code: String },
    /// Stands in for failure text that the plugin supplied.
    #[code("plugins-plugin-text-withheld")]
    #[text("{code}: the plugin's own text is withheld, because it can quote the document")]
    PluginText { code: String },
}

/// The kind of a failed child tool, from a closed list. It is the only part of the tool's own
/// output that reaches the user: the output is never forwarded, because it can name paths
/// outside the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolFailure {
    /// The requested interpreter is not installed and could not be found.
    PythonNotFound,
    /// A download or connection failed.
    Network,
    /// The locked or requested packages could not be resolved.
    Resolution,
    /// The operating system refused access.
    Permission,
    /// Anything the allowlist does not recognise.
    Other,
}

impl ToolFailure {
    /// The kind of the failure that `output` (the end of a child tool's error output) reports.
    /// Each kind has a list of known uv wordings, matched without case at the start of a
    /// diagnostic (see [`diagnostic`]), so a path or name the diagnostic quotes never decides the
    /// kind. A wording that is not on a list gives [`ToolFailure::Other`], and the output is
    /// never shown.
    pub(crate) fn classify(output: &str) -> Self {
        const PERMISSION: &[&str] = &[
            "permission denied",
            "operation not permitted",
            "access is denied",
        ];
        const PYTHON_NOT_FOUND: &[&str] = &[
            "no interpreter found",
            "no download found for request",
            "no matching python",
            "no python installations found",
        ];
        const NETWORK: &[&str] = &[
            "failed to download",
            "failed to fetch",
            "dns error",
            "connection refused",
            "connection reset",
            "tcp connect error",
            "operation timed out",
            "network is unreachable",
        ];
        const RESOLUTION: &[&str] = &[
            "no solution found",
            "failed to resolve",
            "no matching distribution",
            "hash mismatch",
        ];
        let text = output.to_ascii_lowercase();
        let diagnostics: Vec<&str> = text.lines().map(diagnostic).collect();
        let has = |words: &[&str]| {
            diagnostics
                .iter()
                .any(|d| words.iter().any(|w| d.starts_with(w)))
        };
        if has(PERMISSION) {
            Self::Permission
        } else if has(PYTHON_NOT_FOUND) {
            Self::PythonNotFound
        } else if has(NETWORK) {
            Self::Network
        } else if has(RESOLUTION) {
            Self::Resolution
        } else {
            Self::Other
        }
    }

    /// The sentence of a failed step: its name and exit status, which are fixed phrases, and
    /// this kind. The tool's output is not an input.
    fn render(self, code: &str, step: &str, status: &str) -> String {
        let (code, step, status) = (code.to_owned(), step.to_owned(), status.to_owned());
        render(&match self {
            Self::PythonNotFound => ToolFailedText::PythonNotFound { code, step, status },
            Self::Network => ToolFailedText::Network { code, step, status },
            Self::Resolution => ToolFailedText::Resolution { code, step, status },
            Self::Permission => ToolFailedText::Permission { code, step, status },
            Self::Other => ToolFailedText::Other { code, step, status },
        })
    }
}

/// The diagnostic that one lowercased stderr line carries, after its markers: leading space and
/// symbols such as `×` or `╰─▶`, the ASCII marker `x`, and an `error:` or `caused by:` label.
fn diagnostic(line: &str) -> &str {
    let line = line.trim_start_matches(|c: char| !c.is_alphanumeric());
    let line = line.strip_prefix("x ").unwrap_or(line);
    let line = line
        .strip_prefix("error:")
        .or_else(|| line.strip_prefix("caused by:"))
        .unwrap_or(line);
    line.trim_start()
}

/// A failed child tool: the step, its exit status and the kind, one message per kind.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
enum ToolFailedText {
    /// The interpreter the step asked for was not found.
    #[code("plugins-tool-failed-python-not-found")]
    #[text("{code}: {step} failed ({status}): python-not-found")]
    PythonNotFound {
        code: String,
        step: String,
        status: String,
    },
    /// A download or connection failed.
    #[code("plugins-tool-failed-network")]
    #[text("{code}: {step} failed ({status}): network")]
    Network {
        code: String,
        step: String,
        status: String,
    },
    /// The packages could not be resolved.
    #[code("plugins-tool-failed-resolution")]
    #[text("{code}: {step} failed ({status}): resolution")]
    Resolution {
        code: String,
        step: String,
        status: String,
    },
    /// Access was refused.
    #[code("plugins-tool-failed-permission")]
    #[text("{code}: {step} failed ({status}): permission")]
    Permission {
        code: String,
        step: String,
        status: String,
    },
    /// A kind that is not on the list.
    #[code("plugins-tool-failed-other")]
    #[text("{code}: {step} failed ({status}): other")]
    Other {
        code: String,
        step: String,
        status: String,
    },
}

/// The registered entries of the withheld sentences and the failed-tool kinds, for the group's
/// message registry.
pub(crate) fn entries() -> Vec<Entry> {
    [WithheldText::entries(), ToolFailedText::entries()].concat()
}

/// The sentence that stands in for withheld detail, with the code of the failure it replaces.
/// Every withheld text goes through here, so the code always shows beside it.
pub(crate) fn withheld(code: &str) -> String {
    render(&WithheldText::Withheld {
        code: code.to_owned(),
    })
}

/// The sentence that stands in for a failure text that the plugin supplied, with the code of
/// the failure beside it.
pub(crate) fn plugin_text_withheld(code: &str) -> String {
    render(&WithheldText::PluginText {
        code: code.to_owned(),
    })
}

/// The code that the spawn path reports for a trust failure that has none of its own, so that
/// `status` and `trust` report the same code the host reports at spawn.
fn spawn_code(e: &TrustError) -> Option<&'static str> {
    match e {
        TrustError::Program(_) | TrustError::Environment(_) => Some("plugin-usage"),
        TrustError::KeyMissing { .. } => Some("trust-key-missing"),
        TrustError::KeyMismatch => Some("trust-key-mismatch"),
        TrustError::KeyUnusable { .. } => Some("trust-key-unusable"),
        // `plugins trust` verifies the tree and the environment before it records anything, and
        // the spawn gate reports the same two failures as a hash mismatch.
        TrustError::Tree(_) | TrustError::PythonEnv(_) => Some(
            HostMessage::HashMismatch {
                plugin: String::new(),
            }
            .code(),
        ),
        _ => None,
    }
}

/// The code of a trust failure about the plugin's own inputs, which `trust` and `status` report
/// as they report a tree that cannot be loaded. Trust never spawns, so it never reports the
/// spawn failure that the gate reports for the same cause.
pub(crate) fn input_code(e: &TrustError) -> Option<&'static str> {
    match e {
        // The code of the registered message that `plugins trust` reports for the same failure.
        TrustError::TreeUnresolved(_) => Some(
            RunError::TrustInputs {
                id: String::new(),
                detail: String::new(),
            }
            .code(),
        ),
        _ => None,
    }
}

/// The code of a trust store failure that has none of its own: the group's store failure.
const STORE_FAILED: &str = "plugins-store-failed";

fn under(path: &Path, root: &Path) -> String {
    display_under_root(path, root)
}

/// A revocation failure.
pub(crate) fn revocation(e: &RevocationError) -> Reported {
    let text = match e {
        // The parser's text can quote the file and the path names the state directory, so a
        // fixed phrase names the cache by its file name and the recovery.
        RevocationError::CacheInvalid { .. } => {
            crate::messages::trust::revoke_floor(RevokePhrase::CacheDamaged)
        }
        // The recovery is a catalog phrase and names no path.
        RevocationError::FloorDamaged | RevocationError::FloorNotRegular => {
            format!("{}: {e}", e.code())
        }
        RevocationError::NoRootKey
        | RevocationError::TooLarge
        | RevocationError::BadSignature
        | RevocationError::Expired { .. }
        | RevocationError::Rollback { .. }
        | RevocationError::Equivocation { .. }
        | RevocationError::Clock => e.to_string(),
        _ => withheld(e.code()),
    };
    Reported::new(e.code(), text)
}

/// A refusal of the load-time revocation check: the list names the plugin, or the cached list
/// cannot be used. Neither names a path, so it needs no root.
pub(crate) fn load_revocation(e: &SyncError) -> Reported {
    match e {
        SyncError::Revocation(inner) => revocation(inner),
        SyncError::Revoked { .. } => Reported::new(e.code(), e.to_string()),
        _ => Reported::new(e.code(), withheld(e.code())),
    }
}

/// A sync or status failure.
pub(crate) fn sync(root: &Path, e: &SyncError) -> Reported {
    let text = match e {
        SyncError::Revocation(inner) => return revocation(inner),
        SyncError::Unsigned { .. }
        | SyncError::Sign { .. }
        | SyncError::SignatureDiffersFromLock { .. } => return signature(e),
        SyncError::CacheTampered { id, path } => cache_tampered(id, Path::new(&under(path, root))),
        SyncError::CacheUnreadable { id, path, cause } => {
            cache_unreadable(id, Path::new(&under(path, root)), cause)
        }
        SyncError::StoreMoved { path } => store_moved(Path::new(&under(path, root))),
        // A fixed phrase and the kind of the failure, never the directory.
        SyncError::StoreUnprepared { kind, .. } => {
            crate::messages::sync::store_unprepared(*kind)
        }
        SyncError::DownloadReplaced
        | SyncError::OfflinePluginMissing { .. }
        | SyncError::ManifestMismatch { .. }
        | SyncError::ManifestNoKind { .. }
        | SyncError::ManifestNotUtf8 { .. }
        // The id, the version and the API number that the publisher's own manifest declares.
        | SyncError::ApiUnsupportedPublish { .. }
        | SyncError::DigestMismatch { .. }
        | SyncError::Revoked { .. }
        | SyncError::LockMismatch(_)
        // The path is the source as the lock writes it, under the project root.
        | SyncError::PathLink { .. }
        // The manifest by its file name and a fixed reason of the closed `RuntimeError` list.
        | SyncError::PythonEnv {
            source: PyEnvError::Manifest { .. },
            ..
        }
        // Catalog sentences that name no path: the install hint, the interpreter directory
        // by its variable only, and the interpreter request, which `is_python_request`
        // limited to a version specifier before any build ran.
        | SyncError::PythonEnv {
            source:
                PyEnvError::UvNotFound
                | PyEnvError::PythonDirUntrusted(_)
                | PyEnvError::OfflinePythonMissing(_),
            ..
        } => e.to_string(),
        // A failed child tool: the step, the status and a kind, never the tool's output.
        SyncError::PythonEnv {
            source:
                PyEnvError::Step {
                    step,
                    status,
                    output,
                    starts_mid_line,
                },
            ..
        } => {
            // A fragment of a line can be the end of a quoted path, so it decides nothing.
            let lines = if *starts_mid_line {
                output.split_once('\n').map_or("", |(_, rest)| rest)
            } else {
                output
            };
            ToolFailure::classify(lines).render(e.code(), step, status)
        }
        _ => withheld(e.code()),
    };
    Reported::new(e.code(), text)
}

/// The detail a refused `plugins update` line shows after the code: the catalog text of [`sync`]
/// for a cause whose text names no path, not even one under the project root, and none for
/// every other cause, whose line shows the code alone, as `update` printed before it forwarded
/// text. The choice matches the typed cause, so a new variant shows its code alone until
/// someone adds it here. A manifest mismatch names the verified candidate, not the lock,
/// because update checks the candidate manifest against what it verified.
pub(crate) fn update_refusal_detail(root: &Path, e: &SyncError) -> Option<String> {
    let path_free = match e {
        SyncError::ManifestMismatch { id, field } => {
            return Some(candidate_manifest_mismatch(id, field));
        }
        SyncError::DownloadReplaced
        | SyncError::OfflinePluginMissing { .. }
        | SyncError::ManifestNoKind { .. }
        | SyncError::ManifestNotUtf8 { .. }
        | SyncError::DigestMismatch { .. }
        | SyncError::Revoked { .. }
        | SyncError::LockMismatch(_)
        | SyncError::Unsigned { .. } => true,
        SyncError::Sign {
            source: SignError::KeyReplaced { key_id, .. },
            ..
        } => is_key_id(key_id),
        SyncError::Revocation(inner) => matches!(
            inner,
            RevocationError::FloorDamaged
                | RevocationError::FloorNotRegular
                | RevocationError::NoRootKey
                | RevocationError::TooLarge
                | RevocationError::BadSignature
                | RevocationError::Expired { .. }
                | RevocationError::Rollback { .. }
                | RevocationError::Equivocation { .. }
                | RevocationError::Clock
        ),
        _ => false,
    };
    path_free.then(|| sync(root, e).to_string())
}

/// A refusal of the signature check. It names no path, so it needs no root. The text shows for
/// an entry the lock does not sign, and for a key that its pair no longer pins when the key id
/// is a well-formed key id, because each names the next step. The key id of a statement is not
/// verified, and any other signature text can quote the statement, so those are withheld.
pub(crate) fn signature(e: &SyncError) -> Reported {
    let text = match e {
        SyncError::Unsigned { .. } => e.to_string(),
        SyncError::Sign {
            source: SignError::KeyReplaced { key_id, .. },
            ..
        } if is_key_id(key_id) => e.to_string(),
        _ => withheld(e.code()),
    };
    Reported::new(e.code(), text)
}

/// A refusal of the signature check at load time, which `plugins trust` reports. As
/// [`signature`], and it also shows a key that its pair never pinned when the key id is
/// well formed and its namespace is one `plugins pin` accepts (valid and not reserved), because that key id comes from
/// the lock and the text names the next step. Sync
/// and add use [`sync_first_use`], whose text says that the key id is not verified, because
/// their key id comes from the statement.
pub(crate) fn load_signature(e: &SyncError) -> Reported {
    match e {
        SyncError::Sign {
            source: SignError::KeyNotPinned {
                key_id, namespace, ..
            },
            ..
        } if is_key_id(key_id)
            && crate::cli::valid_namespace(namespace)
            && !crate::sign::is_reserved_namespace(namespace) =>
        {
            Reported::new(e.code(), e.to_string())
        }
        _ => signature(e),
    }
}

/// A refusal of a `plugins sync` or `plugins add` install that verified against `policy`. As
/// [`sync`], and a first-use refusal also shows: a key that its pair never pinned, when
/// `policy` holds no key for the registry host and namespace, the key id is well formed and
/// the namespace is one `plugins pin` accepts (valid and not reserved). The namespace is the
/// entry's own. A pair that holds a key, pinned or first-party, keeps the refusal withheld,
/// because the statement names another key and `plugins pin` cannot fix that.
pub(crate) fn sync_first_use(root: &Path, e: &SyncError, policy: &KeyPolicy) -> Reported {
    add_refusal(root, e, policy, None)
}

/// The key id, namespace and registry host of a first-use refusal (see [`sync_first_use`]).
fn first_use<'e>(e: &'e SyncError, policy: &KeyPolicy) -> Option<(&'e str, &'e str, &'e str)> {
    match e {
        SyncError::Sign {
            source:
                SignError::KeyNotPinned {
                    key_id,
                    namespace,
                    registry,
                },
            ..
        } if is_key_id(key_id)
            && crate::cli::valid_namespace(namespace)
            && !is_reserved_namespace(namespace)
            && !policy.holds_keys_for(registry, namespace) =>
        {
            Some((key_id, namespace, registry))
        }
        _ => None,
    }
}

/// A refusal of the version that `plugins add` checks against `policy`. As [`sync_first_use`],
/// and a first-use refusal also shows the fingerprint that the index lists for the key
/// (`listed`, the publisher key of the one listing that add resolved its source from), when
/// that listing names the statement's key id. A listing of another key id says nothing about
/// the signer, so that refusal shows no fingerprint.
pub(crate) fn add_refusal(
    root: &Path,
    e: &SyncError,
    policy: &KeyPolicy,
    listed: Option<&PublisherKey>,
) -> Reported {
    if let (SyncError::Sign { id, .. }, Some((key_id, namespace, registry))) =
        (e, first_use(e, policy))
    {
        let fingerprint = listed
            .filter(|listed| listed.key_id == key_id)
            .map(|listed| listed.fingerprint.as_str());
        let cause = key_not_pinned_first_use(key_id, namespace, registry, fingerprint);
        return Reported::new(e.code(), sign_failed(id, &cause));
    }
    sync(root, e)
}

/// An update failure.
pub(crate) fn update(root: &Path, e: &UpdateError) -> Reported {
    let text = match e {
        UpdateError::Revocation(inner) => return revocation(inner),
        UpdateError::Busy { path, timeout } => {
            update_busy(&under(Path::new(path), root), timeout.as_secs_f32())
        }
        UpdateError::Offline | UpdateError::UnknownPlugin(_) => e.to_string(),
        UpdateError::LockAcl(path) => {
            crate::messages::transport::apply_acl_present(&under(Path::new(path), root))
        }
        _ => withheld(e.code()),
    };
    Reported::new(e.code(), text)
}

/// The code a trust failure reports: its own, else the spawn path's, else its input code.
fn code(e: &TrustError) -> Option<&'static str> {
    e.code().or_else(|| spawn_code(e)).or_else(|| input_code(e))
}

/// A trust store failure: the reported failure when it has a code, else the sentence alone.
/// A refused program or environment, and an unusable trust key, report the code of the spawn
/// path, and a tree or environment that no longer matches reports `plugin-hash-mismatch`. A
/// tree with no location to hash reports `plugins-trust-inputs-failed`. A failure of the store
/// itself has no code of its own and reports `plugins-store-failed`. A store the reader refuses
/// for a fixed reason shows that reason and its path under `root`.
pub(crate) fn store(root: &Path, e: &TrustError) -> Result<Reported, String> {
    let text = match e {
        TrustError::Revocation(inner) => return Ok(revocation(inner)),
        TrustError::Corrupt {
            path,
            why,
            not_json: false,
        } if is_fixed_store_reason(why) => {
            store_damaged(&under(path, root), why)
        }
        TrustError::NotAHash(position) => trust_env_invalid(*position),
        // The refusal keeps its paths typed, so they show under the root or as `<external>`.
        TrustError::Program(refusal) => program_refused(&refusal.render(root)),
        // The one key reason that is a fixed phrase and names no path, so it reaches the user.
        TrustError::KeyUnusable { why, .. } if why == TrustPhrase::KeyAcl.as_static() => {
            e.to_string()
        }
        TrustError::NamespaceBound { .. }
        | TrustError::ReservedNamespace { .. }
        | TrustError::NotPinned { .. }
        | TrustError::Revoked(_)
        | TrustError::TooLarge { .. }
        | TrustError::TreeUnresolved(_)
        | TrustError::KeyInvalid { .. }
        | TrustError::FingerprintMismatch { .. }
        | TrustError::RotationFile { .. }
        | TrustError::RotationStatement { .. }
        | TrustError::RevocationsMissing
        // A parse or key failure can quote the statement, so only the fixed causes print.
        | TrustError::Rotation(
            SignError::BadSignature
            | SignError::KeyNotPinned { .. }
            | SignError::Mismatch(_)
            | SignError::Rollback(_)
            | SignError::StatementTooLarge,
        ) => e.to_string(),
        _ => withheld(code(e).unwrap_or(STORE_FAILED)),
    };
    match code(e) {
        Some(code) => Ok(Reported::new(code, text)),
        None => Err(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_offline_run_without_the_interpreter_names_the_request_and_keeps_its_code() {
        let e = SyncError::PythonEnv {
            id: "demo".parse().unwrap(),
            source: PyEnvError::OfflinePythonMissing("3.12".to_owned()),
        };
        let reported = sync(Path::new("/project"), &e);
        assert_eq!(slopvac_messages::Catalog::code(&reported), "sync-failed");
        assert_eq!(reported.to_string(), e.to_string());
        assert_ne!(reported.to_string(), withheld("sync-failed"));
    }

    /// uv stderr wordings, each with the kind and the label `sync-failed` shows for it. Each
    /// names a path outside the project; one puts a wording of another kind inside its path, and
    /// one carries a sentinel without a path.
    const FIXTURES: [(&str, ToolFailure, &str); 8] = [
        (
            "error: No interpreter found for Python 3.12 in /home/u/.local/share/uv/python",
            ToolFailure::PythonNotFound,
            "python-not-found",
        ),
        (
            "error: No interpreter found in /home/u/permission denied/python",
            ToolFailure::PythonNotFound,
            "python-not-found",
        ),
        (
            "error: Failed to download `x`\n  Caused by: dns error: /etc/resolv.conf",
            ToolFailure::Network,
            "network",
        ),
        (
            "  x No solution found when resolving dependencies:\n  \u{2570}\u{2500}\u{25b6} Because x was not found in /srv/private/req.txt",
            ToolFailure::Resolution,
            "resolution",
        ),
        (
            "error: Failed to create virtual environment at /root/venv\n  Caused by: Permission denied (os error 13)",
            ToolFailure::Permission,
            "permission",
        ),
        (
            "something new at /opt/secret that uv never said before",
            ToolFailure::Other,
            "other",
        ),
        ("uv printed SENTINEL-7Q2", ToolFailure::Other, "other"),
        ("", ToolFailure::Other, "other"),
    ];

    fn step_failure(output: &str) -> SyncError {
        SyncError::PythonEnv {
            id: "demo".parse().unwrap(),
            source: PyEnvError::Step {
                step: "uv venv".to_owned(),
                status: "exit status: 2".to_owned(),
                output: output.to_owned(),
                starts_mid_line: false,
            },
        }
    }

    #[test]
    fn each_known_uv_wording_gives_its_kind_and_an_unknown_one_gives_other() {
        for (output, kind, _) in FIXTURES {
            assert_eq!(ToolFailure::classify(output), kind, "{output}");
        }
    }

    #[test]
    fn a_failed_tool_shows_its_step_status_and_kind_and_never_its_output() {
        let registered = super::super::messages::message_entries();
        for (output, _, label) in FIXTURES {
            let shown = sync(Path::new("/project"), &step_failure(output)).to_string();
            assert_eq!(
                shown,
                format!("sync-failed: uv venv failed (exit status: 2): {label}"),
                "{output}"
            );
            let code = format!("plugins-tool-failed-{label}");
            assert!(registered.iter().any(|e| e.code == code), "{code}");
        }
    }

    #[test]
    fn a_fallback_variant_shows_its_own_code_beside_the_withheld_sentence() {
        let e = SyncError::Store("failed at /home/someone/secret".to_owned());
        let shown = sync(Path::new("/project"), &e).to_string();
        assert_eq!(
            shown,
            "sync-failed: details are withheld because they can name paths outside the project"
        );
    }

    #[test]
    fn an_unreadable_cached_file_shows_its_path_as_external_and_never_in_full() {
        let e = SyncError::CacheUnreadable {
            id: "demo".parse().unwrap(),
            path: std::path::PathBuf::from("/home/someone/cache/blobs/ab12"),
            cause: crate::sync::CacheCause::Io {
                kind: std::io::ErrorKind::PermissionDenied,
                os_code: None,
            },
        };

        let reported = sync(Path::new("/project"), &e);

        assert_eq!(
            slopvac_messages::Catalog::code(&reported),
            "plugin-store-unreadable"
        );
        assert_eq!(
            reported.to_string(),
            "plugin `demo`: cannot read the cached file <external>/ab12: permission denied"
        );
    }

    #[test]
    fn a_replaced_store_shows_its_diagnostic_with_the_path_as_external() {
        let e = SyncError::StoreMoved {
            path: std::path::PathBuf::from("/home/someone/.local/share/slopvac"),
        };

        let reported = sync(Path::new("/project"), &e);

        assert_eq!(slopvac_messages::Catalog::code(&reported), "sync-failed");
        assert_eq!(
            reported.to_string(),
            "the store <external>/slopvac was replaced while sync held its lock"
        );
    }

    #[test]
    fn a_download_replaced_before_its_commit_shows_its_diagnostic() {
        let reported = sync(Path::new("/project"), &SyncError::DownloadReplaced);

        assert_eq!(slopvac_messages::Catalog::code(&reported), "sync-failed");
        assert_eq!(
            reported.to_string(),
            "a download was replaced before it was stored; run sync again"
        );
    }

    #[test]
    fn the_withheld_sentence_always_carries_the_code_it_was_given() {
        assert!(withheld("some-code").starts_with("some-code: "));
    }

    #[test]
    fn a_bad_trust_env_entry_reports_its_code_and_position_and_never_the_entry() {
        let e = crate::trust::parse_trust_env("sha256:secretsecret").unwrap_err();
        let r = store(Path::new("/project"), &e).unwrap();
        assert_eq!(slopvac_messages::Catalog::code(&r), "trust-env-invalid");
        assert!(r.to_string().starts_with("entry 1 of SLOPVAC_TRUST"), "{r}");
        // One wording: the library error and the reported failure read the same.
        assert_eq!(r.to_string(), e.to_string());
        assert!(!r.to_string().contains("secret"), "{r}");
    }

    #[test]
    fn a_refused_program_reports_the_spawn_code_not_the_store_code() {
        let e = TrustError::Program(crate::trust::ProgramRefusal::Outside(
            Path::new("/home/someone/prog").into(),
        ));
        let r = store(Path::new("/project"), &e).unwrap();
        assert_eq!(slopvac_messages::Catalog::code(&r), "plugin-usage");
        assert_eq!(
            r.to_string(),
            "program refused: `<external>/prog` lies outside the verified tree and is \
             not on the external allowlist"
        );
    }

    #[test]
    fn each_key_failure_reports_its_own_spawn_code() {
        for (e, code) in [
            (
                TrustError::KeyMissing {
                    file: "k".to_owned(),
                },
                "trust-key-missing",
            ),
            (TrustError::KeyMismatch, "trust-key-mismatch"),
            (
                TrustError::KeyUnusable {
                    file: "k".to_owned(),
                    why: "w".to_owned(),
                },
                "trust-key-unusable",
            ),
        ] {
            let r = store(Path::new("/project"), &e).unwrap();
            assert_eq!(slopvac_messages::Catalog::code(&r), code);
        }
    }

    #[test]
    fn an_acl_on_the_key_keeps_the_key_code_and_shows_its_fixed_reason() {
        let e = TrustError::KeyUnusable {
            file: "<external>/trust.key".to_owned(),
            why: TrustPhrase::KeyAcl.as_static().to_owned(),
        };
        let r = store(Path::new("/project"), &e).unwrap();
        assert_eq!(slopvac_messages::Catalog::code(&r), "trust-key-unusable");
        let shown = r.to_string();
        assert!(
            shown.contains("it has an access control list, or the list could not be read"),
            "{shown}"
        );
        assert!(!shown.contains("withheld"), "{shown}");
        // Another reason is not known to be path-free, so it stays withheld.
        let other = TrustError::KeyUnusable {
            file: "<external>/trust.key".to_owned(),
            why: "/home/someone/secret".to_owned(),
        };
        let shown = store(Path::new("/project"), &other).unwrap().to_string();
        assert!(
            shown.contains("withheld") && !shown.contains("secret"),
            "{shown}"
        );
    }

    #[test]
    fn a_failure_of_the_store_itself_has_only_the_store_code() {
        let e = TrustError::Corrupt {
            path: std::path::PathBuf::from("/x/trust.json").into(),
            why: "w".to_owned(),
            not_json: false,
        };
        assert_eq!(
            store(Path::new("/project"), &e).unwrap_err(),
            "plugins-store-failed: details are withheld because they can name paths outside the project"
        );
    }

    /// A statement key id of the right form.
    const KEY_ID: &str = "0123456789ABCDEF";

    /// The first-use refusal of plugin `style` on the default registry: the statement names
    /// `key_id`, and no key that the policy holds for `namespace` has it.
    fn not_pinned(key_id: &str, namespace: &str) -> SyncError {
        SyncError::Sign {
            id: "style".parse().unwrap(),
            source: SignError::KeyNotPinned {
                key_id: key_id.to_owned(),
                namespace: namespace.to_owned(),
                registry: crate::sign::DEFAULT_REGISTRY.to_owned(),
            },
        }
    }

    /// A policy that pins a key, with another key id, for `acme` on the default registry.
    fn keyed_pair() -> KeyPolicy {
        let key = crate::sign::PublicKey::from_pub_file(crate::sign::RELEASE_KEY_FILE).unwrap();
        assert_ne!(key.key_id(), KEY_ID);
        KeyPolicy {
            pinned: std::collections::BTreeMap::from([(
                crate::sign::PinScope::new(crate::sign::DEFAULT_REGISTRY, "acme"),
                vec![key],
            )]),
            ..KeyPolicy::default()
        }
    }

    #[test]
    fn a_first_use_sync_names_the_key_only_for_a_key_id_and_namespace_that_plugins_pin_takes() {
        let root = Path::new("/project");
        let unpinned = KeyPolicy::default();
        assert_eq!(
            sync_first_use(root, &not_pinned(KEY_ID, "acme"), &unpinned).to_string(),
            "plugin `style`: signature check failed: key 0123456789ABCDEF is not pinned for \
             namespace `acme`; this run could not verify the key id that the artifact claims: \
             get the key and its fingerprint from the intended publisher's own channel, and pin \
             only that key, with `slopvac plugins pin acme <fingerprint> --key <file>`"
        );
        for (key_id, namespace, policy) in [
            (KEY_ID, "slopvac", &unpinned),
            (KEY_ID, "core", &unpinned),
            (KEY_ID, "not_a_namespace", &unpinned),
            ("0123456789abcdef", "acme", &unpinned),
            (KEY_ID, "acme", &keyed_pair()),
        ] {
            let e = not_pinned(key_id, namespace);
            let reported = sync_first_use(root, &e, policy);
            assert_eq!(
                slopvac_messages::Catalog::code(&reported),
                "signature-invalid"
            );
            assert_eq!(
                reported.to_string(),
                withheld("signature-invalid"),
                "{key_id} {namespace}"
            );
            // Any other command keeps the sync redaction.
            assert_eq!(sync(root, &e).to_string(), withheld("signature-invalid"));
        }
    }

    #[test]
    fn a_first_use_add_shows_the_listed_fingerprint_only_for_the_statements_key_id() {
        let root = Path::new("/project");
        let unpinned = KeyPolicy::default();
        let listed = |key_id: &str| PublisherKey {
            key_id: key_id.to_owned(),
            fingerprint: "a".repeat(64),
        };
        let e = not_pinned(KEY_ID, "acme");
        assert_eq!(
            add_refusal(root, &e, &unpinned, Some(&listed(KEY_ID))).to_string(),
            format!(
                "plugin `style`: signature check failed: key 0123456789ABCDEF is not pinned for \
                 namespace `acme`; an index lists fingerprint {} for it, but an index is not an \
                 authority for keys: get the key and its fingerprint from the intended \
                 publisher's own channel, and compare the two fingerprints; if they differ, do \
                 not pin; if they match, pin that key with `slopvac plugins pin acme \
                 <fingerprint> --key <file>`",
                "a".repeat(64)
            )
        );
        let plain = sync_first_use(root, &e, &unpinned).to_string();
        let other = listed("FEDCBA9876543210");
        assert_eq!(
            add_refusal(root, &e, &unpinned, Some(&other)).to_string(),
            plain
        );
        assert_eq!(add_refusal(root, &e, &unpinned, None).to_string(), plain);
        let reserved = not_pinned(KEY_ID, "slopvac");
        assert_eq!(
            add_refusal(root, &reserved, &unpinned, Some(&listed(KEY_ID))).to_string(),
            withheld("signature-invalid")
        );
        assert_eq!(
            add_refusal(root, &e, &keyed_pair(), Some(&listed(KEY_ID))).to_string(),
            withheld("signature-invalid")
        );
    }
}
