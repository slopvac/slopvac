//! Revocation list, its cache, the spawn-time check and key rotation
//! (threat model section 5.3, K5, K6; TM-26 spawn and status parts, TM-27).
//!
//! The fixed vectors in `fixtures/revoke` come from the `minisign` command line
//! and Python; see the README there. Scenario tests sign at run time with the
//! `minisign` crate and write the JSON by hand.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::revocations;
use crate::support;
use slopvac_fs::fork_fence::FencedCommand as _;

use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flate2::Compression;
use flate2::write::GzEncoder;
use revocations::{ListServer, Root, Signed, list_json};
use slopvac_plugins::extract::{Limits, extract_targz};
use slopvac_plugins::oci::{Anonymous, Client, Descriptor, Digest, Manifest, Reference};
use slopvac_plugins::protocol::{FeatureSet, PluginDeclaration};
use slopvac_plugins::revoke::{
    ARTIFACT_TYPE_REVOCATIONS, MEDIA_REVOCATIONS, RevocationError, RevocationList,
    RevocationNotice, Revocations, Revoked,
};
use slopvac_plugins::sign::{
    MEDIA_MINISIG, PinScope, PublicKey, RotationCause, RotationProof, SignError, plugins_key,
    verify_rotation,
};
use slopvac_plugins::trust::{
    FileCause, NamedFile, RotationFiles, TrustError, TrustGate, TrustState, TrustStore,
    VerifiedPlugin,
};
use slopvac_plugins::{PluginError, PluginSpec, SpawnGate};

const ROOT_PUB: &str = include_str!("../fixtures/revoke/root.pub");
const OLD_PUB: &str = include_str!("../fixtures/revoke/old.pub");
const NEW_PUB: &str = include_str!("../fixtures/revoke/new.pub");
const LIST: &[u8] = include_bytes!("../fixtures/revoke/list.json");
const LIST_SIG: &str = include_str!("../fixtures/revoke/list.minisig");
const LIST_FORGED_SIG: &str = include_str!("../fixtures/revoke/list.forged.minisig");
const LIST_LEGACY_SIG: &str = include_str!("../fixtures/revoke/list.legacy.minisig");
const ROTATION: &[u8] = include_bytes!("../fixtures/revoke/rotation.json");
const ROTATION_OLD_SIG: &str = include_str!("../fixtures/revoke/rotation.old.minisig");
const ROTATION_NEW_SIG: &str = include_str!("../fixtures/revoke/rotation.new.minisig");

/// From the fixture README: sha256 of `revoked manifest`, and the key ids.
const REVOKED_DIGEST: &str =
    "sha256:9bf2927e4aa4f4343f08fb8878cfd0d4385febc236e2579d78031eff23f004d2";
const OLD_KEY_ID: &str = "C0E5E326B2F9B470";
const NEW_KEY_ID: &str = "A7628DAD436BB320";

/// The default list of the scenario tests: issued 2026-10-30, valid 30 days.
const ISSUED: &str = "2026-10-30T00:00:00Z";
const EXPIRES: &str = "2026-11-29T00:00:00Z";
const FETCHED: &str = "2026-11-01T00:00:00Z";

fn key(file: &str) -> PublicKey {
    PublicKey::from_base64(file.lines().nth(1).unwrap()).unwrap()
}

fn client() -> Client {
    Client::with_loopback_http_for_tests(Box::new(Anonymous))
}

fn offline_source() -> Reference {
    Reference::parse("127.0.0.1:9/slopvac/revocations:latest").unwrap()
}

fn codes(notices: &[RevocationNotice]) -> Vec<&'static str> {
    notices.iter().map(RevocationNotice::code).collect()
}

// ---- The list format (fixed vectors) ----

#[test]
fn a_list_signed_by_the_root_names_its_keys_and_digests() {
    let list = RevocationList::verify(LIST, LIST_SIG, &[key(ROOT_PUB)]).unwrap();
    assert_eq!(list.issued(), Some("2026-11-12T00:00:00Z"));
    assert_eq!(list.expires(), Some("2026-12-12T00:00:00Z"));
    assert!(list.revokes_key(OLD_KEY_ID));
    assert!(list.revokes_digest(REVOKED_DIGEST));
    assert!(!list.revokes_key(NEW_KEY_ID));
    assert!(!list.revokes_digest(&Digest::of(b"another manifest").to_string()));
}

#[test]
fn tm27_a_list_signed_by_another_key_is_rejected() {
    let err = RevocationList::verify(LIST, LIST_FORGED_SIG, &[key(ROOT_PUB)]).unwrap_err();
    assert!(matches!(err, RevocationError::BadSignature), "{err:?}");
    assert_eq!(err.code(), "revocation-list-invalid");
}

#[test]
fn tm27_an_edited_list_fails_under_the_root_signature() {
    // Drop the revoked digest: the bytes stay canonical, the signature does not cover them.
    let edited = String::from_utf8(LIST.to_vec())
        .unwrap()
        .replace(&format!("\"{REVOKED_DIGEST}\""), "");
    let err = RevocationList::verify(edited.as_bytes(), LIST_SIG, &[key(ROOT_PUB)]).unwrap_err();
    assert!(matches!(err, RevocationError::BadSignature), "{err:?}");
}

#[test]
fn a_legacy_signature_is_refused() {
    let err = RevocationList::verify(LIST, LIST_LEGACY_SIG, &[key(ROOT_PUB)]).unwrap_err();
    assert!(matches!(err, RevocationError::BadSignature), "{err:?}");
}

#[test]
fn with_no_root_key_every_list_fails_closed() {
    let err = RevocationList::verify(LIST, LIST_SIG, &[]).unwrap_err();
    assert!(matches!(err, RevocationError::NoRootKey), "{err:?}");
}

#[test]
fn the_root_can_revoke_the_compiled_plugins_key_by_its_id() {
    let id = plugins_key().unwrap().key_id();
    let root = Root::new();
    let bytes = list_json(ISSUED, EXPIRES, &[id.as_str()], &[]);
    let list = RevocationList::verify(&bytes, &root.sign(&bytes), &[root.public()]).unwrap();
    assert!(list.revokes_key("089DF22CF142CD2B"));
    assert!(!list.revokes_key("781110D6C6884D0E"));
}

#[test]
fn a_publisher_key_cannot_sign_a_list() {
    // The old key is a valid minisign key, but not a root.
    let err = RevocationList::verify(LIST, LIST_SIG, &[key(OLD_PUB)]).unwrap_err();
    assert!(matches!(err, RevocationError::BadSignature), "{err:?}");
}

