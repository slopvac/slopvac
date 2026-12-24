//! `parse_store`: the trust store rules applied to bytes the caller read itself.

#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::path::Path;

use slopvac_plugins::sign::{PinScope, PublicKey};
use slopvac_plugins::trust::{MAX_STORE_FILE_BYTES, TrustError, TrustStore, parse_store};

const PATH: &str = "trust.json";

fn parse(raw: &[u8]) -> Result<usize, TrustError> {
    parse_store(raw, Path::new(PATH)).map(|s| s.records.len() + s.pins.len())
}

#[test]
fn an_empty_versioned_store_parses() {
    assert_eq!(parse(br#"{"schema_version":2}"#).unwrap(), 0);
}

#[test]
fn bytes_written_by_the_store_parse_back_to_the_same_counts() {
    let dir = tempfile::tempdir().unwrap();
    let store = TrustStore::open(dir.path());
    let key = minisign::KeyPair::generate_unencrypted_keypair()
        .unwrap()
        .pk
        .to_base64();
    store
        .pin_key(
            &PinScope::new("ghcr.io", "acme"),
            &PublicKey::from_base64(&key).unwrap(),
            "2026-11-15T00:00:00Z",
        )
        .unwrap();
    let raw = std::fs::read(dir.path().join("trust.json")).unwrap();
    let snapshot = parse_store(&raw, Path::new(PATH)).unwrap();
    assert_eq!(snapshot.pins.len(), 1);
    assert_eq!(snapshot.pins[0].namespace, "acme");
    assert_eq!(snapshot.records.len(), 0);
}

#[test]
fn extension_keys_are_ignored_and_other_unknown_keys_refused() {
    assert!(parse(br#"{"schema_version":2,"x-note":true}"#).is_ok());
    assert!(matches!(
        parse(br#"{"schema_version":2,"surprise":1}"#),
        Err(TrustError::Corrupt { .. })
    ));
}

#[test]
fn another_schema_version_and_bad_json_are_corrupt() {
    for raw in [
        &br#"{"schema_version":1}"#[..],
        br#"{"schema_version":3}"#,
        b"{broken",
        b"",
        b"[]",
    ] {
        assert!(
            matches!(parse(raw), Err(TrustError::Corrupt { .. })),
            "{raw:?}"
        );
    }
}

/// Valid store JSON of exactly `len` bytes, padded inside an ignored `x-` key.
fn store_of_len(len: usize) -> Vec<u8> {
    let head = br#"{"schema_version":2,"x-pad":""#;
    let tail = br#""}"#;
    let pad = len - head.len() - tail.len();
    let mut raw = head.to_vec();
    raw.extend(std::iter::repeat_n(b'a', pad));
    raw.extend_from_slice(tail);
    assert_eq!(raw.len(), len);
    raw
}

#[test]
fn a_valid_store_exactly_at_the_limit_is_accepted() {
    let len = usize::try_from(MAX_STORE_FILE_BYTES).unwrap();
    assert_eq!(parse(&store_of_len(len)).unwrap(), 0);
}

#[test]
fn a_valid_store_one_byte_over_the_limit_is_refused_for_its_size() {
    let len = usize::try_from(MAX_STORE_FILE_BYTES).unwrap() + 1;
    match parse(&store_of_len(len)) {
        Err(TrustError::Corrupt { why, .. }) => assert!(why.contains("larger than"), "{why}"),
        other => panic!("expected a size refusal, got {other:?}"),
    }
}

const NOW: &str = "2026-11-15T00:00:00Z";

/// Damage outside the entry a read looks at.
#[derive(Debug, Clone, Copy)]
enum Damage {
    /// A trust record whose hash is not a content hash.
    RecordHash,
    /// A pin for `registry.example/other` whose key is not a minisign public key.
    PinKeyInAnotherScope,
}

impl Damage {
    /// The fixed phrase that names the damage.
    fn phrase(self) -> &'static str {
        match self {
            Self::RecordHash => "a trust record holds a hash that is not a content hash",
            Self::PinKeyInAnotherScope => "a key pin holds a key that is not a minisign public key",
        }
    }

    fn apply(self, doc: &mut serde_json::Value) {
        let map = doc.as_object_mut().unwrap();
        let (list, entry) = match self {
            Self::RecordHash => (
                "records",
                serde_json::json!({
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
                    "recorded_at": NOW
                }),
            ),
            Self::PinKeyInAnotherScope => (
                "pins",
                serde_json::json!({
                    "registry": "registry.example",
                    "namespace": "other",
                    "fingerprint": "0".repeat(64),
                    "key": "not-a-minisign-key",
                    "pinned_at": NOW
                }),
            ),
        };
        map.entry(list)
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
            .unwrap()
            .push(entry);
    }
}

/// A read of the trust store, through its public API.
#[derive(Debug, Clone, Copy)]
enum Read {
    ParseStore,
    Records,
    IsTrusted,
    PinnedMap,
}

impl Read {
    fn run(self, dir: &Path) -> Result<(), TrustError> {
        let store = TrustStore::open(dir);
        match self {
            Self::ParseStore => {
                let raw = std::fs::read(dir.join("trust.json")).unwrap();
                parse_store(&raw, Path::new(PATH)).map(drop)
            }
            Self::Records => store.records().map(drop),
            Self::IsTrusted => store
                .is_trusted(&slopvac_plugins::oci::Digest::of(b"fmt"))
                .map(drop),
            Self::PinnedMap => store.pinned_map().map(drop),
        }
    }
}

/// Every read checks every record and every pin, not only the entries it looks at: a store
/// with one valid pin for `ghcr.io/acme` and damage elsewhere is refused with the fixed reason
/// for the damage, and the file keeps its bytes.
#[rstest::rstest]
#[case::parse_store_record_hash(Read::ParseStore, Damage::RecordHash)]
#[case::parse_store_pin_key_in_another_scope(Read::ParseStore, Damage::PinKeyInAnotherScope)]
#[case::records_record_hash(Read::Records, Damage::RecordHash)]
#[case::records_pin_key_in_another_scope(Read::Records, Damage::PinKeyInAnotherScope)]
#[case::is_trusted_record_hash(Read::IsTrusted, Damage::RecordHash)]
#[case::is_trusted_pin_key_in_another_scope(Read::IsTrusted, Damage::PinKeyInAnotherScope)]
#[case::pinned_map_record_hash(Read::PinnedMap, Damage::RecordHash)]
fn every_read_refuses_a_store_damaged_outside_the_entries_it_looks_at(
    #[case] read: Read,
    #[case] damage: Damage,
) {
    let dir = tempfile::tempdir().unwrap();
    let key = minisign::KeyPair::generate_unencrypted_keypair()
        .unwrap()
        .pk
        .to_base64();
    TrustStore::open(dir.path())
        .pin_key(
            &PinScope::new("ghcr.io", "acme"),
            &PublicKey::from_base64(&key).unwrap(),
            NOW,
        )
        .unwrap();
    let file = dir.path().join("trust.json");
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    damage.apply(&mut doc);
    let bytes = serde_json::to_vec(&doc).unwrap();
    std::fs::write(&file, &bytes).unwrap();

    let result = read.run(dir.path());

    assert!(
        matches!(
            &result,
            Err(TrustError::Corrupt { why, not_json: false, .. }) if why == damage.phrase()
        ),
        "{result:?}"
    );
    assert_eq!(
        std::fs::read(&file).unwrap(),
        bytes,
        "the read changed the file"
    );
}
