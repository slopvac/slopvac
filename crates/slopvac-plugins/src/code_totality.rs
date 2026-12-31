//! A guard for the error types that wrap library errors before a command reports them
//! (`policies.md`, section 3.5). Each has a `code()` that returns a `&'static str`, so it is
//! total by type. The guard checks the other half: for every variant that a test can build, the
//! code is a registered code, so no variant falls back to an unregistered or empty string.
//!
//! A code is registered when it is an entry of the generated `docs/reference/error-codes.json`
//! with `kind: "error"` that is not retired. The lock also holds text ids and retired codes, so
//! it is not enough for a command code.
//!
//! Every variant of each wrapper enum has a case. Each enum has a `match` with no wildcard arm
//! (`sync_index`, `update_index`, `lock_read_index`), so a new variant stops the build until the
//! match names it, and the count beside it stops the test until a case builds it.

use std::collections::HashSet;
use std::time::Duration;

use crate::PluginError;
use crate::extract::ExtractError;
use crate::lock::{LockReadError, PluginId, Version, read_project_lock};
use crate::oci::OciError;
use crate::provenance::ProvenanceError;
use crate::pyenv::PyEnvError;
use crate::revoke::RevocationError;
use crate::sign::SignError;
use crate::sync::{CacheCause, FieldFault, NoKind, SyncError};
use crate::update::UpdateError;

/// The codes that a command can report: the entries of the generated registry that are errors
/// and not retired.
fn registered() -> HashSet<String> {
    const REGISTRY: &str = include_str!("../../../docs/reference/error-codes.json");
    let doc: serde_json::Value = serde_json::from_str(REGISTRY).expect("the registry is JSON");
    doc["codes"]
        .as_array()
        .expect("the registry has a `codes` list")
        .iter()
        .filter(|e| e["kind"] == "error" && e["retired"] == false)
        .map(|e| e["code"].as_str().expect("a code is a string").to_owned())
        .collect()
}

fn id() -> PluginId {
    "acme-a".parse().expect("a valid id")
}