#[test]
fn malformed_lists_are_refused_even_when_signed_by_the_root() {
    let root = Root::new();
    let mut ds = [Digest::of(b"1").to_string(), Digest::of(b"2").to_string()];
    ds.sort();
    let [lo, hi] = &ds;
    let mut ks = [OLD_KEY_ID, NEW_KEY_ID];
    ks.sort_unstable();
    let i = "2026-11-12T00:00:00Z";
    let e = "2026-12-12T00:00:00Z";
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("pretty printed", format!("{{ \"digests\": [], \"expires\": \"{e}\", \"issued\": \"{i}\", \"keys\": [], \"schema_version\": 1, \"type\": \"revocations\" }}").into_bytes()),
        ("unknown field", format!(r#"{{"digests":[],"expires":"{e}","extra":1,"issued":"{i}","keys":[],"schema_version":1,"type":"revocations"}}"#).into_bytes()),
        ("duplicate key", format!(r#"{{"digests":[],"digests":[],"expires":"{e}","issued":"{i}","keys":[],"schema_version":1,"type":"revocations"}}"#).into_bytes()),
        ("no expiry", format!(r#"{{"digests":[],"issued":"{i}","keys":[],"schema_version":1,"type":"revocations"}}"#).into_bytes()),
        ("wrong type", format!(r#"{{"digests":[],"expires":"{e}","issued":"{i}","keys":[],"schema_version":1,"type":"rotation"}}"#).into_bytes()),
        ("schema 2", format!(r#"{{"digests":[],"expires":"{e}","issued":"{i}","keys":[],"schema_version":2,"type":"revocations"}}"#).into_bytes()),
        ("bad issued time", list_json("2026-02-30T00:00:00Z", e, &[], &[])),
        ("bad expiry time", list_json(i, "2026-12-32T00:00:00Z", &[], &[])),
        ("expires when issued", list_json(i, i, &[], &[])),
        ("expires before issued", list_json(i, "2026-11-11T00:00:00Z", &[], &[])),
        ("valid for over 30 days", list_json(i, "2026-12-12T00:00:01Z", &[], &[])),
        ("lowercase key id", list_json(i, e, &[&OLD_KEY_ID.to_ascii_lowercase()], &[])),
        ("short key id", list_json(i, e, &[&OLD_KEY_ID[..8]], &[])),
        ("not a digest", list_json(i, e, &[], &["sha256:abc"])),
        ("unsorted digests", list_json(i, e, &[], &[hi, lo])),
        ("repeated digest", list_json(i, e, &[], &[lo, lo])),
        ("unsorted keys", list_json(i, e, &[ks[1], ks[0]], &[])),
    ];
    for (what, bytes) in cases {
        let signed = Signed::by(&root, bytes);
        let err = RevocationList::verify(&signed.statement, &signed.minisig, &[root.public()])
            .unwrap_err();
        assert!(
            matches!(err, RevocationError::Invalid(_)),
            "{what}: {err:?}"
        );
    }
}

#[test]
fn a_canonical_list_over_one_mib_is_refused_for_its_size() {
    let root = Root::new();
    // 15,000 sorted digests of 74 bytes each (quotes and comma) is over 1 MiB.
    let mut digests: Vec<String> = (0..15_000u32)
        .map(|n| Digest::of(&n.to_le_bytes()).to_string())
        .collect();
    digests.sort();
    let refs: Vec<&str> = digests.iter().map(String::as_str).collect();
    let bytes = list_json("2026-11-12T00:00:00Z", "2026-12-12T00:00:00Z", &[], &refs);
    assert!(bytes.len() > 1 << 20);
    let signed = Signed::by(&root, bytes);
    let err =
        RevocationList::verify(&signed.statement, &signed.minisig, &[root.public()]).unwrap_err();
    assert!(matches!(err, RevocationError::TooLarge), "{err:?}");
}

// ---- Cache and freshness (TM-27) ----

struct Env {
    root: Root,
    state: support::Scratch,
}

impl Env {
    fn new() -> Self {
        Self {
            root: Root::new(),
            state: support::scratch(),
        }
    }
    fn at(&self, source: Reference, now: &str) -> Revocations {
        Revocations::new(self.state.path(), vec![self.root.public()], source, now).unwrap()
    }
    fn offline(&self, now: &str) -> Revocations {
        self.at(offline_source(), now)
    }
    fn list(&self, issued: &str, expires: &str, keys: &[&str], digests: &[&str]) -> Signed {
        Signed::by(&self.root, list_json(issued, expires, keys, digests))
    }
    /// Fetch `signed` online at `now`, so the cache holds it.
    fn warm_at(&self, signed: Signed, now: &str) -> ListServer {
        let server = ListServer::start(Some(signed));
        self.at(server.source(), now).refresh(&client()).unwrap();
        server
    }
    fn warm(&self, signed: Signed) -> ListServer {
        self.warm_at(signed, FETCHED)
    }
}

#[test]
fn a_list_verified_against_caller_supplied_roots_gives_no_verified_revocations() {
    let env = Env::new();
    let _server = env.warm(env.list(ISSUED, EXPIRES, &[OLD_KEY_ID], &[]));
    let source = env.offline("2026-11-02T00:00:00Z");
    assert!(source.cached().unwrap().list.revokes_key(OLD_KEY_ID));
    assert!(source.verified_cached().is_none());
}

/// The cache is read from the descriptor that the caller opened: a file that replaces the path
/// after that open is never read, so a caller that checked the descriptor reads what it checked.
#[test]
fn a_cache_read_from_an_opened_file_ignores_a_file_that_replaced_the_path() {
    let env = Env::new();
    env.warm(env.list(ISSUED, EXPIRES, &[OLD_KEY_ID], &[]));
    let revs = env.offline("2026-11-02T00:00:00Z");
    let path = revs.cache_file();
    let opened = fs::File::open(&path).unwrap();
    fs::remove_file(&path).unwrap();
    fs::write(&path, "not json").unwrap();

    let current = revs.cached_from(opened).unwrap();
    assert!(current.list.revokes_key(OLD_KEY_ID));
    assert_eq!(current.fetched_at.as_deref(), Some(FETCHED));
    assert_eq!(current.notices, vec![]);
    // The path itself now holds the replacement, which does not verify.
    assert!(matches!(
        revs.cached(),
        Err(RevocationError::CacheInvalid { .. })
    ));
}

#[test]
fn refresh_verifies_and_caches_the_list_for_offline_use() {
    let env = Env::new();
    let digest = Digest::of(b"bad").to_string();
    let server = env.warm(env.list(ISSUED, EXPIRES, &[OLD_KEY_ID], &[&digest]));
    assert_eq!(server.fetches(), 1);

    let current = env.offline("2026-11-02T00:00:00Z").cached().unwrap();
    assert!(current.list.revokes_key(OLD_KEY_ID));
    assert!(current.list.revokes_digest(&digest));
    assert_eq!(current.fetched_at.as_deref(), Some(FETCHED));
    assert_eq!(current.notices, vec![]);
}

#[test]
fn tm27_an_expired_cache_offline_prints_a_notice_and_still_answers() {
    let env = Env::new();
    let digest = Digest::of(b"bad").to_string();
    // Fetched one day before the list expires: freshness follows the signed
    // expiry, not the fetch time.
    env.warm_at(
        env.list(ISSUED, EXPIRES, &[], &[&digest]),
        "2026-11-28T00:00:00Z",
    );
    for (now, stale) in [
        ("2026-11-29T00:00:00Z", false),
        ("2026-11-29T00:00:01Z", true),
        ("2027-03-01T00:00:00Z", true),
    ] {
        let current = env.offline(now).cached().unwrap();
        assert!(current.list.revokes_digest(&digest), "{now}");
        let want: Vec<&str> = if stale {
            vec!["revocation-list-stale"]
        } else {
            vec![]
        };
        assert_eq!(codes(&current.notices), want, "{now}");
    }
}

#[test]
fn tm27_the_stale_notice_names_the_signed_issue_and_expiry_times() {
    let env = Env::new();
    env.warm(env.list(ISSUED, EXPIRES, &[], &[]));
    let current = env.offline("2026-12-12T06:00:00Z").cached().unwrap();
    assert_eq!(
        current.notices,
        vec![RevocationNotice::Stale {
            issued: ISSUED.into(),
            expires: EXPIRES.into(),
        }]
    );
}

#[test]
fn tm27_a_replayed_list_past_its_expiry_fails_online_and_keeps_the_cache() {
    let env = Env::new();
    let digest = Digest::of(b"bad").to_string();
    let server = env.warm(env.list(ISSUED, EXPIRES, &[], &[&digest]));
    // The registry keeps serving the same valid list after it expired.
    let err = env
        .at(server.source(), "2026-11-29T00:00:01Z")
        .refresh(&client())
        .unwrap_err();
    assert!(matches!(err, RevocationError::Expired { .. }), "{err:?}");
    assert_eq!(err.code(), "revocation-list-expired");
    let current = env.offline("2026-11-29T00:00:01Z").cached().unwrap();
    assert_eq!(current.fetched_at.as_deref(), Some(FETCHED));
    assert!(current.list.revokes_digest(&digest));
    assert_eq!(codes(&current.notices), vec!["revocation-list-stale"]);
}

#[test]
fn a_replayed_list_within_its_validity_is_accepted_online() {
    let env = Env::new();
    let server = env.warm(env.list(ISSUED, EXPIRES, &[], &[]));
    env.at(server.source(), "2026-11-28T23:59:59Z")
        .refresh(&client())
        .unwrap();
    let current = env.offline("2026-11-29T00:00:00Z").cached().unwrap();
    assert_eq!(current.fetched_at.as_deref(), Some("2026-11-28T23:59:59Z"));
}

#[test]
fn a_machine_that_never_fetched_runs_with_a_missing_list_notice() {
    let env = Env::new();
    let current = env.offline(FETCHED).cached().unwrap();
    assert_eq!(current.list, RevocationList::default());
    assert_eq!(current.fetched_at, None);
    assert_eq!(codes(&current.notices), vec!["revocation-list-missing"]);
}

#[test]
fn tm27_a_forged_list_online_is_rejected_and_the_cache_keeps_the_good_one() {
    let env = Env::new();
    let digest = Digest::of(b"bad").to_string();
    let server = env.warm(env.list(ISSUED, EXPIRES, &[], &[&digest]));
    let forger = Root::new();
    server.serve(Some(Signed::by(
        &forger,
        list_json("2026-11-05T00:00:00Z", "2026-12-05T00:00:00Z", &[], &[]),
    )));
    let err = env
        .at(server.source(), "2026-11-06T00:00:00Z")
        .refresh(&client())
        .unwrap_err();
    assert!(matches!(err, RevocationError::BadSignature), "{err:?}");

    let current = env.offline("2026-11-06T00:00:00Z").cached().unwrap();
    assert!(current.list.revokes_digest(&digest));
    assert_eq!(current.fetched_at.as_deref(), Some(FETCHED));
}

#[test]
fn k6_an_older_list_than_the_cache_is_a_rollback() {
    let env = Env::new();
    let digest = Digest::of(b"bad").to_string();
    let server = env.warm(env.list(ISSUED, EXPIRES, &[], &[&digest]));
    server.serve(Some(env.list(
        "2026-10-20T00:00:00Z",
        "2026-11-19T00:00:00Z",
        &[],
        &[],
    )));
    let err = env
        .at(server.source(), "2026-11-06T00:00:00Z")
        .refresh(&client())
        .unwrap_err();
    assert!(matches!(err, RevocationError::Rollback { .. }), "{err:?}");
    assert_eq!(err.code(), "revocation-list-rollback");
    let current = env.offline("2026-11-06T00:00:00Z").cached().unwrap();
    assert!(current.list.revokes_digest(&digest));
}

#[test]
fn a_refresh_with_a_damaged_cache_still_refuses_an_older_list() {
    let env = Env::new();
    let server = env.warm(env.list(ISSUED, EXPIRES, &[], &[]));
    let cache = env.state.path().join("revocations.json");
    fs::write(&cache, b"{").unwrap();
    server.serve(Some(env.list(
        "2026-10-20T00:00:00Z",
        "2026-11-19T00:00:00Z",
        &[],
        &[],
    )));
    let err = env
        .at(server.source(), "2026-11-06T00:00:00Z")
        .refresh(&client())
        .unwrap_err();
    assert_eq!(err.code(), "revocation-list-rollback", "{err:?}");
    assert_eq!(fs::read(&cache).unwrap(), b"{");
}

#[test]
fn a_refresh_with_a_damaged_cache_still_refuses_a_different_list_of_the_same_time() {
    let env = Env::new();
    let server = env.warm(env.list(ISSUED, EXPIRES, &[], &[]));
    let cache = env.state.path().join("revocations.json");
    fs::write(&cache, b"{").unwrap();
    server.serve(Some(env.list(ISSUED, EXPIRES, &[OLD_KEY_ID], &[])));
    let err = env
        .at(server.source(), "2026-11-06T00:00:00Z")
        .refresh(&client())
        .unwrap_err();
    assert_eq!(err.code(), "revocation-list-equivocation", "{err:?}");
    assert_eq!(fs::read(&cache).unwrap(), b"{");
}

#[test]
fn a_damaged_cache_and_a_damaged_floor_refuse_the_refresh() {
    let env = Env::new();
    let server = env.warm(env.list(ISSUED, EXPIRES, &[], &[]));
    let cache = env.state.path().join("revocations.json");
    fs::write(&cache, b"{").unwrap();
    fs::write(env.state.path().join("revocations.floor"), b"{").unwrap();
    let err = env
        .at(server.source(), "2026-11-06T00:00:00Z")
        .refresh(&client())
        .unwrap_err();
    assert_eq!(err.code(), "revocation-cache-invalid", "{err:?}");
    let shown = err.to_string();
    assert!(shown.contains("remove both files"), "{shown}");
    assert!(shown.contains("revocations.json"), "{shown}");
    assert!(shown.contains("revocations.floor"), "{shown}");
    assert!(
        !shown.contains(env.state.path().to_str().unwrap()),
        "path leaked: {shown}"
    );
    assert_eq!(fs::read(&cache).unwrap(), b"{");
}

/// A floor file `issued` at `ISSUED` with the given hash text.
fn floor_text(sha256: &str) -> String {
    format!(r#"{{"schema_version":1,"issued":"{ISSUED}","sha256":"{sha256}"}}"#)
}

fn is_lower_hex_64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[test]
fn a_floor_with_a_malformed_hash_is_rebuilt_by_a_verified_refresh_of_the_same_list() {
    let env = Env::new();
    let server = env.warm(env.list(ISSUED, EXPIRES, &[], &[]));
    let floor = env.state.path().join("revocations.floor");
    fs::write(&floor, floor_text("not-a-hash")).unwrap();
    env.at(server.source(), "2026-11-06T00:00:00Z")
        .refresh(&client())
        .unwrap();
    let rebuilt = fs::read_to_string(&floor).unwrap();
    let doc: serde_json::Value = serde_json::from_str(&rebuilt).unwrap();
    assert!(
        is_lower_hex_64(doc["sha256"].as_str().unwrap()),
        "{rebuilt}"
    );
}

#[test]
fn a_floor_that_is_valid_but_over_the_cap_is_damaged_and_rebuilt() {
    let env = Env::new();
    let server = env.warm(env.list(ISSUED, EXPIRES, &[], &[]));
    let floor = env.state.path().join("revocations.floor");
    // Valid apart from its size, and newer than the list: if it were read, the refresh
    // would fail as rollback. Its cap makes it damaged, so the cache bounds the refresh.
    let valid = fs::read_to_string(&floor).unwrap();
    let newer = valid.replace(ISSUED, "2026-11-05T00:00:00Z");
    assert_ne!(newer, valid);
    fs::write(&floor, format!("{newer}{}", " ".repeat(8192))).unwrap();
    env.at(server.source(), "2026-11-06T00:00:00Z")
        .refresh(&client())
        .unwrap();
    assert_eq!(fs::read_to_string(&floor).unwrap(), valid);
}

#[cfg(unix)]
#[test]
fn a_floor_that_is_not_a_regular_file_fails_with_a_floor_only_recovery_and_no_block() {
    for kind in ["fifo", "dir"] {
        let env = Env::new();
        let server = env.warm(env.list(ISSUED, EXPIRES, &[], &[]));
        let floor = env.state.path().join("revocations.floor");
        fs::remove_file(&floor).unwrap();
        if kind == "fifo" {
            let made = std::process::Command::new("mkfifo")
                .arg(&floor)
                .status_fenced()
                .unwrap();
            assert!(made.success(), "mkfifo failed");
        } else {
            fs::create_dir(&floor).unwrap();
        }
        let refreshed = env.at(server.source(), "2026-11-06T00:00:00Z");
        let err = refreshed.refresh(&client()).unwrap_err();
        assert_eq!(err.code(), "revocation-cache-invalid", "{kind}: {err:?}");
        let shown = err.to_string();
        assert!(
            shown.contains("remove revocations.floor only"),
            "{kind}: {shown}"
        );
        assert!(!shown.contains("revocations.json"), "{kind}: {shown}");
        assert!(
            !shown.contains(env.state.path().to_str().unwrap()),
            "{kind}: path leaked: {shown}"
        );
        // The cache is fine and the floor stays as it was.
        assert!(env.offline("2026-11-06T00:00:00Z").cached().is_ok());
        assert!(!floor.is_file(), "{kind}");
        if kind == "fifo" {
            fs::remove_file(&floor).unwrap();
        } else {
            fs::remove_dir(&floor).unwrap();
        }
        refreshed.refresh(&client()).unwrap();
        assert!(floor.is_file(), "{kind}");
    }
}

#[test]
fn a_refresh_whose_cache_write_fails_after_the_floor_write_keeps_the_new_floor() {
    let env = Env::new();
    let older = env.list("2026-10-20T00:00:00Z", "2026-11-19T00:00:00Z", &[], &[]);
    let _old = env.warm(older);
    let cache = env.state.path().join("revocations.json");
    let old_cache = fs::read(&cache).unwrap();
    let older_server = ListServer::start(Some(env.list(
        "2026-10-20T00:00:00Z",
        "2026-11-19T00:00:00Z",
        &[],
        &[],
    )));
    // A directory at the cache path: the cache reads as damaged, the floor
    // write succeeds and the cache write fails.
    fs::remove_file(&cache).unwrap();
    fs::create_dir(&cache).unwrap();
    let newer = ListServer::start(Some(env.list(ISSUED, EXPIRES, &[OLD_KEY_ID], &[])));
    let err = env
        .at(newer.source(), FETCHED)
        .refresh(&client())
        .unwrap_err();
    assert_eq!(err.code(), "revocation-cache-invalid", "{err:?}");
    let floor: serde_json::Value =
        serde_json::from_slice(&fs::read(env.state.path().join("revocations.floor")).unwrap())
            .unwrap();
    assert_eq!(floor["issued"], ISSUED);
    // The obstacle goes away and the cache is the older verified list again.
    fs::remove_dir(&cache).unwrap();
    fs::write(&cache, &old_cache).unwrap();
    // Offline use and spawn read the cache alone and keep the older list.
    let offline = env.offline(FETCHED).cached().unwrap();
    assert!(!offline.list.revokes_key(OLD_KEY_ID));
    // An older list fails as rollback: a verified newer list exists.
    let err = env
        .at(older_server.source(), FETCHED)
        .refresh(&client())
        .unwrap_err();
    assert_eq!(err.code(), "revocation-list-rollback", "{err:?}");
    // The same list succeeds and writes the cache.
    let current = env.at(newer.source(), FETCHED).refresh(&client()).unwrap();
    assert!(current.list.revokes_key(OLD_KEY_ID));
    assert!(
        env.offline(FETCHED)
            .cached()
            .unwrap()
            .list
            .revokes_key(OLD_KEY_ID)
    );
}

#[test]
fn a_refresh_retried_after_an_interrupted_write_succeeds() {
    // The floor was written and the cache was not: the cache still holds the older list.
    let env = Env::new();
    let older = env.list("2026-10-20T00:00:00Z", "2026-11-19T00:00:00Z", &[], &[]);
    let _old = env.warm(older);
    let cache = env.state.path().join("revocations.json");
    let old_cache = fs::read(&cache).unwrap();
    let server = ListServer::start(Some(env.list(ISSUED, EXPIRES, &[], &[])));
    env.at(server.source(), FETCHED).refresh(&client()).unwrap();
    fs::write(&cache, old_cache).unwrap();
    env.at(server.source(), FETCHED).refresh(&client()).unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&fs::read(&cache).unwrap()).unwrap();
    assert_eq!(doc["schema_version"], 1);
    assert!(
        doc["statement"].as_str().unwrap().contains(ISSUED),
        "the retry did not store the newer list"
    );
}

#[test]
fn the_first_refresh_with_no_cache_and_no_floor_accepts_any_list() {
    let env = Env::new();
    let server = ListServer::start(Some(env.list(ISSUED, EXPIRES, &[], &[])));
    env.at(server.source(), FETCHED).refresh(&client()).unwrap();
    assert!(env.state.path().join("revocations.floor").exists());
}

#[test]
fn k6_a_withheld_list_fails_the_refresh() {
    let env = Env::new();
    let server = ListServer::start(None);
    let err = env
        .at(server.source(), FETCHED)
        .refresh(&client())
        .unwrap_err();
    assert!(matches!(err, RevocationError::Fetch(_)), "{err:?}");
    assert_eq!(err.code(), "revocation-list-unavailable");
}

#[test]
fn a_newer_list_replaces_the_cache() {
    let env = Env::new();
    let server = env.warm(env.list(ISSUED, EXPIRES, &[], &[]));
    server.serve(Some(env.list(
        "2026-11-20T00:00:00Z",
        "2026-12-20T00:00:00Z",
        &[OLD_KEY_ID],
        &[],
    )));
    env.at(server.source(), "2026-12-01T00:00:00Z")
        .refresh(&client())
        .unwrap();
    let current = env.offline("2026-12-10T00:00:00Z").cached().unwrap();
    assert!(current.list.revokes_key(OLD_KEY_ID));
    assert_eq!(current.fetched_at.as_deref(), Some("2026-12-01T00:00:00Z"));
    assert_eq!(current.notices, vec![]);
}

fn wrong_artifact_type(m: &mut Manifest) {
    m.artifact_type = Some("application/vnd.slopvac.plugin.data.v1".into());
}
fn extra_layer(m: &mut Manifest) {
    m.layers
        .push(Descriptor::for_bytes("application/octet-stream", b"{}"));
}
fn no_signature_layer(m: &mut Manifest) {
    m.layers.retain(|l| l.media_type != MEDIA_MINISIG);
}
fn two_list_layers(m: &mut Manifest) {
    for l in &mut m.layers {
        l.media_type = MEDIA_REVOCATIONS.into();
    }
}
fn two_signature_layers(m: &mut Manifest) {
    for l in &mut m.layers {
        l.media_type = MEDIA_MINISIG.into();
    }
}

type Edit = fn(&mut Manifest);

#[test]
fn a_correctly_signed_list_in_a_malformed_artifact_is_refused_and_the_cache_kept() {
    assert_ne!(
        ARTIFACT_TYPE_REVOCATIONS,
        "application/vnd.slopvac.plugin.data.v1"
    );
    let edits: [(&str, Edit); 5] = [
        ("wrong artifact type", wrong_artifact_type),
        ("extra layer", extra_layer),
        ("no signature layer", no_signature_layer),
        ("two list layers", two_list_layers),
        ("two signature layers", two_signature_layers),
    ];
    for (what, edit) in edits {
        let env = Env::new();
        let digest = Digest::of(b"bad").to_string();
        let server = env.warm(env.list(ISSUED, EXPIRES, &[], &[&digest]));
        server.serve_edited(
            env.list("2026-11-05T00:00:00Z", "2026-12-05T00:00:00Z", &[], &[]),
            edit,
        );
        let err = env
            .at(server.source(), "2026-11-06T00:00:00Z")
            .refresh(&client())
            .unwrap_err();
        assert!(matches!(err, RevocationError::Layout(_)), "{what}: {err:?}");
        let current = env.offline("2026-11-06T00:00:00Z").cached().unwrap();
        assert!(current.list.revokes_digest(&digest), "{what}");
        assert_eq!(current.fetched_at.as_deref(), Some(FETCHED), "{what}");
    }
}

#[test]
fn k6_a_refresh_compares_and_replaces_under_the_cache_lock() {
    // A refresh with an older list waits for the lock, then compares against
    // what is cached by then, not what was cached when it started.
    let env = Env::new();
    env.warm(env.list(ISSUED, EXPIRES, &[], &[]));
    let older = ListServer::start(Some(env.list(
        "2026-10-31T00:00:00Z",
        "2026-11-30T00:00:00Z",
        &[],
        &[],
    )));
    // The cache file another process would write for a newer list.
    let newer_state = support::scratch();
    let newer = ListServer::start(Some(env.list(
        "2026-11-05T00:00:00Z",
        "2026-12-05T00:00:00Z",
        &[OLD_KEY_ID],
        &[],
    )));
    Revocations::new(
        newer_state.path(),
        vec![env.root.public()],
        newer.source(),
        "2026-11-06T00:00:00Z",
    )
    .unwrap()
    .refresh(&client())
    .unwrap();
    let newer_cache = fs::read(newer_state.path().join("revocations.json")).unwrap();

    let revs = env.at(older.source(), "2026-11-06T00:00:00Z");
    let held = revs.lock().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            tx.send(revs.refresh(&client())).unwrap();
        });
        assert!(
            rx.recv_timeout(Duration::from_millis(400)).is_err(),
            "the refresh replaced the cache while the lock was held"
        );
        fs::write(revs.cache_file(), &newer_cache).unwrap();
        drop(held);
        let got = rx.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(
            matches!(got, Err(RevocationError::Rollback { .. })),
            "{got:?}"
        );
    });
    let current = env.offline("2026-11-06T00:00:00Z").cached().unwrap();
    assert_eq!(current.list.issued(), Some("2026-11-05T00:00:00Z"));
}

fn edit_cache(path: &Path, from: &str, to: &str) {
    let text = fs::read_to_string(path).unwrap();
    assert!(text.contains(from), "cache does not contain {from}");
    fs::write(path, text.replace(from, to)).unwrap();
}

const EQ_ROOT_PUB: &str = include_str!("../fixtures/revoke/equivocation.root.pub");
const EQ_A: &[u8] = include_bytes!("../fixtures/revoke/equivocation.a.json");
const EQ_A_SIG: &str = include_str!("../fixtures/revoke/equivocation.a.minisig");
const EQ_B: &[u8] = include_bytes!("../fixtures/revoke/equivocation.b.json");
const EQ_B_SIG: &str = include_str!("../fixtures/revoke/equivocation.b.minisig");

#[test]
fn k6_a_different_list_with_the_same_issued_time_is_refused_and_the_cache_kept() {
    // Two authentic root-signed lists with one `issued` time: `a` revokes a
    // digest, `b` revokes nothing. `b` must not undo `a`.
    let state = support::scratch();
    let server = ListServer::start(Some(Signed {
        statement: EQ_A.to_vec(),
        minisig: EQ_A_SIG.into(),
    }));
    let at = |source: Reference, now: &str| {
        Revocations::new(state.path(), vec![key(EQ_ROOT_PUB)], source, now).unwrap()
    };
    at(server.source(), "2026-11-13T00:00:00Z")
        .refresh(&client())
        .unwrap();

    server.serve(Some(Signed {
        statement: EQ_B.to_vec(),
        minisig: EQ_B_SIG.into(),
    }));
    let err = at(server.source(), "2026-11-14T00:00:00Z")
        .refresh(&client())
        .unwrap_err();
    assert!(
        matches!(err, RevocationError::Equivocation { .. }),
        "{err:?}"
    );
    assert_eq!(err.code(), "revocation-list-equivocation");
    let current = at(offline_source(), "2026-11-14T00:00:00Z")
        .cached()
        .unwrap();
    assert!(current.list.revokes_digest(REVOKED_DIGEST));
    assert_eq!(current.fetched_at.as_deref(), Some("2026-11-13T00:00:00Z"));

    // The identical list again is a plain refresh.
    server.serve(Some(Signed {
        statement: EQ_A.to_vec(),
        minisig: EQ_A_SIG.into(),
    }));
    at(server.source(), "2026-11-15T00:00:00Z")
        .refresh(&client())
        .unwrap();
    let current = at(offline_source(), "2026-11-15T00:00:00Z")
        .cached()
        .unwrap();
    assert!(current.list.revokes_digest(REVOKED_DIGEST));
    assert_eq!(current.fetched_at.as_deref(), Some("2026-11-15T00:00:00Z"));
}

#[test]
fn a_tampered_cache_fails_closed_and_a_refresh_repairs_it() {
    let env = Env::new();
    let digest = Digest::of(b"bad").to_string();
    let server = env.warm(env.list(ISSUED, EXPIRES, &[], &[&digest]));
    let revs = env.offline("2026-11-02T00:00:00Z");
    // Remove the revoked digest from the cached statement.
    edit_cache(&revs.cache_file(), &format!("\\\"{digest}\\\""), "");
    let err = revs.cached().unwrap_err();
    assert!(
        matches!(err, RevocationError::CacheInvalid { .. }),
        "{err:?}"
    );
    assert_eq!(err.code(), "revocation-cache-invalid");
    // `Debug` of the error names the cache file as `<external>/<file name>`, never in full.
    let cache = revs.cache_file();
    let debug = format!("{err:?}");
    assert!(!debug.contains(&*cache.to_string_lossy()), "{debug}");

    env.at(server.source(), "2026-11-02T00:00:00Z")
        .refresh(&client())
        .unwrap();
    assert!(revs.cached().unwrap().list.revokes_digest(&digest));
}

#[test]
fn a_cache_that_is_not_a_cache_file_fails_closed() {
    let env = Env::new();
    env.warm(env.list(ISSUED, EXPIRES, &[], &[]));
    let revs = env.offline("2026-11-02T00:00:00Z");
    for body in ["", "{}", "not json", "{\"schema_version\":1}"] {
        fs::write(revs.cache_file(), body).unwrap();
        assert!(
            matches!(revs.cached(), Err(RevocationError::CacheInvalid { .. })),
            "{body:?}"
        );
    }
}

/// The cache holds a statement the root signed that the strict parser rejects. The message
/// gives a fixed phrase and holds no text from the statement.
#[test]
fn a_root_signed_but_invalid_cache_reports_a_fixed_reason() {
    let env = Env::new();
    env.warm(env.list(ISSUED, EXPIRES, &[], &[]));
    let revs = env.offline("2026-11-02T00:00:00Z");
    let bytes = format!(
        "{{\"digests\":[],\"expires\":\"{EXPIRES}\",\"extra\u{202e}\\\\##[x\":1,\"issued\":\"{ISSUED}\",\"keys\":[],\"schema_version\":1,\"type\":\"revocations\"}}"
    );
    let signed = Signed::by(&env.root, bytes.clone().into_bytes());
    let doc = serde_json::json!({
        "schema_version": 1,
        "fetched_at": FETCHED,
        "statement": bytes,
        "minisig": signed.minisig,
    });
    fs::write(revs.cache_file(), doc.to_string()).unwrap();
    let msg = revs.cached().unwrap_err().to_string();
    assert!(
        msg.ends_with(
            "is damaged: the revocation list is invalid: the signed statement is invalid: a field is missing, unknown, or of the wrong type or value; run an online sync to replace it"
        ),
        "{msg}"
    );
    // The cache path is in `msg`, so check the hostile key's own markers, not the word "extra".
    assert!(!msg.contains('\u{202e}'), "{msg}");
    assert!(!msg.contains("##[x"), "{msg}");
}

/// A path-valued string in the numeric `schema_version` field is quoted by the JSON parser. The
/// error holds a fixed reason, so `{:?}` shows neither the cache location nor that path.
#[test]
fn a_path_quoted_by_the_cache_parser_does_not_reach_debug() {
    let env = Env::new();
    env.warm(env.list(ISSUED, EXPIRES, &[], &[]));
    let revs = env.offline("2026-11-02T00:00:00Z");
    let quoted = "/home/victim/.secret/plugins";
    let doc = format!("{{\"schema_version\":\"{quoted}\",\"fetched_at\":\"{FETCHED}\"}}");
    fs::write(revs.cache_file(), doc).unwrap();
    let err = revs.cached().unwrap_err();
    assert!(
        matches!(err, RevocationError::CacheInvalid { .. }),
        "{err:?}"
    );
    let debug = format!("{err:?}");
    let location = revs.cache_file();
    let dir = location.parent().unwrap().to_str().unwrap();
    assert!(!debug.contains(dir), "{debug}");
    assert!(!debug.contains(quoted), "{debug}");
}

#[test]
fn an_invalid_clock_is_refused() {
    let env = Env::new();
    let err = Revocations::new(env.state.path(), vec![], offline_source(), "yesterday")
        .err()
        .unwrap();
    assert!(matches!(err, RevocationError::Clock), "{err:?}");
}

#[test]
fn an_invalid_clock_never_echoes_the_caller_string() {
    let env = Env::new();
    let err = Revocations::new(
        env.state.path(),
        vec![],
        offline_source(),
        "/home/someone/secret-token",
    )
    .err()
    .unwrap();
    for shown in [err.to_string(), format!("{err:?}")] {
        assert!(!shown.contains("secret-token"), "{shown}");
    }
}

#[cfg(unix)]
#[test]
fn the_cache_is_private_to_the_user() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new();
    env.warm(env.list(ISSUED, EXPIRES, &[], &[]));
    let file = env.offline(FETCHED).cache_file();
    let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let dir = fs::metadata(file.parent().unwrap())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dir, 0o700);
}

// ---- Spawn check from the cache and status flags (TM-26) ----

fn targz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for (name, data) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        tar.append_data(&mut h, name, *data).unwrap();
    }
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&tar.into_inner().unwrap()).unwrap();
    enc.finish().unwrap()
}

