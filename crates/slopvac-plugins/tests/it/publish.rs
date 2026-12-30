//! `plugins publish` in the library: the layout that the build writes, signed outside slopvac,
//! checked as sync checks it, pushed to a registry and then synced back (threat model, section
//! 5.1, and TM-42).
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::oci_server;
use crate::plugins_output;
use crate::revocations;
use crate::signed_fixture;
use crate::support;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use oci_server::{Request, Response, Server};
use revocations::{ListServer, Root, Signed, list_json};
use rstest::rstest;
use signed_fixture::Key;
use slopvac_plugins::PublishResult;
use slopvac_plugins::author::{self, Subject, Unsigned};
use slopvac_plugins::lock::Lockfile;
use slopvac_plugins::oci::{
    Anonymous, Client, Descriptor, Digest, MAX_MANIFEST_BYTES, MEDIA_MANIFEST, OciError, Reference,
};
use slopvac_plugins::publish::{
    self, Layout, LayoutError, LayoutFault, PushError, Pushed, Verified, VerifyError,
};
use slopvac_plugins::revoke::Revocations;
use slopvac_plugins::sign::{KeyPolicy, PinScope, SignError, Statement};
use slopvac_plugins::sync::{
    ARTIFACT_TYPE_CODE, ARTIFACT_TYPE_DATA, Change, MEDIA_PLUGIN_LAYER, Network, NoKind, Store,
    SyncError, Syncer,
};

const NOT_BEFORE: &str = "2026-11-01T00:00:00Z";
const NOW: &str = "2026-11-14T00:00:00Z";

/// The files of the data plugin `style` 1.2.0.
const FILES: &[(&str, &[u8])] = &[
    ("slopvac-plugin.toml", b"schema_version = 3\nid = \"style\"\nversion = \"1.2.0\"\nslopvac_api = 1\nkind = \"data\"\n"),
    ("pack.toml", b"id = \"style\"\n"),
    ("rules/a.yml", b"rule: a\n"),
];

/// A registry that keeps what it is sent and answers each write with its
/// `Docker-Content-Digest`. `deny` answers every upload start with that status. `steal` is the
/// manifest of another publish that takes the tag as this one sets it. `redirect` sends a read
/// of the tag somewhere else.
struct Registry {
    server: Server,
    manifests: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

/// Where a registry sends a read of the tag `1.2.0`.
#[derive(Clone, Copy)]
enum Redirect {
    /// Always to a manifest that the registry does not hold, which answers 404.
    ToMissing,
    /// To the manifest by digest once the tag was written, and the tag write is dropped. Until
    /// then the tag answers 404.
    ToDigestOnceWritten,
}

impl Redirect {
    /// The answer to a `method` request for the tag that sends the digest `digest`, when this
    /// redirect makes one. `tagged` holds the digest of the dropped tag write.
    fn answer(
        self,
        method: &str,
        digest: &str,
        tagged: &Mutex<Option<String>>,
    ) -> Option<Response> {
        match (self, method) {
            (Self::ToMissing, "GET") => {
                Some(Response::new(307).header("Location", "/v2/acme/style/manifests/missing"))
            }
            (Self::ToDigestOnceWritten, "PUT") => {
                *tagged.lock().unwrap() = Some(digest.to_owned());
                Some(Response::new(201).header("Docker-Content-Digest", digest))
            }
            (Self::ToDigestOnceWritten, "GET") => {
                Some(tagged.lock().unwrap().as_ref().map_or_else(
                    || Response::new(404),
                    |written| {
                        Response::new(307)
                            .header("Location", &format!("/v2/acme/style/manifests/{written}"))
                    },
                ))
            }
            _ => None,
        }
    }
}

impl Registry {
    fn start(deny: Option<u16>) -> Self {
        Self::with(deny, None, None, false)
    }

    fn stealing(steal: Vec<u8>) -> Self {
        Self::with(None, Some(steal), None, false)
    }

    fn redirecting(redirect: Redirect) -> Self {
        Self::with(None, None, Some(redirect), false)
    }

    /// A registry that demands a token, as GHCR does, and gives one to a request without a login.
    fn authed() -> Self {
        Self::with(None, None, None, true)
    }

    fn with(
        deny: Option<u16>,
        steal: Option<Vec<u8>>,
        redirect: Option<Redirect>,
        authed: bool,
    ) -> Self {
        let manifests: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let blobs: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let tagged: Arc<Mutex<Option<String>>> = Arc::default();
        let (m, b) = (Arc::clone(&manifests), Arc::clone(&blobs));
        let handler = move |req: &Request| {
            let (path, query) = req.path.split_once('?').unwrap_or((req.path.as_str(), ""));
            let last = path.rsplit('/').next().unwrap_or_default().to_owned();
            let method = req.method.as_str();
            let digest = Digest::of(&req.body).to_string();
            if path.contains("/manifests/") {
                if last == "1.2.0"
                    && let Some(redirect) = redirect
                    && let Some(answer) = redirect.answer(method, &digest, &tagged)
                {
                    return answer;
                }
                let mut store = m.lock().unwrap();
                if method == "PUT" {
                    let kept = match &steal {
                        Some(other) if !last.starts_with("sha256:") => other.clone(),
                        _ => req.body.clone(),
                    };
                    store.insert(last, kept);
                    return Response::new(201).header("Docker-Content-Digest", &digest);
                }
                return store.get(&last).map_or_else(
                    || Response::new(404),
                    |body| {
                        Response::new(200)
                            .header("Content-Type", MEDIA_MANIFEST)
                            .body(body.clone())
                    },
                );
            }
            if path.ends_with("/blobs/uploads/") {
                if let Some(status) = deny {
                    return Response::new(status);
                }
                return Response::new(202).header("Location", "/v2/acme/style/blobs/uploads/1");
            }
            if path.contains("/blobs/uploads/") {
                let named = query.strip_prefix("digest=").unwrap_or_default();
                b.lock().unwrap().insert(named.to_owned(), req.body.clone());
                return Response::new(201).header("Docker-Content-Digest", &digest);
            }
            b.lock().unwrap().get(&last).map_or_else(
                || Response::new(404),
                |body| Response::new(200).body(body.clone()),
            )
        };
        let server = if authed {
            Server::start(oci_server::with_auth("reg", None, handler))
        } else {
            Server::start(handler)
        };
        Self { server, manifests }
    }

