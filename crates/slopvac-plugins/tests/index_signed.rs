//! The signed default index: verified with the compiled plugins key only, never the release
//! key or a pinned key (plugin-index.md sections 5.1 and 8, conformance I10 to I12).
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

mod log_capture;
mod oci_server;
mod plugins_output;
mod revocations;

use std::collections::BTreeMap;
use std::io::Cursor;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::{Arc, Mutex};

use oci_server::{Response, Server};
use rstest::rstest;
use slopvac_plugins::index::{
    ARTIFACT_TYPE_INDEX, INDEX_ARTIFACT_ID, Index, IndexArtifact, IndexCache, IndexFloor, IndexKey,
    IndexNotice, IndexRead, IndexReader, IndexSpec, MEDIA_PLUGIN_INDEX, SignedIndexError,
    fetch_and_verify_index, verify_index,
};
use slopvac_plugins::oci::{Anonymous, Client, Descriptor, MEDIA_MANIFEST, Manifest, Reference};
use slopvac_plugins::revoke::{RevocationList, RevocationNotice, Revocations, VerifiedRevocations};
use slopvac_plugins::sign::{
    ANNOTATION_ID, ANNOTATION_VERSION, Expectation, KeyPolicy, MEDIA_MINISIG, MEDIA_STATEMENT,
    PublicKey, SignError, Statement, plugins_key, release_key, verify,
};
use slopvac_plugins::sync::{ARTIFACT_TYPE_CODE, ARTIFACT_TYPE_DATA, Network};
use slopvac_plugins::{IndexSearch, command, search_indexes, search_json, search_with_notices};

const REG: &str = "ghcr.io";
const NOT_BEFORE: &str = "2026-11-01T00:00:00Z";

/// A directory for a cache: the user's, closed to group and others, as the cache requires.
fn private_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

struct Key {
    pk: minisign::PublicKey,
    sk: minisign::SecretKey,
}

impl Key {
    fn new() -> Self {
        let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        Self {
            pk: kp.pk,
            sk: kp.sk,
        }
    }
    fn public(&self) -> PublicKey {
        PublicKey::from_base64(&self.pk.to_base64()).unwrap()
    }
    fn index_key(&self) -> IndexKey {
        IndexKey::for_tests(self.public())
    }
    fn sign(&self, bytes: &[u8]) -> String {
        minisign::sign(
            Some(&self.pk),
            &self.sk,
            Cursor::new(bytes),
            Some("trusted"),
            Some("untrusted"),
        )
        .unwrap()
        .to_string()
    }
}

/// What a test varies about the published artifact.
struct Spec<'a> {
    artifact_type: &'a str,
    namespace: &'a str,
    id: &'a str,
    version: &'a str,
    not_before: &'a str,
    layers: Vec<(&'a str, Vec<u8>)>,
    /// The key id the statement names, when it is not the signer's own.
    key_id: Option<String>,
}

impl Spec<'_> {
    fn index(version: &str) -> Spec<'_> {
        Spec {
            artifact_type: ARTIFACT_TYPE_INDEX,
            namespace: "slopvac",
            id: INDEX_ARTIFACT_ID,
            version,
            not_before: NOT_BEFORE,
            layers: vec![(MEDIA_PLUGIN_INDEX, document())],
            key_id: None,
        }
    }
}

#[derive(Clone)]
struct Signed {
    manifest: Manifest,
    statement: Vec<u8>,
    minisig: String,
    document: Vec<u8>,
}

impl Signed {
    fn artifact(&self) -> IndexArtifact<'_> {
        IndexArtifact {
            manifest: &self.manifest,
            statement: &self.statement,
            minisig: &self.minisig,
            document: &self.document,
        }
    }
}

/// A valid, canonical index document with no entries.
fn document() -> Vec<u8> {
    Index::default().to_json().into_bytes()
}

fn publish(signer: &Key, spec: &Spec<'_>) -> Signed {
    let mut annotations = BTreeMap::new();
    annotations.insert(ANNOTATION_ID.to_owned(), spec.id.to_owned());
    annotations.insert(ANNOTATION_VERSION.to_owned(), spec.version.to_owned());
    let mut manifest = Manifest {
        schema_version: 2,
        media_type: Some(MEDIA_MANIFEST.into()),
        artifact_type: Some(spec.artifact_type.into()),
        config: Descriptor::for_bytes("application/vnd.oci.empty.v1+json", b"{}"),
        layers: spec
            .layers
            .iter()
            .map(|(m, b)| Descriptor::for_bytes(m, b))
            .collect(),
        subject: None,
        annotations,
    };
    let key_id = spec
        .key_id
        .clone()
        .unwrap_or_else(|| signer.public().key_id());
    let st = Statement::for_manifest(
        spec.namespace,
        spec.id,
        spec.version,
        &key_id,
        spec.not_before,
        &manifest,
    );
    let statement = st.canonical_bytes();
    let minisig = signer.sign(&statement);
    manifest
        .layers
        .push(Descriptor::for_bytes(MEDIA_STATEMENT, &statement));
    manifest
        .layers
        .push(Descriptor::for_bytes(MEDIA_MINISIG, minisig.as_bytes()));
    let document = spec
        .layers
        .first()
        .map(|(_, b)| b.clone())
        .unwrap_or_default();
    Signed {
        manifest,
        statement,
        minisig,
        document,
    }
}

fn check(s: &Signed, key: &IndexKey, floor: Option<&IndexFloor>) -> Result<(), SignedIndexError> {
    verify_index(&s.artifact(), key, REG, floor, Some(&signed_empty())).map(|_| ())
}

#[test]
fn a_plugin_verifier_refuses_the_index_artifact() {
    let plugins = Key::new();
    let s = publish(&plugins, &Spec::index("1.0.1"));
    let policy = KeyPolicy {
        first_party: vec![plugins.public()],
        first_party_namespaces: vec!["slopvac".into()],
        ..KeyPolicy::default()
    };
    let expect = Expectation {
        id: INDEX_ARTIFACT_ID,
        registry: REG,
        namespace: "slopvac",
        version: "1.0.1",
        artifact_types: &[ARTIFACT_TYPE_DATA, ARTIFACT_TYPE_CODE],
        floor: None,
        allow_downgrade: false,
    };
    let err = verify(&s.manifest, &s.statement, &s.minisig, &policy, &expect).unwrap_err();
    assert!(matches!(err, SignError::Mismatch(_)), "{err:?}");
}

#[rstest]
#[case::no_document(vec![])]
#[case::two_documents(vec![(MEDIA_PLUGIN_INDEX, document()), (MEDIA_PLUGIN_INDEX, document())])]
#[case::other_media_type(vec![("application/json", document())])]
fn an_index_without_exactly_one_document_layer_is_refused(#[case] layers: Vec<(&str, Vec<u8>)>) {
    let plugins = Key::new();
    let s = publish(
        &plugins,
        &Spec {
            layers,
            ..Spec::index("1.0.1")
        },
    );
    let err = check(&s, &plugins.index_key(), None).unwrap_err();
    assert!(matches!(err, SignedIndexError::Layout(_)), "{err:?}");
}

#[test]
fn a_document_that_differs_from_its_signed_layer_is_refused() {
    let plugins = Key::new();
    let mut s = publish(&plugins, &Spec::index("1.0.1"));
    s.document = b"{\"plugins\":[],\"schema_version\":3}".to_vec();
    let err = check(&s, &plugins.index_key(), None).unwrap_err();
    assert!(matches!(err, SignedIndexError::Layout(_)), "{err:?}");
}

#[test]
fn a_signed_document_that_fails_the_reader_is_refused() {
    let plugins = Key::new();
    let s = publish(
        &plugins,
        &Spec {
            layers: vec![(MEDIA_PLUGIN_INDEX, b"{}".to_vec())],
            ..Spec::index("1.0.1")
        },
    );
    let err = check(&s, &plugins.index_key(), None).unwrap_err();
    assert!(matches!(err, SignedIndexError::Document(_)), "{err:?}");
}

/// Serve `s` at `<registry>/slopvac/plugin-index:latest`.
fn serve(s: &Signed) -> Server {
    let s = s.clone();
    Server::start(move |req| respond(&s, req))
}

/// The registry response for `req` when it serves `s`.
fn respond(s: &Signed, req: &oci_server::Request) -> Response {
    if req.path.ends_with("/manifests/latest") {
        return Response::new(200)
            .header("Content-Type", MEDIA_MANIFEST)
            .body(serde_json::to_vec(&s.manifest).unwrap());
    }
    let digest = req.path.rsplit('/').next().unwrap_or_default();
    let blob = [
        (&s.manifest.layers[0].digest, s.document.clone()),
        (&s.manifest.layers[1].digest, s.statement.clone()),
        (&s.manifest.layers[2].digest, s.minisig.clone().into_bytes()),
    ]
    .into_iter()
    .find(|(d, _)| d.to_string() == digest);
    match blob {
        Some((_, b)) => Response::new(200).body(b),
        None => Response::new(404),
    }
}