fn install(dir: &Path, manifest: &str, key_id: &str) -> VerifiedPlugin {
    let out = extract_targz(
        targz(&[("plugin.py", b"print('hi')\n")]).as_slice(),
        dir,
        Limits::default(),
    )
    .unwrap();
    VerifiedPlugin {
        exec: slopvac_plugins::extract::ExecSource::Listed,
        name: "fake".into(),
        version: Some("1.0.0".into()),
        source: "oci:ghcr.io/acme/fake".into(),
        manifest: manifest_of(&out.root),
        root: out.root,
        tree: out.hash,
        manifest_digest: Some(manifest.into()),
        key_fingerprint: Some("f".repeat(64)),
        key_id: Some(key_id.into()),
        runtime: Ok(None),
        in_place: None,
    }
}

fn spec_for(vp: &VerifiedPlugin) -> PluginSpec {
    PluginSpec {
        name: vp.name.clone(),
        program: vp.root.join("plugin.py"),
        args: vec![],
        cwd: vp.root.clone(),
        declaration: PluginDeclaration {
            hooks: vec![],
            features: FeatureSet::default(),
            network: false,
        },
        path_env: std::env::join_paths([std::env::temp_dir()])
            .unwrap()
            .into_string()
            .unwrap(),
        env: vec![],
    }
}