    fn destination(&self) -> String {
        format!("oci://{}/acme/style", self.server.registry())
    }

    fn uploads(&self) -> usize {
        self.server
            .requests()
            .iter()
            .filter(|r| r.method != "GET" && r.method != "HEAD")
            .count()
    }
}

fn client() -> Client {
    Client::with_loopback_http_for_tests(Box::new(Anonymous))
}

fn policy(registry: &str, key: &Key) -> KeyPolicy {
    KeyPolicy {
        pinned: BTreeMap::from([(PinScope::new(registry, "acme"), vec![key.public()])]),
        ..KeyPolicy::default()
    }
}

/// A data directory, a project directory and a revocation source that serves `keys` as
/// revoked, cached before the test runs.
struct Env {
    data: support::Scratch,
    project: support::Scratch,
    root: Root,
    list: ListServer,
}

impl Env {
    fn new(keys: &[&str]) -> Self {
        let root = Root::new();
        let list = Signed::by(
            &root,
            list_json("2026-11-01T00:00:00Z", "2026-12-01T00:00:00Z", keys, &[]),
        );
        let env = Self {
            data: support::scratch(),
            project: support::scratch(),
            root,
            list: ListServer::start(Some(list)),
        };
        env.revocations().refresh(&client()).unwrap();
        env
    }

    fn revocations(&self) -> Revocations {
        Revocations::new(
            self.data.path().join("state"),
            vec![self.root.public()],
            self.list.source(),
            NOW,
        )
        .unwrap()
    }
}

/// The layout that `plugins build` writes for [`FILES`], into `dir`, for `destination`, with
/// the key id of `key` in the statement and `extra` added to the files.
fn build(dir: &Path, destination: &str, key: &Key, extra: &[(&str, &[u8])]) -> PathBuf {
    let files: BTreeMap<String, Vec<u8>> = FILES
        .iter()
        .chain(extra)
        .map(|(p, d)| ((*p).to_owned(), d.to_vec()))
        .collect();
    build_with(
        dir,
        destination,
        key,
        author::plugin_layer(&files).unwrap(),
        |_| {},
    )
}

/// The layout of the plugin layer `layer`, as [`build`] writes it, with `edit` made to the
/// unsigned artifact first and the statement made again for the edited manifest. So a
/// signature over the statement is valid for whatever `edit` did.
fn build_with(
    dir: &Path,
    destination: &str,
    key: &Key,
    layer: Vec<u8>,
    edit: impl FnOnce(&mut Unsigned),
) -> PathBuf {
    let key_id = key.public().key_id();
    let mut unsigned = author::unsigned(
        &Subject::new(
            "style",
            "1.2.0",
            "acme",
            ARTIFACT_TYPE_DATA,
            &key_id,
            NOT_BEFORE,
        ),
        "r.example",
        layer,
    );
    edit(&mut unsigned);
    unsigned.statement = Statement::for_manifest(
        "acme",
        "style",
        "1.2.0",
        &key_id,
        NOT_BEFORE,
        &unsigned.manifest,
    )
    .canonical_bytes();
    let plugin = cap_std::fs::Dir::open_ambient_dir(dir, cap_std::ambient_authority()).unwrap();
    let written = unsigned
        .write_layout(&plugin, "1.2.0", destination)
        .unwrap();
    assert_eq!(
        written.leftover, None,
        "a first build leaves no earlier layout"
    );
    dir.join(author::LAYOUT_DIR)
}

/// The destination that the caller of [`Layout::verify`] publishes to, for the `oci://`
/// repository `destination`, with the version as its tag.
fn to(destination: &str) -> Reference {
    let repository = destination.strip_prefix("oci://").unwrap();
    Reference::parse(&format!("{repository}:1.2.0")).unwrap()
}

/// Sign the statement of `layout` with `key`, the way the publisher runs minisign.
fn sign(layout: &Path, key: &Key) -> String {
    key.sign(&fs::read(layout.join(author::STATEMENT_FILE)).unwrap())
}

/// The layout of `dir`, signed by `key` and verified against a pin of `key` for `registry`.
fn verified(dir: &Path, registry: &Registry, key: &Key, env: &Env) -> (Layout, Verified) {
    let layout = build(dir, &registry.destination(), key, &[]);
    let read = publish::read_layout(&layout).unwrap();
    let policy = policy(&registry.server.registry(), key);
    let verified = read
        .verify(
            &to(&registry.destination()),
            &sign(&layout, key),
            &policy,
            &env.revocations(),
        )
        .unwrap();
    (read, verified)
}

#[test]
fn a_published_artifact_syncs_back_to_the_files_it_was_built_from() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[]);
    let (_, verified) = verified(env.project.path(), &registry, &key, &env);
    let policy = policy(&registry.server.registry(), &key);

    let pushed = publish::push(&client(), &verified).unwrap();
    assert_eq!(pushed, Pushed::Published);
    let tagged = registry.manifests.lock().unwrap()["1.2.0"].clone();
    assert_eq!(&Digest::of(&tagged), verified.digest());

    let lock = Lockfile::parse(&format!(
        "schema_version = 3\n\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.2.0\"\n\
         slopvac_api = 1\nsource = \"oci://{}/acme/style:1.2.0\"\ndigest = \"{}\"\n\n\
         [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{NOT_BEFORE}\"\n",
        registry.server.registry(),
        verified.digest(),
        key.public().key_id(),
    ))
    .unwrap();
    let store = Store::new(env.data.path().join("slopvac"));
    let revocations = env.revocations();
    let c = client();
    let report = Syncer::new(
        &store,
        Network::Online(&c),
        &policy,
        env.project.path(),
        &revocations,
    )
    .sync(&lock)
    .unwrap();
    assert_eq!(report.plugins[0].change, Change::Installed);
    let tree = &report.plugins[0].tree;
    for (path, data) in FILES {
        assert_eq!(&fs::read(tree.join(path)).unwrap(), data, "{path}");
    }
}

