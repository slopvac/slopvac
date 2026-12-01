//! A synced data plugin in a namespace with a pinned key loads only when its cached signature
//! verifies against that key. The loader reads the signer from the verified bytes.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

#[path = "../../slopvac-plugins/tests/signed_fixture/mod.rs"]
mod signed_fixture;

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use slopvac_model::PackId;
use slopvac_packs::{SyncedError, Trust, TrustQuery, TrustQueryError, TrustSubject, load_synced};
use slopvac_plugins::extract::{Limits, extract_targz};
use slopvac_plugins::lock::Lockfile;
use slopvac_plugins::sign::{KeyPolicy, PinScope, PublicKey};
use slopvac_plugins::sync::Store;

const REGISTRY: &str = "registry.example";
const NOT_BEFORE: &str = "2026-11-01T00:00:00Z";
const MANIFEST: &str = "schema_version = 3\nid = \"rulepack\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
    kind = \"data\"\n\n[provides]\ncategories = [\"categories/c.json\"]\n";
const CATEGORY: &str = r#"{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{"id":"r0","name":"N","message":"m","match":{"kind":"pattern","pattern":"zorblax"},"citation":{"source":"s"}}]}"#;
/// The files of `rulepack`.
const FILES: [(&str, &[u8]); 2] = [
    ("slopvac-plugin.toml", MANIFEST.as_bytes()),
    ("categories/c.json", CATEGORY.as_bytes()),
];

/// A store that holds `rulepack` the way a sync of the artifact `key` signed leaves it: the
/// manifest, the layer, the statement and the signature in the blobs, and the tree.
struct World {
    dir: tempfile::TempDir,
    published: signed_fixture::Published,
}

impl World {
    fn signed_by(key: &signed_fixture::Key) -> Self {
        Self::holding(signed_fixture::publish(
            key, "acme", "rulepack", "1.0.0", NOT_BEFORE, &FILES,
        ))
    }

    /// A store that holds `published` the way a sync leaves it, with the tree of [`FILES`].
    fn holding(published: signed_fixture::Published) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        published.cache_into(&store);
        let done = extract_targz(
            &signed_fixture::targz(&FILES)[..],
            &dir.path().join("scratch"),
            &HashSet::<String>::new(),
            Limits::default(),
        )
        .unwrap();
        fs::set_permissions(&done.root, fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir_all(store.join("trees")).unwrap();
        fs::rename(
            &done.root,
            store
                .join("trees")
                .join(format!("tree-{}", done.hash.hex())),
        )
        .unwrap();
        Self { dir, published }
    }

    fn store(&self) -> Store {
        Store::new(self.dir.path().join("store"))
    }

    /// The lock entry of `rulepack`, with `signature` as its signature table.
    fn lock(&self, signature: &str) -> Lockfile {
        self.lock_in("acme", signature)
    }

    /// As [`Self::lock`], with a source in `namespace`.
    fn lock_in(&self, namespace: &str, signature: &str) -> Lockfile {
        Lockfile::parse(&format!(
            "schema_version = 3\n[[plugins]]\nid = \"rulepack\"\nkind = \"data\"\nversion = \"1.0.0\"\n\
             slopvac_api = 1\nsource = \"oci://{REGISTRY}/{namespace}/rulepack:1.0.0\"\n\
             digest = \"{}\"\n{signature}",
            self.published.digest
        ))
        .unwrap()
    }