/// The gate a run builds once: it reads the revocation cache at every check.
fn gate(env: &Env, vp: &VerifiedPlugin, now: &str) -> TrustGate {
    TrustGate::new(
        TrustStore::open(env.state.path().join("trust")),
        vec![],
        vec![vp.clone()],
    )
    .with_run_dir(env.state.path().join("runs"))
    .with_revocation_cache(env.offline(now))
}

/// `hashlib.sha256(b"plugin manifest")`.
const MANIFEST: &str = "sha256:342b51663477cd347b07bde625d035780b2d14e8f89b80e7bfc24ad9a28554e7";

#[test]
fn tm26_a_revocation_cached_after_the_gate_was_built_stops_the_same_gate() {
    let other = Digest::of(b"other").to_string();
    let cases: [(&str, &[&str], &[&str]); 2] = [
        ("digest", &[], &[MANIFEST]),
        ("key", &[NEW_KEY_ID], &[other.as_str()]),
    ];
    for (what, keys, digests) in cases {
        let env = Env::new();
        let trees = support::scratch();
        let vp = install(trees.path(), MANIFEST, NEW_KEY_ID);
        let spec = spec_for(&vp);
        let gate = gate(&env, &vp, "2026-11-02T00:00:00Z");
        let record = gate.record_trust(&vp, &spec, FETCHED).unwrap();
        gate.check(&spec).unwrap();

        env.warm(env.list(ISSUED, EXPIRES, keys, digests));
        assert_eq!(
            gate.state(&vp, &spec).unwrap().1,
            TrustState::Revoked,
            "{what}"
        );
        assert!(
            matches!(gate.check(&spec), Err(PluginError::Untrusted(_))),
            "{what}"
        );

        let list = env.offline(FETCHED).cached().unwrap().list;
        let want = if what == "digest" {
            Revoked::Digest(MANIFEST.into())
        } else {
            Revoked::Key(NEW_KEY_ID.into())
        };
        assert_eq!(list.flag(&record), Some(want), "{what}");
    }
}

#[test]
fn tm26_a_list_that_names_other_things_lets_the_plugin_run_and_flags_nothing() {
    let env = Env::new();
    let trees = support::scratch();
    let vp = install(trees.path(), MANIFEST, NEW_KEY_ID);
    let spec = spec_for(&vp);
    let other = Digest::of(b"other").to_string();
    env.warm(env.list(ISSUED, EXPIRES, &[OLD_KEY_ID], &[&other]));
    let gate = gate(&env, &vp, "2026-11-02T00:00:00Z");
    let record = gate.record_trust(&vp, &spec, FETCHED).unwrap();
    gate.check(&spec).unwrap();
    let list = env.offline(FETCHED).cached().unwrap().list;
    assert_eq!(list.flag(&record), None);
}

#[test]
fn tm27_an_expired_cache_still_revokes_a_trusted_plugin() {
    let env = Env::new();
    let trees = support::scratch();
    let vp = install(trees.path(), MANIFEST, NEW_KEY_ID);
    let spec = spec_for(&vp);
    let gate = gate(&env, &vp, "2027-06-01T00:00:00Z");
    gate.record_trust(&vp, &spec, FETCHED).unwrap();
    gate.check(&spec).unwrap();
    env.warm(env.list(ISSUED, EXPIRES, &[], &[MANIFEST]));
    assert_eq!(gate.state(&vp, &spec).unwrap().1, TrustState::Revoked);
}

#[test]
fn a_cache_tampered_after_the_gate_was_built_refuses_the_spawn() {
    let env = Env::new();
    let trees = support::scratch();
    let vp = install(trees.path(), MANIFEST, NEW_KEY_ID);
    let spec = spec_for(&vp);
    env.warm(env.list(ISSUED, EXPIRES, &[], &[MANIFEST]));
    let gate = gate(&env, &vp, FETCHED);
    gate.record_trust(&vp, &spec, FETCHED).unwrap();
    edit_cache(
        &env.offline(FETCHED).cache_file(),
        &format!("\\\"{MANIFEST}\\\""),
        "",
    );
    assert!(matches!(
        gate.state(&vp, &spec),
        Err(TrustError::Revocation(RevocationError::CacheInvalid { .. }))
    ));
    assert!(matches!(gate.check(&spec), Err(PluginError::Untrusted(_))));
}

// ---- Rotation (section 5.3) ----

fn proof<'a>(old_sig: &'a str, new_sig: &'a str, new_key: &'a PublicKey) -> RotationProof<'a> {
    RotationProof {
        statement: ROTATION,
        old_signature: old_sig,
        new_signature: new_sig,
        new_key,
    }
}

#[test]
fn a_rotation_signed_by_the_old_and_the_new_key_verifies() {
    let new = key(NEW_PUB);
    let st = verify_rotation(
        &proof(ROTATION_OLD_SIG, ROTATION_NEW_SIG, &new),
        "ghcr.io",
        "acme",
        &key(OLD_PUB),
        None,
    )
    .unwrap();
    assert_eq!(st.old_key_id, OLD_KEY_ID);
    assert_eq!(st.new_key_id, NEW_KEY_ID);
    assert_eq!(st.new_key, NEW_PUB.lines().nth(1).unwrap());
    assert_eq!(st.not_before, "2026-11-10T00:00:00Z");
}

#[test]
fn a_rotation_missing_either_signature_is_refused() {
    let new = key(NEW_PUB);
    let old = key(OLD_PUB);
    for (what, old_sig, new_sig) in [
        ("old signature only", ROTATION_OLD_SIG, ROTATION_OLD_SIG),
        ("new signature only", ROTATION_NEW_SIG, ROTATION_NEW_SIG),
        ("signatures swapped", ROTATION_NEW_SIG, ROTATION_OLD_SIG),
    ] {
        let err = verify_rotation(
            &proof(old_sig, new_sig, &new),
            "ghcr.io",
            "acme",
            &old,
            None,
        )
        .unwrap_err();
        assert_eq!(err, SignError::BadSignature, "{what}");
    }
}

#[test]
fn a_rotation_for_another_namespace_or_key_is_refused() {
    let new = key(NEW_PUB);
    let old = key(OLD_PUB);
    let p = proof(ROTATION_OLD_SIG, ROTATION_NEW_SIG, &new);
    assert!(matches!(
        verify_rotation(&p, "ghcr.io", "other", &old, None),
        Err(SignError::Mismatch(_))
    ));
    // The pin holds a key the statement does not name as old.
    assert!(matches!(
        verify_rotation(&p, "ghcr.io", "acme", &key(ROOT_PUB), None),
        Err(SignError::KeyNotPinned { .. })
    ));
    // The offered new key is not the one the statement names.
    let wrong_new = key(ROOT_PUB);
    assert!(matches!(
        verify_rotation(
            &proof(ROTATION_OLD_SIG, ROTATION_NEW_SIG, &wrong_new),
            "ghcr.io",
            "acme",
            &old,
            None
        ),
        Err(SignError::Mismatch(_))
    ));
}

/// Re-label `raw` (algorithm, key id, key) with `id`, the 8 bytes at 2..10.
fn with_key_id(mut raw: Vec<u8>, id: &[u8]) -> Vec<u8> {
    raw[2..10].copy_from_slice(id);
    raw
}

#[test]
fn k5_a_different_key_that_claims_the_new_key_id_cannot_complete_a_rotation() {
    // A minisign key id is unsigned metadata: an attacker can give their own key
    // the new key's id and re-label their signature to match. The statement
    // binds the whole new key, so the substitute is refused.
    let genuine = STANDARD.decode(NEW_PUB.lines().nth(1).unwrap()).unwrap();
    let id = &genuine[2..10];
    let attacker = Root::new();
    let forged_key =
        PublicKey::from_base64(&STANDARD.encode(with_key_id(attacker.raw(), id))).unwrap();
    assert_eq!(forged_key.key_id(), NEW_KEY_ID);
    let mut lines: Vec<String> = attacker.sign(ROTATION).lines().map(str::to_owned).collect();
    lines[1] = STANDARD.encode(with_key_id(STANDARD.decode(&lines[1]).unwrap(), id));
    let forged_sig = lines.join("\n") + "\n";

    let err = verify_rotation(
        &proof(ROTATION_OLD_SIG, &forged_sig, &forged_key),
        "ghcr.io",
        "acme",
        &key(OLD_PUB),
        None,
    )
    .unwrap_err();
    assert!(matches!(err, SignError::Mismatch(_)), "{err:?}");
}

#[test]
fn a_rotation_must_be_newer_than_the_pins_not_before() {
    let new = key(NEW_PUB);
    let old = key(OLD_PUB);
    let p = proof(ROTATION_OLD_SIG, ROTATION_NEW_SIG, &new);
    for (floor, ok) in [
        ("2026-11-09T23:59:59Z", true),
        ("2026-11-10T00:00:00Z", false),
        ("2026-12-01T00:00:00Z", false),
    ] {
        let got = verify_rotation(&p, "ghcr.io", "acme", &old, Some(floor));
        if ok {
            got.unwrap();
        } else {
            assert!(
                matches!(got, Err(SignError::Rollback(_))),
                "{floor}: {got:?}"
            );
        }
    }
}

fn pinned_ids(store: &TrustStore) -> Vec<String> {
    store.pinned_map().unwrap()[&PinScope::new("ghcr.io", "acme")]
        .iter()
        .map(PublicKey::key_id)
        .collect()
}