/// A credential source whose helper slopvac refused to start, as one in an untrusted directory.
struct RefusedHelper;

impl slopvac_plugins::oci::CredentialSource for RefusedHelper {
    fn credential(
        &self,
        _: &str,
    ) -> Result<Option<slopvac_plugins::oci::Credential>, slopvac_plugins::oci::OciError> {
        Err(slopvac_plugins::oci::OciError::HelperUntrusted {
            program: "docker-credential-x".into(),
            dir: "<external>/bin".into(),
        })
    }
}

/// A push that a registry serves without a login, after the credential helper was refused,
/// writes the `credential-helper-anonymous` notice that `run_with_notices` writes for sync
/// (policies.md, section 3.5), once for the registry.
#[test]
fn a_push_without_a_login_after_a_refused_helper_writes_the_anonymous_notice() {
    let registry = Registry::authed();
    let key = Key::primary();
    let env = Env::new(&[]);
    let (_, verified) = verified(env.project.path(), &registry, &key, &env);
    let client = Client::with_loopback_http_for_tests(Box::new(RefusedHelper));
    let mut notices = Vec::new();

    let pushed = slopvac_plugins::push_with_notices(&client, &verified, &mut notices).unwrap();

    assert_eq!(pushed, Pushed::Published);
    let notices = String::from_utf8(notices).unwrap();
    let lines: Vec<&str> = notices.lines().collect();
    assert_eq!(lines.len(), 1, "{notices}");
    assert!(
        lines[0].starts_with("notice[credential-helper-anonymous]: "),
        "{notices}"
    );
}

/// The document of `plugins publish --format json` after a push that the registry served
/// without a login: the result names the destination, the version and the digest, and the
/// fallback is one `credential-helper-anonymous` notice (plugins.md, section 8.1).
#[test]
fn the_json_document_of_a_push_holds_the_digest_and_the_anonymous_notice() {
    let registry = Registry::authed();
    let key = Key::primary();
    let env = Env::new(&[]);
    let (_, verified) = verified(env.project.path(), &registry, &key, &env);
    let client = Client::with_loopback_http_for_tests(Box::new(RefusedHelper));
    let pushed = publish::push(&client, &verified).unwrap();
    let digest = verified.digest().to_string();
    let destination = registry.destination();
    let result = PublishResult::new("style", "1.2.0", &destination, &digest, pushed);
    let mut out = Vec::new();

    slopvac_plugins::write_publish_json(&client, Ok(result), &mut out).unwrap();

    let out = String::from_utf8(out).unwrap();
    let doc = plugins_output::document(&out);
    assert_eq!(doc["command"], "publish");
    assert_eq!(
        doc["result"],
        serde_json::json!({
            "id": "style",
            "version": "1.2.0",
            "destination": destination,
            "digest": digest,
            "outcome": "published"
        })
    );
    assert_eq!(
        plugins_output::notice_codes(&doc),
        ["credential-helper-anonymous"]
    );
}

/// A push that fails after the registry served it without a login prints the error and keeps
/// the notice.
#[test]
fn the_json_document_of_a_failed_push_holds_the_error_and_the_anonymous_notice() {
    let theirs = b"{\"schemaVersion\":2}".to_vec();
    let registry = Registry::with(None, Some(theirs), None, true);
    let key = Key::primary();
    let env = Env::new(&[]);
    let (_, verified) = verified(env.project.path(), &registry, &key, &env);
    let client = Client::with_loopback_http_for_tests(Box::new(RefusedHelper));
    let err = publish::push(&client, &verified).unwrap_err();
    assert!(matches!(err, PushError::TagChanged { .. }), "{err:?}");
    let mut out = Vec::new();

    slopvac_plugins::write_publish_json(
        &client,
        Err((
            slopvac_model::KebabName::new("plugin-version-exists").unwrap(),
            err.to_string(),
        )),
        &mut out,
    )
    .unwrap();

    let out = String::from_utf8(out).unwrap();
    let doc = plugins_output::document(&out);
    assert_eq!(doc["error"]["code"], "plugin-version-exists");
    assert!(doc.get("result").is_none(), "{out}");
    assert_eq!(
        plugins_output::notice_codes(&doc),
        ["credential-helper-anonymous"]
    );
}

