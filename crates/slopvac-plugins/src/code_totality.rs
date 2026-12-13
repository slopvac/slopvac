//! A guard for the error types that wrap library errors before a command reports them
//! (`policies.md`, section 3.5). Each has a `code()` that returns a `&'static str`, so it is
//! total by type. The guard checks the other half: for every variant that a test can build, the
//! code is a registered code, so no variant falls back to an unregistered or empty string.
//!
//! Variants that hold a type with no public constructor (`LockMismatch`, `Extract`, `PythonEnv`,
//! `Launcher`) are not built here. They reach the fallback code `sync-failed`, which the
//! registry holds, and the sync tests cover their own codes.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use crate::lock::{PackId, Version, read_project_lock};
use crate::oci::OciError;
use crate::revoke::RevocationError;
use crate::sign::SignError;
use crate::sync::{CacheCause, FieldFault, NoKind, SyncError};
use crate::update::UpdateError;

/// Every message code that has shipped, one per line of `docs/reference/error-codes.lock`.
fn registered() -> HashSet<String> {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/error-codes.lock");
    std::fs::read_to_string(path)
        .expect("the code lock is in the repository")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

fn id() -> PackId {
    "acme-a".parse().expect("a valid id")
}

fn assert_registered(owner: &str, codes: Vec<(String, &'static str)>) {
    let known = registered();
    for (variant, code) in codes {
        assert!(
            known.contains(code),
            "{owner}::{variant} reports `{code}`, which is not in the error-code lock"
        );
    }
}

/// The variants about fetching and verifying the artifact.
fn fetch_cases() -> Vec<(&'static str, SyncError)> {
    vec![
        (
            "OfflinePackMissing",
            SyncError::OfflinePackMissing {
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
        ("Store", SyncError::Store("s".into())),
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
fn every_buildable_sync_error_has_a_registered_code() {
    let cases: Vec<_> = fetch_cases().into_iter().chain(manifest_cases()).collect();
    assert_registered(
        "SyncError",
        cases
            .iter()
            .map(|(v, e)| ((*v).to_owned(), e.code()))
            .collect(),
    );
}

#[test]
fn every_buildable_update_error_has_a_registered_code() {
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
    ];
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
}