// ---- revocation of the plugins key, and the signature cap (section 5.1) ----

/// A revocation list that names `key_ids`, signed by a test root in place of the compiled
/// release root. It is in force from before [`EARLIER`] until after [`NOW`].
fn revoking(key_ids: &[&str]) -> VerifiedRevocations {
    signed_list("2026-11-20T00:00:00Z", "2026-12-19T00:00:00Z", key_ids)
}

fn signed_list(issued: &str, expires: &str, key_ids: &[&str]) -> VerifiedRevocations {
    let root = revocations::Root::new();
    let bytes = revocations::list_json(issued, expires, key_ids, &[]);
    VerifiedRevocations::for_tests(&bytes, &root.sign(&bytes), &root.public()).unwrap()
}

/// A signed list that names nothing and expired two days before [`NOW`].
fn expired_list() -> VerifiedRevocations {
    signed_list("2026-10-30T00:00:00Z", "2026-11-29T00:00:00Z", &[])
}

/// A signed revocation list that names nothing.
fn signed_empty() -> VerifiedRevocations {
    revoking(&[])
}

fn reference(server: &Server) -> Reference {
    Reference::parse(&format!(
        "{}/slopvac/plugin-index:latest",
        server.registry()
    ))
    .unwrap()
}

#[test]
fn a_valid_index_is_refused_once_the_revocation_list_names_its_signer() {
    let plugins = Key::new();
    let s = publish(&plugins, &Spec::index("1.0.3"));
    let key = plugins.index_key();
    let other = revoking(&["0123456789ABCDEF"]);
    assert!(verify_index(&s.artifact(), &key, REG, None, Some(&other)).is_ok());
    let revoked = revoking(&[key.key_id().as_str()]);
    let err = verify_index(&s.artifact(), &key, REG, None, Some(&revoked)).unwrap_err();
    assert!(matches!(err, SignedIndexError::KeyRevoked), "{err:?}");
}

#[test]
fn fetch_refuses_a_revoked_plugins_key_before_any_request() {
    let plugins = Key::new();
    let s = publish(&plugins, &Spec::index("1.0.3"));
    let server = serve(&s);
    let client = Client::with_loopback_http_for_tests(Box::new(Anonymous));
    let key = plugins.index_key();
    let revoked = revoking(&[key.key_id().as_str()]);
    let err = fetch_and_verify_index(&client, &reference(&server), &key, None, Some(&revoked))
        .unwrap_err();
    assert!(matches!(err, SignedIndexError::KeyRevoked), "{err:?}");
    assert!(
        server.requests().is_empty(),
        "a revoked key makes no request"
    );
}

/// `s` with a `.minisig` padded past 4 KiB. The signature line is unchanged.
fn with_large_minisig(mut s: Signed) -> Signed {
    s.minisig.push_str(&" ".repeat(4 * 1024));
    s.manifest.layers[2] = Descriptor::for_bytes(MEDIA_MINISIG, s.minisig.as_bytes());
    s
}

#[test]
fn verify_refuses_a_signature_over_4_kib() {
    let plugins = Key::new();
    let s = with_large_minisig(publish(&plugins, &Spec::index("1.0.3")));
    let err = check(&s, &plugins.index_key(), None).unwrap_err();
    assert!(matches!(err, SignedIndexError::Layout(_)), "{err:?}");
}

#[test]
fn fetch_refuses_a_signature_over_4_kib_before_it_reads_it() {
    let plugins = Key::new();
    let s = with_large_minisig(publish(&plugins, &Spec::index("1.0.3")));
    let server = serve(&s);
    let client = Client::with_loopback_http_for_tests(Box::new(Anonymous));
    let none = signed_empty();
    let err = fetch_and_verify_index(
        &client,
        &reference(&server),
        &plugins.index_key(),
        None,
        Some(&none),
    )
    .unwrap_err();
    assert!(matches!(err, SignedIndexError::Layout(_)), "{err:?}");
    let minisig = format!("/blobs/{}", s.manifest.layers[2].digest);
    assert!(
        server
            .requests()
            .iter()
            .all(|q| !q.path.ends_with(&minisig))
    );
}

// ---- the revocation state is a required, verified input (section 5.1) ----

/// What the shipped source gives on a machine with no cached list: `cached` answers with the
/// unsigned default list, and no verified list.
fn cache_miss() -> Option<VerifiedRevocations> {
    let dir = tempfile::tempdir().unwrap();
    let source = Reference::parse("127.0.0.1:9/slopvac/revocations:latest").unwrap();
    let shipped =
        Revocations::with_compiled_root(dir.path(), source, "2026-11-02T00:00:00Z").unwrap();
    assert_eq!(shipped.cached().unwrap().list, RevocationList::default());
    shipped.verified_cached()
}

fn assert_unusable(err: &SignedIndexError) {
    assert!(
        matches!(err, SignedIndexError::RevocationsUnavailable),
        "{err:?}"
    );
    assert_eq!(err.code(), Some("revocation-cache-invalid"));
}

#[test]
fn verify_refuses_a_missing_revocation_list() {
    let plugins = Key::new();
    let s = publish(&plugins, &Spec::index("1.0.3"));
    let err = verify_index(&s.artifact(), &plugins.index_key(), REG, None, None).unwrap_err();
    assert_unusable(&err);
}

#[test]
fn verify_refuses_the_unsigned_default_list_of_a_cache_miss() {
    let plugins = Key::new();
    let s = publish(&plugins, &Spec::index("1.0.3"));
    let missed = cache_miss();
    assert!(missed.is_none());
    let err = verify_index(
        &s.artifact(),
        &plugins.index_key(),
        REG,
        None,
        missed.as_ref(),
    )
    .unwrap_err();
    assert_unusable(&err);
}

#[test]
fn verify_accepts_a_signed_empty_list() {
    let plugins = Key::new();
    let s = publish(&plugins, &Spec::index("1.0.3"));
    let empty = signed_empty();
    assert!(verify_index(&s.artifact(), &plugins.index_key(), REG, None, Some(&empty)).is_ok());
}

fn fetch_with(revocations: Option<&VerifiedRevocations>) -> (Result<(), SignedIndexError>, Server) {
    let plugins = Key::new();
    let s = publish(&plugins, &Spec::index("1.0.3"));
    let server = serve(&s);
    let client = Client::with_loopback_http_for_tests(Box::new(Anonymous));
    let r = fetch_and_verify_index(
        &client,
        &reference(&server),
        &plugins.index_key(),
        None,
        revocations,
    )
    .map(|_| ());
    (r, server)
}

#[test]
fn fetch_refuses_a_missing_revocation_list_before_any_request() {
    let (r, server) = fetch_with(None);
    assert_unusable(&r.unwrap_err());
    assert!(server.requests().is_empty());
}

#[test]
fn fetch_refuses_the_unsigned_default_list_of_a_cache_miss_before_any_request() {
    let missed = cache_miss();
    let (r, server) = fetch_with(missed.as_ref());
    assert_unusable(&r.unwrap_err());
    assert!(server.requests().is_empty());
}

#[test]
fn fetch_accepts_a_signed_empty_list() {
    let empty = signed_empty();
    let (r, _server) = fetch_with(Some(&empty));
    r.unwrap();
}

// ---- the default index in a search: cache and floor (I11 and I12, search parts) ----

const NOW: &str = "2026-12-01T10:00:00Z";
const EARLIER: &str = "2026-11-30T09:00:00Z";

fn listed() -> Index {
    Index::parse(include_bytes!(
        "../../../schemas/v3/conformance/plugin-index/valid/one-data-plugin.json"
    ))
    .unwrap()
}

/// Read the default index that `s` publishes, with `key` and a cache in `dir`.
fn search_read(s: &Signed, key: Option<&IndexKey>, cache: &IndexCache) -> (IndexRead, Server) {
    let server = serve(s);
    let spec = IndexSpec::default_index_at_for_tests(format!(
        "oci://{}/slopvac/plugin-index",
        server.registry()
    ));
    let client = Client::with_loopback_http_for_tests(Box::new(Anonymous));
    let read = IndexReader::new(cache, key, Some(&signed_empty()), NOW)
        .read(&spec, &Network::Online(&client));
    (read, server)
}

/// A hook that runs once, inside the next manifest request.
type Hook = Box<dyn FnOnce() + Send>;

/// A registry whose artifact a test replaces, or takes away so every request fails.
struct Switch {
    server: Server,
    state: Arc<Mutex<Option<Signed>>>,
    hook: Arc<Mutex<Option<Hook>>>,
}