#[test]
fn publishing_the_same_artifact_again_sends_nothing() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[]);
    let (_, verified) = verified(env.project.path(), &registry, &key, &env);
    publish::push(&client(), &verified).unwrap();
    let sent = registry.uploads();

    let again = publish::push(&client(), &verified).unwrap();

    assert_eq!(again, Pushed::Unchanged);
    assert_eq!(registry.uploads(), sent);
}

#[test]
fn another_artifact_under_a_published_version_is_refused_before_any_upload() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[]);
    let (_, first) = verified(env.project.path(), &registry, &key, &env);
    publish::push(&client(), &first).unwrap();
    let sent = registry.uploads();
    let other_dir = support::scratch();
    let second = build(
        other_dir.path(),
        &registry.destination(),
        &key,
        &[("rules/b.yml", b"rule: b\n")],
    );
    let other = publish::read_layout(&second)
        .unwrap()
        .verify(
            &to(&registry.destination()),
            &sign(&second, &key),
            &policy(&registry.server.registry(), &key),
            &env.revocations(),
        )
        .unwrap();

    let err = publish::push(&client(), &other).unwrap_err();

    match err {
        PushError::VersionExists { existing } => assert_eq!(&existing, first.digest()),
        other => panic!("expected VersionExists, got {other:?}"),
    }
    assert_eq!(registry.uploads(), sent);
}

/// OCI has no create-only tag, so a publish that sets the tag at the same time can win. The
/// push reads the tag back and reports the other artifact.
#[test]
fn a_tag_that_another_publish_takes_during_the_push_is_reported() {
    let theirs = b"{\"schemaVersion\":2}".to_vec();
    let registry = Registry::stealing(theirs.clone());
    let key = Key::primary();
    let env = Env::new(&[]);
    let (_, verified) = verified(env.project.path(), &registry, &key, &env);

    let err = publish::push(&client(), &verified).unwrap_err();

    match &err {
        PushError::TagChanged { existing } => assert_eq!(existing, &Digest::of(&theirs)),
        other => panic!("expected TagChanged, got {other:?}"),
    }
    assert!(
        err.to_string().contains(&Digest::of(&theirs).to_string()),
        "{err}"
    );
}

/// TM-42: credentials without write access stop the push with a refusal that carries nothing
/// from the registry's answer.
#[rstest]
#[case::unauthorized(401)]
#[case::forbidden(403)]
fn a_registry_that_refuses_the_upload_gives_write_denied(#[case] status: u16) {
    let registry = Registry::start(Some(status));
    let key = Key::primary();
    let env = Env::new(&[]);
    let (_, verified) = verified(env.project.path(), &registry, &key, &env);

    let err = publish::push(&client(), &verified).unwrap_err();

    assert!(matches!(err, PushError::WriteDenied), "{err:?}");
    assert!(registry.manifests.lock().unwrap().is_empty());
}

#[test]
fn a_signature_by_a_key_the_trust_store_does_not_pin_is_refused_as_sync_refuses_it() {
    let registry = Registry::start(None);
    let (key, pinned) = (Key::primary(), Key::secondary());
    let env = Env::new(&[]);
    let layout = build(env.project.path(), &registry.destination(), &key, &[]);
    let minisig = sign(&layout, &key);
    let read = publish::read_layout(&layout).unwrap();
    let policy = policy(&registry.server.registry(), &pinned);

    let err = read
        .verify(
            &to(&registry.destination()),
            &minisig,
            &policy,
            &env.revocations(),
        )
        .unwrap_err();

    assert!(
        matches!(
            err,
            VerifyError::Refused(SyncError::Sign {
                source: SignError::KeyNotPinned { .. } | SignError::KeyReplaced { .. },
                ..
            })
        ),
        "{err:?}"
    );
    assert_eq!(err.code(), "signature-invalid");
    assert_eq!(registry.server.requests().len(), 0);
}

/// Sync reads a signature of at most 4 KiB. The untrusted comment is not signed, so a valid
/// signature can carry a long one. Publish must refuse it, or the tag would name an artifact
/// that nobody can sync.
#[test]
fn a_valid_signature_over_the_sync_cap_is_refused_before_it_is_verified() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[]);
    let layout = build(env.project.path(), &registry.destination(), &key, &[]);
    let minisig = sign(&layout, &key);
    let (_, rest) = minisig.split_once('\n').unwrap();
    let long = format!("untrusted comment: {}\n{rest}", "x".repeat(5000));
    let read = publish::read_layout(&layout).unwrap();
    let policy = policy(&registry.server.registry(), &key);
    read.verify(
        &to(&registry.destination()),
        &minisig,
        &policy,
        &env.revocations(),
    )
    .unwrap();

    let err = read
        .verify(
            &to(&registry.destination()),
            &long,
            &policy,
            &env.revocations(),
        )
        .unwrap_err();

    assert_eq!(err.code(), "signature-invalid", "{err:?}");
}