#[test]
fn rotation_replaces_the_pin_and_sets_its_not_before() {
    let state = support::scratch();
    let store = TrustStore::open(state.path());
    store
        .pin_key(&PinScope::new("ghcr.io", "acme"), &key(OLD_PUB), FETCHED)
        .unwrap();
    let new = key(NEW_PUB);
    let pin = store
        .rotate_key(
            &PinScope::new("ghcr.io", "acme"),
            &proof(ROTATION_OLD_SIG, ROTATION_NEW_SIG, &new),
            &RevocationList::default(),
            "2026-11-14T00:00:00Z",
        )
        .unwrap();
    assert_eq!(pin.fingerprint, new.fingerprint());
    assert_eq!(pin.not_before.as_deref(), Some("2026-11-10T00:00:00Z"));
    assert_eq!(pinned_ids(&store), vec![NEW_KEY_ID.to_owned()]);

    // The same statement again no longer names the pinned key as the old one.
    let again = store.rotate_key(
        &PinScope::new("ghcr.io", "acme"),
        &proof(ROTATION_OLD_SIG, ROTATION_NEW_SIG, &new),
        &RevocationList::default(),
        "2026-11-15T00:00:00Z",
    );
    assert!(
        matches!(
            again,
            Err(TrustError::Rotation(SignError::KeyNotPinned { .. }))
        ),
        "{again:?}"
    );
}

/// Damage that a read of only the pin a change touches does not see.
#[derive(Debug, Clone, Copy)]
enum Hidden {
    /// A trust record whose hash is not a content hash.
    RecordHash,
    /// A pin for `registry.example/other` whose key is not a minisign public key.
    PinKeyInAnotherScope,
}

impl Hidden {
    /// The fixed phrase that names the damage.
    fn phrase(self) -> &'static str {
        match self {
            Self::RecordHash => "a trust record holds a hash that is not a content hash",
            Self::PinKeyInAnotherScope => "a key pin holds a key that is not a minisign public key",
        }
    }

    /// Add the damage to the store file in `state` and return the bytes it now holds.
    fn apply(self, state: &Path) -> Vec<u8> {
        let file = state.join("trust.json");
        let mut doc: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        let map = doc.as_object_mut().unwrap();
        match self {
            Self::RecordHash => map
                .entry("records")
                .or_insert_with(|| serde_json::json!([]))
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({
                    "hash": "sha256:not-a-content-hash",
                    "name": "fmt",
                    "version": null,
                    "source": "test",
                    "key_fingerprint": null,
                    "declaration": {
                        "network": false,
                        "hooks": [],
                        "required_features": [],
                        "optional_features": []
                    },
                    "recorded_at": FETCHED
                })),
            Self::PinKeyInAnotherScope => map
                .entry("pins")
                .or_insert_with(|| serde_json::json!([]))
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({
                    "registry": "registry.example",
                    "namespace": "other",
                    "fingerprint": "0".repeat(64),
                    "key": "not-a-minisign-key",
                    "pinned_at": FETCHED
                })),
        }
        let bytes = serde_json::to_vec(&doc).unwrap();
        fs::write(&file, &bytes).unwrap();
        bytes
    }
}

/// `pin_key` and `rotate_key` read the whole store before they change it. Damage outside the
/// pair they change refuses the change as a damaged store, and the file keeps its bytes.
#[rstest::rstest]
#[case::pin_record_hash(Hidden::RecordHash, false)]
#[case::pin_key_in_another_scope(Hidden::PinKeyInAnotherScope, false)]
#[case::rotate_record_hash(Hidden::RecordHash, true)]
#[case::rotate_key_in_another_scope(Hidden::PinKeyInAnotherScope, true)]
fn a_change_to_one_pin_is_refused_when_the_store_is_damaged_elsewhere(
    #[case] damage: Hidden,
    #[case] rotate: bool,
) {
    let state = support::scratch();
    let store = TrustStore::open(state.path());
    let acme = PinScope::new("ghcr.io", "acme");
    store.pin_key(&acme, &key(OLD_PUB), FETCHED).unwrap();
    let before = damage.apply(state.path());

    let new = key(NEW_PUB);
    let err = if rotate {
        store
            .rotate_key(
                &acme,
                &proof(ROTATION_OLD_SIG, ROTATION_NEW_SIG, &new),
                &RevocationList::default(),
                "2026-11-14T00:00:00Z",
            )
            .map(|_| ())
            .unwrap_err()
    } else {
        store
            .pin_key(&PinScope::new("ghcr.io", "beta"), &new, FETCHED)
            .map(|_| ())
            .unwrap_err()
    };

    match &err {
        TrustError::Corrupt { why, .. } => assert_eq!(why, damage.phrase()),
        other => panic!("not a damaged store: {other:?}"),
    }
    assert_eq!(fs::read(state.path().join("trust.json")).unwrap(), before);
}

#[test]
fn rotation_needs_an_existing_pin() {
    let state = support::scratch();
    let store = TrustStore::open(state.path());
    let new = key(NEW_PUB);
    let err = store
        .rotate_key(
            &PinScope::new("ghcr.io", "acme"),
            &proof(ROTATION_OLD_SIG, ROTATION_NEW_SIG, &new),
            &RevocationList::default(),
            FETCHED,
        )
        .unwrap_err();
    assert!(matches!(err, TrustError::NotPinned { .. }), "{err:?}");
    assert!(store.pinned_map().unwrap().is_empty());
}

#[rstest::rstest]
#[case::core("core")]
#[case::first_party("slopvac")]
fn k13_a_rotation_for_a_reserved_namespace_is_refused_with_a_code(#[case] namespace: &str) {
    let state = support::scratch();
    let store = TrustStore::open(state.path());
    let new = key(NEW_PUB);
    let err = store
        .rotate_key(
            &PinScope::new("ghcr.io", namespace),
            &proof(ROTATION_OLD_SIG, ROTATION_NEW_SIG, &new),
            &RevocationList::default(),
            FETCHED,
        )
        .unwrap_err();
    assert!(
        matches!(&err, TrustError::ReservedNamespace { namespace: n } if n == namespace),
        "{err:?}"
    );
    assert_eq!(err.code(), Some("namespace-reserved"));
    assert!(
        !state.path().join("trust.json").exists(),
        "nothing was written"
    );
}

#[test]
fn k17_a_rotation_on_a_registry_without_the_pin_is_not_pinned() {
    let state = support::scratch();
    let store = TrustStore::open(state.path());
    let pinned_on = PinScope::new("registry-a.example", "acme");
    store.pin_key(&pinned_on, &key(OLD_PUB), FETCHED).unwrap();
    let new = key(NEW_PUB);
    let err = store
        .rotate_key(
            &PinScope::new("registry-b.example", "acme"),
            &proof(ROTATION_OLD_SIG, ROTATION_NEW_SIG, &new),
            &RevocationList::default(),
            "2026-11-14T00:00:00Z",
        )
        .unwrap_err();
    assert!(matches!(err, TrustError::NotPinned { .. }), "{err:?}");
    assert_eq!(
        store.pinned_map().unwrap()[&pinned_on][0].key_id(),
        OLD_KEY_ID
    );
}

#[test]
fn k5_a_revoked_old_key_cannot_rotate_to_a_new_one() {
    // The fixture list revokes the old key: whoever stole it cannot rotate away from it.
    let list = RevocationList::verify(LIST, LIST_SIG, &[key(ROOT_PUB)]).unwrap();
    let state = support::scratch();
    let store = TrustStore::open(state.path());
    store
        .pin_key(&PinScope::new("ghcr.io", "acme"), &key(OLD_PUB), FETCHED)
        .unwrap();
    let new = key(NEW_PUB);
    let err = store
        .rotate_key(
            &PinScope::new("ghcr.io", "acme"),
            &proof(ROTATION_OLD_SIG, ROTATION_NEW_SIG, &new),
            &list,
            "2026-11-14T00:00:00Z",
        )
        .unwrap_err();
    assert!(matches!(err, TrustError::Revoked(_)), "{err:?}");
    assert_eq!(pinned_ids(&store), vec![OLD_KEY_ID.to_owned()]);
}

/// A rotation statement written by hand, with `kind` and `schema` free.
fn rotation_doc(
    old: &PublicKey,
    new: &PublicKey,
    not_before: &str,
    kind: &str,
    schema: u32,
) -> Vec<u8> {
    format!(
        "{{\"namespace\":\"acme\",\"newKey\":\"{}\",\"newKeyId\":\"{}\",\"notBefore\":\"{not_before}\",\"oldKeyId\":\"{}\",\"schema_version\":{schema},\"type\":\"{kind}\"}}",
        new.to_base64(),
        new.key_id(),
        old.key_id()
    )
    .into_bytes()
}

fn rotate_with(
    store: &TrustStore,
    old: &Root,
    new: &Root,
    statement: &[u8],
    revoked: &RevocationList,
) -> Result<(), TrustError> {
    let (old_sig, new_sig) = (old.sign(statement), new.sign(statement));
    let new_key = new.public();
    let p = RotationProof {
        statement,
        old_signature: &old_sig,
        new_signature: &new_sig,
        new_key: &new_key,
    };
    store
        .rotate_key(
            &PinScope::new("ghcr.io", "acme"),
            &p,
            revoked,
            "2026-12-31T00:00:00Z",
        )
        .map(drop)
}

fn rotate(store: &TrustStore, old: &Root, new: &Root, not_before: &str) -> Result<(), TrustError> {
    let statement = rotation_doc(&old.public(), &new.public(), not_before, "rotation", 1);
    rotate_with(store, old, new, &statement, &RevocationList::default())
}

fn pinned_store(key: &Root) -> (support::Scratch, TrustStore) {
    let state = support::scratch();
    let store = TrustStore::open(state.path());
    store
        .pin_key(&PinScope::new("ghcr.io", "acme"), &key.public(), FETCHED)
        .unwrap();
    (state, store)
}

#[test]
fn k5_a_rotation_to_a_revoked_key_is_refused_and_the_pin_kept() {
    let (a, b, root) = (Root::new(), Root::new(), Root::new());
    let (_state, store) = pinned_store(&a);
    let id = b.public().key_id();
    let signed = Signed::by(
        &root,
        list_json("2026-11-12T00:00:00Z", "2026-12-12T00:00:00Z", &[&id], &[]),
    );
    let list =
        RevocationList::verify(&signed.statement, &signed.minisig, &[root.public()]).unwrap();
    let statement = rotation_doc(
        &a.public(),
        &b.public(),
        "2026-11-10T00:00:00Z",
        "rotation",
        1,
    );
    let err = rotate_with(&store, &a, &b, &statement, &list).unwrap_err();
    assert!(matches!(err, TrustError::Revoked(_)), "{err:?}");
    assert_eq!(pinned_ids(&store), vec![a.public().key_id()]);
}

#[test]
fn a_signed_statement_that_is_not_a_version_1_rotation_is_refused_and_the_pin_kept() {
    let (a, b) = (Root::new(), Root::new());
    let (_state, store) = pinned_store(&a);
    for (kind, schema) in [("revocations", 1), ("rotation", 2), ("rotation", 0)] {
        let statement = rotation_doc(
            &a.public(),
            &b.public(),
            "2026-11-10T00:00:00Z",
            kind,
            schema,
        );
        let err = rotate_with(&store, &a, &b, &statement, &RevocationList::default()).unwrap_err();
        assert!(
            matches!(err, TrustError::Rotation(SignError::InvalidStatement(_))),
            "{kind} {schema}: {err:?}"
        );
        assert_eq!(pinned_ids(&store), vec![a.public().key_id()]);
    }
}

#[test]
fn a_second_rotation_must_be_newer_than_the_first() {
    let (a, b, c) = (Root::new(), Root::new(), Root::new());
    let (_state, store) = pinned_store(&a);
    rotate(&store, &a, &b, "2026-11-10T00:00:00Z").unwrap();

    for older in ["2026-11-10T00:00:00Z", "2026-11-01T00:00:00Z"] {
        let err = rotate(&store, &b, &c, older).unwrap_err();
        assert!(
            matches!(err, TrustError::Rotation(SignError::Rollback(_))),
            "{older}: {err:?}"
        );
    }
    rotate(&store, &b, &c, "2026-11-10T00:00:01Z").unwrap();
    assert_eq!(pinned_ids(&store), vec![c.public().key_id()]);
}

/// A signed statement the strict parser rejects: the error gives a fixed phrase and holds no
/// text from the statement, so the field name that the root signed never reaches the output.
#[test]
fn an_unknown_field_name_in_a_signed_list_is_not_shown() {
    let root = Root::new();
    let (i, e) = ("2026-11-12T00:00:00Z", "2026-12-12T00:00:00Z");
    // Canonical order: digests, expires, extra..., issued, keys. The name holds
    // U+202E, a literal backslash and a legacy runner command.
    let bytes = format!(
        "{{\"digests\":[],\"expires\":\"{e}\",\"extra\u{202e}\\\\##[x\":1,\"issued\":\"{i}\",\"keys\":[],\"schema_version\":1,\"type\":\"revocations\"}}"
    )
    .into_bytes();
    let signed = Signed::by(&root, bytes);
    let err =
        RevocationList::verify(&signed.statement, &signed.minisig, &[root.public()]).unwrap_err();
    let msg = err.to_string();
    assert_eq!(
        msg,
        "the revocation list is invalid: the signed statement is invalid: a field is missing, unknown, or of the wrong type or value"
    );
    assert!(!msg.contains("extra"), "{msg}");
}