impl Switch {
    fn start(s: Signed) -> Self {
        let state = Arc::new(Mutex::new(Some(s)));
        let hook: Arc<Mutex<Option<Hook>>> = Arc::new(Mutex::new(None));
        let (state2, hook2) = (Arc::clone(&state), Arc::clone(&hook));
        let server = Server::start(move |req| {
            if req.path.ends_with("/manifests/latest") {
                let next = hook2.lock().unwrap().take();
                if let Some(run) = next {
                    run();
                }
            }
            match state2.lock().unwrap().as_ref() {
                Some(s) => respond(s, req),
                None => Response::new(500),
            }
        });
        Self {
            server,
            state,
            hook,
        }
    }
    fn set(&self, s: Option<Signed>) {
        *self.state.lock().unwrap() = s;
    }
    fn source(&self) -> String {
        format!("oci://{}/slopvac/plugin-index", self.server.registry())
    }
    fn spec(&self) -> IndexSpec {
        IndexSpec::default_index_at_for_tests(self.source())
    }
}

/// An index artifact whose document lists [`listed`].
fn listing(signer: &Key, version: &str) -> Signed {
    publish(
        signer,
        &Spec {
            layers: vec![(MEDIA_PLUGIN_INDEX, listed().to_json().into_bytes())],
            ..Spec::index(version)
        },
    )
}

/// Read the default index from `switch` at `now`, online.
fn read_at(
    switch: &Switch,
    cache: &IndexCache,
    key: &IndexKey,
    revocations: &VerifiedRevocations,
    now: &str,
) -> IndexRead {
    let client = Client::with_loopback_http_for_tests(Box::new(Anonymous));
    IndexReader::new(cache, Some(key), Some(revocations), now)
        .read(&switch.spec(), &Network::Online(&client))
}

/// Accept what `switch` serves at [`EARLIER`], so the cache holds it.
fn seed(switch: &Switch, cache: &IndexCache, key: &IndexKey) {
    let read = read_at(switch, cache, key, &signed_empty(), EARLIER);
    assert_eq!(read.notice(), None);
}

#[test]
fn a_fresh_default_index_is_cached_with_its_floor() {
    let plugins = Key::new();
    let s = publish(&plugins, &Spec::index("1.0.7"));
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    let (read, server) = search_read(&s, Some(&plugins.index_key()), &cache);
    assert_eq!((read.notice(), read.cached_at()), (None, None));
    let source = format!("oci://{}/slopvac/plugin-index", server.registry());
    let cached = cache.read("slopvac", &source, true).unwrap();
    assert_eq!(cached.floor(), Some(&IndexFloor::new("1.0.7", NOT_BEFORE)));
}

#[test]
fn without_a_usable_plugins_key_the_default_index_is_not_fetched() {
    let plugins = Key::new();
    let s = publish(&plugins, &Spec::index("1.0.7"));
    let dir = private_dir();
    let (read, server) = search_read(&s, None, &IndexCache::new(dir.path()));
    assert_eq!(
        (read.index(), read.notice()),
        (None, Some(IndexNotice::SignatureInvalid))
    );
    assert!(server.requests().is_empty());
}

#[rstest]
#[case::online(true)]
#[case::offline(false)]
fn a_cache_signed_by_a_since_revoked_plugins_key_is_refused(#[case] online: bool) {
    let plugins = Key::new();
    let key = plugins.index_key();
    let switch = Switch::start(listing(&plugins, "1.0.1"));
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    seed(&switch, &cache, &key);
    let before = switch.server.requests().len();
    let revoked = revoking(&[key.key_id().as_str()]);
    let read = if online {
        read_at(&switch, &cache, &key, &revoked, NOW)
    } else {
        IndexReader::new(&cache, Some(&key), Some(&revoked), NOW)
            .read(&switch.spec(), &Network::Offline)
    };
    assert_eq!(
        (read.index(), read.notice()),
        (None, Some(IndexNotice::KeyRevoked))
    );
    assert_eq!(read.notice().unwrap().code(), "index-key-revoked");
    assert_eq!(switch.server.requests().len(), before, "no request");
}

#[test]
fn an_edited_cache_file_is_refused_on_read() {
    let plugins = Key::new();
    let key = plugins.index_key();
    let switch = Switch::start(listing(&plugins, "1.0.1"));
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    seed(&switch, &cache, &key);
    let offline = |cache: &IndexCache| {
        IndexReader::new(cache, Some(&key), Some(&signed_empty()), NOW)
            .read(&switch.spec(), &Network::Offline)
    };
    assert_eq!(offline(&cache).index(), Some(&listed()));
    let path = cache.file("slopvac").unwrap();
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    doc["document"] = serde_json::Value::String(Index::default().to_json());
    std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
    assert_eq!(offline(&cache).index(), None);
}

/// Replace the document in the default index's cache file in `cache` with `document`, and keep
/// its evidence.
fn edit_cached_document(cache: &IndexCache, document: String) {
    let path = cache.file("slopvac").unwrap();
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    doc["document"] = serde_json::Value::String(document);
    std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
}

/// A cached document that fails the checks of section 4 makes the record no cache: offline
/// the index shows no cache, and online the search fetches it again (plugin-index.md,
/// section 9).
#[test]
fn a_cached_document_that_fails_the_reader_counts_as_no_cache() {
    let plugins = Key::new();
    let key = plugins.index_key();
    let switch = Switch::start(listing(&plugins, "1.0.1"));
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    seed(&switch, &cache, &key);
    edit_cached_document(&cache, listed().to_json().replace("\"data\"", "\"other\""));
    let read = IndexReader::new(&cache, Some(&key), Some(&signed_empty()), NOW)
        .read(&switch.spec(), &Network::Offline);
    assert_eq!(
        (read.index(), read.notice()),
        (None, Some(IndexNotice::OfflineNoCache))
    );
    let state = private_dir();
    let in_force = confirmed_source(
        state.path(),
        "2026-11-20T00:00:00Z",
        "2026-12-19T00:00:00Z",
        NOW,
    );
    let search = IndexSearch::new(
        Network::Offline,
        Some(&in_force),
        Some(key.clone()),
        vec![switch.spec()],
        Some(cache.clone()),
        NOW,
    );
    let err = search_indexes(&search, "acme", None, &mut Vec::new()).unwrap_err();
    assert_eq!(err.code(), "offline-network-needed", "{err}");
    // Online, a failed fetch has no cache to fall back to, and a good fetch reads it afresh.
    switch.set(None);
    let read = read_at(&switch, &cache, &key, &signed_empty(), NOW);
    assert_eq!(
        (read.index(), read.notice()),
        (None, Some(IndexNotice::FetchFailed))
    );
    switch.set(Some(listing(&plugins, "1.0.1")));
    let read = read_at(&switch, &cache, &key, &signed_empty(), NOW);
    assert_eq!(
        (read.index(), read.notice(), read.cached_at()),
        (Some(&listed()), None, None)
    );
}

/// A cached document that the reader accepts but that differs from its signed layer is a
/// refusal with `index-signature-invalid`, and not a missing cache (plugin-index.md,
/// section 9).
#[test]
fn a_parseable_cached_document_that_differs_from_its_signed_digest_is_index_signature_invalid() {
    let plugins = Key::new();
    let key = plugins.index_key();
    let switch = Switch::start(listing(&plugins, "1.0.1"));
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    seed(&switch, &cache, &key);
    edit_cached_document(&cache, Index::default().to_json());
    let read = IndexReader::new(&cache, Some(&key), Some(&signed_empty()), NOW)
        .read(&switch.spec(), &Network::Offline);
    assert_eq!(
        (read.index(), read.notice()),
        (None, Some(IndexNotice::SignatureInvalid))
    );
    let state = private_dir();
    let in_force = confirmed_source(
        state.path(),
        "2026-11-20T00:00:00Z",
        "2026-12-19T00:00:00Z",
        NOW,
    );
    let (code, text) = search_default(&switch, Network::Offline, &key, &in_force, cache);
    assert_eq!(code, 2, "{text}");
    assert!(text.contains("notice[index-signature-invalid]: "), "{text}");
    assert!(!text.contains("acme/acme-style"), "{text}");
}