    /// Every file of the store, by path, with its bytes.
    fn store_bytes(&self) -> BTreeMap<String, Vec<u8>> {
        fn walk(dir: &Path, base: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, base, out);
                } else {
                    let name = path.strip_prefix(base).unwrap().display().to_string();
                    out.insert(name, fs::read(&path).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        let root = self.dir.path().join("store");
        walk(&root, &root, &mut out);
        out
    }
}

fn signature_table(key_id: &str) -> String {
    format!("[plugins.signature]\nkey_id = \"{key_id}\"\nnot_before = \"{NOT_BEFORE}\"\n")
}

/// A trust store that trusts nothing. The loader asks it only for a code plugin, and these
/// tests load a data plugin.
struct NoTrust;

impl TrustQuery for NoTrust {
    fn trust(&self, _subject: &TrustSubject<'_>) -> Result<Trust, TrustQueryError> {
        Ok(Trust::Untrusted)
    }
}

/// A policy that pins `keys` for the plugin's registry host and the namespace `acme`.
fn pinned(keys: &[PublicKey]) -> KeyPolicy {
    KeyPolicy {
        pinned: BTreeMap::from([(PinScope::new(REGISTRY, "acme"), keys.to_vec())]),
        ..KeyPolicy::default()
    }
}

fn load(w: &World, lock: &Lockfile, policy: &KeyPolicy) -> Result<Vec<String>, SyncedError> {
    load_synced(
        &[PackId::new("rulepack").unwrap()],
        lock,
        w.dir.path(),
        &w.store(),
        &NoTrust,
        policy,
    )
    .map(|packs| packs.iter().map(|p| p.manifest().id.to_string()).collect())
}

#[test]
fn an_intact_entry_loads_under_the_key_pinned_for_its_namespace() {
    let old = signed_fixture::Key::primary();
    let w = World::signed_by(&old);
    let lock = w.lock(&signature_table(&old.public().key_id()));

    let loaded = load(&w, &lock, &pinned(&[old.public()])).unwrap();

    assert_eq!(loaded, ["rulepack"]);
}

/// The lock is project text, so a `signature` table that someone deleted does not turn a
/// signed artifact into one that needs no signature.
#[test]
fn an_entry_whose_lock_records_no_signature_is_refused_as_unsigned_and_loads_nothing() {
    let old = signed_fixture::Key::primary();
    let w = World::signed_by(&old);
    let lock = w.lock("");
    let before = w.store_bytes();

    let result = load(&w, &lock, &pinned(&[old.public()]));

    assert_eq!(result.as_ref().ok(), None, "nothing from the entry loads");
    let err = result.unwrap_err();
    assert_eq!(err.code(), Some("sync-unsigned"));
    assert_eq!(
        err.to_string(),
        "plugin `rulepack`: the lock has no signature for an OCI plugin; pin its key, then update"
    );
    assert_eq!(w.store_bytes(), before, "the load changed the store");
}

/// After a rotation the policy pins only the new key. A lock edited to name the new key does
/// not make the bytes that the old key signed load: the signer is read from the verified bytes.
#[test]
fn an_entry_whose_lock_names_the_new_key_while_the_old_key_signed_it_is_refused() {
    let (old, new) = (
        signed_fixture::Key::primary(),
        signed_fixture::Key::secondary(),
    );
    let w = World::signed_by(&old);
    let lock = w.lock(&signature_table(&new.public().key_id()));
    let before = w.store_bytes();

    let result = load(&w, &lock, &pinned(&[new.public()]));

    assert_eq!(result.as_ref().ok(), None, "nothing from the entry loads");
    let err = result.unwrap_err();
    assert_eq!(err.code(), Some("signature-invalid"));
    assert_eq!(
        err.to_string(),
        format!(
            "plugin `rulepack`: signature check failed: key {} is not pinned for namespace `acme`, \
             which pins another key; run `slopvac plugins update` for a release that key signs",
            old.public().key_id()
        )
    );
    assert_eq!(w.store_bytes(), before, "the load changed the store");
}

/// A statement and signature that the pinned key made for another artifact of `rulepack`, at
/// the same version in the same namespace, verify for that key but do not sign this artifact:
/// the statement lists the layers of the other one.
#[test]
fn an_entry_whose_valid_signature_was_made_for_another_artifact_is_refused() {
    let key = signed_fixture::Key::primary();
    let other_category = CATEGORY.replace("zorblax", "quuxly");
    let other = signed_fixture::publish(
        &key,
        "acme",
        "rulepack",
        "1.0.0",
        NOT_BEFORE,
        &[
            ("slopvac-plugin.toml", MANIFEST.as_bytes()),
            ("categories/c.json", other_category.as_bytes()),
        ],
    );
    let own = signed_fixture::publish(&key, "acme", "rulepack", "1.0.0", NOT_BEFORE, &FILES);
    let w = World::holding(own.signed_as(&other));
    let lock = w.lock(&signature_table(&key.public().key_id()));
    let before = w.store_bytes();

    let result = load(&w, &lock, &pinned(&[key.public()]));

    assert_eq!(result.as_ref().ok(), None, "nothing from the entry loads");
    let err = result.unwrap_err();
    assert_eq!(err.code(), Some("signature-invalid"));
    assert_eq!(
        err.to_string(),
        "plugin `rulepack`: signature check failed: the signed statement does not match the \
         manifest: the layers differ from the signed list"
    );
    assert_eq!(w.store_bytes(), before, "the load changed the store");
}
/// A cached statement for the pinned key that names another namespace than the lock entry's is
/// refused as a statement for another artifact. Its text is the fixed identity phrase, and the
/// namespace that only the statement claims is in no `Display` along the whole `source()` chain.
#[test]
fn an_entry_whose_statement_claims_another_namespace_is_refused_without_naming_it() {
    let key = signed_fixture::Key::primary();
    let claimed = signed_fixture::publish_claiming(
        &key,
        &key.public().key_id(),
        "elsewhere",
        "rulepack",
        "1.0.0",
        NOT_BEFORE,
        &FILES,
    );
    let w = World::holding(claimed);
    let lock = w.lock(&signature_table(&key.public().key_id()));
    let before = w.store_bytes();

    let result = load(&w, &lock, &pinned(&[key.public()]));

    assert_eq!(result.as_ref().ok(), None, "nothing from the entry loads");
    let err = result.unwrap_err();
    assert_eq!(err.code(), Some("signature-invalid"));
    assert_eq!(
        err.to_string(),
        "plugin `rulepack`: signature check failed: the signed statement does not match the \
         manifest: the id, namespace or version is not the one requested"
    );
    let mut next: Option<&dyn std::error::Error> = Some(&err);
    while let Some(e) = next {
        let text = e.to_string();
        assert!(!text.contains("elsewhere"), "{text}");
        next = e.source();
    }
    assert_eq!(w.store_bytes(), before, "the load changed the store");
}

/// The phrase for a first-party entry signed with a key other than the first-party key.
const FIRST_PARTY_KEY_REFUSAL: &str = "the signature is not from the first-party key";

/// A policy whose first-party key is `key`: the namespace `slopvac` holds only that key.
fn first_party(key: &PublicKey) -> KeyPolicy {
    KeyPolicy {
        first_party: vec![key.clone()],
        ..KeyPolicy::default()
    }
}

/// The refusal of a first-party entry names neither the namespace nor a key id: its text is the
/// fixed phrase, and the namespace and both key ids are in no `Display` along the `source()`
/// chain. Nothing loads.
fn assert_first_party_refusal(result: Result<Vec<String>, SyncedError>, ids: &[&str]) {
    assert_eq!(result.as_ref().ok(), None, "nothing from the entry loads");
    let err = result.unwrap_err();
    assert_eq!(err.code(), Some("signature-invalid"));
    assert_eq!(
        err.to_string(),
        format!("plugin `rulepack`: signature check failed: {FIRST_PARTY_KEY_REFUSAL}")
    );
    let mut next: Option<&dyn std::error::Error> = Some(&err);
    while let Some(e) = next {
        let text = e.to_string();
        for needle in ids.iter().copied().chain(["slopvac"]) {
            assert!(!text.contains(needle), "{needle}: {text}");
        }
        next = e.source();
    }
}

/// A first-party entry whose statement matches its id, namespace and version, but claims a key
/// other than the compiled one, is refused by key selection, not as a statement for another
/// artifact. A claimed key id that is not well formed gets the same refusal.
#[rstest::rstest]
#[case::another_key(None)]
#[case::lowercase_hex(Some("0123456789abcdef"))]
#[case::non_hex_character(Some("0123456789ABCDEG"))]
fn a_first_party_statement_that_claims_another_key_is_refused_by_key_selection(
    #[case] malformed: Option<&str>,
) {
    let compiled = signed_fixture::Key::primary();
    let other = signed_fixture::Key::secondary();
    let claimed_id = malformed.map_or_else(|| other.public().key_id(), str::to_owned);
    let claimed = signed_fixture::publish_claiming(
        &other,
        &claimed_id,
        "slopvac",
        "rulepack",
        "1.0.0",
        NOT_BEFORE,
        &FILES,
    );
    let w = World::holding(claimed);
    let lock = w.lock_in("slopvac", &signature_table(&compiled.public().key_id()));
    let before = w.store_bytes();

    let result = load(&w, &lock, &first_party(&compiled.public()));

    assert_first_party_refusal(
        result,
        &[
            &compiled.public().key_id(),
            &other.public().key_id(),
            &claimed_id,
        ],
    );
    assert_eq!(w.store_bytes(), before, "the load changed the store");
}

/// A first-party entry whose lock names a key other than the compiled one is refused before
/// any cached file is read.
#[test]
fn a_first_party_lock_entry_that_names_another_key_is_refused_by_key_selection() {
    let compiled = signed_fixture::Key::primary();
    let other = signed_fixture::Key::secondary();
    let w = World::holding(signed_fixture::publish(
        &other, "slopvac", "rulepack", "1.0.0", NOT_BEFORE, &FILES,
    ));
    let lock = w.lock_in("slopvac", &signature_table(&other.public().key_id()));
    let before = w.store_bytes();

    let result = load(&w, &lock, &first_party(&compiled.public()));

    assert_first_party_refusal(
        result,
        &[&compiled.public().key_id(), &other.public().key_id()],
    );
    assert_eq!(w.store_bytes(), before, "the load changed the store");
}