#[test]
fn the_revocation_root_defaults_to_the_compiled_release_key() {
    let dir = support::scratch();
    let revocations =
        Revocations::with_compiled_root(dir.path(), offline_source(), FETCHED).unwrap();
    let ids: Vec<String> = revocations.roots().iter().map(PublicKey::key_id).collect();
    assert_eq!(ids, ["781110D6C6884D0E"]);
}

// ---- The publisher script ----

/// The list `scripts/revocation_list.py render` prints at `now`, for `days` days.
fn rendered_by_the_publisher(now: &str, days: u32) -> Vec<u8> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/revocation_list.py");
    let out = std::process::Command::new("python3")
        .arg(script)
        .args(["render", "--now", now, "--days", &days.to_string()])
        .output_fenced()
        .expect("python3 runs the publisher script");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

#[test]
fn the_verifier_accepts_the_list_the_publisher_script_renders() {
    let bytes = rendered_by_the_publisher("2026-11-17T05:17:42Z", 30);
    let root = Root::new();
    let minisig = root.sign(&bytes);
    let list = RevocationList::verify(&bytes, &minisig, &[root.public()]).unwrap();
    assert_eq!(list.issued(), Some("2026-11-17T05:17:42Z"));
    assert_eq!(list.expires(), Some("2026-12-17T05:17:42Z"));
    assert!(!list.revokes_key(OLD_KEY_ID));
    assert!(!list.revokes_digest(REVOKED_DIGEST));
}

// ---- The plugins key and the revocation root ----

#[test]
fn the_plugins_key_is_not_a_revocation_root() {
    let dir = support::scratch();
    let revocations =
        Revocations::with_compiled_root(dir.path(), offline_source(), FETCHED).unwrap();
    let ids: Vec<String> = revocations.roots().iter().map(PublicKey::key_id).collect();
    assert_eq!(ids, ["781110D6C6884D0E"]);
    assert!(!ids.contains(&plugins_key().unwrap().key_id()));
}

#[test]
fn a_list_naming_the_plugins_key_stops_a_plugin_signed_by_it() {
    let plugins_id = plugins_key().unwrap().key_id();
    let env = Env::new();
    let trees = support::scratch();
    let mut vp = install(trees.path(), MANIFEST, &plugins_id);
    vp.source = "oci:ghcr.io/slopvac/fake".into();
    let spec = spec_for(&vp);
    let gate = gate(&env, &vp, "2026-11-02T00:00:00Z");
    gate.record_trust(&vp, &spec, FETCHED).unwrap();
    gate.check(&spec).unwrap();

    env.warm(env.list(ISSUED, EXPIRES, &[plugins_id.as_str()], &[]));
    assert_eq!(gate.state(&vp, &spec).unwrap().1, TrustState::Revoked);
    assert!(matches!(gate.check(&spec), Err(PluginError::Untrusted(_))));
}

/// The manifest bytes of the fixture tree at `root`: the file when it exists, a native manifest
/// when it is absent, and a failed setup for any other error.
fn manifest_of(root: &Path) -> Vec<u8> {
    const NATIVE: &str = "schema_version = 3\nid = \"fake\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"code\"\n\n[plugin]\ncommand = \"plugin.py\"\nnetwork = false\nhooks = []\nfeatures = { required = [], optional = [] }\n";
    let read = fs::read(root.join("slopvac-plugin.toml"));
    if read
        .as_ref()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return NATIVE.as_bytes().to_vec();
    }
    read.expect("the fixture manifest is readable")
}

// ---- `plugins rotate` from files: the statement and both signatures, checked offline ----

const ACME: (&str, &str) = ("ghcr.io", "acme");

fn acme() -> PinScope {
    PinScope::new(ACME.0, ACME.1)
}

/// A scratch state directory with `old` pinned for `acme`, the three rotation files, and a
/// revocation cache signed by a test root that revokes `revoked` key ids.
struct Rotation {
    state: support::Scratch,
    root: Root,
}

impl Rotation {
    fn new(old: &PublicKey) -> Self {
        let r = Self {
            state: support::scratch(),
            root: Root::new(),
        };
        r.store().pin_key(&acme(), old, FETCHED).unwrap();
        r.files(
            ROTATION,
            ROTATION_OLD_SIG.as_bytes(),
            ROTATION_NEW_SIG.as_bytes(),
        );
        r
    }
    fn store(&self) -> TrustStore {
        TrustStore::open(self.state.path())
    }
    fn path(&self, name: &str) -> std::path::PathBuf {
        self.state.path().join(name)
    }
    fn files(&self, statement: &[u8], old_sig: &[u8], new_sig: &[u8]) {
        fs::write(self.path("rotation.json"), statement).unwrap();
        fs::write(self.path("old.minisig"), old_sig).unwrap();
        fs::write(self.path("new.minisig"), new_sig).unwrap();
    }
    fn revocations(&self) -> Revocations {
        Revocations::new(
            self.state.path(),
            vec![self.root.public()],
            offline_source(),
            "2026-11-14T00:00:00Z",
        )
        .unwrap()
    }
    /// Cache a list that revokes `keys`.
    fn cache(&self, keys: &[&str]) -> Revocations {
        let list = Signed::by(
            &self.root,
            list_json("2026-11-12T00:00:00Z", "2026-12-12T00:00:00Z", keys, &[]),
        );
        let revocations = self.revocations();
        let doc = serde_json::json!({
            "schema_version": 1,
            "fetched_at": "2026-11-13T00:00:00Z",
            "statement": String::from_utf8(list.statement).unwrap(),
            "minisig": list.minisig,
        });
        fs::write(revocations.cache_file(), doc.to_string()).unwrap();
        revocations
    }
    fn rotate(
        &self,
        fingerprint: &str,
        revocations: &Revocations,
    ) -> Result<slopvac_plugins::trust::Rotated, TrustError> {
        let (st, old, new) = (
            self.path("rotation.json"),
            self.path("old.minisig"),
            self.path("new.minisig"),
        );
        let files = RotationFiles {
            statement: NamedFile {
                path: &st,
                shown: "rotation.json",
            },
            old_signature: NamedFile {
                path: &old,
                shown: "old.minisig",
            },
            new_signature: NamedFile {
                path: &new,
                shown: "new.minisig",
            },
        };
        self.store().rotate_key_files(
            &acme(),
            fingerprint,
            &files,
            revocations,
            "2026-11-14T00:00:00Z",
        )
    }
    fn pinned_id(&self) -> String {
        self.store().pinned_map().unwrap()[&acme()][0].key_id()
    }
}

fn new_fp() -> String {
    key(NEW_PUB).fingerprint()
}

#[test]
fn k16_a_rotation_from_files_replaces_the_pin_and_records_its_not_before() {
    let r = Rotation::new(&key(OLD_PUB));
    let rotated = r.rotate(&new_fp(), &r.cache(&[])).unwrap();
    assert_eq!(rotated.old_fingerprint, key(OLD_PUB).fingerprint());
    assert_eq!(rotated.pin.fingerprint, new_fp());
    assert_eq!(
        rotated.pin.not_before.as_deref(),
        Some("2026-11-10T00:00:00Z")
    );
    assert_eq!(r.pinned_id(), NEW_KEY_ID);
}

#[rstest::rstest]
#[case::only_the_old_key_signs(ROTATION.to_vec(), ROTATION_OLD_SIG, ROTATION_OLD_SIG)]
#[case::only_the_new_key_signs(ROTATION.to_vec(), ROTATION_NEW_SIG, ROTATION_NEW_SIG)]
#[case::not_canonical([b" ", ROTATION].concat(), ROTATION_OLD_SIG, ROTATION_NEW_SIG)]
fn k18_a_rotation_that_does_not_verify_is_invalid_and_the_pin_kept(
    #[case] statement: Vec<u8>,
    #[case] old_sig: &str,
    #[case] new_sig: &str,
) {
    let r = Rotation::new(&key(OLD_PUB));
    r.files(&statement, old_sig.as_bytes(), new_sig.as_bytes());
    let err = r.rotate(&new_fp(), &r.cache(&[])).unwrap_err();
    assert_eq!(err.code(), Some("rotation-invalid"), "{err:?}");
    assert_eq!(r.pinned_id(), OLD_KEY_ID);
}

/// `ROTATION` with `from` replaced by `to`, once.
fn rotation_with(from: &str, to: &str) -> Vec<u8> {
    let text = std::str::from_utf8(ROTATION).unwrap();
    assert_eq!(text.matches(from).count(), 1, "{from}");
    text.replacen(from, to, 1).into_bytes()
}

/// Every text in the chain of `err`: its own text and each `source()`.
fn chain_texts(err: &dyn std::error::Error) -> Vec<String> {
    let mut texts = vec![err.to_string()];
    let mut next = err.source();
    while let Some(e) = next {
        texts.push(e.to_string());
        next = e.source();
    }
    texts
}

/// A statement that cannot be a rotation is refused with a fixed cause from the catalog. The
/// statement holds the marker `LEAKME`, and neither the refusal nor any `source()` quotes it,
/// so formatting the library error cannot print parser text.
#[rstest::rstest]
#[case::not_canonical(
    rotation_with("{\"namespace\"", "{\"zLEAKME\":1,\"namespace\""),
    "rotation refused: the signed statement is not canonical JSON: re-encoding differs"
)]
#[case::unknown_field(
    rotation_with("{\"namespace\"", "{\"LEAKME\":1,\"namespace\""),
    "rotation refused: the signed statement is invalid: not a version 1 rotation statement"
)]
#[case::wrong_type(
    rotation_with("\"schema_version\":1", "\"schema_version\":\"LEAKME\""),
    "rotation refused: the signed statement is invalid: not a version 1 rotation statement"
)]
#[case::malformed_new_key(
    rotation_with("RWQgs2tDrY1ip2l9SfL958lf2hmUP8UvS/k8OgururPoo9yB2P0Sidyx", "LEAKME"),
    "rotation refused: the signed statement is invalid: newKey is not a minisign public key"
)]
fn a_statement_that_is_not_a_rotation_is_refused_with_a_fixed_cause(
    #[case] statement: Vec<u8>,
    #[case] text: &str,
) {
    let r = Rotation::new(&key(OLD_PUB));
    r.files(
        &statement,
        ROTATION_OLD_SIG.as_bytes(),
        ROTATION_NEW_SIG.as_bytes(),
    );
    let err = r.rotate(&new_fp(), &r.cache(&[])).unwrap_err();
    assert_eq!(err.code(), Some("rotation-invalid"), "{err:?}");
    assert_eq!(err.to_string(), text);
    for shown in chain_texts(&err) {
        assert!(!shown.contains("LEAKME"), "{shown}");
    }
    assert!(!format!("{err:?}").contains("LEAKME"), "{err:?}");
    assert_eq!(r.pinned_id(), OLD_KEY_ID);
}

/// `text` padded to exactly `len` bytes inside its first line, the untrusted comment of a
/// `.minisig` file, so the signature still verifies.
fn padded_signature(text: &str, len: usize) -> Vec<u8> {
    let (first, rest) = text.split_once('\n').unwrap();
    let pad = len - text.len();
    format!("{first}{}\n{rest}", "p".repeat(pad)).into_bytes()
}

/// Each file is capped on its own, and the refusal names the file. The signatures are padded
/// in their untrusted comment, so without the cap the rotation would verify; the statement
/// cannot be padded and stay canonical, so it is checked by the refusal it gets.
#[rstest::rstest]
#[case::statement("rotation.json")]
#[case::old_signature("old.minisig")]
#[case::new_signature("new.minisig")]
fn k18_a_rotation_file_over_4_kib_is_refused_with_its_name(#[case] name: &str) {
    let r = Rotation::new(&key(OLD_PUB));
    let statement = if name == "rotation.json" {
        let mut s = ROTATION.to_vec();
        s.resize(4097, b' ');
        s
    } else {
        ROTATION.to_vec()
    };
    let old = if name == "old.minisig" {
        padded_signature(ROTATION_OLD_SIG, 4097)
    } else {
        ROTATION_OLD_SIG.as_bytes().to_vec()
    };
    let new = if name == "new.minisig" {
        padded_signature(ROTATION_NEW_SIG, 4097)
    } else {
        ROTATION_NEW_SIG.as_bytes().to_vec()
    };
    r.files(&statement, &old, &new);
    let err = r.rotate(&new_fp(), &r.cache(&[])).unwrap_err();
    assert!(
        matches!(
            &err,
            TrustError::RotationFile { file, cause }
                if file == name && *cause == FileCause::Read(slopvac_fs::InputKind::TooLarge)
        ),
        "{err:?}"
    );
    assert_eq!(err.code(), Some("rotation-invalid"), "{err:?}");
    let text = err.to_string();
    assert!(text.contains(name), "{text}");
    assert_eq!(r.pinned_id(), OLD_KEY_ID);
}