#[test]
fn a_failed_fetch_falls_back_to_the_cache_as_it_is_now_and_not_as_it_was_read() {
    let plugins = Key::new();
    let key = plugins.index_key();
    // Search A reads the cache and finds the empty index 1.0.1.
    let switch = Switch::start(publish(&plugins, &Spec::index("1.0.1")));
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    seed(&switch, &cache, &key);
    // While A's request is in flight, search B accepts 1.0.2, which lists a plugin. Then the
    // registry fails A's request.
    let v2 = listing(&plugins, "1.0.2");
    let (state, b_cache, b_key, b_spec) = (
        Arc::clone(&switch.state),
        cache.clone(),
        key.clone(),
        switch.spec(),
    );
    *switch.hook.lock().unwrap() = Some(Box::new(move || {
        *state.lock().unwrap() = Some(v2);
        let client = Client::with_loopback_http_for_tests(Box::new(Anonymous));
        let b = IndexReader::new(&b_cache, Some(&b_key), Some(&signed_empty()), NOW)
            .read(&b_spec, &Network::Online(&client));
        assert_eq!(b.notice(), None);
        *state.lock().unwrap() = None;
    }));
    let a = read_at(
        &switch,
        &cache,
        &key,
        &signed_empty(),
        "2026-12-01T11:00:00Z",
    );
    assert_eq!(a.notice(), Some(IndexNotice::FetchFailed));
    assert_eq!((a.index(), a.cached_at()), (Some(&listed()), Some(NOW)));
}

// ---- the floor comes from the signed statement, and a fresh index needs its floor stored ----

/// Make the next write of the cache in `dir` fail: with `too_large`, through a cap that the
/// cached record fills; otherwise by a directory in place of the lock file. Gives the cache to
/// read with.
fn failing_writes(dir: &std::path::Path, too_large: bool) -> IndexCache {
    let cache = IndexCache::new(dir);
    if too_large {
        let len = std::fs::metadata(cache.file("slopvac").unwrap())
            .unwrap()
            .len();
        return IndexCache::with_cap_for_tests(dir, len);
    }
    let lock = dir.join(".lock");
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    cache
}

#[rstest]
#[case::record_too_large(true)]
#[case::lock_refused(false)]
fn a_default_index_whose_floor_cannot_be_stored_is_not_shown_as_fresh(#[case] too_large: bool) {
    let plugins = Key::new();
    let key = plugins.index_key();
    let switch = Switch::start(publish(&plugins, &Spec::index("1.0.5")));
    let dir = private_dir();
    seed(&switch, &IndexCache::new(dir.path()), &key);
    let cache = failing_writes(dir.path(), too_large);
    switch.set(Some(listing(&plugins, "1.0.6")));
    let read = read_at(&switch, &cache, &key, &signed_empty(), NOW);
    assert_eq!(read.notice(), Some(IndexNotice::FetchFailed));
    assert_ne!(read.index(), Some(&listed()), "the unstored index is shown");
    if too_large {
        // The fallback reads the cache under its lock and shows the stored index.
        assert_eq!(
            (read.index(), read.cached_at()),
            (Some(&Index::default()), Some(EARLIER))
        );
    } else {
        // Without the lock the fallback shows no cache.
        assert_eq!(read.index(), None);
    }
}

// ---- freshness of the revocation list (threat-model.md, section 5.3) ----

#[test]
fn online_an_expired_revocation_list_verifies_no_default_index() {
    let plugins = Key::new();
    let key = plugins.index_key();
    let switch = Switch::start(listing(&plugins, "1.0.1"));
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    seed(&switch, &cache, &key);
    let before = switch.server.requests().len();
    let read = read_at(&switch, &cache, &key, &expired_list(), NOW);
    assert_eq!(
        (read.index(), read.notice()),
        (None, Some(IndexNotice::RevocationsUnavailable))
    );
    assert_eq!(
        read.notice().unwrap().code(),
        "index-revocations-unavailable"
    );
    assert_eq!(switch.server.requests().len(), before, "no request");
}

#[test]
fn offline_an_expired_revocation_list_still_verifies_the_cache_with_a_warning() {
    let plugins = Key::new();
    let key = plugins.index_key();
    let switch = Switch::start(listing(&plugins, "1.0.1"));
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    seed(&switch, &cache, &key);
    let expired = expired_list();
    let capture = log_capture::Capture::default();
    // As in `index_fetch.rs`: a second live dispatcher keeps the interest of each callsite
    // from being cached by a thread that runs without a subscriber.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let read = tracing::subscriber::with_default(capture.clone(), || {
        IndexReader::new(&cache, Some(&key), Some(&expired), NOW)
            .read(&switch.spec(), &Network::Offline)
    });
    assert_eq!(
        (read.index(), read.cached_at(), read.notice()),
        (Some(&listed()), Some(EARLIER), None)
    );
    let warned = capture.events().into_iter().any(|(level, fields)| {
        level == tracing::Level::WARN
            && fields
                .iter()
                .any(|(name, value)| name == "code" && value == "revocation-list-stale")
    });
    assert!(warned, "{:?}", capture.events());
    // The warning is returned as well, apart from the notice, so the read stays complete.
    let warning = read.warning().unwrap();
    assert_eq!(
        warning,
        &RevocationNotice::Stale {
            issued: "2026-10-30T00:00:00Z".to_owned(),
            expires: "2026-11-29T00:00:00Z".to_owned(),
        }
    );
    assert_eq!(warning.code(), "revocation-list-stale");
}

#[test]
fn offline_a_list_in_force_or_no_cache_gives_no_stale_warning() {
    let plugins = Key::new();
    let key = plugins.index_key();
    let switch = Switch::start(listing(&plugins, "1.0.1"));
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    seed(&switch, &cache, &key);
    let in_force = IndexReader::new(&cache, Some(&key), Some(&signed_empty()), NOW)
        .read(&switch.spec(), &Network::Offline);
    assert_eq!(
        (in_force.index(), in_force.warning()),
        (Some(&listed()), None)
    );
    let empty = private_dir();
    let no_cache = IndexReader::new(
        &IndexCache::new(empty.path()),
        Some(&key),
        Some(&expired_list()),
        NOW,
    )
    .read(&switch.spec(), &Network::Offline);
    assert_eq!(
        (no_cache.notice(), no_cache.warning()),
        (Some(IndexNotice::OfflineNoCache), None)
    );
}

// ---- a clock that is not a UTC timestamp confirms no list (threat-model.md, section 5.3) ----

#[rstest]
#[case::online(true)]
#[case::offline(false)]
fn a_malformed_clock_verifies_no_default_index(#[case] online: bool) {
    let plugins = Key::new();
    let key = plugins.index_key();
    let switch = Switch::start(listing(&plugins, "1.0.1"));
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    seed(&switch, &cache, &key);
    let before = switch.server.requests().len();
    let (list, now) = (signed_empty(), "yesterday");
    let read = if online {
        read_at(&switch, &cache, &key, &list, now)
    } else {
        IndexReader::new(&cache, Some(&key), Some(&list), now)
            .read(&switch.spec(), &Network::Offline)
    };
    assert_eq!(
        (read.index(), read.notice()),
        (None, Some(IndexNotice::RevocationsUnavailable))
    );
    assert_eq!(switch.server.requests().len(), before, "no request");
}

#[test]
fn a_counting_client_counts_every_default_index_request_that_completes() {
    let plugins = Key::new();
    let s = listing(&plugins, "1.0.7");
    let server = public_registry(&s);
    let spec = IndexSpec::default_index_at_for_tests(format!(
        "oci://{}/slopvac/plugin-index",
        server.registry()
    ));
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let client = Client::counting_loopback_for_tests(Box::new(StaleLogin), Arc::clone(&attempts));
    let read = IndexReader::new(
        &cache,
        Some(&plugins.index_key()),
        Some(&signed_empty()),
        NOW,
    )
    .read(&spec, &Network::Online(&client));
    // The transport matches the plaintext listener, so every request completes, and the
    // anonymous retry client shares the counter.
    assert!(read.index().is_some());
    let seen = server.requests().len();
    assert!(seen > 0, "the listener saw no request");
    assert_eq!(
        attempts.load(std::sync::atomic::Ordering::SeqCst),
        seen,
        "the counter must advance once per completed request"
    );
}

#[test]
fn an_inherited_login_does_not_stop_a_fresh_machine_from_fetching_the_revocation_list() {
    let plugins = Key::new();
    let s = listing(&plugins, "1.0.7");
    let server = public_registry(&s);
    let spec = IndexSpec::default_index_at_for_tests(format!(
        "oci://{}/slopvac/plugin-index",
        server.registry()
    ));
    let root = revocations::Root::new();
    let statement =
        revocations::list_json("2026-11-20T00:00:00Z", "2026-12-19T00:00:00Z", &[], &[]);
    let lists =
        revocations::ListServer::start_public(Some(revocations::Signed::by(&root, statement)));
    let state = private_dir();
    let source =
        Revocations::with_root_for_tests(state.path(), root.public(), lists.source(), NOW).unwrap();
    let dir = private_dir();
    let client = Client::with_loopback_http_for_tests(Box::new(StaleLogin));
    let search = IndexSearch::new(
        Network::Online(&client),
        Some(&source),
        Some(plugins.index_key()),
        vec![spec],
        Some(IndexCache::new(dir.path())),
        NOW,
    );
    let mut out = Vec::new();
    let code = search_indexes(&search, "acme", None, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("notice["), "{text}");
    assert!(lists.fetches() > 0);
    assert_eq!(
        token_requests(&lists.server),
        [true, false],
        "a login token request, then one anonymous request"
    );
}