#[test]
fn a_signature_that_does_not_cover_the_statement_is_refused() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[]);
    let layout = build(env.project.path(), &registry.destination(), &key, &[]);
    let minisig = key.sign(b"another statement");
    let read = publish::read_layout(&layout).unwrap();
    let policy = policy(&registry.server.registry(), &key);

    let err = read
        .verify(
            &to(&registry.destination()),
            &minisig,
            &policy,
            &env.revocations(),
        )
        .unwrap_err();

    assert_eq!(err.code(), "signature-invalid", "{err:?}");
}

/// The verified value holds the statement that was read, so a statement changed after the
/// publisher signed it cannot reach the registry.
#[test]
fn a_statement_changed_after_signing_is_refused() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[]);
    let layout = build(env.project.path(), &registry.destination(), &key, &[]);
    let minisig = sign(&layout, &key);
    let statement = layout.join(author::STATEMENT_FILE);
    let changed = fs::read_to_string(&statement)
        .unwrap()
        .replace("1.2.0", "1.2.1");
    fs::write(&statement, changed).unwrap();
    let read = publish::read_layout(&layout).unwrap();

    let err = read
        .verify(
            &to(&registry.destination()),
            &minisig,
            &policy(&registry.server.registry(), &key),
            &env.revocations(),
        )
        .unwrap_err();

    assert_eq!(err.code(), "signature-invalid", "{err:?}");
}

/// The signature does not cover the destination, so a layout whose annotation names another
/// registry than the caller's destination is refused before anything else is checked.
#[test]
fn a_destination_changed_after_signing_is_refused() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[]);
    let layout = build(env.project.path(), &registry.destination(), &key, &[]);
    let minisig = sign(&layout, &key);
    let index = layout.join("index.json");
    let moved = fs::read_to_string(&index)
        .unwrap()
        .replace(&registry.destination(), "oci://registry.example/acme/style");
    fs::write(&index, moved).unwrap();
    let read = publish::read_layout(&layout).unwrap();

    let err = read
        .verify(
            &to(&registry.destination()),
            &minisig,
            &policy(&registry.server.registry(), &key),
            &env.revocations(),
        )
        .unwrap_err();

    assert!(matches!(err, VerifyError::Destination), "{err:?}");
    assert_eq!(err.code(), "plugins-publish-destination-differs");
    assert_eq!(read.reference().registry, "registry.example");
}

#[test]
fn a_signature_by_a_revoked_key_is_refused_as_sync_refuses_it() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[&key.public().key_id()]);
    let layout = build(env.project.path(), &registry.destination(), &key, &[]);
    let minisig = sign(&layout, &key);
    let read = publish::read_layout(&layout).unwrap();
    let policy = policy(&registry.server.registry(), &key);

    let err = read
        .verify(
            &to(&registry.destination()),
            &minisig,
            &policy,
            &env.revocations(),
        )
        .unwrap_err();

    assert_eq!(err.code(), "plugin-revoked", "{err:?}");
}

#[test]
fn a_layout_with_a_changed_blob_is_refused() {
    let key = Key::primary();
    let dir = support::scratch();
    let layout = build(dir.path(), "oci://ghcr.io/acme/style", &key, &[]);
    publish::read_layout(&layout).unwrap();
    let config = layout.join("blobs/sha256").join(Digest::of(b"{}").hex());
    fs::write(&config, b"{ }").unwrap();

    let err = publish::read_layout(&layout).unwrap_err();

    assert!(
        matches!(
            err,
            publish::LayoutError::Invalid(publish::LayoutFault::Blob)
        ),
        "{err:?}"
    );
}

/// The signature covers the registry host and the first segment of the repository, not the
/// rest of it. A layout that names a sibling repository in the same namespace keeps a valid
/// signature, so the destination of the caller decides, before anything is checked or sent.
#[test]
fn a_layout_that_names_a_sibling_repository_is_refused() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[]);
    let sibling = format!("oci://{}/acme/other", registry.server.registry());
    let layout = build(env.project.path(), &sibling, &key, &[]);
    let read = publish::read_layout(&layout).unwrap();

    let err = read
        .verify(
            &to(&registry.destination()),
            &sign(&layout, &key),
            &policy(&registry.server.registry(), &key),
            &env.revocations(),
        )
        .unwrap_err();

    assert!(matches!(err, VerifyError::Destination), "{err:?}");
    assert_eq!(registry.server.requests().len(), 0);
}

/// The plugin layer of [`FILES`].
fn files_layer() -> Vec<u8> {
    author::plugin_layer(
        &FILES
            .iter()
            .map(|(p, d)| ((*p).to_owned(), d.to_vec()))
            .collect(),
    )
    .unwrap()
}

/// Sync refuses a manifest of another media type before it fetches the layer. The statement
/// does not cover the media type, so the signature stays valid and publish must refuse it.
#[test]
fn a_manifest_that_is_not_an_image_manifest_is_refused_as_sync_refuses_it() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[]);
    let layout = build_with(
        env.project.path(),
        &registry.destination(),
        &key,
        files_layer(),
        |u| u.manifest.media_type = Some("application/vnd.oci.image.index.v1+json".to_owned()),
    );
    let read = publish::read_layout(&layout).unwrap();

    let err = read
        .verify(
            &to(&registry.destination()),
            &sign(&layout, &key),
            &policy(&registry.server.registry(), &key),
            &env.revocations(),
        )
        .unwrap_err();

    assert!(
        matches!(err, VerifyError::Refused(SyncError::Layout { .. })),
        "{err:?}"
    );
}