#[test]
fn a_padded_signature_file_of_exactly_4_kib_still_rotates() {
    let r = Rotation::new(&key(OLD_PUB));
    r.files(
        ROTATION,
        &padded_signature(ROTATION_OLD_SIG, 4096),
        &padded_signature(ROTATION_NEW_SIG, 4096),
    );
    r.rotate(&new_fp(), &r.cache(&[])).unwrap();
    assert_eq!(r.pinned_id(), NEW_KEY_ID);
}

#[test]
fn k18_a_rotation_whose_old_key_is_not_the_pinned_key_is_invalid() {
    let other = Root::new();
    let r = Rotation::new(&other.public());
    let err = r.rotate(&new_fp(), &r.cache(&[])).unwrap_err();
    assert_eq!(err.code(), Some("rotation-invalid"), "{err:?}");
    assert_eq!(r.pinned_id(), other.public().key_id());
}

#[test]
fn k19_a_rotation_no_later_than_the_pins_is_a_rollback() {
    let (a, b, c) = (Root::new(), Root::new(), Root::new());
    let r = Rotation::new(&a.public());
    let at = "2026-11-10T00:00:00Z";
    let first = rotation_doc(&a.public(), &b.public(), at, "rotation", 1);
    r.files(&first, a.sign(&first).as_bytes(), b.sign(&first).as_bytes());
    r.rotate(&b.public().fingerprint(), &r.cache(&[])).unwrap();
    let second = rotation_doc(&b.public(), &c.public(), at, "rotation", 1);
    r.files(
        &second,
        b.sign(&second).as_bytes(),
        c.sign(&second).as_bytes(),
    );
    let err = r
        .rotate(&c.public().fingerprint(), &r.cache(&[]))
        .unwrap_err();
    assert_eq!(err.code(), Some("rotation-rollback"), "{err:?}");
    assert_eq!(r.pinned_id(), b.public().key_id());
}

#[rstest::rstest]
#[case::old_key_revoked(Some(OLD_KEY_ID), "rotation-key-revoked")]
#[case::new_key_revoked(Some(NEW_KEY_ID), "rotation-key-revoked")]
#[case::never_fetched(None, "rotation-revocations-missing")]
fn k20_a_rotation_needs_a_cached_list_that_revokes_neither_key(
    #[case] revoked: Option<&str>,
    #[case] code: &str,
) {
    let r = Rotation::new(&key(OLD_PUB));
    let revocations = match revoked {
        Some(id) => r.cache(&[id]),
        None => r.revocations(),
    };
    let err = r.rotate(&new_fp(), &revocations).unwrap_err();
    assert_eq!(err.code(), Some(code), "{err:?}");
    assert_eq!(r.pinned_id(), OLD_KEY_ID);
}

/// Whether another holder has the lock file `name` in `state` now: a second open of the file
/// cannot take the lock. A lock file that does not exist is not held.
pub(crate) fn held_by_another(state: &Path, name: &str) -> bool {
    fs::OpenOptions::new()
        .write(true)
        .open(state.join(name))
        .is_ok_and(|f| matches!(f.try_lock(), Err(fs::TryLockError::WouldBlock)))
}

/// Which locks another holder had at each read of a rotation.
#[derive(Debug, PartialEq, Eq)]
struct LocksAtReads {
    /// The trust store lock, at the read of the revocation list.
    trust_at_list: bool,
    /// The revocation cache lock, at the read of the revocation list.
    cache_at_list: bool,
    /// The revocation cache lock, at the read of the store that the pin write starts with.
    cache_at_store: bool,
}

/// How long a test waits for the whole FIFO rendezvous of a rotation before it gives up.
const FIFO_DEADLINE: Duration = Duration::from_secs(10);

/// How long a timed-out rendezvous waits for the rotation to report after it is woken.
const WAKE_GRACE: Duration = Duration::from_secs(2);

type RotationResult = Result<slopvac_plugins::trust::Rotated, TrustError>;

/// What the two threads of a rendezvous report, over one channel so that the order the test
/// reads them in is the order they happened in. The writer sends `Opened` after its open
/// returns and before it writes, and the rotation cannot return before it has read what the
/// writer then writes, so every `Opened` that a reader of the rotation needed arrives
/// before the rotation's own report.
enum Event {
    /// The write end of a FIFO is open: the rotation opened the read end.
    Opened,
    /// The writer finished both FIFOs (or failed on one).
    Written(Result<LocksAtReads, String>),
    /// The rotation returned.
    Rotated(RotationResult),
    /// The rotation panicked.
    Panicked,
}

/// Open the read-write end of each FIFO once and close it again. A thread blocked in the
/// open of the other end wakes, and a reader blocked on an empty FIFO reads end of file.
fn wake_fifos(paths: &[&Path]) {
    for path in paths {
        let _ = fs::OpenOptions::new().read(true).write(true).open(path);
    }
}

/// Write `list` to the FIFO `list_path` and `store` to `store_path`, each when the rotation
/// opens its read end, and record the locks another holder has at that moment. The open
/// blocks until the rotation opens the read end; `wake_fifos` releases it.
fn write_fifos(
    tx: &std::sync::mpsc::Sender<Event>,
    state: &Path,
    fifos: [(&Path, &[u8]); 2],
) -> Result<LocksAtReads, String> {
    let mut seen = Vec::new();
    for (path, bytes) in fifos {
        let mut writer = fs::OpenOptions::new()
            .write(true)
            .open(path)
            .map_err(|e| format!("open {}: {e}", path.display()))?;
        let _ = tx.send(Event::Opened);
        seen.push((
            held_by_another(state, "trust.lock"),
            held_by_another(state, "revocations.lock"),
        ));
        // A woken open has no reader left: the error is the test's own timeout.
        writer
            .write_all(bytes)
            .map_err(|e| format!("write {}: {e}", path.display()))?;
    }
    Ok(LocksAtReads {
        trust_at_list: seen[0].0,
        cache_at_list: seen[0].1,
        cache_at_store: seen[1].1,
    })
}

/// Run `rotate` on a thread while the cached list (revoking `revoked`) and the store are
/// FIFOs. A read of a FIFO blocks until the test opens the other end, so each read is a
/// rendezvous: there the test records which locks another holder has, then hands over the
/// bytes. Every wait is on one event channel, bounded by `limit` for the whole rendezvous. On
/// timeout `Err` says how far it got and, when the rotation had already returned, what it
/// returned; a rotation that cannot be woken is left running on its own thread (it owns the
/// fixture through the `Arc`), so the test fails and nothing else does. The store is a
/// regular file again afterwards, with its bytes before the rotation when the rotation wrote
/// nothing.
fn rendezvous<F>(
    r: &Arc<Rotation>,
    revoked: &[&str],
    limit: Duration,
    rotate: F,
) -> Result<(RotationResult, LocksAtReads), String>
where
    F: FnOnce(&Rotation, &Revocations) -> RotationResult + Send + 'static,
{
    let revocations = r.cache(revoked);
    let (list_path, store_path) = (revocations.cache_file(), r.path("trust.json"));
    let (list, store) = (
        fs::read(&list_path).unwrap(),
        fs::read(&store_path).unwrap(),
    );
    for path in [&list_path, &store_path] {
        fs::remove_file(path).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(path)
            .status_fenced()
            .unwrap();
        assert!(made.success(), "mkfifo");
    }
    let deadline = std::time::Instant::now() + limit;
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let (r, tx) = (Arc::clone(r), tx.clone());
        std::thread::spawn(move || {
            let ran =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rotate(&r, &revocations)));
            let _ = tx.send(ran.map_or(Event::Panicked, Event::Rotated));
        });
    }
    {
        let state = r.state.path().to_owned();
        let (list_path, store_path, store) = (list_path.clone(), store_path.clone(), store.clone());
        std::thread::spawn(move || {
            let written = write_fifos(&tx, &state, [(&list_path, &list), (&store_path, &store)]);
            let _ = tx.send(Event::Written(written));
        });
    }
    let (mut opened, mut written, mut rotated): (usize, Option<Result<LocksAtReads, String>>, _) =
        (0, None, None);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match rx.recv_timeout(left) {
            Ok(Event::Opened) => opened += 1,
            Ok(Event::Written(w)) => written = Some(w),
            Ok(Event::Rotated(result)) => rotated = Some(result),
            Ok(Event::Panicked) => return Err(panicked(written.as_ref())),
            Err(_) => break,
        }
        // A rotation that returned without both reads has nothing more to wait for, and a
        // failed writer will not be answered.
        let finished = rotated.is_some() && (written.is_some() || opened < 2);
        if finished || matches!(written, Some(Err(_))) {
            break;
        }
    }
    let fifos: [&Path; 2] = [list_path.as_path(), store_path.as_path()];
    let blocked_on = || fifos[opened.min(1)].display();
    let cause = match &written {
        Some(Err(e)) => e.clone(),
        Some(Ok(_)) => "the rotation did not finish before the deadline".to_owned(),
        None if rotated.is_some() => {
            format!(
                "the rotation finished without opening the read end of {}",
                blocked_on()
            )
        }
        None => format!(
            "the rotation did not open the read end of {} before the deadline",
            blocked_on()
        ),
    };
    match (rotated, written) {
        (Some(result), Some(Ok(seen))) => {
            restore_store(&store_path, &store);
            Ok((result, seen))
        }
        (Some(result), _) => {
            wake_fifos(&fifos);
            Err(format!(
                "{cause}; the rotation had already finished with {result:?}"
            ))
        }
        (None, written) => {
            // Wake the rotation, then give it a bounded wait to say how it ended.
            wake_fifos(&fifos);
            let grace = std::time::Instant::now() + WAKE_GRACE;
            loop {
                let left = grace.saturating_duration_since(std::time::Instant::now());
                match rx.recv_timeout(left) {
                    Ok(Event::Rotated(result)) => {
                        return Err(format!(
                            "{cause}; the rotation returned {result:?} while the helper was timing out"
                        ));
                    }
                    Ok(Event::Panicked) => return Err(panicked(written.as_ref())),
                    Ok(_) => {}
                    Err(_) => {
                        return Err(format!(
                            "{cause}; the rotation is still running after the wake-up"
                        ));
                    }
                }
            }
        }
    }
}

/// The report for a rotation worker that exited without a result.
fn panicked(written: Option<&Result<LocksAtReads, String>>) -> String {
    let before = match written {
        Some(Err(e)) => format!("{e}; "),
        _ => String::new(),
    };
    format!("{before}the rotation worker exited without a result, so it panicked")
}

/// Make the store a regular file again with its bytes before the rotation, when the
/// rotation left the FIFO in its place.
fn restore_store(store_path: &Path, store: &[u8]) {
    use std::os::unix::fs::FileTypeExt;
    if fs::symlink_metadata(store_path)
        .unwrap()
        .file_type()
        .is_fifo()
    {
        fs::remove_file(store_path).unwrap();
        fs::write(store_path, store).unwrap();
    }
}

/// Rotate `r` from its files through the FIFO rendezvous under [`FIFO_DEADLINE`].
fn rotate_through_fifos(r: &Arc<Rotation>, revoked: &[&str]) -> (RotationResult, LocksAtReads) {
    rendezvous(r, revoked, FIFO_DEADLINE, |r, revocations| {
        r.rotate(&new_fp(), revocations)
    })
    .expect("the rotation completed the FIFO rendezvous before the deadline")
}

/// A rotation that stalls after it has read both FIFOs fails the test at the deadline
/// instead of hanging it.
#[test]
fn nightly_k20_rendezvous_stalled_after_both_fifos_connect_times_out() {
    let r = Arc::new(Rotation::new(&key(OLD_PUB)));
    let (release, stall) = std::sync::mpsc::channel::<()>();
    let (exited, exit) = std::sync::mpsc::channel::<()>();
    let why = rendezvous(
        &r,
        &[],
        Duration::from_millis(500),
        move |r, revocations| {
            let result = r.rotate(&new_fp(), revocations);
            // Stall until the test releases it (or drops the sender); the timeout only
            // bounds a test that never gets there.
            let _ = stall.recv_timeout(Duration::from_secs(30));
            let _ = exited.send(());
            result
        },
    )
    .unwrap_err();
    assert!(why.contains("did not finish before the deadline"), "{why}");
    assert!(why.contains("still running"), "{why}");
    // Release the worker and wait for it to say it is done, so its fixture handle drops
    // and the `TempDir` is cleaned up.
    release.send(()).unwrap();
    exit.recv_timeout(Duration::from_secs(10))
        .expect("the stalled worker exited");
}