// ---- what `plugins search` prints for the default index (plugin-index.md, section 9) ----

/// A revocation source in `dir` that the search confirms, at the clock `now`. Its cache holds
/// the list that a test root signed for `issued` to `expires`, fetched at `issued`.
fn confirmed_source(dir: &std::path::Path, issued: &str, expires: &str, now: &str) -> Revocations {
    let root = revocations::Root::new();
    let statement = revocations::list_json(issued, expires, &[], &[]);
    let lists = revocations::ListServer::start(Some(revocations::Signed::by(&root, statement)));
    let client = Client::with_loopback_http_for_tests(Box::new(Anonymous));
    Revocations::with_root_for_tests(dir, root.public(), lists.source(), issued)
        .unwrap()
        .refresh(&client)
        .unwrap();
    Revocations::with_root_for_tests(dir, root.public(), lists.source(), now).unwrap()
}

/// Run `plugins search acme` over the default index that `switch` serves, at [`NOW`], with no
/// tracing subscriber, so only the output can show a warning. Gives the exit and the output.
fn search_default(
    switch: &Switch,
    network: Network<'_>,
    key: &IndexKey,
    revocations: &Revocations,
    cache: IndexCache,
) -> (u8, String) {
    let search = IndexSearch::new(
        network,
        Some(revocations),
        Some(key.clone()),
        vec![switch.spec()],
        Some(cache),
        NOW,
    );
    let mut out = Vec::new();
    let code = search_indexes(&search, "acme", None, &mut out).unwrap();
    (code, String::from_utf8(out).unwrap())
}

#[test]
fn offline_a_search_over_a_cache_verified_with_an_expired_list_prints_the_warning_and_exits_0() {
    let plugins = Key::new();
    let key = plugins.index_key();
    let switch = Switch::start(listing(&plugins, "1.0.1"));
    let dir = private_dir();
    seed(&switch, &IndexCache::new(dir.path()), &key);
    let expired_dir = private_dir();
    let stale = confirmed_source(
        expired_dir.path(),
        "2026-10-30T00:00:00Z",
        "2026-11-29T00:00:00Z",
        NOW,
    );
    let (code, text) = search_default(
        &switch,
        Network::Offline,
        &key,
        &stale,
        IndexCache::new(dir.path()),
    );
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("acme/acme-style 1.2.0"), "{text}");
    assert!(text.contains("notice[revocation-list-stale]: "), "{text}");
    // A list in force gives no warning.
    let fresh = private_dir();
    let in_force = confirmed_source(
        fresh.path(),
        "2026-11-20T00:00:00Z",
        "2026-12-19T00:00:00Z",
        NOW,
    );
    let (code, text) = search_default(
        &switch,
        Network::Offline,
        &key,
        &in_force,
        IndexCache::new(dir.path()),
    );
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("acme/acme-style 1.2.0"), "{text}");
    assert!(!text.contains("notice["), "{text}");
}

#[rstest]
#[case::record_too_large(true)]
#[case::lock_refused(false)]
fn online_a_default_index_that_the_cache_cannot_record_prints_index_fetch_failed_and_exits_2(
    #[case] too_large: bool,
) {
    let plugins = Key::new();
    let key = plugins.index_key();
    let switch = Switch::start(publish(&plugins, &Spec::index("1.0.5")));
    let dir = private_dir();
    seed(&switch, &IndexCache::new(dir.path()), &key);
    let cache = failing_writes(dir.path(), too_large);
    switch.set(Some(listing(&plugins, "1.0.6")));
    let state = private_dir();
    let in_force = confirmed_source(
        state.path(),
        "2026-11-20T00:00:00Z",
        "2026-12-19T00:00:00Z",
        NOW,
    );
    let client = Client::with_loopback_http_for_tests(Box::new(Anonymous));
    let (code, text) = search_default(&switch, Network::Online(&client), &key, &in_force, cache);
    assert_eq!(code, 2, "{text}");
    assert!(
        text.contains(
            "notice[index-fetch-failed]: index `slopvac` could not be fetched, read or recorded in its cache"
        ),
        "{text}"
    );
    assert!(
        !text.contains(&switch.server.registry()),
        "the source is named: {text}"
    );
    assert!(
        !text.contains("acme/acme-style"),
        "the fetched document is shown: {text}"
    );
}

// ---- `plugins search` refreshes the revocation list first (plugin-index.md, section 9) ----

/// A fresh machine: the list a test root signed is served, and the state directory holds none.
struct FreshMachine {
    plugins: Key,
    switch: Switch,
    lists: revocations::ListServer,
    root: revocations::Root,
    state: tempfile::TempDir,
    cache: tempfile::TempDir,
}

impl FreshMachine {
    fn new() -> Self {
        let plugins = Key::new();
        let switch = Switch::start(listing(&plugins, "1.0.1"));
        let root = revocations::Root::new();
        let statement =
            revocations::list_json("2026-11-20T00:00:00Z", "2026-12-19T00:00:00Z", &[], &[]);
        let lists = revocations::ListServer::start(Some(revocations::Signed::by(&root, statement)));
        Self {
            plugins,
            switch,
            lists,
            root,
            state: private_dir(),
            cache: private_dir(),
        }
    }

    fn revocations(&self) -> Revocations {
        Revocations::with_root_for_tests(
            self.state.path(),
            self.root.public(),
            self.lists.source(),
            NOW,
        )
        .unwrap()
    }

    /// `plugins search acme` over `specs`, as the binary runs it: `(exit, text, notices)` or the
    /// JSON document when `json` is set (then the text is empty).
    fn search(
        &self,
        network: Network<'_>,
        specs: Vec<IndexSpec>,
        json: bool,
    ) -> (u8, String, String) {
        self.search_selecting(network, specs, json, None)
    }

    /// As [`Self::search`], with `--index <name>` when `index` is set.
    fn search_selecting(
        &self,
        network: Network<'_>,
        specs: Vec<IndexSpec>,
        json: bool,
        index: Option<&str>,
    ) -> (u8, String, String) {
        let revocations = self.revocations();
        let search = IndexSearch::new(
            network,
            Some(&revocations),
            Some(self.plugins.index_key()),
            specs,
            Some(IndexCache::new(self.cache.path())),
            NOW,
        );
        let mut words = vec!["plugins", "search", "acme"];
        if let Some(name) = index {
            words.extend(["--index", name]);
        }
        let matches = command().try_get_matches_from(words).unwrap();
        let (_, m) = matches.subcommand().unwrap();
        let (mut out, mut notices) = (Vec::new(), Vec::new());
        let code = if json {
            search_json(&search, m, &mut out, str::to_owned).unwrap()
        } else {
            search_with_notices(&search, m, &mut out, &mut notices).unwrap()
        };
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(notices).unwrap(),
        )
    }

    fn list_is_cached(&self) -> bool {
        self.revocations().cache_file().exists()
    }
}

/// Every file of the cache directory, by name, with its bytes.
fn cache_files(dir: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (
                e.file_name().into_string().unwrap(),
                std::fs::read(e.path()).unwrap_or_default(),
            )
        })
        .collect()
}

/// TM-64: a search, as the binary runs it, over a default index that went back to a lower
/// version, and over one with an earlier `notBefore`. The rolled-back document lists another
/// plugin (`acme-rogue`) than the cached one (`acme-style`). Each is refused with
/// `index-rollback`, the search shows the cached listing and not the rejected one, it exits 2,
/// and the cache directory is byte for byte what it was.
#[rstest]
#[case::lower_version("1.0.4", NOT_BEFORE)]
#[case::earlier_not_before("1.0.6", "2026-10-01T00:00:00Z")]
fn tm64_a_search_over_a_rolled_back_default_index_shows_the_cache_and_exits_2(
    #[case] version: &str,
    #[case] not_before: &str,
) {
    let m = FreshMachine::new();
    m.switch.set(Some(listing(&m.plugins, "1.0.5")));
    let client = online_client();
    let (code, text, _) = m.search(Network::Online(&client), vec![m.switch.spec()], false);
    assert_eq!(code, 0, "{text}");
    let before = cache_files(m.cache.path());
    assert!(!before.is_empty(), "the first search filled the cache");
    let rogue = Index::parse(
        listed()
            .to_json()
            .replace("acme-style", "acme-rogue")
            .as_bytes(),
    )
    .unwrap();
    m.switch.set(Some(publish(
        &m.plugins,
        &Spec {
            not_before,
            layers: vec![(MEDIA_PLUGIN_INDEX, rogue.to_json().into_bytes())],
            ..Spec::index(version)
        },
    )));

    let (code, text, notices) = m.search(Network::Online(&client), vec![m.switch.spec()], false);

    assert_eq!(code, 2, "{text}{notices}");
    assert!(
        format!("{text}{notices}").contains("notice[index-rollback]"),
        "{text}{notices}"
    );
    assert!(
        text.contains("acme/acme-style 1.2.0"),
        "the cache shows: {text}"
    );
    let cache = IndexCache::new(m.cache.path());
    let kept = cache.read("slopvac", &m.switch.source(), true).unwrap();
    assert_eq!(kept.floor(), Some(&IndexFloor::new("1.0.5", NOT_BEFORE)));
    assert!(!text.contains("acme-rogue"), "the rejected one: {text}");
    assert_eq!(kept.index().to_json(), listed().to_json());
    assert_eq!(cache_files(m.cache.path()), before);
}