fn assert_registered(owner: &str, codes: Vec<(String, &'static str)>) {
    let known = registered();
    for (variant, code) in codes {
        assert!(
            known.contains(code),
            "{owner}::{variant} reports `{code}`, which is not a live error code of the registry"
        );
    }
}

const SYNC_VARIANTS: usize = 29;
const UPDATE_VARIANTS: usize = 9;
const LOCK_READ_VARIANTS: usize = 2;

/// The position of a variant. No wildcard arm: a new variant does not compile until it is here.
fn sync_index(e: &SyncError) -> usize {
    match e {
        SyncError::OfflinePluginMissing { .. } => 0,
        SyncError::Source { .. } => 1,
        SyncError::Git { .. } => 2,
        SyncError::Launcher { .. } => 3,
        SyncError::GitLimit { .. } => 4,
        SyncError::Fetch { .. } => 5,
        SyncError::Sign { .. } => 6,
        SyncError::Unsigned { .. } => 7,
        SyncError::SignatureDiffersFromLock { .. } => 8,
        SyncError::DigestMismatch { .. } => 9,
        SyncError::Layout { .. } => 10,
        SyncError::CacheTampered { .. } => 11,
        SyncError::CacheUnreadable { .. } => 12,
        SyncError::ManifestMismatch { .. } => 13,
        SyncError::ManifestField { .. } => 14,
        SyncError::ApiUnsupported { .. } => 15,
        SyncError::ManifestNoKind { .. } => 16,
        SyncError::ManifestNotUtf8 { .. } => 17,
        SyncError::Extract { .. } => 18,
        SyncError::PythonEnv { .. } => 19,
        SyncError::Store(_) => 20,
        SyncError::StoreMoved { .. } => 21,
        SyncError::DownloadReplaced => 22,
        SyncError::Revoked { .. } => 23,
        SyncError::Revocation(_) => 24,
        SyncError::LockMismatch(_) => 25,
        SyncError::PathLink { .. } => 26,
        SyncError::ApiUnsupportedPublish { .. } => 27,
        SyncError::StoreUnprepared { .. } => 28,
    }
}

fn update_index(e: &UpdateError) -> usize {
    match e {
        UpdateError::Offline => 0,
        UpdateError::Busy { .. } => 1,
        UpdateError::UnsupportedOnWindows(_) => 2,
        UpdateError::UnknownPlugin(_) => 3,
        UpdateError::Lock { .. } => 4,
        UpdateError::Revocation(_) => 5,
        UpdateError::Write { .. } => 6,
        UpdateError::Provenance(_) => 7,
        UpdateError::LockAcl(_) => 8,
    }
}

fn lock_read_index(e: &LockReadError) -> usize {
    match e {
        LockReadError::Unreadable(_) => 0,
        LockReadError::Invalid(_) => 1,
    }
}

/// Every position below `count` has a case.
fn assert_every_variant(owner: &str, count: usize, built: impl Iterator<Item = usize>) {
    let built: std::collections::BTreeSet<usize> = built.collect();
    let all: std::collections::BTreeSet<usize> = (0..count).collect();
    assert_eq!(built, all, "a {owner} variant has no case");
}

/// The variants about fetching and verifying the artifact.
fn fetch_cases() -> Vec<(&'static str, SyncError)> {
    vec![
        (
            "OfflinePackMissing",
            SyncError::OfflinePluginMissing {
                id: id(),
                digest: "d".into(),
                what: "w".into(),
            },
        ),
        (
            "Source",
            SyncError::Source {
                id: id(),
                why: "w".into(),
                cause: None,
            },
        ),
        (
            "PathLink",
            SyncError::PathLink {
                id: id(),
                rel: "r".into(),
            },
        ),
        (
            "Git",
            SyncError::Git {
                id: id(),
                why: "w".into(),
            },
        ),
        (
            "GitLimit",
            SyncError::GitLimit {
                id: id(),
                why: "w".into(),
            },
        ),
        (
            "Fetch",
            SyncError::Fetch {
                id: id(),
                source: OciError::HelperUntrusted {
                    program: "p".into(),
                    dir: "d".into(),
                },
            },
        ),
        (
            "Sign",
            SyncError::Sign {
                id: id(),
                source: SignError::MissingSignature,
            },
        ),
        ("Unsigned", SyncError::Unsigned { id: id() }),
        (
            "SignatureDiffersFromLock",
            SyncError::SignatureDiffersFromLock {
                id: id(),
                why: "w".into(),
            },
        ),
        (
            "DigestMismatch",
            SyncError::DigestMismatch {
                id: id(),
                expected: "e".into(),
                actual: "a".into(),
                relock: None,
            },
        ),
        (
            "Layout",
            SyncError::Layout {
                id: id(),
                why: "w".into(),
            },
        ),
        (
            "CacheTampered",
            SyncError::CacheTampered {
                id: id(),
                path: "p".into(),
            },
        ),
        (
            "CacheUnreadable",
            SyncError::CacheUnreadable {
                id: id(),
                path: "p".into(),
                cause: CacheCause::NotRegular,
            },
        ),
    ]
}

/// The variants about the manifest, the cache and the store.
fn manifest_cases() -> Vec<(&'static str, SyncError)> {
    let bad_utf8 = String::from_utf8(vec![0xff])
        .expect_err("not UTF-8")
        .utf8_error();
    vec![
        (
            "ManifestMismatch",
            SyncError::ManifestMismatch {
                id: id(),
                field: "id",
            },
        ),
        (
            "ManifestField",
            SyncError::ManifestField {
                id: id(),
                field: "id",
                fault: FieldFault::IdInvalid,
            },
        ),
        (
            "ApiUnsupported",
            SyncError::ApiUnsupported {
                id: id(),
                version: Version::new(1, 0, 0),
                api: 9,
                locked: None,
            },
        ),
        (
            "ApiUnsupportedPublish",
            SyncError::ApiUnsupportedPublish {
                id: id(),
                version: Version::new(1, 0, 0),
                api: 9,
            },
        ),
        (
            "ManifestNoKind",
            SyncError::ManifestNoKind {
                id: id(),
                reason: NoKind::Missing,
            },
        ),
        (
            "ManifestNotUtf8",
            SyncError::ManifestNotUtf8 {
                id: id(),
                source: bad_utf8,
            },
        ),
        (
            "Extract",
            SyncError::Extract {
                id: id(),
                source: ExtractError::Refused("r".into()),
            },
        ),
        (
            "PythonEnv",
            SyncError::PythonEnv {
                id: id(),
                source: PyEnvError::Lock("l".into()),
            },
        ),
        (
            "Launcher",
            SyncError::Launcher {
                id: id(),
                source: PluginError::LauncherNotInstalled,
            },
        ),
        ("LockMismatch", SyncError::LockMismatch(Box::default())),
        ("Store", SyncError::Store("s".into())),
        (
            "StoreUnprepared",
            SyncError::StoreUnprepared {
                detail: "s".into(),
                kind: None,
            },
        ),
        ("StoreMoved", SyncError::StoreMoved { path: "p".into() }),
        ("DownloadReplaced", SyncError::DownloadReplaced),
        (
            "Revoked",
            SyncError::Revoked {
                id: id(),
                what: "w".into(),
            },
        ),
        (
            "Revocation",
            SyncError::Revocation(RevocationError::NoRootKey),
        ),
    ]
}

#[test]
fn every_sync_error_variant_has_a_registered_code() {
    let cases: Vec<_> = fetch_cases().into_iter().chain(manifest_cases()).collect();
    assert_every_variant(
        "SyncError",
        SYNC_VARIANTS,
        cases.iter().map(|(_, e)| sync_index(e)),
    );
    assert_registered(
        "SyncError",
        cases
            .iter()
            .map(|(v, e)| ((*v).to_owned(), e.code()))
            .collect(),
    );
}

#[test]
fn every_update_error_variant_has_a_registered_code() {
    let cases: Vec<(&str, UpdateError)> = vec![
        ("Offline", UpdateError::Offline),
        (
            "Busy",
            UpdateError::Busy {
                path: "p".into(),
                timeout: Duration::from_secs(1),
            },
        ),
        (
            "UnsupportedOnWindows",
            UpdateError::UnsupportedOnWindows("w".into()),
        ),
        ("UnknownPlugin", UpdateError::UnknownPlugin(id())),
        (
            "Lock",
            UpdateError::Lock {
                path: "p".into(),
                message: "m".into(),
            },
        ),
        (
            "Revocation",
            UpdateError::Revocation(RevocationError::NoRootKey),
        ),
        (
            "Write",
            UpdateError::Write {
                path: "p".into(),
                source: std::io::Error::other("x"),
            },
        ),
        ("LockAcl", UpdateError::LockAcl("p".into())),
        (
            "Provenance(Downgrade)",
            UpdateError::Provenance(ProvenanceError::Downgrade {
                id: id(),
                origin: "o".into(),
                change: "c".into(),
                cause: crate::provenance::DowngradeCause::Changed,
            }),
        ),
        (
            "Provenance(Damaged)",
            UpdateError::Provenance(ProvenanceError::Damaged {
                path: "p".into(),
                why: "w",
            }),
        ),
        (
            "Provenance(Io)",
            UpdateError::Provenance(ProvenanceError::Io {
                what: "w",
                source: std::io::Error::other("x"),
            }),
        ),
    ];
    assert_every_variant(
        "UpdateError",
        UPDATE_VARIANTS,
        cases.iter().map(|(_, e)| update_index(e)),
    );
    assert_registered(
        "UpdateError",
        cases
            .iter()
            .map(|(v, e)| ((*v).to_owned(), e.code()))
            .collect(),
    );
}

#[test]
fn both_lock_read_errors_have_a_registered_code() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let missing = read_project_lock(dir.path(), true).expect_err("a required lock is missing");
    std::fs::create_dir(dir.path().join(".slopvac")).expect("create .slopvac");
    std::fs::write(dir.path().join(".slopvac/plugins.lock"), "not a lock").expect("write");
    let invalid = read_project_lock(dir.path(), true).expect_err("the lock is invalid");
    assert_registered(
        "LockReadError",
        vec![
            ("Unreadable".into(), missing.code()),
            ("Invalid".into(), invalid.code()),
        ],
    );
    assert_ne!(missing.code(), invalid.code());
    assert_every_variant(
        "LockReadError",
        LOCK_READ_VARIANTS,
        [lock_read_index(&missing), lock_read_index(&invalid)].into_iter(),
    );
}