/// A rotation worker that panics after both FIFOs connect is reported as a panic, not a stall.
#[test]
fn k20_rendezvous_reports_a_worker_that_panicked_after_both_fifos_connect() {
    let r = Arc::new(Rotation::new(&key(OLD_PUB)));
    let why = rendezvous(&r, &[], Duration::from_secs(5), |r, revocations| {
        let _ = r.rotate(&new_fp(), revocations);
        panic!("a deliberate worker panic after the rendezvous");
    })
    .unwrap_err();
    assert!(why.contains("panicked"), "{why}");
    assert!(!why.contains("still running"), "{why}");
}

/// A rotation that fails before it opens a FIFO reports its own error, not a bare timeout.
/// The report comes through the same channel as the writer's opens, so the first thing the
/// rendezvous reads is the rotation's result, however the threads are scheduled.
#[test]
fn k20_rendezvous_reports_a_rotation_that_finished_first() {
    let r = Arc::new(Rotation::new(&key(OLD_PUB)));
    fs::remove_file(r.path("rotation.json")).unwrap();
    let why = rendezvous(&r, &[], FIFO_DEADLINE, |r, revocations| {
        r.rotate(&new_fp(), revocations)
    })
    .unwrap_err();
    assert!(why.contains("finished without opening"), "{why}");
    assert!(why.contains("had already finished with Err"), "{why}");
    assert!(!why.contains("while the helper was timing out"), "{why}");
}

/// A rotation reads the revocation list while it holds the trust store lock and the cache
/// lock, and still holds the cache lock when it reads the store for the pin write, so a sync
/// cannot cache a list between the check and the write. The list it reads revokes the old
/// key, so the rotation is refused and the pin kept.
#[test]
fn k20_a_list_cached_while_the_rotation_waits_for_the_lock_refuses_it() {
    let r = Arc::new(Rotation::new(&key(OLD_PUB)));
    let (result, seen) = rotate_through_fifos(&r, &[OLD_KEY_ID]);
    assert_eq!(
        seen,
        LocksAtReads {
            trust_at_list: true,
            cache_at_list: true,
            cache_at_store: true,
        }
    );
    let err = result.unwrap_err();
    assert_eq!(err.code(), Some("rotation-key-revoked"), "{err:?}");
    assert_eq!(r.pinned_id(), OLD_KEY_ID);
}

/// The same locks hold on a rotation that succeeds: the list is read under both locks, and the
/// cache lock is still held when the store is read for the write that replaces the pin.
#[test]
fn k20_a_rotation_holds_the_cache_lock_from_the_list_read_to_the_pin_write() {
    let r = Arc::new(Rotation::new(&key(OLD_PUB)));
    let (result, seen) = rotate_through_fifos(&r, &[]);
    assert_eq!(
        seen,
        LocksAtReads {
            trust_at_list: true,
            cache_at_list: true,
            cache_at_store: true,
        }
    );
    assert_eq!(result.unwrap().pin.fingerprint, new_fp());
    assert_eq!(r.pinned_id(), NEW_KEY_ID);
}

/// A statement of another version or type is invalid as soon as it is read, so a machine that
/// never fetched a revocation list still gets `rotation-invalid` for it.
#[rstest::rstest]
#[case::version_2(rotation_with("\"schema_version\":1", "\"schema_version\":2"))]
#[case::another_type(rotation_with("\"type\":\"rotation\"", "\"type\":\"revocations\""))]
fn a_statement_of_another_version_or_type_is_invalid_before_the_list_is_read(
    #[case] statement: Vec<u8>,
) {
    let r = Rotation::new(&key(OLD_PUB));
    r.files(
        &statement,
        ROTATION_OLD_SIG.as_bytes(),
        ROTATION_NEW_SIG.as_bytes(),
    );
    let err = r.rotate(&new_fp(), &r.revocations()).unwrap_err();
    assert_eq!(err.code(), Some("rotation-invalid"), "{err:?}");
    assert_eq!(
        err.to_string(),
        "rotation refused: the signed statement is invalid: not a version 1 rotation statement"
    );
    assert_eq!(r.pinned_id(), OLD_KEY_ID);
}

/// Write a store that pins the pair `ghcr.io`/`acme` twice, as `ghcr.io` with the old key and
/// as `ghcr.io:443` with the new key. Both spellings name one pair. Returns the bytes.
fn store_with_two_spellings_of_one_pair(r: &Rotation) -> Vec<u8> {
    let pin = |registry: &str, k: &PublicKey| {
        serde_json::json!({
            "registry": registry,
            "namespace": "acme",
            "fingerprint": k.fingerprint(),
            "key": k.to_base64(),
            "pinned_at": FETCHED,
        })
    };
    let doc = serde_json::json!({
        "schema_version": 2,
        "records": [],
        "pins": [pin("ghcr.io", &key(OLD_PUB)), pin("ghcr.io:443", &key(NEW_PUB))],
    });
    let bytes = serde_json::to_vec_pretty(&doc).unwrap();
    fs::write(r.path("trust.json"), &bytes).unwrap();
    bytes
}

/// Two pins for one pair would let two keys sign for it. The store is damaged, so verification,
/// a new pin and a rotation are each refused before anything is checked or changed, and the
/// file is kept as it is.
#[rstest::rstest]
#[case::verify("verify")]
#[case::pin("pin")]
#[case::rotate("rotate")]
fn a_store_that_pins_one_pair_under_two_spellings_is_damaged(#[case] operation: &str) {
    let r = Rotation::new(&key(OLD_PUB));
    let revocations = r.cache(&[]);
    let before = store_with_two_spellings_of_one_pair(&r);
    let err = match operation {
        "verify" => r.store().pinned_map().map(drop).unwrap_err(),
        "pin" => r
            .store()
            .pin_key(&acme(), &key(NEW_PUB), FETCHED)
            .map(drop)
            .unwrap_err(),
        _ => r.rotate(&new_fp(), &revocations).map(drop).unwrap_err(),
    };
    assert!(
        matches!(
            &err,
            TrustError::Corrupt { why, .. }
                if why == "two key pins name the same registry host and namespace"
        ),
        "{err:?}"
    );
    assert_eq!(fs::read(r.path("trust.json")).unwrap(), before);
}

/// `rotate_key`, given the proof itself, refuses a statement that does not parse as a rotation
/// with the typed cause: its `source()` is the `RotationCause`, and no text in its chain quotes
/// the statement.
#[test]
fn rotate_key_refuses_a_statement_that_does_not_parse_with_the_typed_cause() {
    let (a, b) = (Root::new(), Root::new());
    let (_state, store) = pinned_store(&a);
    let doc = rotation_doc(
        &a.public(),
        &b.public(),
        "2026-11-10T00:00:00Z",
        "rotation",
        1,
    );
    let statement = String::from_utf8(doc)
        .unwrap()
        .replacen("{\"namespace\"", "{\"LEAKME\":1,\"namespace\"", 1)
        .into_bytes();
    let err = rotate_with(&store, &a, &b, &statement, &RevocationList::default()).unwrap_err();
    assert_eq!(err.code(), Some("rotation-invalid"), "{err:?}");
    assert_eq!(
        err.to_string(),
        "rotation refused: the signed statement is invalid: not a version 1 rotation statement"
    );
    assert!(
        matches!(
            err,
            TrustError::RotationStatement {
                cause: RotationCause::NotRotation
            }
        ),
        "{err:?}"
    );
    let source = std::error::Error::source(&err).expect("the refusal keeps its cause");
    assert_eq!(
        source.downcast_ref::<RotationCause>(),
        Some(&RotationCause::NotRotation),
        "{source:?}"
    );
    for shown in chain_texts(&err) {
        assert!(!shown.contains("LEAKME"), "{shown}");
    }
    assert!(!format!("{err:?}").contains("LEAKME"), "{err:?}");
    assert_eq!(pinned_ids(&store), vec![a.public().key_id()]);
}

#[test]
fn k20_a_damaged_revocation_cache_refuses_the_rotation() {
    let r = Rotation::new(&key(OLD_PUB));
    let revocations = r.revocations();
    fs::write(revocations.cache_file(), b"{}").unwrap();
    let err = r.rotate(&new_fp(), &revocations).unwrap_err();
    assert!(
        matches!(&err, TrustError::Revocation(e) if e.code() == "revocation-cache-invalid"),
        "{err:?}"
    );
    assert_eq!(r.pinned_id(), OLD_KEY_ID);
}

#[test]
fn k21_a_fingerprint_that_is_not_the_new_keys_is_refused_with_both() {
    let r = Rotation::new(&key(OLD_PUB));
    let named = "0".repeat(64);
    let err = r.rotate(&named, &r.cache(&[])).unwrap_err();
    assert_eq!(err.code(), Some("key-fingerprint-mismatch"), "{err:?}");
    let text = err.to_string();
    assert!(text.contains(&named) && text.contains(&new_fp()), "{text}");
    assert!(
        matches!(
            &err,
            TrustError::FingerprintMismatch { expected, actual }
                if *expected == named && *actual == new_fp()
        ),
        "{err:?}"
    );
    assert_eq!(r.pinned_id(), OLD_KEY_ID);
}

#[rstest::rstest]
#[case::core("core")]
#[case::first_party("slopvac")]
fn k13_rotate_from_files_refuses_a_reserved_namespace_before_any_read(#[case] namespace: &str) {
    let state = support::scratch();
    let counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let revocations = Revocations::new(
        state.path(),
        vec![Root::new().public()],
        offline_source(),
        FETCHED,
    )
    .unwrap()
    .with_access_counter_for_tests(std::sync::Arc::clone(&counter));
    let missing = state.path().join("missing");
    let file = NamedFile {
        path: &missing,
        shown: "missing",
    };
    let files = RotationFiles {
        statement: file,
        old_signature: file,
        new_signature: file,
    };
    let err = TrustStore::open(state.path())
        .rotate_key_files(
            &PinScope::new("ghcr.io", namespace),
            &new_fp(),
            &files,
            &revocations,
            FETCHED,
        )
        .unwrap_err();
    assert_eq!(err.code(), Some("namespace-reserved"), "{err:?}");
    assert_eq!(
        counter.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the revocation source was used"
    );
}

/// A FIFO with no writer would block a read forever, so `rotate` refuses it at once.
#[cfg(unix)]
#[rstest::rstest]
#[case::statement("rotation.json")]
#[case::old_signature("old.minisig")]
#[case::new_signature("new.minisig")]
fn k18_rotate_refuses_a_fifo_without_waiting_for_a_writer(#[case] name: &str) {
    let r = Rotation::new(&key(OLD_PUB));
    let path = r.path(name);
    fs::remove_file(&path).unwrap();
    let status = std::process::Command::new("mkfifo")
        .arg(&path)
        .status_fenced()
        .unwrap();
    assert!(status.success());
    let revocations = r.cache(&[]);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(r.rotate(&new_fp(), &revocations).map(drop));
    });
    let err = rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("rotate returned within the deadline")
        .unwrap_err();
    assert!(
        matches!(&err, TrustError::RotationFile { file, .. } if file == name),
        "{err:?}"
    );
    let source = std::error::Error::source(&err).expect("a typed source");
    assert_eq!(source.to_string(), "not a regular file");
}

/// What sits at the path of the revocation cache, for the tests of how a read treats it.
#[cfg(unix)]
#[derive(Debug, Clone, Copy)]
enum AtCachePath {
    Absent,
    DanglingLink,
    Unreadable,
    Malformed,
}

/// Only an absent cache reads as a machine that never fetched a list: a dangling link, a file
/// that cannot be read and a file that is not a cache all fail the read with
/// `revocation-cache-invalid`.
#[cfg(unix)]
#[rstest::rstest]
#[case::absent(AtCachePath::Absent)]
#[case::dangling_link(AtCachePath::DanglingLink)]
#[case::unreadable(AtCachePath::Unreadable)]
#[case::malformed(AtCachePath::Malformed)]
fn only_an_absent_revocation_cache_reads_as_never_fetched(#[case] what: AtCachePath) {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new();
    let cache = env.state.path().join("revocations.json");
    fs::create_dir_all(env.state.path()).unwrap();
    match what {
        AtCachePath::Absent => {}
        AtCachePath::DanglingLink => {
            std::os::unix::fs::symlink(env.state.path().join("gone.json"), &cache).unwrap();
        }
        AtCachePath::Unreadable => {
            // A valid cache, so only the failed read can refuse it.
            env.warm(env.list(ISSUED, EXPIRES, &[], &[]));
            fs::set_permissions(&cache, fs::Permissions::from_mode(0o000)).unwrap();
        }
        AtCachePath::Malformed => fs::write(&cache, "{not json").unwrap(),
    }

    let read = env.offline(FETCHED).cached();

    match what {
        AtCachePath::Absent => assert_eq!(read.unwrap().fetched_at, None),
        _ => assert_eq!(read.unwrap_err().code(), "revocation-cache-invalid"),
    }
}