/// TM-64, the unsigned half: a default index at a higher version whose manifest carries no
/// statement and no signature layer is refused with `index-signature-invalid`, the search shows
/// the cache and exits 2, and the cache directory is byte for byte what it was.
#[test]
fn tm64_a_search_over_an_unsigned_replacement_index_shows_the_cache_and_exits_2() {
    let m = FreshMachine::new();
    m.switch.set(Some(listing(&m.plugins, "1.0.5")));
    let client = online_client();
    let (code, text, _) = m.search(Network::Online(&client), vec![m.switch.spec()], false);
    assert_eq!(code, 0, "{text}");
    let before = cache_files(m.cache.path());
    assert!(!before.is_empty(), "the first search filled the cache");
    let rogue = Index::parse(
        listed()
            .to_json()
            .replace("acme-style", "acme-rogue")
            .as_bytes(),
    )
    .unwrap();
    let mut unsigned = publish(
        &m.plugins,
        &Spec {
            layers: vec![(MEDIA_PLUGIN_INDEX, rogue.to_json().into_bytes())],
            ..Spec::index("1.0.9")
        },
    );
    unsigned
        .manifest
        .layers
        .retain(|l| l.media_type != MEDIA_STATEMENT && l.media_type != MEDIA_MINISIG);
    assert_eq!(unsigned.manifest.layers.len(), 1, "only the document stays");
    m.switch.set(Some(unsigned));

    let (code, text, notices) = m.search(Network::Online(&client), vec![m.switch.spec()], false);

    assert_eq!(code, 2, "{text}{notices}");
    assert!(
        format!("{text}{notices}").contains("notice[index-signature-invalid]"),
        "{text}{notices}"
    );
    assert!(
        text.contains("acme/acme-style 1.2.0"),
        "the cache shows: {text}"
    );
    assert!(!text.contains("acme-rogue"), "the rejected one: {text}");
    assert_eq!(cache_files(m.cache.path()), before);
}

fn online_client() -> Client {
    Client::with_loopback_http_for_tests(Box::new(Anonymous))
}

#[test]
fn online_a_text_search_refreshes_the_list_before_it_reads_the_default_index() {
    let m = FreshMachine::new();
    let client = online_client();
    let (code, text, _) = m.search(Network::Online(&client), vec![m.switch.spec()], false);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("acme/acme-style 1.2.0"), "{text}");
    assert!(!text.contains("index-revocations-unavailable"), "{text}");
    assert_eq!(m.lists.fetches(), 1);
    assert!(m.list_is_cached(), "the list is cached in the state dir");
}

#[test]
fn online_a_json_search_refreshes_the_list_before_it_reads_the_default_index() {
    let m = FreshMachine::new();
    let client = online_client();
    let (code, out, _) = m.search(Network::Online(&client), vec![m.switch.spec()], true);
    assert_eq!(code, 0, "{out}");
    let doc = plugins_output::document(&out);
    assert_eq!(doc["result"]["listings"][0]["id"], "acme-style", "{out}");
    assert!(
        plugins_output::notice_codes(&doc).is_empty(),
        "no notice: {out}"
    );
    assert_eq!(m.lists.fetches(), 1);
    assert!(m.list_is_cached(), "the list is cached in the state dir");
}

#[test]
fn offline_a_search_without_a_cached_list_fetches_none_and_notes_the_default_index() {
    let m = FreshMachine::new();
    // An offline search needs a cache to read, so the default index is cached earlier.
    seed(
        &m.switch,
        &IndexCache::new(m.cache.path()),
        &m.plugins.index_key(),
    );
    let before = m.switch.server.requests().len();
    let (code, text, _) = m.search(Network::Offline, vec![m.switch.spec()], false);
    assert_eq!(code, 2, "{text}");
    assert!(
        text.contains("notice[index-revocations-unavailable]: "),
        "{text}"
    );
    assert_eq!(m.lists.fetches(), 0, "no revocation request");
    assert_eq!(
        m.switch.server.requests().len(),
        before,
        "no request at all"
    );
    assert!(!m.list_is_cached());
}

#[test]
fn online_a_failed_refresh_leaves_an_unexpired_cached_list_in_force() {
    let m = FreshMachine::new();
    let client = online_client();
    m.revocations().refresh(&client).unwrap();
    assert!(m.list_is_cached());
    m.lists.serve(None);
    let before = m.lists.fetches();
    let (code, text, _) = m.search(Network::Online(&client), vec![m.switch.spec()], false);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("acme/acme-style 1.2.0"), "{text}");
    assert!(!text.contains("notice["), "{text}");
    assert_eq!(m.lists.fetches(), before + 1, "the refresh was tried");
}

#[test]
fn online_a_search_selecting_an_extra_index_makes_no_revocation_request() {
    let m = FreshMachine::new();
    let body = listed().to_json().into_bytes();
    let extra = Server::start(move |_| Response::new(200).body(body.clone()));
    let source = format!("https://{}/index.json", extra.registry());
    let client = online_client();
    // The default index is configured too, but `--index acme` leaves it out of the selection.
    let (code, text, _) = m.search_selecting(
        Network::Online(&client),
        vec![m.switch.spec(), IndexSpec::extra("acme", &source)],
        false,
        Some("acme"),
    );
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("acme/acme-style 1.2.0"), "{text}");
    assert_eq!(m.lists.fetches(), 0, "no revocation request");
    assert!(!m.list_is_cached());
}

// ---- search without a plugin execution policy (section 5.1) ----

/// Under a revocation list in force, a compiled plugins key that does not parse refuses the
/// default index and still shows the extra index. The valid key shows the default index too.
#[rstest]
#[case::bad_key(false)]
#[case::valid_key(true)]
fn a_bad_compiled_plugins_key_refuses_the_default_index_and_still_shows_the_extras(
    #[case] valid: bool,
) {
    let plugins = Key::new();
    let switch = Switch::start(listing(&plugins, "1.0.1"));
    let body = listed().to_json().into_bytes();
    let extra = Server::start(move |_| Response::new(200).body(body.clone()));
    let source = format!("https://{}/index.json", extra.registry());
    let key = if valid {
        Some(plugins.index_key())
    } else {
        IndexKey::from_pub_file("not a minisign public key").ok()
    };
    assert_eq!(key.is_some(), valid, "the bad key does not parse");
    let state = private_dir();
    let in_force = confirmed_source(
        state.path(),
        "2026-11-20T00:00:00Z",
        "2026-12-19T00:00:00Z",
        NOW,
    );
    let dir = private_dir();
    let client = Client::with_loopback_http_for_tests(Box::new(Anonymous));
    let search = IndexSearch::new(
        Network::Online(&client),
        Some(&in_force),
        key,
        vec![switch.spec(), IndexSpec::extra("acme", &source)],
        Some(IndexCache::new(dir.path())),
        NOW,
    );
    let mut out = Vec::new();
    let code = search_indexes(&search, "acme", None, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("acme/acme-style 1.2.0"), "{text}");
    if valid {
        assert_eq!(code, 0, "{text}");
        assert!(text.contains("listed by slopvac, acme"), "{text}");
        assert!(!text.contains("notice["), "{text}");
    } else {
        assert_eq!(code, 2, "{text}");
        assert!(!text.contains("listed by slopvac"), "{text}");
        assert!(text.contains("notice[index-signature-invalid]: "), "{text}");
    }
}

mod conformance {
    use super::*;

    /// Contract case I12 (docs/contract/plugin-index.md).
    #[rstest]
    #[case::lower_version("1.0.4", NOT_BEFORE)]
    #[case::earlier_not_before("1.0.5", "2026-10-31T23:59:59Z")]
    fn i12_an_index_below_the_floor_is_a_rollback(#[case] version: &str, #[case] not_before: &str) {
        let plugins = Key::new();
        let s = publish(
            &plugins,
            &Spec {
                not_before,
                ..Spec::index(version)
            },
        );
        let floor = IndexFloor::new("1.0.5", NOT_BEFORE);
        let err = check(&s, &plugins.index_key(), Some(&floor)).unwrap_err();
        assert!(matches!(err, SignedIndexError::Rollback(_)), "{err:?}");
    }

