//! `plugins publish` in the library: the layout that the build writes, signed outside slopvac,
//! checked as sync checks it, pushed to a registry and then synced back (threat model, section
//! 5.1, and TM-42).
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

mod oci_server;
mod revocations;
mod signed_fixture;
mod support;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use oci_server::{Request, Response, Server};
use revocations::{ListServer, Root, Signed, list_json};
use rstest::rstest;
use signed_fixture::Key;
use slopvac_plugins::author::{self, Subject};
use slopvac_plugins::lock::Lockfile;
use slopvac_plugins::oci::{Anonymous, Client, Digest, MEDIA_MANIFEST};
use slopvac_plugins::publish::{self, Layout, PushError, Pushed, Verified};
use slopvac_plugins::revoke::Revocations;
use slopvac_plugins::sign::{KeyPolicy, PinScope, SignError};
use slopvac_plugins::sync::{ARTIFACT_TYPE_DATA, Change, Network, Store, SyncError, Syncer};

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
/// manifest of another publish that takes the tag as this one sets it.
struct Registry {
    server: Server,
    manifests: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl Registry {
    fn start(deny: Option<u16>) -> Self {
        Self::with(deny, None)
    }

    fn stealing(steal: Vec<u8>) -> Self {
        Self::with(None, Some(steal))
    }

    fn with(deny: Option<u16>, steal: Option<Vec<u8>>) -> Self {
        let manifests: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let blobs: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let (m, b) = (Arc::clone(&manifests), Arc::clone(&blobs));
        let server = Server::start(move |req: &Request| {
            let (path, query) = req.path.split_once('?').unwrap_or((req.path.as_str(), ""));
            let last = path.rsplit('/').next().unwrap_or_default().to_owned();
            let method = req.method.as_str();
            let digest = Digest::of(&req.body).to_string();
            if path.contains("/manifests/") {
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
        });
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
    let unsigned = author::unsigned(
        &Subject {
            id: "style",
            version: "1.2.0",
            namespace: "acme",
            artifact_type: ARTIFACT_TYPE_DATA,
            key_id: &key.public().key_id(),
            not_before: NOT_BEFORE,
        },
        author::pack_layer(&files).unwrap(),
    );
    let layout = dir.join(author::LAYOUT_DIR);
    unsigned
        .write_layout(&layout, "1.2.0", destination)
        .unwrap();
    layout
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
        .verify(&sign(&layout, key), &policy, &env.revocations())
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
    assert_eq!(report.packs[0].change, Change::Installed);
    let tree = &report.packs[0].tree;
    for (path, data) in FILES {
        assert_eq!(&fs::read(tree.join(path)).unwrap(), data, "{path}");
    }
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
        .verify(&minisig, &policy, &env.revocations())
        .unwrap_err();

    assert!(
        matches!(
            err,
            SyncError::Sign {
                source: SignError::KeyNotPinned { .. } | SignError::KeyReplaced { .. },
                ..
            }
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
    read.verify(&minisig, &policy, &env.revocations()).unwrap();

    let err = read.verify(&long, &policy, &env.revocations()).unwrap_err();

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
        .verify(&minisig, &policy, &env.revocations())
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
            &minisig,
            &policy(&registry.server.registry(), &key),
            &env.revocations(),
        )
        .unwrap_err();

    assert_eq!(err.code(), "signature-invalid", "{err:?}");
}

/// The verified value is bound to the destination that was checked against the pin, so a
/// destination on another registry host needs a pin for that host.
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
            &minisig,
            &policy(&registry.server.registry(), &key),
            &env.revocations(),
        )
        .unwrap_err();

    assert_eq!(err.code(), "signature-invalid", "{err:?}");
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
        .verify(&minisig, &policy, &env.revocations())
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