/// A variant that holds a library error reports the code of that error, one case each so a
/// failure names its case.
#[rstest::rstest]
#[case::lock_mismatch(SyncError::LockMismatch(Box::default()), "lock-mismatch")]
#[case::launcher_not_installed(
    SyncError::Launcher { id: id(), source: PluginError::LauncherNotInstalled },
    "launcher-not-installed"
)]
#[case::extract_refused(
    SyncError::Extract { id: id(), source: ExtractError::Refused("r".into()) },
    "sync-failed"
)]
#[case::python_env_lock(
    SyncError::PythonEnv { id: id(), source: PyEnvError::Lock("l".into()) },
    "sync-failed"
)]
#[case::python_env_uv_not_found(
    SyncError::PythonEnv { id: id(), source: PyEnvError::UvNotFound },
    "plugins-pyenv-uv-not-found"
)]
#[case::python_dir_not_absolute(python_dir(slopvac_fs::DirRefusal::NotAbsolute), PYTHON_DIR)]
#[case::python_dir_inside(python_dir(slopvac_fs::DirRefusal::Inside), PYTHON_DIR)]
#[case::python_dir_untrusted(python_dir(slopvac_fs::DirRefusal::Untrusted), PYTHON_DIR)]
fn a_sync_variant_that_holds_a_library_error_reports_its_own_code(
    #[case] error: SyncError,
    #[case] code: &str,
) {
    assert_eq!(error.code(), code);
}

const PYTHON_DIR: &str = "plugins-pyenv-python-dir-untrusted";

fn python_dir(why: slopvac_fs::DirRefusal) -> SyncError {
    SyncError::PythonEnv {
        id: id(),
        source: PyEnvError::PythonDirUntrusted(why),
    }
}

#[rstest::rstest]
#[case::provenance_downgrade(
    UpdateError::Provenance(ProvenanceError::Downgrade {
        id: id(),
        origin: "o".into(),
        change: "c".into(),
        cause: crate::provenance::DowngradeCause::Changed,
    }),
    "lock-provenance-downgrade"
)]
#[case::provenance_damaged(
    UpdateError::Provenance(ProvenanceError::Damaged { path: "p".into(), why: "w" }),
    "plugins-store-failed"
)]
fn an_update_variant_that_holds_a_library_error_reports_its_own_code(
    #[case] error: UpdateError,
    #[case] code: &str,
) {
    assert_eq!(error.code(), code);
}