    /// Contract case I10 (docs/contract/plugin-index.md).
    #[test]
    fn i10_an_index_signed_by_the_plugins_key_verifies_with_its_floor() {
        let plugins = Key::new();
        let s = publish(&plugins, &Spec::index("1.0.42"));
        let v = verify_index(
            &s.artifact(),
            &plugins.index_key(),
            REG,
            None,
            Some(&signed_empty()),
        )
        .unwrap();
        assert_eq!(v.floor(), &IndexFloor::new("1.0.42", NOT_BEFORE));
        assert_eq!(v.index(), &Index::default());
    }

    /// Contract case I11 (docs/contract/plugin-index.md).
    #[test]
    fn a_release_key_signature_that_names_the_plugins_key_id_is_refused() {
        let (plugins, release) = (Key::new(), Key::new());
        let s = publish(
            &release,
            &Spec {
                key_id: Some(plugins.public().key_id()),
                ..Spec::index("1.0.1")
            },
        );
        let err = check(&s, &plugins.index_key(), None).unwrap_err();
        assert!(
            matches!(err, SignedIndexError::Signature(SignError::BadSignature)),
            "{err:?}"
        );
    }

    /// Contract case I11 (docs/contract/plugin-index.md).
    #[test]
    fn an_index_signed_by_the_release_key_is_refused() {
        let (plugins, release) = (Key::new(), Key::new());
        let s = publish(&release, &Spec::index("1.0.1"));
        let err = check(&s, &plugins.index_key(), None).unwrap_err();
        assert!(
            matches!(
                err,
                SignedIndexError::Signature(SignError::KeyNotPinned { .. })
            ),
            "{err:?}"
        );
        assert!(
            err.to_string()
                .contains("not signed by the plugins key compiled into slopvac"),
            "{err}"
        );
    }

    /// Contract case I11 (docs/contract/plugin-index.md).
    #[rstest]
    #[case::data(ARTIFACT_TYPE_DATA)]
    #[case::code(ARTIFACT_TYPE_CODE)]
    fn i11_a_plugin_artifact_presented_as_the_index_is_refused(#[case] artifact_type: &str) {
        let plugins = Key::new();
        let s = publish(
            &plugins,
            &Spec {
                artifact_type,
                ..Spec::index("1.0.1")
            },
        );
        let err = check(&s, &plugins.index_key(), None).unwrap_err();
        assert!(matches!(err, SignedIndexError::Layout(_)), "{err:?}");
    }

    /// Contract case I11 (docs/contract/plugin-index.md).
    #[test]
    fn fetch_and_verify_index_refuses_another_key_before_it_fetches_the_document() {
        let (plugins, release) = (Key::new(), Key::new());
        let s = publish(&release, &Spec::index("1.0.9"));
        let server = serve(&s);
        let r = Reference::parse(&format!(
            "{}/slopvac/plugin-index:latest",
            server.registry()
        ))
        .unwrap();
        let client = Client::with_loopback_http_for_tests(Box::new(Anonymous));
        let none = signed_empty();
        let err = fetch_and_verify_index(&client, &r, &plugins.index_key(), None, Some(&none))
            .unwrap_err();
        assert!(matches!(err, SignedIndexError::Signature(_)), "{err:?}");
        let document = format!("/blobs/{}", s.manifest.layers[0].digest);
        assert!(
            server
                .requests()
                .iter()
                .all(|q| !q.path.ends_with(&document)),
            "the document was fetched"
        );
    }

    /// Contract case I11 (docs/contract/plugin-index.md).
    #[rstest]
    #[case::another_key(true)]
    #[case::a_plugin_artifact(false)]
    fn i11_a_refused_default_index_shows_the_cache(#[case] other_key: bool) {
        let (plugins, release) = (Key::new(), Key::new());
        let key = plugins.index_key();
        let switch = Switch::start(listing(&plugins, "1.0.1"));
        let dir = private_dir();
        let cache = IndexCache::new(dir.path());
        seed(&switch, &cache, &key);
        switch.set(Some(if other_key {
            publish(&release, &Spec::index("1.0.9"))
        } else {
            publish(
                &plugins,
                &Spec {
                    artifact_type: ARTIFACT_TYPE_DATA,
                    ..Spec::index("1.0.9")
                },
            )
        }));
        let read = read_at(&switch, &cache, &key, &signed_empty(), NOW);
        assert_eq!(read.notice(), Some(IndexNotice::SignatureInvalid));
        assert_eq!(read.notice().unwrap().code(), "index-signature-invalid");
        assert_eq!(
            (read.index(), read.cached_at()),
            (Some(&listed()), Some(EARLIER))
        );
    }

    /// Contract case I12 (docs/contract/plugin-index.md).
    #[rstest]
    #[case::lower_version("1.0.4", NOT_BEFORE)]
    #[case::earlier_not_before("1.0.6", "2026-10-01T00:00:00Z")]
    fn i12_a_rolled_back_default_index_keeps_and_shows_the_cache(
        #[case] version: &str,
        #[case] not_before: &str,
    ) {
        let plugins = Key::new();
        let key = plugins.index_key();
        let switch = Switch::start(listing(&plugins, "1.0.5"));
        let dir = private_dir();
        let cache = IndexCache::new(dir.path());
        seed(&switch, &cache, &key);
        switch.set(Some(publish(
            &plugins,
            &Spec {
                not_before,
                ..Spec::index(version)
            },
        )));
        let read = read_at(&switch, &cache, &key, &signed_empty(), NOW);
        assert_eq!(read.notice(), Some(IndexNotice::Rollback));
        assert_eq!(read.notice().unwrap().code(), "index-rollback");
        assert_eq!(
            (read.index(), read.cached_at()),
            (Some(&listed()), Some(EARLIER))
        );
        let kept = cache.read("slopvac", &switch.source(), true).unwrap();
        let floor = IndexFloor::new("1.0.5", NOT_BEFORE);
        assert_eq!((kept.floor(), kept.fetched_at()), (Some(&floor), EARLIER));
    }

    /// Contract case I10 (docs/contract/plugin-index.md).
    #[test]
    fn the_compiled_index_key_is_the_plugins_key_and_not_the_release_key() {
        let key = IndexKey::compiled().unwrap();
        assert_eq!(key.key_id(), plugins_key().unwrap().key_id());
        assert_ne!(key.key_id(), release_key().unwrap().key_id());
    }

    /// Contract case I10 (docs/contract/plugin-index.md).
    #[rstest]
    #[case::other_id("slopvac", "style")]
    #[case::other_namespace("acme", INDEX_ARTIFACT_ID)]
    fn a_statement_for_another_artifact_is_refused(#[case] namespace: &str, #[case] id: &str) {
        let plugins = Key::new();
        let s = publish(
            &plugins,
            &Spec {
                namespace,
                id,
                ..Spec::index("1.0.1")
            },
        );
        let err = check(&s, &plugins.index_key(), None).unwrap_err();
        assert!(matches!(err, SignedIndexError::Signature(_)), "{err:?}");
    }

    /// Contract case I10 (docs/contract/plugin-index.md).
    #[rstest]
    #[case::major("2.0.1")]
    #[case::minor("1.1.0")]
    #[case::prerelease("1.0.7-rc.1")]
    fn a_version_not_of_the_form_1_0_n_is_refused(#[case] version: &str) {
        let plugins = Key::new();
        let s = publish(&plugins, &Spec::index(version));
        let err = check(&s, &plugins.index_key(), None).unwrap_err();
        assert!(matches!(err, SignedIndexError::Layout(_)), "{err:?}");
    }

    /// Contract case I10 (docs/contract/plugin-index.md).
    #[test]
    fn fetch_and_verify_index_reads_the_artifact_from_the_registry() {
        let plugins = Key::new();
        let s = publish(&plugins, &Spec::index("1.0.9"));
        let server = serve(&s);
        let r = Reference::parse(&format!(
            "{}/slopvac/plugin-index:latest",
            server.registry()
        ))
        .unwrap();
        let client = Client::with_loopback_http_for_tests(Box::new(Anonymous));
        let none = signed_empty();
        let v =
            fetch_and_verify_index(&client, &r, &plugins.index_key(), None, Some(&none)).unwrap();
        assert_eq!(v.floor().version(), "1.0.9");
    }

    /// Contract case I12 (docs/contract/plugin-index.md).
    #[rstest]
    #[case::same("1.0.5", NOT_BEFORE)]
    #[case::newer("1.0.6", "2026-11-02T00:00:00Z")]
    fn an_index_at_or_above_the_floor_verifies(#[case] version: &str, #[case] not_before: &str) {
        let plugins = Key::new();
        let s = publish(
            &plugins,
            &Spec {
                not_before,
                ..Spec::index(version)
            },
        );
        let floor = IndexFloor::new("1.0.5", NOT_BEFORE);
        check(&s, &plugins.index_key(), Some(&floor)).unwrap();
    }