/// The extractor that sync runs refuses an entry name with a colon. The signature covers the
/// layer, so only the archive check stops a tag that sync cannot install.
#[test]
fn a_plugin_layer_that_sync_would_not_extract_is_refused() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[]);
    let files = BTreeMap::from([("rules/a:b.yml".to_owned(), b"rule: a\n".to_vec())]);
    let layer = author::plugin_layer(&files).unwrap();
    let layout = build_with(
        env.project.path(),
        &registry.destination(),
        &key,
        layer,
        |_| {},
    );
    let read = publish::read_layout(&layout).unwrap();

    let err = read
        .verify(
            &to(&registry.destination()),
            &sign(&layout, &key),
            &policy(&registry.server.registry(), &key),
            &env.revocations(),
        )
        .unwrap_err();

    assert!(
        matches!(err, VerifyError::Refused(SyncError::Extract { .. })),
        "{err:?}"
    );
}

/// Sync reads the kind of a plugin from the `slopvac-plugin.toml` at the root of its layer and
/// refuses a layer without one. The signature covers the layer, so only the check of that
/// manifest stops a tag that sync cannot install.
#[test]
fn a_plugin_layer_without_a_plugin_manifest_is_refused_as_sync_refuses_it() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[]);
    let files = FILES
        .iter()
        .filter(|(p, _)| *p != "slopvac-plugin.toml")
        .map(|(p, d)| ((*p).to_owned(), d.to_vec()))
        .collect();
    let layout = build_with(
        env.project.path(),
        &registry.destination(),
        &key,
        author::plugin_layer(&files).unwrap(),
        |_| {},
    );
    let read = publish::read_layout(&layout).unwrap();

    let err = read
        .verify(
            &to(&registry.destination()),
            &sign(&layout, &key),
            &policy(&registry.server.registry(), &key),
            &env.revocations(),
        )
        .unwrap_err();

    assert!(
        matches!(
            err,
            VerifyError::Refused(SyncError::ManifestNoKind {
                reason: NoKind::Missing,
                ..
            })
        ),
        "{err:?}"
    );
    assert_eq!(registry.server.requests().len(), 0);
}

/// Sync locks the kind that the signed artifact type names and installs only a layer whose
/// manifest declares that kind. A data manifest under the code type signs validly, so publish
/// must refuse it.
#[test]
fn a_manifest_kind_that_differs_from_the_signed_artifact_type_is_refused() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[]);
    let layout = build_with(
        env.project.path(),
        &registry.destination(),
        &key,
        files_layer(),
        |u| u.manifest.artifact_type = Some(ARTIFACT_TYPE_CODE.to_owned()),
    );
    let read = publish::read_layout(&layout).unwrap();

    let err = read
        .verify(
            &to(&registry.destination()),
            &sign(&layout, &key),
            &policy(&registry.server.registry(), &key),
            &env.revocations(),
        )
        .unwrap_err();

    assert!(
        matches!(
            err,
            VerifyError::Refused(SyncError::ManifestMismatch { field: "kind", .. })
        ),
        "{err:?}"
    );
    assert_eq!(registry.server.requests().len(), 0);
}

/// A manifest whose `slopvac_api` is past the cap no host implements is refused with the typed
/// cause `ApiUnsupportedPublish` and the code `plugin-api-unsupported`. That the run opens no
/// connection is pinned through the binary (`plugins_publish.rs` of the `slopvac` crate).
#[test]
fn a_manifest_api_over_the_cap_is_refused_with_the_api_code_before_any_request() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[]);
    let layout = build(
        env.project.path(),
        &registry.destination(),
        &key,
        &[(
            "slopvac-plugin.toml",
            b"schema_version = 3\nid = \"style\"\nversion = \"1.2.0\"\nslopvac_api = 4294967296\nkind = \"data\"\n",
        )],
    );
    let read = publish::read_layout(&layout).unwrap();

    let err = read
        .verify(
            &to(&registry.destination()),
            &sign(&layout, &key),
            &policy(&registry.server.registry(), &key),
            &env.revocations(),
        )
        .unwrap_err();

    let VerifyError::Refused(refused) = err else {
        panic!("{err:?}");
    };
    assert_eq!(refused.code(), "plugin-api-unsupported");
    assert!(
        matches!(
            refused,
            SyncError::ApiUnsupportedPublish {
                api: 4_294_967_296,
                ..
            }
        ),
        "{refused:?}"
    );
}

/// Sync installs one plugin layer. A statement over two of them signs validly, so the layout
/// read refuses the manifest before it reads either layer.
#[test]
fn a_manifest_with_two_plugin_layers_is_refused() {
    let key = Key::primary();
    let dir = support::scratch();
    let files = BTreeMap::from([("rules/b.yml".to_owned(), b"rule: b\n".to_vec())]);
    let second = author::plugin_layer(&files).unwrap();
    let layout = build_with(
        dir.path(),
        "oci://ghcr.io/acme/style",
        &key,
        files_layer(),
        |u| {
            let descriptor = Descriptor::for_bytes(MEDIA_PLUGIN_LAYER, &second);
            u.blobs.insert(descriptor.digest.clone(), second);
            u.manifest.layers.push(descriptor);
        },
    );

    let err = publish::read_layout(&layout).unwrap_err();

    assert!(
        matches!(err, LayoutError::Invalid(LayoutFault::Manifest)),
        "{err:?}"
    );
}

