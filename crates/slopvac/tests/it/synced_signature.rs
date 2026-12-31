//! A synced data plugin in a namespace with a pinned key loads only when its cached signature
//! verifies against that key. The loader reads the signer from the verified bytes. A signed
//! plugin, data or code, that the cached revocation list names does not load.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::signed_fixture;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use slopvac_model::PluginId;
use slopvac_plugin_loader::{
    SyncedError, Trust, TrustQuery, TrustQueryError, TrustSubject, load_synced,
};
use slopvac_plugins::extract::{Limits, extract_targz};
use slopvac_plugins::lock::Lockfile;
use slopvac_plugins::revoke::Revocations;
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
const CODE_MANIFEST: &str = "schema_version = 3\nid = \"rulepack\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
    kind = \"code\"\n\n[provides]\ncategories = [\"categories/c.json\"]\n\n[plugin]\n\
    command = \"bin/rulepack\"\nnetwork = false\nhooks = []\nfeatures = { required = [], optional = [] }\n";
/// The files of `rulepack` as a code plugin.
const CODE_FILES: [(&str, &[u8]); 3] = [
    ("slopvac-plugin.toml", CODE_MANIFEST.as_bytes()),
    ("categories/c.json", CATEGORY.as_bytes()),
    ("bin/rulepack", b""),
];
/// The clock of a load, after the cached list was issued and before it expires.
const NOW: &str = "2026-11-29T00:00:00Z";

/// A store that holds `rulepack` the way a sync of the artifact `key` signed leaves it: the
/// manifest, the layer, the statement and the signature in the blobs, and the tree.
struct World {
    dir: tempfile::TempDir,
    published: signed_fixture::Published,
    kind: &'static str,
}

impl World {
    fn signed_by(key: &signed_fixture::Key) -> Self {
        Self::holding(signed_fixture::publish(
            key, "acme", "rulepack", "1.0.0", NOT_BEFORE, &FILES,
        ))
    }

    /// As [`Self::signed_by`], for `rulepack` of `kind`, `data` or `code`.
    fn signed_as_kind(key: &signed_fixture::Key, kind: &'static str) -> Self {
        if kind == "data" {
            return Self::signed_by(key);
        }
        let published = signed_fixture::publish_as(
            signed_fixture::CODE_TYPE,
            key,
            "acme",
            "rulepack",
            "1.0.0",
            NOT_BEFORE,
            &CODE_FILES,
        );
        Self::holding_files(published, "code", &CODE_FILES)
    }

    /// A store that holds `published` the way a sync leaves it, with the tree of [`FILES`].
    fn holding(published: signed_fixture::Published) -> Self {
        Self::holding_files(published, "data", &FILES)
    }