    /// Contract case I12 (docs/contract/plugin-index.md).
    #[test]
    fn an_edit_to_the_cached_floor_alone_does_not_let_an_older_index_in() {
        let plugins = Key::new();
        let key = plugins.index_key();
        let switch = Switch::start(listing(&plugins, "1.0.6"));
        let dir = private_dir();
        let cache = IndexCache::new(dir.path());
        seed(&switch, &cache, &key);
        // Lower the unsigned copy of the floor; the statement and its signature stay valid.
        let path = cache.file("slopvac").unwrap();
        let mut doc: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        doc["floor"]["version"] = serde_json::Value::String("1.0.1".to_owned());
        std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        switch.set(Some(publish(&plugins, &Spec::index("1.0.5"))));
        let read = read_at(&switch, &cache, &key, &signed_empty(), NOW);
        assert_eq!(read.notice(), Some(IndexNotice::Rollback));
        assert_eq!(
            (read.index(), read.cached_at()),
            (Some(&listed()), Some(EARLIER))
        );
        let kept = cache.read("slopvac", &switch.source(), true).unwrap();
        let floor = IndexFloor::new("1.0.6", NOT_BEFORE);
        assert_eq!((kept.floor(), kept.fetched_at()), (Some(&floor), EARLIER));
    }
}

// ---- an inherited registry login does not reach the default index ----

/// A source that offers a login for every registry, as an inherited Docker config or
/// `GITHUB_TOKEN` does.
struct StaleLogin;

impl slopvac_plugins::oci::CredentialSource for StaleLogin {
    fn credential(
        &self,
        _: &str,
    ) -> Result<Option<slopvac_plugins::oci::Credential>, slopvac_plugins::oci::OciError> {
        Ok(Some(slopvac_plugins::oci::Credential {
            username: "slopvac".into(),
            secret: "stale".into(),
        }))
    }
}

/// A public registry that, like GHCR, denies a token request that carries a login it does
/// not accept, and grants an anonymous one.
fn public_registry(s: &Signed) -> Server {
    let s = s.clone();
    let inner = oci_server::with_auth("reg", None, move |req| respond(&s, req));
    Server::start(move |req| {
        if req.path.starts_with("/token?") && req.header("authorization").is_some() {
            return Response::new(401);
        }
        inner(req)
    })
}

/// For each token request that `server` saw, in order, whether it carried a login.
fn token_requests(server: &Server) -> Vec<bool> {
    server
        .requests()
        .iter()
        .filter(|r| r.path.starts_with("/token?"))
        .map(|r| r.header("authorization").is_some())
        .collect()
}

/// A registry whose token endpoint fails with a 500 for a request that carries a login, and
/// grants an anonymous one.
fn failing_registry(s: &Signed) -> Server {
    let s = s.clone();
    let inner = oci_server::with_auth("reg", None, move |req| respond(&s, req));
    Server::start(move |req| {
        if req.path.starts_with("/token?") && req.header("authorization").is_some() {
            return Response::new(500);
        }
        inner(req)
    })
}

#[test]
fn a_server_error_at_the_token_request_is_not_retried_without_the_login() {
    let plugins = Key::new();
    let s = listing(&plugins, "1.0.7");
    let server = failing_registry(&s);
    let spec = IndexSpec::default_index_at_for_tests(format!(
        "oci://{}/slopvac/plugin-index",
        server.registry()
    ));
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    let client = Client::with_loopback_http_for_tests(Box::new(StaleLogin));
    let read = IndexReader::new(
        &cache,
        Some(&plugins.index_key()),
        Some(&signed_empty()),
        NOW,
    )
    .read(&spec, &Network::Online(&client));
    assert!(read.index().is_none());
    assert_eq!(read.notice(), Some(IndexNotice::FetchFailed));
    assert_eq!(
        token_requests(&server),
        [true],
        "one login token request and no anonymous retry"
    );
}

#[test]
fn an_inherited_login_does_not_stop_the_default_index_from_being_read() {
    let plugins = Key::new();
    let s = listing(&plugins, "1.0.7");
    let server = public_registry(&s);
    let spec = IndexSpec::default_index_at_for_tests(format!(
        "oci://{}/slopvac/plugin-index",
        server.registry()
    ));
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    let client = Client::with_loopback_http_for_tests(Box::new(StaleLogin));
    let read = IndexReader::new(
        &cache,
        Some(&plugins.index_key()),
        Some(&signed_empty()),
        NOW,
    )
    .read(&spec, &Network::Online(&client));
    assert_eq!((read.notice(), read.cached_at()), (None, None));
    assert!(read.index().is_some());
    assert_eq!(
        token_requests(&server),
        [true, false],
        "a login token request, then one anonymous request"
    );
}

// ---- a denial that is not a refused login is never retried ----

/// A source that offers no login at all.
struct NoLogin;

impl slopvac_plugins::oci::CredentialSource for NoLogin {
    fn credential(
        &self,
        _: &str,
    ) -> Result<Option<slopvac_plugins::oci::Credential>, slopvac_plugins::oci::OciError> {
        Ok(None)
    }
}

/// A registry that, like [`public_registry`], serves the index, except that `tamper` may
/// replace the answer to any request after the auth wrapper has run for it.
fn tampered_registry(
    s: &Signed,
    tamper: impl Fn(&oci_server::Request) -> Option<Response> + Send + Sync + 'static,
) -> Server {
    let s = s.clone();
    let inner = oci_server::with_auth("reg", None, move |req| {
        tamper(req).unwrap_or_else(|| respond(&s, req))
    });
    Server::start(inner)
}

/// Read the default index from `server` with `login`, and give the notice and the token
/// requests, each as whether it carried a login.
fn read_default_with(
    plugins: &Key,
    server: &Server,
    login: Box<dyn slopvac_plugins::oci::CredentialSource>,
) -> (Option<IndexNotice>, Vec<bool>, usize) {
    let spec = IndexSpec::default_index_at_for_tests(format!(
        "oci://{}/slopvac/plugin-index",
        server.registry()
    ));
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    let client = Client::with_loopback_http_for_tests(login);
    let read = IndexReader::new(
        &cache,
        Some(&plugins.index_key()),
        Some(&signed_empty()),
        NOW,
    )
    .read(&spec, &Network::Online(&client));
    assert!(read.index().is_none());
    (
        read.notice(),
        token_requests(server),
        server.requests().len(),
    )
}

#[test]
fn a_manifest_401_after_a_granted_token_is_not_retried_without_the_login() {
    let plugins = Key::new();
    let s = listing(&plugins, "1.0.7");
    let server = tampered_registry(&s, |req| {
        req.path
            .ends_with("/manifests/latest")
            .then(|| Response::new(401))
    });
    let (notice, tokens, _) = read_default_with(&plugins, &server, Box::new(StaleLogin));
    assert_eq!(notice, Some(IndexNotice::FetchFailed));
    assert_eq!(tokens, [true], "one login token request and no retry");
}

#[test]
fn a_blob_403_after_a_granted_token_is_not_retried_without_the_login() {
    let plugins = Key::new();
    let s = listing(&plugins, "1.0.7");
    let server = tampered_registry(&s, |req| {
        req.path.contains("/blobs/").then(|| Response::new(403))
    });
    let (notice, tokens, _) = read_default_with(&plugins, &server, Box::new(StaleLogin));
    assert_eq!(notice, Some(IndexNotice::FetchFailed));
    assert_eq!(tokens, [true], "one login token request and no retry");
}

#[test]
fn a_token_200_without_a_token_is_not_retried_without_the_login() {
    let plugins = Key::new();
    let s = listing(&plugins, "1.0.7");
    let inner = oci_server::with_auth("reg", None, move |req| respond(&s, req));
    let server = Server::start(move |req| {
        if req.path.starts_with("/token?") {
            return Response::new(200).json(&serde_json::json!({}));
        }
        inner(req)
    });
    let (notice, tokens, _) = read_default_with(&plugins, &server, Box::new(StaleLogin));
    assert_eq!(notice, Some(IndexNotice::FetchFailed));
    assert_eq!(tokens, [true], "one login token request and no retry");
}

#[test]
fn a_token_401_when_no_login_was_sent_is_not_retried() {
    let plugins = Key::new();
    let s = listing(&plugins, "1.0.7");
    let inner = oci_server::with_auth("reg", None, move |req| respond(&s, req));
    let server = Server::start(move |req| {
        if req.path.starts_with("/token?") {
            return Response::new(401);
        }
        inner(req)
    });
    let (notice, tokens, _) = read_default_with(&plugins, &server, Box::new(NoLogin));
    assert_eq!(notice, Some(IndexNotice::FetchFailed));
    assert_eq!(tokens, [false], "one anonymous token request and no retry");
}