/// Signing adds the statement and signature descriptors to the manifest, so a manifest one byte
/// under the cap that sync reads and push writes goes over it once signed. Publish refuses it
/// before any registry request, as sync would refuse to read it.
#[test]
fn a_manifest_that_signing_takes_over_the_cap_is_refused_before_any_request() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[]);
    let layout = build_with(
        env.project.path(),
        &registry.destination(),
        &key,
        files_layer(),
        |u| {
            u.manifest
                .annotations
                .insert("pad".to_owned(), String::new());
            let unpadded = serde_json::to_vec(&u.manifest).unwrap().len();
            let pad = "x".repeat(MAX_MANIFEST_BYTES - unpadded - 1);
            u.manifest.annotations.insert("pad".to_owned(), pad);
        },
    );
    let read = publish::read_layout(&layout).unwrap();

    let err = read
        .verify(
            &to(&registry.destination()),
            &sign(&layout, &key),
            &policy(&registry.server.registry(), &key),
            &env.revocations(),
        )
        .unwrap_err();

    assert!(
        matches!(
            err,
            VerifyError::Refused(SyncError::Fetch {
                source: OciError::TooLarge { limit, .. },
                ..
            }) if limit == MAX_MANIFEST_BYTES as u64
        ),
        "{err:?}"
    );
    assert_eq!(registry.server.requests().len(), 0);
}

/// A semantic version can have a prerelease that makes it longer than the 128 characters of an
/// OCI tag. The layout read refuses such a tag before it reads any blob: the manifest blob is
/// gone, so a refusal of the annotations, not of a missing blob, shows that the read reached no
/// blob.
#[test]
fn a_version_too_long_for_a_tag_is_refused_before_any_blob_is_read() {
    let key = Key::primary();
    let dir = support::scratch();
    let layout = build(dir.path(), "oci://ghcr.io/acme/style", &key, &[]);
    let index_file = layout.join("index.json");
    let mut index: serde_json::Value =
        serde_json::from_slice(&fs::read(&index_file).unwrap()).unwrap();
    let entry = &mut index["manifests"][0];
    let digest = entry["digest"].as_str().unwrap().to_owned();
    let version = format!("1.2.0-{}", "a".repeat(130));
    assert!(version.parse::<semver::Version>().is_ok());
    entry["annotations"][author::ANNOTATION_REF_NAME] = version.into();
    fs::write(&index_file, serde_json::to_vec(&index).unwrap()).unwrap();
    let hex = digest.strip_prefix("sha256:").unwrap();
    fs::remove_file(layout.join("blobs/sha256").join(hex)).unwrap();

    let err = publish::read_layout(&layout).unwrap_err();

    assert!(
        matches!(err, LayoutError::Invalid(LayoutFault::Annotations)),
        "{err:?}"
    );
}

/// Many large plugin layers that the layout does not hold.
fn many_layers(u: &mut Unsigned) {
    for n in 0..64_u8 {
        u.manifest.layers.push(Descriptor {
            size: 1 << 30,
            ..Descriptor::for_bytes(MEDIA_PLUGIN_LAYER, &[n])
        });
    }
}

/// A plugin layer over the archive size limit that the layout does not hold.
fn large_layer(u: &mut Unsigned) {
    u.manifest.layers[0] = Descriptor {
        size: 1 << 40,
        ..Descriptor::for_bytes(MEDIA_PLUGIN_LAYER, b"absent")
    };
}

/// A large config of another media type that the layout does not hold.
fn other_config(u: &mut Unsigned) {
    u.manifest.config = Descriptor {
        size: 1 << 40,
        ..Descriptor::for_bytes("application/octet-stream", b"absent")
    };
}

/// The descriptors of the manifest are checked before any blob is read. Each case names blobs
/// that the layout does not hold, so a refusal for the manifest, not a missing blob, shows
/// that none of them was read.
#[rstest]
#[case::many_layers(many_layers)]
#[case::large_layer(large_layer)]
#[case::other_config(other_config)]
fn a_manifest_over_what_sync_accepts_is_refused_before_any_blob_is_read(
    #[case] edit: fn(&mut Unsigned),
) {
    let key = Key::primary();
    let dir = support::scratch();
    let layout = build_with(
        dir.path(),
        "oci://ghcr.io/acme/style",
        &key,
        files_layer(),
        edit,
    );

    let err = publish::read_layout(&layout).unwrap_err();

    assert!(
        matches!(err, LayoutError::Invalid(LayoutFault::Manifest)),
        "{err:?}"
    );
}

/// Each file of the layout is read below the layout directory without following a link: a
/// link in place of the layout, of a blob directory or of a file is refused.
#[cfg(unix)]
#[rstest]
#[case::layout("")]
#[case::blobs("blobs")]
#[case::blob_dir("blobs/sha256")]
#[case::index("index.json")]
fn a_layout_reached_through_a_link_is_refused(#[case] linked: &str) {
    let key = Key::primary();
    let dir = support::scratch();
    let layout = build(dir.path(), "oci://ghcr.io/acme/style", &key, &[]);
    let elsewhere = dir.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let place = if linked.is_empty() {
        layout.clone()
    } else {
        layout.join(linked)
    };
    let moved = elsewhere.join("moved");
    fs::rename(&place, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &place).unwrap();

    let err = publish::read_layout(&layout).unwrap_err();

    assert!(
        matches!(err, LayoutError::Invalid(LayoutFault::Link)),
        "{err:?}"
    );
}