    /// A store that holds `published`, a plugin of `kind`, with the tree of `files`.
    fn holding_files(
        published: signed_fixture::Published,
        kind: &'static str,
        files: &[(&str, &[u8])],
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        published.cache_into(&store);
        let done = extract_targz(
            &signed_fixture::targz(files)[..],
            &dir.path().join("scratch"),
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
        Self {
            dir,
            published,
            kind,
        }
    }

    /// The revocation cache of the load, verified by `root`. Nothing is cached until a test
    /// writes [`Revocations::cache_file`].
    fn revocations(&self, root: &signed_fixture::Key) -> Revocations {
        let source =
            slopvac_plugins::oci::Reference::parse(slopvac_plugins::revoke::DEFAULT_SOURCE)
                .unwrap();
        Revocations::new(
            self.dir.path().join("state"),
            vec![root.public()],
            source,
            NOW,
        )
        .unwrap()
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
        Lockfile::parse(&self.lock_text(namespace, signature)).unwrap()
    }

    /// The text of the lock that [`Self::lock_in`] parses.
    fn lock_text(&self, namespace: &str, signature: &str) -> String {
        format!(
            "schema_version = 3\n[[plugins]]\nid = \"rulepack\"\nkind = \"{}\"\nversion = \"1.0.0\"\n\
             slopvac_api = 1\nsource = \"oci://{REGISTRY}/{namespace}/rulepack:1.0.0\"\n\
             digest = \"{}\"\n{signature}",
            self.kind, self.published.digest
        )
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

/// A trust store that trusts no code plugin and every data plugin, as for a user who trusted
/// the data plugin these tests load, so only the signature checks decide the load.
struct NoTrust;

impl TrustQuery for NoTrust {
    fn trust(&self, subject: &TrustSubject<'_>) -> Result<Trust, TrustQueryError> {
        Ok(
            if subject.locked.kind == slopvac_plugins::lock::PluginKind::Data {
                Trust::Trusted
            } else {
                Trust::Untrusted
            },
        )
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
    let no_list = w.revocations(&signed_fixture::Key::secondary());
    load_with(w, lock, policy, &NoTrust, &no_list)
}

/// As [`load`], with the answers of `trust` and the revocation cache `revocations`.
fn load_with(
    w: &World,
    lock: &Lockfile,
    policy: &KeyPolicy,
    trust: &dyn TrustQuery,
    revocations: &Revocations,
) -> Result<Vec<String>, SyncedError> {
    load_synced(
        &[PluginId::new("rulepack").unwrap()],
        lock,
        w.dir.path(),
        &w.store(),
        trust,
        policy,
        revocations,
        // A record that does not exist holds no floor, and the load writes none.
        &slopvac_plugins::provenance::ProvenanceStore::open(w.dir.path().join("no-state")),
    )
    .map(|plugins| {
        plugins
            .iter()
            .map(|p| p.manifest().id.to_string())
            .collect()
    })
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
/// signed artifact into one that needs no signature. That holds with no key pinned for the
/// pair too: `sync` installs no unsigned OCI entry, so no load reads one either.
#[rstest::rstest]
#[case::with_a_pinned_key(true)]
#[case::with_no_key_pinned_for_the_pair(false)]
fn an_entry_whose_lock_records_no_signature_is_refused_as_unsigned_and_loads_nothing(
    #[case] pin: bool,
) {
    let old = signed_fixture::Key::primary();
    let w = World::signed_by(&old);
    let lock = w.lock("");
    let before = w.store_bytes();
    let policy = if pin {
        pinned(&[old.public()])
    } else {
        KeyPolicy::default()
    };

    let result = load(&w, &lock, &policy);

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

/// A key pinned for the same namespace on another registry host verifies nothing here, also when
/// the cached artifact carries a statement and a signature that key made. The refusal names the
/// pin step for this registry, and the store stays as it was.
#[test]
fn a_signed_entry_whose_key_is_pinned_for_its_namespace_on_another_registry_is_refused() {
    let key = signed_fixture::Key::primary();
    let w = World::signed_by(&key);
    let lock = w.lock(&signature_table(&key.public().key_id()));
    let policy = KeyPolicy {
        pinned: BTreeMap::from([(PinScope::new("other.example", "acme"), vec![key.public()])]),
        ..KeyPolicy::default()
    };
    let before = w.store_bytes();

    let result = load(&w, &lock, &policy);

    assert_eq!(result.as_ref().ok(), None, "nothing from the entry loads");
    let err = result.unwrap_err();
    assert_eq!(err.code(), Some("signature-invalid"));
    assert_eq!(
        err.to_string(),
        format!(
            "plugin `rulepack`: signature check failed: key {} is not pinned for namespace `acme`; \
             pin it with `slopvac plugins pin acme <fingerprint> --key <file> --registry {REGISTRY}`",
            key.public().key_id()
        )
    );
    assert_eq!(w.store_bytes(), before, "the load changed the store");
}

/// The statement is unverified text: a key id in it of another form, and the namespace it
/// claims, reach no error of the load.
#[test]
fn a_statement_key_id_with_control_characters_names_no_key_id_in_the_load_error() {
    let key = signed_fixture::Key::primary();
    let published = signed_fixture::publish_claiming(
        &key,
        "\u{1b}]8;;x",
        "acme",
        "rulepack",
        "1.0.0",
        NOT_BEFORE,
        &FILES,
    );
    let w = World::holding(published);
    let lock = w.lock(&signature_table(&key.public().key_id()));

    let err = load(&w, &lock, &pinned(&[key.public()])).unwrap_err();

    let mut text = err.to_string();
    let mut next = std::error::Error::source(&err);
    while let Some(e) = next {
        text.push_str(&e.to_string());
        next = e.source();
    }
    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert!(!text.contains("8;;x"), "{text:?}");
}

#[test]
fn a_statement_namespace_is_not_named_when_its_key_is_not_pinned() {
    let (key, other) = (
        signed_fixture::Key::primary(),
        signed_fixture::Key::secondary(),
    );
    let published =
        signed_fixture::publish(&key, "elsewhere", "rulepack", "1.0.0", NOT_BEFORE, &FILES);
    let w = World::holding(published);
    let lock = w.lock(&signature_table(&key.public().key_id()));

    let err = load(&w, &lock, &pinned(&[other.public()])).unwrap_err();

    let text = err.to_string();
    assert!(text.contains("namespace `acme`"), "{text}");
    assert!(!text.contains("elsewhere"), "{text}");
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

/// A trust store that trusts every code plugin the load asks about.
struct TrustAll;

impl TrustQuery for TrustAll {
    fn trust(&self, _subject: &TrustSubject<'_>) -> Result<Trust, TrustQueryError> {
        Ok(Trust::Trusted)
    }
}

/// What the revocation cache holds when the load runs.
#[derive(Clone, Copy, Debug)]
enum Cached {
    /// A list that names the locked manifest digest.
    Digest,
    /// A list that names the key id the lock entry records for its signature.
    Key,
    /// A list that no root key signed, so it does not verify.
    Unverified,
    /// A list in a file that cannot be read.
    Unreadable,
}

/// The list root of these tests. The publisher key is [`signed_fixture::Key::primary`].
fn list_root() -> signed_fixture::Key {
    signed_fixture::Key::secondary()
}

/// Fill the revocation cache of `revocations` as `cached` says, for the plugin `w` holds.
/// An unreadable cache is a directory at the cache path, which fails to read for every user,
/// root included.
fn cache(w: &World, revocations: &Revocations, cached: Cached) {
    let file = revocations.cache_file();
    let key_id = w.published.key_id.as_str();
    let digest = w.published.digest.as_str();
    match cached {
        Cached::Digest => signed_fixture::cache_revocations(&file, &list_root(), &[], &[digest]),
        Cached::Key => signed_fixture::cache_revocations(&file, &list_root(), &[key_id], &[]),
        // The publisher key is no root of the list.
        Cached::Unverified => signed_fixture::cache_revocations(
            &file,
            &signed_fixture::Key::primary(),
            &[key_id],
            &[digest],
        ),
        Cached::Unreadable => {
            fs::create_dir_all(&file).unwrap();
        }
    }
}

/// A load refuses a plugin whose locked artifact or signing key the cached revocation list
/// names, data and trusted code alike, with `plugin-revoked`. A cached list that does not
/// verify or cannot be read stops the load with `revocation-cache-invalid`, which names the cache
/// by its file name and not by the cache's own detail, because that names the state directory
/// (policies section 1.7). Nothing of the plugin loads, and the trust store is not what refuses
/// it.
#[rstest::rstest]
#[case::data_named_by_digest("data", Cached::Digest)]
#[case::data_named_by_key("data", Cached::Key)]
#[case::data_with_an_unverified_list("data", Cached::Unverified)]
#[case::data_with_an_unreadable_list("data", Cached::Unreadable)]
#[case::trusted_code_named_by_digest("code", Cached::Digest)]
#[case::trusted_code_named_by_key("code", Cached::Key)]
#[case::trusted_code_with_an_unverified_list("code", Cached::Unverified)]
#[case::trusted_code_with_an_unreadable_list("code", Cached::Unreadable)]
fn a_load_refuses_a_plugin_the_cached_revocation_list_names_or_a_damaged_list(
    #[case] kind: &'static str,
    #[case] cached: Cached,
) {
    let publisher = signed_fixture::Key::primary();
    let w = World::signed_as_kind(&publisher, kind);
    let lock = w.lock(&signature_table(&publisher.public().key_id()));
    let revocations = w.revocations(&list_root());
    cache(&w, &revocations, cached);

    let result = load_with(
        &w,
        &lock,
        &pinned(&[publisher.public()]),
        &TrustAll,
        &revocations,
    );

    let revoked = |what: String| format!("plugin `rulepack`: {what} is on the revocation list");
    let (code, text) = match cached {
        Cached::Digest => (
            "plugin-revoked",
            revoked(format!("artifact {}", w.published.digest)),
        ),
        Cached::Key => (
            "plugin-revoked",
            revoked(format!("publisher key {}", w.published.key_id)),
        ),
        // The message names the cache by its file name, never by its path.
        Cached::Unverified | Cached::Unreadable => ("revocation-cache-invalid", String::new()),
    };
    assert_eq!(result.as_ref().ok(), None, "nothing from the plugin loads");
    let err = result.unwrap_err();
    assert_eq!(err.code(), Some(code), "{err}");
    if text.is_empty() {
        let shown = err.to_string();
        assert_ne!(shown, code, "the message says more than its code");
        assert!(shown.contains("revocations.json"), "{shown}");
    } else {
        assert_eq!(err.to_string(), text);
    }
    let state = w.dir.path().to_string_lossy().into_owned();
    let mut next: Option<&dyn std::error::Error> = Some(&err);
    while let Some(e) = next {
        let shown = e.to_string();
        assert!(
            !shown.contains(&state),
            "names the state directory: {shown}"
        );
        assert!(!shown.contains(" /") && !shown.starts_with('/'), "{shown}");
        next = e.source();
    }
}

/// What is at the path that a path entry names when the load runs.
#[derive(Clone, Copy, Debug)]
enum AtPath {
    /// Nothing: the load reads the cached archive of the lock digest.
    Nothing,
    /// A project directory, which the load reads in place.
    Directory,
}

/// A path entry whose lock digest names a cached archive that the revocation list names. With
/// nothing at the path the load reads that archive, so the list refuses it with `plugin-revoked`,
/// trusted or not. A project directory at the path is read in place, its lock digest is never
/// read, and the same list does not stop it (plugins.md, section 7).
#[rstest::rstest]
#[case::archive_from_the_cache(AtPath::Nothing)]
#[case::directory_read_in_place(AtPath::Directory)]
fn a_path_entry_is_revocable_by_its_digest_unless_its_directory_is_read_in_place(
    #[case] at_path: AtPath,
) {
    let dir = tempfile::tempdir().unwrap();
    let archive = signed_fixture::targz(&FILES);
    let digest = slopvac_plugins::oci::Digest::of(&archive);
    let blobs = dir.path().join("store/blobs");
    fs::create_dir_all(&blobs).unwrap();
    fs::write(blobs.join(digest.hex()), &archive).unwrap();
    let done = extract_targz(&archive[..], &dir.path().join("scratch"), Limits::default()).unwrap();
    fs::set_permissions(&done.root, fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir_all(dir.path().join("store/trees")).unwrap();
    fs::rename(
        &done.root,
        dir.path()
            .join("store/trees")
            .join(format!("tree-{}", done.hash.hex())),
    )
    .unwrap();
    let project = dir.path().join("project");
    fs::create_dir_all(&project).unwrap();
    if matches!(at_path, AtPath::Directory) {
        for (name, bytes) in FILES {
            let file = project.join("plugins/rulepack").join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, bytes).unwrap();
        }
    }
    let lock = Lockfile::parse(&format!(
        "schema_version = 3\n[[plugins]]\nid = \"rulepack\"\nkind = \"data\"\n\
         version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/rulepack\"\n\
         digest = \"{digest}\"\n"
    ))
    .unwrap();
    let revocations = Revocations::new(
        dir.path().join("state"),
        vec![list_root().public()],
        slopvac_plugins::oci::Reference::parse(slopvac_plugins::revoke::DEFAULT_SOURCE).unwrap(),
        NOW,
    )
    .unwrap();
    signed_fixture::cache_revocations(
        &revocations.cache_file(),
        &list_root(),
        &[],
        &[digest.as_str()],
    );

    let result = load_synced(
        &[PluginId::new("rulepack").unwrap()],
        &lock,
        &project,
        &Store::new(dir.path().join("store")),
        &TrustAll,
        &KeyPolicy::default(),
        &revocations,
        &slopvac_plugins::provenance::ProvenanceStore::open(dir.path().join("no-state")),
    )
    .map(|plugins| {
        plugins
            .iter()
            .map(|p| p.manifest().id.to_string())
            .collect::<Vec<_>>()
    })
    .map_err(|e| (e.code().map(str::to_owned), e.to_string()));

    let expected = match at_path {
        AtPath::Nothing => Err((
            Some("plugin-revoked".to_owned()),
            format!("plugin `rulepack`: artifact {digest} is on the revocation list"),
        )),
        AtPath::Directory => Ok(vec!["rulepack".to_owned()]),
    };
    assert_eq!(result, expected);
}

/// With no revocation list cached, as on a machine that never fetched one, a signed data
/// plugin and a trusted code plugin load (threat model R3).
#[rstest::rstest]
#[case::data("data")]
#[case::trusted_code("code")]
fn a_plugin_loads_when_no_revocation_list_is_cached(#[case] kind: &'static str) {
    let publisher = signed_fixture::Key::primary();
    let w = World::signed_as_kind(&publisher, kind);
    let lock = w.lock(&signature_table(&publisher.public().key_id()));
    let revocations = w.revocations(&list_root());

    let loaded = load_with(
        &w,
        &lock,
        &pinned(&[publisher.public()]),
        &TrustAll,
        &revocations,
    )
    .unwrap();

    assert_eq!(loaded, ["rulepack"]);
}

/// A trust store that sees a list that a refresh cached after the load's own check: it writes
/// a list that names the artifact into the cache, as the refresh would, and answers that the
/// plugin is revoked.
struct RevokedWhileAsked<'a> {
    revocations: &'a Revocations,
    digest: &'a str,
}

impl TrustQuery for RevokedWhileAsked<'_> {
    fn trust(&self, subject: &TrustSubject<'_>) -> Result<Trust, TrustQueryError> {
        signed_fixture::cache_revocations(
            &self.revocations.cache_file(),
            &list_root(),
            &[],
            &[self.digest],
        );
        Ok(Trust::Revoked(slopvac_plugins::sync::revoked_refusal(
            subject.locked,
        )))
    }
}

/// A trust store that answers revoked makes the load refuse the code plugin as revoked, under
/// the text of the list, and not as untrusted, which `plugins trust` cannot mend.
#[test]
fn a_code_plugin_the_trust_store_finds_revoked_is_refused_as_revoked() {
    let publisher = signed_fixture::Key::primary();
    let w = World::signed_as_kind(&publisher, "code");
    let lock = w.lock(&signature_table(&publisher.public().key_id()));
    let revocations = w.revocations(&list_root());
    let trust = RevokedWhileAsked {
        revocations: &revocations,
        digest: &w.published.digest,
    };

    let result = load_with(
        &w,
        &lock,
        &pinned(&[publisher.public()]),
        &trust,
        &revocations,
    );

    let err = result.unwrap_err();
    assert_eq!(err.code(), Some("plugin-revoked"), "{err}");
    assert_eq!(
        err.to_string(),
        format!(
            "plugin `rulepack`: artifact {} is on the revocation list",
            w.published.digest
        )
    );
}

/// The other check that a revoked entry also fails in the refusal-order table below.
#[derive(Clone, Copy, Debug)]
enum AlsoFails {
    /// The lock entry targets an extension API this build does not implement.
    Api,
    /// The policy pins no key for the entry's registry host and namespace.
    Pin,
    /// The store holds no installed tree for the entry.
    Tree,
}

/// The revocation check runs before every other check of a locked plugin: an entry that the
/// cached list names is refused with `plugin-revoked` even when it would also fail the API
/// check, the pin check or the tree lookup.
#[rstest::rstest]
#[case::data_with_an_unsupported_api("data", AlsoFails::Api)]
#[case::data_with_no_pin_for_its_key("data", AlsoFails::Pin)]
#[case::data_with_no_installed_tree("data", AlsoFails::Tree)]
#[case::trusted_code_with_an_unsupported_api("code", AlsoFails::Api)]
#[case::trusted_code_with_no_pin_for_its_key("code", AlsoFails::Pin)]
#[case::trusted_code_with_no_installed_tree("code", AlsoFails::Tree)]
fn a_revoked_entry_that_also_fails_another_check_is_refused_as_revoked(
    #[case] kind: &'static str,
    #[case] also: AlsoFails,
) {
    let publisher = signed_fixture::Key::primary();
    let w = World::signed_as_kind(&publisher, kind);
    let mut text = w.lock_text("acme", &signature_table(&publisher.public().key_id()));
    let mut policy = pinned(&[publisher.public()]);
    match also {
        AlsoFails::Api => text = text.replace("slopvac_api = 1", "slopvac_api = 2"),
        AlsoFails::Pin => policy = KeyPolicy::default(),
        // The store's trees are read-only, so they are moved aside rather than removed.
        AlsoFails::Tree => {
            let store = w.dir.path().join("store");
            fs::rename(store.join("trees"), store.join("trees-aside")).unwrap();
        }
    }
    let lock = Lockfile::parse(&text).unwrap();
    let revocations = w.revocations(&list_root());
    cache(&w, &revocations, Cached::Digest);

    let err = load_with(&w, &lock, &policy, &TrustAll, &revocations).unwrap_err();

    assert_eq!(err.code(), Some("plugin-revoked"), "{err}");
}

/// A trust store that answers that the plugin is revoked, whatever the cache holds.
struct AnswersRevoked;

impl TrustQuery for AnswersRevoked {
    fn trust(&self, subject: &TrustSubject<'_>) -> Result<Trust, TrustQueryError> {
        Ok(Trust::Revoked(slopvac_plugins::sync::revoked_refusal(
            subject.locked,
        )))
    }
}

/// When the trust store answers revoked but the cached list, read again, names neither the
/// artifact nor the key, the load still refuses the code plugin as revoked: the answer that
/// made the decision stands, and the refusal never downgrades to `plugin-untrusted`
/// (threat model TM-26, section 7.4).
#[test]
fn a_code_plugin_the_trust_store_finds_revoked_but_the_list_does_not_name_is_refused_as_revoked() {
    let publisher = signed_fixture::Key::primary();
    let w = World::signed_as_kind(&publisher, "code");
    let lock = w.lock(&signature_table(&publisher.public().key_id()));
    let revocations = w.revocations(&list_root());
    let other = format!("sha256:{}", "f".repeat(64));
    signed_fixture::cache_revocations(
        &revocations.cache_file(),
        &list_root(),
        &["FFFFFFFFFFFFFFFF"],
        &[&other],
    );

    let err = load_with(
        &w,
        &lock,
        &pinned(&[publisher.public()]),
        &AnswersRevoked,
        &revocations,
    )
    .unwrap_err();

    assert_eq!(err.code(), Some("plugin-revoked"), "{err}");
}

/// A trust store that confirms a real key match and then lets the cache become unreadable: it
/// lists the publisher key in the cache, takes the refusal the load's own check gives for it,
/// and puts a directory in the place of the cache file.
struct RevokedThenDamaged<'a> {
    revocations: &'a Revocations,
    key_id: &'a str,
}

impl TrustQuery for RevokedThenDamaged<'_> {
    fn trust(&self, subject: &TrustSubject<'_>) -> Result<Trust, TrustQueryError> {
        let file = self.revocations.cache_file();
        signed_fixture::cache_revocations(&file, &list_root(), &[self.key_id], &[]);
        let refusal = slopvac_plugins::sync::refuse_revoked(
            subject.locked,
            subject.in_place.is_some(),
            self.revocations,
        )
        .expect_err("the cached list names the publisher key");
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        Ok(Trust::Revoked(refusal))
    }
}

/// Once a match is confirmed, the load does not read the cache again: a cache that becomes
/// unreadable afterwards leaves the refusal as `plugin-revoked`, with the matched key.
#[test]
fn a_cache_damaged_after_a_confirmed_match_still_refuses_as_revoked() {
    let publisher = signed_fixture::Key::primary();
    let w = World::signed_as_kind(&publisher, "code");
    let lock = w.lock(&signature_table(&publisher.public().key_id()));
    let revocations = w.revocations(&list_root());
    let trust = RevokedThenDamaged {
        revocations: &revocations,
        key_id: &w.published.key_id,
    };

    let err = load_with(
        &w,
        &lock,
        &pinned(&[publisher.public()]),
        &trust,
        &revocations,
    )
    .unwrap_err();

    assert_eq!(err.code(), Some("plugin-revoked"), "{err}");
    assert_eq!(
        err.to_string(),
        format!(
            "plugin `rulepack`: publisher key {} is on the revocation list",
            w.published.key_id
        )
    );
}