/// A file of the layout with a second hard link may be the same file as one outside it, so it
/// is refused as a link is.
#[cfg(unix)]
#[test]
fn a_layout_file_with_a_second_hard_link_is_refused() {
    let key = Key::primary();
    let dir = support::scratch();
    let layout = build(dir.path(), "oci://ghcr.io/acme/style", &key, &[]);
    fs::hard_link(
        layout.join(author::STATEMENT_FILE),
        dir.path().join("statement-copy.json"),
    )
    .unwrap();

    let err = publish::read_layout(&layout).unwrap_err();

    assert!(
        matches!(err, LayoutError::Invalid(LayoutFault::Link)),
        "{err:?}"
    );
}

/// The tag read before the push must come from the tag's own manifest endpoint. A redirect to
/// a 404 would make a tag that exists look absent, so it stops the push before any upload.
#[test]
fn a_redirected_tag_read_before_the_push_stops_it_before_any_upload() {
    let registry = Registry::redirecting(Redirect::ToMissing);
    let key = Key::primary();
    let env = Env::new(&[]);
    let (_, verified) = verified(env.project.path(), &registry, &key, &env);

    let err = publish::push(&client(), &verified).unwrap_err();

    assert!(
        matches!(err, PushError::Oci(OciError::BadRedirect { .. })),
        "{err:?}"
    );
    assert_eq!(registry.uploads(), 0);
}

/// The read of the tag after the push must come from the tag's own manifest endpoint too. A
/// registry that drops the tag write and redirects the read to the manifest by digest has not
/// set the tag, so the push does not report it published.
#[test]
fn a_redirected_tag_read_after_the_push_is_not_reported_as_published() {
    let registry = Registry::redirecting(Redirect::ToDigestOnceWritten);
    let key = Key::primary();
    let env = Env::new(&[]);
    let (_, verified) = verified(env.project.path(), &registry, &key, &env);

    let err = publish::push(&client(), &verified).unwrap_err();

    assert!(
        matches!(err, PushError::Oci(OciError::BadRedirect { .. })),
        "{err:?}"
    );
    assert!(!registry.manifests.lock().unwrap().contains_key("1.2.0"));
}

/// The text of `err` and of each of its causes, in order.
fn texts(err: &dyn std::error::Error) -> Vec<String> {
    let mut chain = vec![err.to_string()];
    let mut source = err.source();
    while let Some(cause) = source {
        chain.push(cause.to_string());
        source = cause.source();
    }
    chain
}

/// A statement field of the wrong type is refused with a fixed phrase. The decoder's message
/// quotes the value, so no text of the refusal or of its causes may hold it.
#[test]
fn a_statement_with_a_field_of_the_wrong_type_is_refused_without_its_value() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[]);
    let layout = build(env.project.path(), &registry.destination(), &key, &[]);
    let statement = layout.join(author::STATEMENT_FILE);
    let text = fs::read_to_string(&statement).unwrap();
    let (head, rest) = text.split_once("\"schema_version\":1").unwrap();
    fs::write(
        &statement,
        format!("{head}\"schema_version\":\"secret-value\"{rest}"),
    )
    .unwrap();
    let read = publish::read_layout(&layout).unwrap();

    let err = read
        .verify(
            &to(&registry.destination()),
            &sign(&layout, &key),
            &policy(&registry.server.registry(), &key),
            &env.revocations(),
        )
        .unwrap_err();

    assert!(
        matches!(
            err,
            VerifyError::Refused(SyncError::Sign {
                source: SignError::StatementFields(_),
                ..
            })
        ),
        "{err:?}"
    );
    let chain = texts(&err);
    assert!(chain.len() > 1, "{chain:?}");
    assert!(chain.iter().all(|t| !t.contains("secret")), "{chain:?}");
}

/// A key id is 16 uppercase hex digits. Verify refuses one of another form before it asks the
/// trust store, with a fixed phrase: no text of the refusal or of its causes holds it.
#[test]
fn a_statement_key_id_of_another_form_is_refused_without_its_value() {
    let registry = Registry::start(None);
    let key = Key::primary();
    let env = Env::new(&[]);
    let layout = build(env.project.path(), &registry.destination(), &key, &[]);
    let statement = layout.join(author::STATEMENT_FILE);
    let text = fs::read_to_string(&statement).unwrap();
    let pinned = format!("\"keyId\":\"{}\"", key.public().key_id());
    assert!(text.contains(&pinned), "{text}");
    fs::write(
        &statement,
        text.replace(&pinned, "\"keyId\":\"secret-key-id\""),
    )
    .unwrap();
    let read = publish::read_layout(&layout).unwrap();

    let err = read
        .verify(
            &to(&registry.destination()),
            &sign(&layout, &key),
            &policy(&registry.server.registry(), &key),
            &env.revocations(),
        )
        .unwrap_err();

    assert!(
        matches!(
            err,
            VerifyError::Refused(SyncError::Sign {
                source: SignError::StatementFields(_),
                ..
            })
        ),
        "{err:?}"
    );
    let chain = texts(&err);
    assert!(chain.len() > 1, "{chain:?}");
    assert!(chain.iter().all(|t| !t.contains("secret")), "{chain:?}");
}
