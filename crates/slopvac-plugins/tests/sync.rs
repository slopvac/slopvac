//! Sync, status, offline cache and CI lock check (bead 8l4.9.3; threat model
//! TM-22, TM-39, TM-46, TM-48; policies.md N2, N4, N7).
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(
    clippy::allow_attributes_without_reason,
    reason = "TEMPORARY: burn-down in slopvac-8l4.2.32"
)]

mod common;
mod oci_server;
mod revocations;
mod signed_fixture;
mod support;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use oci_server::{Response, Server};
use revocations::{ListServer, Root, Signed, list_json};
use rstest::rstest;
use signed_fixture::{Key, Published, targz};
use slopvac_plugins::lock::{
    Lockfile, PackId, ResolvedPack, Source, Version, VersionReq, parse_version_req,
};
use slopvac_plugins::oci::{
    Anonymous, Client, Digest, MEDIA_MANIFEST, Manifest, OciError, Reference,
};
use slopvac_plugins::revoke::{RevocationError, RevocationNotice, Revocations};
use slopvac_plugins::sign::{KeyPolicy, MEDIA_MINISIG, MEDIA_STATEMENT, PinScope, SignError};
use slopvac_plugins::sync::{
    Change, Network, PackState, Store, SyncError, Syncer, available_versions, check_lock,
    refuse_revoked, status, update_notices,
};

const NOT_BEFORE: &str = "2026-11-01T00:00:00Z";
const NOW: &str = "2026-11-14T00:00:00Z";

fn publish(key: &Key, namespace: &str, files: &[(&str, &[u8])]) -> Published {
    signed_fixture::publish(key, namespace, "style", "1.2.0", NOT_BEFORE, files)
}

/// The artifact of [`publish`] with its statement and signature layers removed.
fn publish_without_signature(key: &Key, namespace: &str, files: &[(&str, &[u8])]) -> Published {
    let mut p = publish(key, namespace, files);
    let mut manifest: Manifest = serde_json::from_slice(&p.manifest).unwrap();
    manifest
        .layers
        .retain(|l| l.media_type != MEDIA_STATEMENT && l.media_type != MEDIA_MINISIG);
    p.manifest = serde_json::to_vec(&manifest).unwrap();
    p.digest = Digest::of(&p.manifest).to_string();
    p
}

/// A registry that serves `artifacts` by digest (and any manifest tag as the first one).
fn registry(artifacts: &[&Published]) -> Server {
    let mut manifests: HashMap<String, Vec<u8>> = HashMap::new();
    let mut blobs: HashMap<String, Vec<u8>> = HashMap::new();
    for a in artifacts {
        manifests.insert(a.digest.clone(), a.manifest.clone());
        blobs.extend(a.blobs.clone());
    }
    let first = artifacts.first().map(|a| a.manifest.clone());
    Server::start(move |req| {
        let last = req.path.rsplit('/').next().unwrap_or_default();
        if req.path.contains("/tags/list") {
            return Response::new(200).json(&serde_json::json!({
                "name": "acme/style",
                "tags": ["1.0.0", "latest", "1.2.0", "1.3.0", "2.0.0-rc.1"]
            }));
        }
        if req.path.contains("/manifests/") {
            let body = manifests.get(last).cloned().or_else(|| first.clone());
            return body.map_or_else(
                || Response::new(404),
                |b| {
                    Response::new(200)
                        .header("Content-Type", MEDIA_MANIFEST)
                        .body(b)
                },
            );
        }
        blobs.get(last).map_or_else(
            || Response::new(404),
            |b| Response::new(200).body(b.clone()),
        )
    })
}

fn client() -> Client {
    Client::with_loopback_http_for_tests(Box::new(Anonymous))
}

fn policy(registry: &str, namespace: &str, keys: &[&Key]) -> KeyPolicy {
    KeyPolicy {
        pinned: BTreeMap::from([(
            PinScope::new(registry, namespace),
            keys.iter().map(|k| k.public()).collect(),
        )]),
        ..KeyPolicy::default()
    }
}

fn lock_text(entries: &[String]) -> Lockfile {
    let mut text = String::from("schema_version = 3\n");
    for e in entries {
        text.push_str(e);
    }
    Lockfile::parse(&text).unwrap()
}

fn oci_entry(id: &str, registry: &str, digest: &str, key_id: &str) -> String {
    format!(
        "\n[[plugins]]\nid = \"{id}\"\nkind = \"data\"\nversion = \"1.2.0\"\nslopvac_api = 1\n\
         source = \"oci://{registry}/acme/style:1.2.0\"\ndigest = \"{digest}\"\n\n\
         [plugins.signature]\nkey_id = \"{key_id}\"\nnot_before = \"{NOT_BEFORE}\"\n"
    )
}

fn oci_lock(registry: &str, p: &Published) -> Lockfile {
    lock_text(&[oci_entry("style", registry, &p.digest, &p.key_id)])
}

struct Env {
    data: support::Scratch,
    project: support::Scratch,
    root: Root,
    list: ListServer,
}

impl Env {
    /// The revocation source serves an empty list signed by the root.
    fn new() -> Self {
        let root = Root::new();
        let empty = Signed::by(
            &root,
            list_json("2026-11-01T00:00:00Z", "2026-12-01T00:00:00Z", &[], &[]),
        );
        Self {
            data: support::scratch(),
            project: support::scratch(),
            root,
            list: ListServer::start(Some(empty)),
        }
    }
    fn revocations(&self, now: &str) -> Revocations {
        Revocations::new(
            self.data.path().join("state"),
            vec![self.root.public()],
            self.list.source(),
            now,
        )
        .unwrap()
    }
    fn revoke(&self, keys: &[&str], digests: &[&str]) {
        self.list.serve(Some(Signed::by(
            &self.root,
            list_json(
                "2026-11-10T00:00:00Z",
                "2026-12-10T00:00:00Z",
                keys,
                digests,
            ),
        )));
    }
    fn store(&self) -> Store {
        Store::new(self.data.path().join("slopvac"))
    }
    fn assert_no_trees(&self) {
        let trees = self.trees();
        assert!(trees.is_empty(), "unexpected trees: {trees:?}");
    }
    fn trees(&self) -> Vec<PathBuf> {
        let dir = self.data.path().join("slopvac/trees");
        fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.file_name()
                            .is_some_and(|n| n.to_string_lossy().starts_with("tree-"))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn run(
    env: &Env,
    network: Network<'_>,
    policy: &KeyPolicy,
    lock: &Lockfile,
) -> Result<slopvac_plugins::sync::SyncReport, SyncError> {
    run_at(env, network, policy, lock, NOW)
}

fn run_at(
    env: &Env,
    network: Network<'_>,
    policy: &KeyPolicy,
    lock: &Lockfile,
    now: &str,
) -> Result<slopvac_plugins::sync::SyncReport, SyncError> {
    let store = env.store();
    let revs = env.revocations(now);
    Syncer::new(&store, network, policy, env.project.path(), &revs).sync(lock)
}

/// The files of the data plugin `style` 1.2.0 that the OCI and archive entries lock.
const FILES: &[(&str, &[u8])] = &[
    ("slopvac-plugin.toml", b"schema_version = 3\nid = \"style\"\nversion = \"1.2.0\"\nslopvac_api = 1\nkind = \"data\"\n"),
    ("pack.toml", b"id = \"style\"\n"),
    ("rules/a.yml", b"rule: a\n"),
];

#[test]
fn sync_installs_exactly_the_locked_pack() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let report = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &oci_lock(&server.registry(), &p),
    )
    .unwrap();

    assert_eq!(report.packs.len(), 1);
    assert_eq!(report.packs[0].change, Change::Installed);
    let tree = &report.packs[0].tree;
    assert_eq!(fs::read(tree.join("rules/a.yml")).unwrap(), b"rule: a\n");
    assert_eq!(
        fs::read(tree.join("pack.toml")).unwrap(),
        b"id = \"style\"\n"
    );
    assert_eq!(env.trees(), vec![tree.clone()]);
    // The lock names the digest, so the manifest is fetched by digest and never by the tag.
    let by_tag = server.count("/v2/acme/style/manifests/1.2.0");
    assert_eq!(by_tag, 0);
    assert_eq!(
        server.count(&format!("/v2/acme/style/manifests/{}", p.digest)),
        1
    );
}

/// The lock entry of [`oci_entry`] with `kind` in place of `data`.
fn oci_entry_of_kind(kind: &str, registry: &str, p: &Published) -> String {
    oci_entry("style", registry, &p.digest, &p.key_id)
        .replace("kind = \"data\"", &format!("kind = \"{kind}\""))
}

/// Sync asks for the artifact type of the kind that the lock records: a code plugin installs
/// from an artifact of the code type.
#[test]
fn sync_installs_a_code_artifact_for_a_plugin_locked_as_code() {
    let key = Key::primary();
    let manifest = common::plugin_manifest("style", "1.2.0", "code");
    let p = signed_fixture::publish_as(
        signed_fixture::CODE_TYPE,
        &key,
        "acme",
        "style",
        "1.2.0",
        NOT_BEFORE,
        &[
            ("slopvac-plugin.toml", manifest.as_bytes()),
            ("rules/a.yml", b"rule: a\n"),
        ],
    );
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let report = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &lock_text(&[oci_entry_of_kind("code", &server.registry(), &p)]),
    )
    .unwrap();

    assert_eq!(report.packs.len(), 1);
    assert_eq!(report.packs[0].change, Change::Installed);
    assert_eq!(env.trees(), vec![report.packs[0].tree.clone()]);
}

/// JV-0007: an OCI plugin gets the execute bit on the manifest's `command` only. A file that
/// the layer marks 0755 gets none. The loader reads the installed tree's execute bits as
/// `ExecSource::Listed`.
#[cfg(unix)]
#[test]
fn sync_installs_an_oci_plugin_with_the_execute_bit_on_its_command_only() {
    use std::os::unix::fs::PermissionsExt;
    let key = Key::primary();
    let manifest = common::plugin_manifest("style", "1.2.0", "code");
    let p = signed_fixture::publish_code_with_modes(
        &key,
        "acme",
        NOT_BEFORE,
        &[
            ("slopvac-plugin.toml", manifest.as_bytes()),
            ("plugin", b"#!/bin/sh\n"),
            ("extra", b"#!/bin/sh\n"),
        ],
        &["plugin", "extra"],
    );
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let lock = lock_text(&[oci_entry_of_kind("code", &server.registry(), &p)]);
    let report = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &lock,
    )
    .unwrap();

    let verified = env
        .store()
        .verified_tree(
            &lock.packs()[0],
            slopvac_plugins::extract::Limits::default(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(verified.exec, slopvac_plugins::extract::ExecSource::Listed);

    let mode = |name: &str| {
        fs::metadata(report.packs[0].tree.join(name))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777
    };
    assert_eq!(mode("plugin"), 0o555);
    assert_eq!(mode("extra"), 0o444);
}

/// The content layer of a plugin has the media type
/// `application/vnd.slopvac.plugin.layer.v1.tar+gzip`. A layer of the 3.0 pre-release type
/// `application/vnd.slopvac.pack.layer.v1.tar+gzip`, signed or not, is refused.
#[rstest]
#[case::the_plugin_type("application/vnd.slopvac.plugin.layer.v1.tar+gzip", true)]
#[case::the_retired_pack_type("application/vnd.slopvac.pack.layer.v1.tar+gzip", false)]
fn sync_accepts_only_the_plugin_layer_type(#[case] layer_type: &str, #[case] accepted: bool) {
    let key = Key::primary();
    let p = signed_fixture::publish_with_layer(layer_type, &key, "acme", NOT_BEFORE, FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let result = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &oci_lock(&server.registry(), &p),
    );
    if accepted {
        let report = result.unwrap();
        assert_eq!(report.packs[0].change, Change::Installed);
    } else {
        let err = result.unwrap_err();
        assert!(
            matches!(&err, SyncError::Layout { why, .. } if why == "the content layer is not a plugin archive"),
            "{err:?}"
        );
        env.assert_no_trees();
    }
}

#[test]
fn a_registry_serving_other_content_for_the_locked_digest_installs_nothing() {
    let key = Key::primary();
    let locked_pack = publish(&key, "acme", FILES);
    let forged = publish(&key, "acme", &[("pack.toml", b"evil\n")]);
    let server = registry(&[&forged]);
    let env = Env::new();
    let c = client();
    // The lock pins `locked_pack`, but the registry answers with the forged manifest.
    let lock = oci_lock(&server.registry(), &locked_pack);
    let err = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &lock,
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            SyncError::Fetch {
                source: OciError::DigestMismatch { .. },
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(err.exit_code(), 2);
    env.assert_no_trees();
}

#[test]
fn a_fetch_failure_with_no_code_of_its_own_reports_sync_fetch() {
    let key = Key::primary();
    let good = publish(&key, "acme", FILES);
    let server = registry(&[&good]);
    let env = Env::new();
    let c = client();
    let missing = format!("sha256:{}", "ab".repeat(32));
    let lock = lock_text(&[oci_entry(
        "style",
        &server.registry(),
        &missing,
        &good.key_id,
    )]);
    let err = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &lock,
    )
    .unwrap_err();
    assert!(matches!(err, SyncError::Fetch { .. }), "{err:?}");
    assert_eq!(err.code(), "sync-fetch");
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn a_key_that_is_not_pinned_is_refused_and_nothing_is_extracted() {
    // TM-22: the artifact verifies against a key the user did not pin.
    let signer = Key::primary();
    let pinned = Key::secondary();
    let p = publish(&signer, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let err = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&pinned]),
        &oci_lock(&server.registry(), &p),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            SyncError::Sign {
                source: SignError::KeyNotPinned { .. },
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(err.code(), "signature-invalid");
    env.assert_no_trees();
}

/// Every message of the error and of its `source()` chain.
fn chain_text(err: &(dyn std::error::Error + 'static)) -> String {
    let mut out = err.to_string();
    let mut next = err.source();
    while let Some(e) = next {
        out.push('\n');
        out.push_str(&e.to_string());
        next = e.source();
    }
    out
}

#[test]
fn a_statement_key_id_with_control_characters_names_no_key_id_in_the_error_chain() {
    let key = Key::primary();
    let hostile = "\u{1b}]8;;x";
    let p = signed_fixture::publish_claiming(
        &key, hostile, "acme", "style", "1.2.0", NOT_BEFORE, FILES,
    );
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let lock = lock_text(&[oci_entry(
        "style",
        &server.registry(),
        &p.digest,
        &key.public().key_id(),
    )]);
    let err = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &lock,
    )
    .unwrap_err();
    let text = chain_text(&err);
    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert!(!text.contains("8;;x"), "{text:?}");
    assert!(
        matches!(
            err,
            SyncError::Sign {
                source: SignError::StatementFields(_) | SignError::FirstPartyKeyRefused,
                ..
            }
        ),
        "{err:?}"
    );
}

/// The statement names `other`, the entry `acme`. The key lookup misses under `other`, and pinning
/// a key cannot fix a namespace mismatch, so the refusal is the fixed identity mismatch, not a
/// `KeyNotPinned` hint (which would name `acme` and send the user to pin a key). Neither
/// namespace's text is in the error.
#[test]
fn a_statement_with_a_different_namespace_is_an_identity_mismatch() {
    let key = Key::primary();
    let pinned = Key::secondary();
    let p = signed_fixture::publish(&key, "other", "style", "1.2.0", NOT_BEFORE, FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let err = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&pinned]),
        &oci_lock(&server.registry(), &p),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            SyncError::Sign {
                source: SignError::Mismatch(_),
                ..
            }
        ),
        "{err:?}"
    );
    let text = chain_text(&err);
    assert!(!text.contains("other"), "{text}");
    assert!(!text.contains("acme"), "{text}");
}

#[test]
fn a_first_party_namespace_fails_closed_without_compiled_keys() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let mut pol = policy(&server.registry(), "acme", &[&key]);
    pol.first_party_namespaces.push("acme".into());
    let err = run(
        &env,
        Network::Online(&c),
        &pol,
        &oci_lock(&server.registry(), &p),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            SyncError::Sign {
                source: SignError::KeyNotPinned { .. },
                ..
            }
        ),
        "{err:?}"
    );
    env.assert_no_trees();
}

#[test]
fn a_lock_entry_without_a_signature_is_refused() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let mut entry = oci_entry("style", &server.registry(), &p.digest, &p.key_id);
    entry.truncate(entry.find("\n[plugins.signature]").unwrap());
    let env = Env::new();
    let c = client();
    let err = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &lock_text(&[entry]),
    )
    .unwrap_err();
    assert!(matches!(err, SyncError::Unsigned { .. }), "{err:?}");
    assert_eq!(server.requests().len(), 0, "nothing is fetched first");
}

#[test]
fn a_lock_entry_without_a_signature_reports_sync_unsigned() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let mut entry = oci_entry("style", &server.registry(), &p.digest, &p.key_id);
    entry.truncate(entry.find("\n[plugins.signature]").unwrap());
    let env = Env::new();
    let c = client();
    let err = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &lock_text(&[entry]),
    )
    .unwrap_err();
    assert_eq!(err.code(), "sync-unsigned");
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn an_artifact_without_the_signature_its_lock_entry_records_reports_signature_invalid() {
    let key = Key::primary();
    let stripped = publish_without_signature(&key, "acme", FILES);
    let server = registry(&[&stripped]);
    let env = Env::new();
    let c = client();
    // The lock entry records a signature; the registry serves the artifact without one.
    let lock = oci_lock(&server.registry(), &stripped);
    let err = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &lock,
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            SyncError::Sign {
                source: SignError::MissingSignature,
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(err.code(), "signature-invalid");
    env.assert_no_trees();
}

/// The artifact of [`publish`] whose signature layer holds `bytes`, with the descriptor that
/// matches them, so the blob passes its digest check.
fn publish_with_signature_bytes(
    key: &Key,
    namespace: &str,
    files: &[(&str, &[u8])],
    bytes: &[u8],
) -> Published {
    let mut p = publish(key, namespace, files);
    let mut manifest: Manifest = serde_json::from_slice(&p.manifest).unwrap();
    let layer = manifest
        .layers
        .iter_mut()
        .find(|l| l.media_type == MEDIA_MINISIG)
        .unwrap();
    p.blobs.remove(&layer.digest.to_string());
    *layer = slopvac_plugins::oci::Descriptor::for_bytes(MEDIA_MINISIG, bytes);
    p.blobs.insert(layer.digest.to_string(), bytes.to_vec());
    p.manifest = serde_json::to_vec(&manifest).unwrap();
    p.digest = Digest::of(&p.manifest).to_string();
    p
}

#[test]
fn a_signature_blob_that_is_not_utf_8_reports_signature_invalid_not_a_layout_error() {
    let key = Key::primary();
    let bad = publish_with_signature_bytes(&key, "acme", FILES, &[0xff, 0xfe, 0x00, 0xc3]);
    let server = registry(&[&bad]);
    let env = Env::new();
    let c = client();
    let lock = oci_lock(&server.registry(), &bad);
    let err = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &lock,
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            SyncError::Sign {
                source: SignError::BadSignature,
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(err.code(), "signature-invalid");
    env.assert_no_trees();
}

#[test]
fn a_signature_that_differs_from_the_lock_still_reports_signature_invalid() {
    let locked_key = Key::primary();
    let other = Key::secondary();
    let p = publish(&other, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let lock = lock_text(&[oci_entry(
        "style",
        &server.registry(),
        &p.digest,
        &locked_key.public().key_id(),
    )]);
    let err = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&locked_key, &other]),
        &lock,
    )
    .unwrap_err();
    assert!(
        matches!(err, SyncError::SignatureDiffersFromLock { .. }),
        "{err:?}"
    );
    assert_eq!(err.code(), "signature-invalid");
}

#[test]
fn a_signature_by_another_pinned_key_than_the_lock_records_is_refused() {
    let locked_key = Key::primary();
    let other = Key::secondary();
    let p = publish(&other, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let lock = lock_text(&[oci_entry(
        "style",
        &server.registry(),
        &p.digest,
        &locked_key.public().key_id(),
    )]);
    let err = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&locked_key, &other]),
        &lock,
    )
    .unwrap_err();
    assert!(
        matches!(err, SyncError::SignatureDiffersFromLock { .. }),
        "{err:?}"
    );
    env.assert_no_trees();
}

#[test]
fn one_bad_pack_leaves_the_store_without_any_tree() {
    let key = Key::primary();
    let good = publish(&key, "acme", FILES);
    let server = registry(&[&good]);
    let env = Env::new();
    let c = client();
    let missing = format!("sha256:{}", "ab".repeat(32));
    // `style` sorts first and would install before `z-bad` fails, if sync did not verify all first.
    let lock = lock_text(&[
        oci_entry("style", &server.registry(), &good.digest, &good.key_id),
        oci_entry("z-bad", &server.registry(), &missing, &good.key_id),
    ]);
    let err = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &lock,
    )
    .unwrap_err();
    assert!(matches!(err, SyncError::Fetch { .. }), "{err:?}");
    env.assert_no_trees();
}

#[test]
fn a_second_sync_changes_nothing_and_makes_no_request() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let pol = policy(&server.registry(), "acme", &[&key]);
    let lock = oci_lock(&server.registry(), &p);
    let first = run(&env, Network::Online(&c), &pol, &lock).unwrap();
    let requests = server.requests().len();
    let second = run(&env, Network::Online(&c), &pol, &lock).unwrap();
    assert_eq!(second.packs[0].change, Change::Unchanged);
    assert_eq!(second.packs[0].tree, first.packs[0].tree);
    assert_eq!(server.requests().len(), requests);
}

#[test]
fn offline_sync_from_a_warm_cache_succeeds_without_the_network() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let env = Env::new();
    let server = registry(&[&p]);
    let pol = policy(&server.registry(), "acme", &[&key]);
    let (lock, requests) = {
        let c = client();
        let lock = oci_lock(&server.registry(), &p);
        run(&env, Network::Online(&c), &pol, &lock).unwrap();
        (lock, server.requests().len())
    };
    drop(server);
    assert!(requests > 0);
    // The trees are gone (for example a cleaned data dir), the downloads are not.
    slopvac_plugins::extract::evict(&env.data.path().join("slopvac/trees")).unwrap();
    fs::remove_dir_all(env.data.path().join("slopvac/refs")).unwrap();
    let report = run(&env, Network::Offline, &pol, &lock).unwrap();
    assert_eq!(report.packs[0].change, Change::Installed);
    assert_eq!(
        fs::read(report.packs[0].tree.join("rules/a.yml")).unwrap(),
        b"rule: a\n"
    );
}

#[test]
fn offline_sync_from_a_cold_cache_names_the_missing_pack_and_digest() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let env = Env::new();
    let lock = oci_lock("127.0.0.1:9", &p);
    let err = run(
        &env,
        Network::Offline,
        &policy("127.0.0.1:9", "acme", &[&key]),
        &lock,
    )
    .unwrap_err();
    assert_eq!(err.code(), "offline-plugin-missing");
    assert_eq!(err.exit_code(), 2);
    let text = err.to_string();
    assert!(text.contains("style") && text.contains(&p.digest), "{text}");
    env.assert_no_trees();
}

#[test]
fn offline_sync_rechecks_a_cached_blob_and_refuses_a_swapped_one() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let env = Env::new();
    let server = registry(&[&p]);
    let pol = policy(&server.registry(), "acme", &[&key]);
    let c = client();
    let lock = oci_lock(&server.registry(), &p);
    run(&env, Network::Online(&c), &pol, &lock).unwrap();
    // Replace the downloaded manifest by other bytes under the same name.
    let blob = env
        .data
        .path()
        .join("slopvac/blobs")
        .join(p.digest.trim_start_matches("sha256:"));
    fs::write(&blob, b"{}").unwrap();
    let err = run(&env, Network::Offline, &pol, &lock).unwrap_err();
    assert_eq!(err.code(), "offline-plugin-missing", "{err:?}");
}

fn tamper_edit(tree: &Path) {
    let file = tree.join("rules/a.yml");
    let mut perms = fs::metadata(&file).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    fs::set_permissions(&file, perms).unwrap();
    fs::write(&file, b"rule: evil\n").unwrap();
}

#[cfg(unix)]
fn tamper_add(tree: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(tree, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(tree.join("extra.yml"), b"x").unwrap();
}

#[cfg(not(unix))]
fn tamper_add(tree: &Path) {
    fs::write(tree.join("extra.yml"), b"x").unwrap();
}

#[test]
fn a_tampered_tree_is_reinstalled_online() {
    // TM-46: edit a file; add a file.
    for tamper in [tamper_edit as fn(&Path), tamper_add] {
        let key = Key::primary();
        let p = publish(&key, "acme", FILES);
        let server = registry(&[&p]);
        let env = Env::new();
        let c = client();
        let pol = policy(&server.registry(), "acme", &[&key]);
        let lock = oci_lock(&server.registry(), &p);
        let first = run(&env, Network::Online(&c), &pol, &lock).unwrap();
        let tree = first.packs[0].tree.clone();
        tamper(&tree);
        let states = status(&env.store(), env.project.path(), &lock).unwrap();
        assert!(
            matches!(states[0].state, PackState::Tampered(_)),
            "{states:?}"
        );

        let again = run(&env, Network::Online(&c), &pol, &lock).unwrap();
        assert_eq!(again.packs[0].change, Change::Reinstalled);
        assert_eq!(fs::read(tree.join("rules/a.yml")).unwrap(), b"rule: a\n");
        assert!(!tree.join("extra.yml").exists());
        let states = status(&env.store(), env.project.path(), &lock).unwrap();
        assert!(states[0].is_recorded(), "{states:?}");
    }
}

#[test]
fn a_tampered_tree_is_refused_offline_and_removed() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let pol = policy(&server.registry(), "acme", &[&key]);
    let lock = oci_lock(&server.registry(), &p);
    let first = run(&env, Network::Online(&c), &pol, &lock).unwrap();
    tamper_edit(&first.packs[0].tree);
    let err = run(&env, Network::Offline, &pol, &lock).unwrap_err();
    assert!(matches!(err, SyncError::CacheTampered { .. }), "{err:?}");
    assert_eq!(err.code(), "cache-tampered");
    assert_eq!(err.exit_code(), 2);
    env.assert_no_trees();
}

#[test]
fn status_reports_missing_then_installed() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let lock = oci_lock(&server.registry(), &p);
    let before = status(&env.store(), env.project.path(), &lock).unwrap();
    assert_eq!(before[0].state, PackState::NotInstalled);
    assert!(!before[0].is_recorded());
    let report = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &lock,
    )
    .unwrap();
    let after = status(&env.store(), env.project.path(), &lock).unwrap();
    assert_eq!(
        after[0].state,
        PackState::Recorded(report.packs[0].tree.clone())
    );
}

fn path_archive_entry(digest: &str) -> String {
    format!(
        "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.2.0\"\nslopvac_api = 1\n\
         source = \"dist/style.tar.gz\"\ndigest = \"{digest}\"\n"
    )
}

/// An archive whose manifest declares another kind than the lock is refused before its tree
/// reaches the store: no tree and no record are left.
#[test]
fn a_path_archive_whose_manifest_has_another_kind_than_the_lock_publishes_nothing() {
    let env = Env::new();
    let archive = targz(&[(
        "slopvac-plugin.toml",
        common::plugin_manifest("style", "1.2.0", "code").as_bytes(),
    )]);
    fs::create_dir_all(env.project.path().join("dist")).unwrap();
    fs::write(env.project.path().join("dist/style.tar.gz"), &archive).unwrap();
    let lock = lock_text(&[path_archive_entry(&Digest::of(&archive).to_string())]);

    let err = run(&env, Network::Offline, &KeyPolicy::default(), &lock).unwrap_err();

    assert!(
        matches!(&err, SyncError::ManifestMismatch { .. }),
        "{err:?}"
    );
    assert_eq!(err.code(), "plugin-manifest-mismatch");
    env.assert_no_trees();
    let states = status(&env.store(), env.project.path(), &lock).unwrap();
    assert!(!states[0].is_recorded(), "{states:?}");
}

/// An archive whose manifest gives other lock fields than the lock entry is refused, naming
/// the field, before its tree reaches the store. `requires` compares the ids as a set.
#[rstest::rstest]
#[case::api_differs("slopvac_api = 1\n", "slopvac_api = 2\n", "", "slopvac_api")]
#[case::lock_requires_more(
    "slopvac_api = 1\n",
    "slopvac_api = 1\nrequires = [\"b\"]\n",
    "",
    "requires"
)]
#[case::manifest_requires_more(
    "slopvac_api = 1\n",
    "slopvac_api = 1\n",
    "\n[[requires]]\nid = \"b\"\nversion = \"^1\"\n",
    "requires"
)]
fn a_path_archive_whose_manifest_has_other_lock_fields_publishes_nothing(
    #[case] from: &str,
    #[case] to: &str,
    #[case] manifest_extra: &str,
    #[case] field: &str,
) {
    let env = Env::new();
    let manifest = format!(
        "{}{manifest_extra}",
        common::plugin_manifest("style", "1.2.0", "data")
    );
    let archive = targz(&[("slopvac-plugin.toml", manifest.as_bytes())]);
    fs::create_dir_all(env.project.path().join("dist")).unwrap();
    fs::write(env.project.path().join("dist/style.tar.gz"), &archive).unwrap();
    let entry = path_archive_entry(&Digest::of(&archive).to_string()).replace(from, to);
    let lock = lock_text(&[entry]);

    let err = run(&env, Network::Offline, &KeyPolicy::default(), &lock).unwrap_err();

    assert_eq!(
        (err.code(), err.to_string()),
        (
            "plugin-manifest-mismatch",
            format!("plugin `style`: the manifest has another {field} than the lock")
        )
    );
    env.assert_no_trees();
}

#[test]
fn a_path_archive_whose_manifest_requires_the_locked_ids_twice_installs() {
    let env = Env::new();
    let manifest = format!(
        "{}\n[[requires]]\nid = \"b\"\nversion = \"^1\"\n\n[[requires]]\nid = \"b\"\nversion = \"<2\"\n",
        common::plugin_manifest("style", "1.2.0", "data")
    );
    let archive = targz(&[("slopvac-plugin.toml", manifest.as_bytes())]);
    fs::create_dir_all(env.project.path().join("dist")).unwrap();
    fs::write(env.project.path().join("dist/style.tar.gz"), &archive).unwrap();
    let entry = path_archive_entry(&Digest::of(&archive).to_string())
        .replace("slopvac_api = 1\n", "slopvac_api = 1\nrequires = [\"b\"]\n");

    let report = run(
        &env,
        Network::Offline,
        &KeyPolicy::default(),
        &lock_text(&[entry]),
    )
    .unwrap();

    assert_eq!(report.packs[0].change, Change::Installed);
}

#[test]
fn a_path_archive_is_installed_by_its_digest_and_cached_for_offline_use() {
    let env = Env::new();
    let archive = targz(FILES);
    fs::create_dir_all(env.project.path().join("dist")).unwrap();
    fs::write(env.project.path().join("dist/style.tar.gz"), &archive).unwrap();
    let lock = lock_text(&[path_archive_entry(&Digest::of(&archive).to_string())]);
    let pol = KeyPolicy::default();
    let report = run(&env, Network::Offline, &pol, &lock).unwrap();
    assert_eq!(report.packs[0].change, Change::Installed);
    assert_eq!(
        fs::read(report.packs[0].tree.join("rules/a.yml")).unwrap(),
        b"rule: a\n"
    );
}

/// An archive source synced offline, so the store holds a recorded tree. Returns the lock and the
/// tree, made writable so a test can change it.
#[cfg(unix)]
fn recorded_archive(env: &Env) -> (Lockfile, PathBuf) {
    use std::os::unix::fs::PermissionsExt;

    let archive = targz(FILES);
    fs::create_dir_all(env.project.path().join("dist")).unwrap();
    fs::write(env.project.path().join("dist/style.tar.gz"), &archive).unwrap();
    let lock = lock_text(&[path_archive_entry(&Digest::of(&archive).to_string())]);
    let report = run(env, Network::Offline, &KeyPolicy::default(), &lock).unwrap();
    let tree = report.packs[0].tree.clone();
    fs::set_permissions(&tree, fs::Permissions::from_mode(0o755)).unwrap();
    (lock, tree)
}

/// A recorded tree that the walk refuses is reported as refused. It is tampering only when a hash
/// finished and does not match.
#[cfg(unix)]
#[test]
fn status_reports_a_recorded_tree_the_walk_refuses_as_refused_and_not_tampered() {
    let env = Env::new();
    let (lock, tree) = recorded_archive(&env);
    std::os::unix::fs::symlink("rules", tree.join("link")).unwrap();

    let err = status(&env.store(), env.project.path(), &lock).unwrap_err();

    assert!(
        matches!(
            &err,
            SyncError::Extract {
                source: slopvac_plugins::extract::ExtractError::Refused(_),
                ..
            }
        ),
        "{err:?}"
    );
}

/// A recorded tree whose manifest cannot be kept is reported with that cause, not as changed.
#[cfg(unix)]
#[test]
fn status_keeps_the_capture_limit_of_a_recorded_tree() {
    let env = Env::new();
    let (lock, tree) = recorded_archive(&env);
    // The installed manifest is read-only; a new file of the same name replaces it.
    fs::remove_file(tree.join("slopvac-plugin.toml")).unwrap();
    fs::write(tree.join("slopvac-plugin.toml"), vec![b'x'; (1 << 20) + 1]).unwrap();

    let err = status(&env.store(), env.project.path(), &lock).unwrap_err();

    assert!(
        matches!(
            &err,
            SyncError::Extract {
                source: slopvac_plugins::extract::ExtractError::CaptureLimit { .. },
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn a_path_archive_that_does_not_match_the_lock_digest_installs_nothing() {
    let env = Env::new();
    fs::create_dir_all(env.project.path().join("dist")).unwrap();
    fs::write(env.project.path().join("dist/style.tar.gz"), targz(FILES)).unwrap();
    let lock = lock_text(&[path_archive_entry(&format!("sha256:{}", "00".repeat(32)))]);
    let err = run(&env, Network::Offline, &KeyPolicy::default(), &lock).unwrap_err();
    assert_eq!(err.code(), "digest-mismatch");
    env.assert_no_trees();
}

#[test]
fn download_reads_up_to_the_limit_and_production_clients_refuse_http() {
    let server = Server::start(|_| Response::new(200).body(vec![7u8; 100]));
    let url = format!("http://{}/a.tar.gz", server.registry());
    let mut out = Vec::new();
    client().download(&url, 100, &mut out).unwrap();
    assert_eq!(out.len(), 100);
    let err = client().download(&url, 99, &mut Vec::new()).unwrap_err();
    assert!(
        matches!(err, OciError::TooLarge { limit: 99, .. }),
        "{err:?}"
    );
    let err = Client::new(std::env::temp_dir())
        .download(&url, 100, &mut Vec::new())
        .unwrap_err();
    assert!(matches!(err, OciError::InsecureUrl(_)), "{err:?}");
}

#[test]
fn a_path_source_directory_is_checked_by_tree_hash_and_used_in_place() {
    let env = Env::new();
    let dir = env.project.path().join("packs/local");
    fs::create_dir_all(dir.join("rules")).unwrap();
    fs::write(
        dir.join("slopvac-plugin.toml"),
        common::plugin_manifest("local", "0.0.1", "data"),
    )
    .unwrap();
    fs::write(dir.join("pack.toml"), b"id = \"local\"\n").unwrap();
    fs::write(dir.join("rules/a.yml"), b"rule: a\n").unwrap();
    let hash =
        slopvac_plugins::extract::tree_hash_as(&dir, slopvac_plugins::extract::ExecSource::Modes)
            .unwrap();
    let entry = |digest: &str| {
        format!(
            "\n[[plugins]]\nid = \"local\"\nkind = \"data\"\nversion = \"0.0.1\"\nslopvac_api = 1\n\
             source = \"packs/local\"\ndigest = \"{digest}\"\n"
        )
    };
    let pol = KeyPolicy::default();
    let lock = lock_text(&[entry(hash.as_str())]);
    let report = run(&env, Network::Offline, &pol, &lock).unwrap();
    assert_eq!(report.packs[0].change, Change::InPlace);
    assert_eq!(report.packs[0].tree, dir);
    let states = status(&env.store(), env.project.path(), &lock).unwrap();
    assert_eq!(states[0].state, PackState::InPlace(dir.clone()));

    fs::write(dir.join("rules/a.yml"), b"rule: changed\n").unwrap();
    let err = run(&env, Network::Offline, &pol, &lock).unwrap_err();
    assert_eq!(err.code(), "digest-mismatch");
    let states = status(&env.store(), env.project.path(), &lock).unwrap();
    assert_eq!(states[0].state, PackState::InPlaceChanged(dir));
}

/// A same-user process swaps an ancestor of an in-place directory for a link out of the project
/// after sync resolved the directory and before it hashes the tree. Sync resolves the directory
/// through handles and hashes from the last one, so it accepts the tree it opened in the project
/// and never hashes the tree outside, which would differ from the lock (threat model R6, bead
/// slopvac-8l4.9.134). The swap runs on its own thread at the hook between the two steps, and
/// each wait is bounded, so the test fails instead of hanging.
#[cfg(unix)]
#[test]
fn a_swapped_ancestor_of_an_in_place_directory_never_points_sync_out_of_the_project() {
    use std::sync::mpsc;
    use std::time::Duration;
    let write_tree = |dir: &Path, rule: &[u8]| {
        fs::create_dir_all(dir.join("rules")).unwrap();
        fs::write(
            dir.join("slopvac-plugin.toml"),
            common::plugin_manifest("local", "0.0.1", "data"),
        )
        .unwrap();
        fs::write(dir.join("pack.toml"), b"id = \"local\"\n").unwrap();
        fs::write(dir.join("rules/a.yml"), rule).unwrap();
    };
    let env = Env::new();
    let outside = support::scratch();
    let packs = env.project.path().join("packs");
    write_tree(&packs.join("local"), b"rule: inside\n");
    write_tree(&outside.path().join("packs/local"), b"rule: outside\n");
    let hash = slopvac_plugins::extract::tree_hash_as(
        &packs.join("local"),
        slopvac_plugins::extract::ExecSource::Modes,
    )
    .unwrap();
    let lock = lock_text(&[format!(
        "\n[[plugins]]\nid = \"local\"\nkind = \"data\"\nversion = \"0.0.1\"\nslopvac_api = 1\n\
         source = \"packs/local\"\ndigest = \"{}\"\n",
        hash.as_str()
    )]);
    // The swapper replaces `packs` with a link to the copy outside when the hook asks, and
    // acknowledges once the link is in place.
    let (request, requested) = mpsc::channel::<()>();
    let (done, acknowledged) = mpsc::channel::<()>();
    let swapper = {
        let packs = packs.clone();
        let real = env.project.path().join("packs.real");
        let target = outside.path().join("packs");
        std::thread::spawn(move || {
            if requested.recv_timeout(Duration::from_secs(30)).is_ok() {
                fs::rename(&packs, &real).unwrap();
                std::os::unix::fs::symlink(&target, &packs).unwrap();
                done.send(()).unwrap();
            }
        })
    };
    let handshake = std::sync::Mutex::new(Some((request, acknowledged)));
    let hooked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let store = env.store().with_resolve_hook({
        let hooked = std::sync::Arc::clone(&hooked);
        std::sync::Arc::new(move |_: &Path| {
            hooked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if let Some((request, acknowledged)) = handshake.lock().unwrap().take() {
                request.send(()).unwrap();
                acknowledged
                    .recv_timeout(Duration::from_secs(10))
                    .expect("the swap is done before the hash");
            }
        })
    });
    // Sync runs on a thread of its own, so a sync that hangs fails the test at the deadline.
    let (result, synced) = mpsc::channel();
    {
        let project = env.project.path().to_path_buf();
        let revs = env.revocations(NOW);
        let lock = lock.clone();
        std::thread::spawn(move || {
            let got = Syncer::new(
                &store,
                Network::Offline,
                &KeyPolicy::default(),
                &project,
                &revs,
            )
            .sync(&lock)
            .map(|_| ())
            .map_err(|e| e.code().to_owned());
            let _ = result.send(got);
        });
    }
    let got = synced
        .recv_timeout(Duration::from_secs(60))
        .expect("sync finished within its deadline");
    assert_eq!(
        got,
        Ok(()),
        "sync accepts the tree it opened in the project"
    );
    swapper.join().unwrap();
    assert_eq!(
        hooked.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the hook ran once, between the resolve and the hash"
    );
    assert!(
        fs::symlink_metadata(&packs)
            .unwrap()
            .file_type()
            .is_symlink(),
        "the ancestor was swapped before the hash"
    );
}

/// `plugins status` resolves an in-place directory from the project root through handles, as
/// sync does. An ancestor swapped for a link to a directory outside the project, which holds a
/// tree with the locked hash, is refused, not hashed and reported as in place (threat model E8,
/// bead slopvac-8l4.9.211).
#[cfg(unix)]
#[test]
fn status_refuses_an_in_place_directory_below_an_ancestor_linked_out_of_the_project() {
    let env = Env::new();
    let outside = support::scratch();
    let dir = outside.path().join("packs/local");
    fs::create_dir_all(dir.join("rules")).unwrap();
    fs::write(
        dir.join("slopvac-plugin.toml"),
        common::plugin_manifest("local", "0.0.1", "data"),
    )
    .unwrap();
    fs::write(dir.join("pack.toml"), b"id = \"local\"\n").unwrap();
    fs::write(dir.join("rules/a.yml"), b"rule: a\n").unwrap();
    let hash =
        slopvac_plugins::extract::tree_hash_as(&dir, slopvac_plugins::extract::ExecSource::Modes)
            .unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("packs"),
        env.project.path().join("packs"),
    )
    .unwrap();
    let lock = lock_text(&[format!(
        "\n[[plugins]]\nid = \"local\"\nkind = \"data\"\nversion = \"0.0.1\"\nslopvac_api = 1\n\
         source = \"packs/local\"\ndigest = \"{}\"\n",
        hash.as_str()
    )]);

    let got = status(&env.store(), env.project.path(), &lock);

    let err = got.expect_err("status refuses the linked ancestor");
    assert!(matches!(&err, SyncError::PathLink { .. }), "{err:?}");
    assert!(err.to_string().contains("goes through a link"), "{err}");
}

/// A linked ancestor is refused even when the directory it leads to does not hold the source:
/// status classifies the source by the walk that follows no link, so it reports the link, not a
/// plugin that is not installed in place.
#[cfg(unix)]
#[test]
fn status_refuses_a_linked_ancestor_that_leads_to_a_missing_source() {
    let env = Env::new();
    let outside = support::scratch();
    std::os::unix::fs::symlink(outside.path(), env.project.path().join("packs")).unwrap();
    let lock = lock_text(&[format!(
        "\n[[plugins]]\nid = \"local\"\nkind = \"data\"\nversion = \"0.0.1\"\nslopvac_api = 1\n\
         source = \"packs/local\"\ndigest = \"sha256:{}\"\n",
        "00".repeat(32)
    )]);

    let got = status(&env.store(), env.project.path(), &lock);

    let err = got.expect_err("status refuses the linked ancestor");
    assert!(matches!(&err, SyncError::PathLink { .. }), "{err:?}");
    assert!(
        err.to_string()
            .contains("`packs/local` goes through a link"),
        "{err}"
    );
}

/// A same-user process swaps an ancestor of an in-place directory for a link out of the project
/// after status resolved the directory and before it hashes the tree. Status hashes from the
/// handle that the resolve opened, so it reports the tree in the project as in place and never
/// hashes the different tree outside (threat model E8).
#[cfg(unix)]
#[test]
fn status_hashes_an_in_place_directory_from_its_handle_after_an_ancestor_is_linked_out() {
    let write_tree = |dir: &Path, rule: &[u8]| {
        fs::create_dir_all(dir.join("rules")).unwrap();
        fs::write(
            dir.join("slopvac-plugin.toml"),
            common::plugin_manifest("local", "0.0.1", "data"),
        )
        .unwrap();
        fs::write(dir.join("pack.toml"), b"id = \"local\"\n").unwrap();
        fs::write(dir.join("rules/a.yml"), rule).unwrap();
    };
    let env = Env::new();
    let outside = support::scratch();
    let packs = env.project.path().join("packs");
    write_tree(&packs.join("local"), b"rule: inside\n");
    write_tree(&outside.path().join("packs/local"), b"rule: outside\n");
    let hash = slopvac_plugins::extract::tree_hash_as(
        &packs.join("local"),
        slopvac_plugins::extract::ExecSource::Modes,
    )
    .unwrap();
    let lock = lock_text(&[format!(
        "\n[[plugins]]\nid = \"local\"\nkind = \"data\"\nversion = \"0.0.1\"\nslopvac_api = 1\n\
         source = \"packs/local\"\ndigest = \"{}\"\n",
        hash.as_str()
    )]);
    let hooked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let store = env.store().with_resolve_hook({
        let hooked = std::sync::Arc::clone(&hooked);
        let packs = packs.clone();
        let real = env.project.path().join("packs.real");
        let target = outside.path().join("packs");
        std::sync::Arc::new(move |_: &Path| {
            if hooked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                fs::rename(&packs, &real).unwrap();
                std::os::unix::fs::symlink(&target, &packs).unwrap();
            }
        })
    });

    let states = status(&store, env.project.path(), &lock).expect("status");

    assert_eq!(
        hooked.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the hook ran once, between the resolve and the hash"
    );
    assert!(
        matches!(&states[0].state, PackState::InPlace(_)),
        "status hashes the tree it opened in the project: {:?}",
        states[0].state
    );
}

/// A same-user process swaps the directory that holds a path archive for a link to a directory
/// outside the project, after sync resolved the source and before it copies the archive. The
/// copy opens the file from the handle that the resolve opened, so sync installs the archive it
/// checked in the project and never reads the one outside, which differs from the lock (threat
/// model E8, bead slopvac-8l4.9.211).
#[cfg(unix)]
#[test]
fn a_path_archive_is_copied_from_its_handle_after_an_ancestor_is_linked_out_of_the_project() {
    path_archive_ancestor_swap(false);
}

/// As above, with the archive already in the cache, so sync takes the cached blob and only checks
/// the file in the project. That check opens the file from the resolve's handle as well, so it
/// reads the archive in the project, not the different one outside.
#[cfg(unix)]
#[test]
fn a_cached_path_archive_is_checked_from_its_handle_after_an_ancestor_is_linked_out() {
    path_archive_ancestor_swap(true);
}

/// Sync a path archive while its directory is swapped for a link out of the project between the
/// resolve and the read. With `cached`, a first sync has put the archive in the cache.
#[cfg(unix)]
fn path_archive_ancestor_swap(cached: bool) {
    let env = Env::new();
    let outside = support::scratch();
    let archive = targz(FILES);
    let other = targz(&[
        FILES[0],
        FILES[1],
        ("rules/a.yml", b"rule: outside\n" as &[u8]),
    ]);
    let dist = env.project.path().join("dist");
    fs::create_dir_all(&dist).unwrap();
    fs::write(dist.join("style.tar.gz"), &archive).unwrap();
    fs::create_dir_all(outside.path().join("dist")).unwrap();
    fs::write(outside.path().join("dist/style.tar.gz"), &other).unwrap();
    let lock = lock_text(&[path_archive_entry(&Digest::of(&archive).to_string())]);
    if cached {
        run(&env, Network::Offline, &KeyPolicy::default(), &lock).expect("the first sync");
    }
    let hooked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let store = env.store().with_resolve_hook({
        let hooked = std::sync::Arc::clone(&hooked);
        let real = env.project.path().join("dist.real");
        let target = outside.path().join("dist");
        std::sync::Arc::new(move |_: &Path| {
            if hooked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                fs::rename(&dist, &real).unwrap();
                std::os::unix::fs::symlink(&target, &dist).unwrap();
            }
        })
    });
    let revs = env.revocations(NOW);

    let got = Syncer::new(
        &store,
        Network::Offline,
        &KeyPolicy::default(),
        env.project.path(),
        &revs,
    )
    .sync(&lock)
    .map(|_| ())
    .map_err(|e| e.code().to_owned());

    assert_eq!(got, Ok(()), "sync installs the archive it checked");
    assert_eq!(
        hooked.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the hook ran once, between the resolve and the copy"
    );
    assert!(
        fs::symlink_metadata(env.project.path().join("dist"))
            .unwrap()
            .file_type()
            .is_symlink(),
        "the ancestor was swapped before the copy"
    );
}

/// An in-place directory below an ancestor that can be searched but not listed syncs: a lookup
/// by path needs only search permission on each ancestor, and so does the handle walk that
/// resolves it (bead slopvac-8l4.9.134). Only the targets with a search-only directory open run
/// it; elsewhere the walk needs listable ancestors, as `docs/engineering.md` records.
#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_os = "freebsd",
    target_os = "macos"
))]
#[test]
fn an_in_place_directory_below_a_searchable_unlistable_ancestor_syncs() {
    use std::os::unix::fs::PermissionsExt as _;
    let env = Env::new();
    let packs = env.project.path().join("packs");
    let dir = packs.join("local");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("slopvac-plugin.toml"),
        common::plugin_manifest("local", "0.0.1", "data"),
    )
    .unwrap();
    fs::write(dir.join("pack.toml"), b"id = \"local\"\n").unwrap();
    fs::write(dir.join("rule.yml"), b"rule: a\n").unwrap();
    let hash =
        slopvac_plugins::extract::tree_hash_as(&dir, slopvac_plugins::extract::ExecSource::Modes)
            .unwrap();
    let lock = lock_text(&[format!(
        "\n[[plugins]]\nid = \"local\"\nkind = \"data\"\nversion = \"0.0.1\"\nslopvac_api = 1\n\
         source = \"packs/local\"\ndigest = \"{}\"\n",
        hash.as_str()
    )]);
    fs::set_permissions(&packs, fs::Permissions::from_mode(0o111)).unwrap();
    let listable = fs::read_dir(&packs).is_ok();
    let result = run(&env, Network::Offline, &KeyPolicy::default(), &lock);
    fs::set_permissions(&packs, fs::Permissions::from_mode(0o755)).unwrap();
    if listable {
        // Root lists a directory whatever its mode, so the case cannot be provoked.
        return;
    }
    result.expect("a searchable ancestor is enough");
}

/// A regular file in an intermediate segment of a path source is reported as not a directory, as
/// the lookup by path reports it, and never as a link (bead slopvac-8l4.9.134).
#[test]
fn a_path_source_below_a_regular_file_reports_not_a_directory() {
    let env = Env::new();
    fs::write(env.project.path().join("packs"), b"a file\n").unwrap();
    let lock = lock_text(&[format!(
        "\n[[plugins]]\nid = \"local\"\nkind = \"data\"\nversion = \"0.0.1\"\nslopvac_api = 1\n\
         source = \"packs/local\"\ndigest = \"sha256:{}\"\n",
        "ab".repeat(32)
    )]);
    let err = run(&env, Network::Offline, &KeyPolicy::default(), &lock).unwrap_err();
    let shown = err.to_string();
    assert!(!shown.contains("link"), "{shown}");
    assert!(shown.to_lowercase().contains("not a directory"), "{shown}");
}

/// A path source spelled with a terminal `/.` or `/` names a directory, so a valid archive at that
/// path is refused as not a directory, as the lookup by path refuses it (bead slopvac-8l4.9.134).
#[rstest]
#[case::a_terminal_dot("dist/style.tar.gz/.")]
#[case::a_terminal_slash("dist/style.tar.gz/")]
fn a_path_source_that_names_a_directory_refuses_an_archive(#[case] source: &str) {
    let env = Env::new();
    let archive = targz(FILES);
    fs::create_dir_all(env.project.path().join("dist")).unwrap();
    fs::write(env.project.path().join("dist/style.tar.gz"), &archive).unwrap();
    let lock = lock_text(&[path_archive_entry(&Digest::of(&archive).to_string())
        .replace("\"dist/style.tar.gz\"", &format!("\"{source}\""))]);
    let err = run(&env, Network::Offline, &KeyPolicy::default(), &lock).unwrap_err();
    let shown = err.to_string();
    assert!(!shown.contains("link"), "{shown}");
    assert!(shown.to_lowercase().contains("not a directory"), "{shown}");
}

fn resolved(id: &str, version: &str, digest: &str) -> ResolvedPack {
    ResolvedPack {
        id: id.parse().unwrap(),
        version: version.parse().unwrap(),
        source: "oci://ghcr.io/acme/style:1.2.0".parse::<Source>().unwrap(),
        digest: digest.parse().unwrap(),
    }
}

#[test]
fn ci_check_passes_on_a_match_and_exits_2_on_a_mismatch() {
    let digest = format!("sha256:{}", "ab".repeat(32));
    let lock = lock_text(&[oci_entry("style", "ghcr.io", &digest, "A1B2C3D4E5F60718")]);
    assert!(check_lock(&lock, &[resolved("style", "1.2.0", &digest)]).is_ok());

    let other = format!("sha256:{}", "cd".repeat(32));
    let err = check_lock(&lock, &[resolved("style", "1.2.0", &other)]).unwrap_err();
    assert_eq!(err.exit_code(), 2);
    assert_eq!(err.code(), "lock-mismatch");
    let text = err.to_string();
    assert!(
        text.contains(&format!("digest {digest} -> {other}")),
        "{text}"
    );
}

#[test]
fn update_notices_separate_in_range_updates_from_out_of_range_releases() {
    let digest = format!("sha256:{}", "ab".repeat(32));
    let lock = lock_text(&[oci_entry("style", "ghcr.io", &digest, "A1B2C3D4E5F60718")]);
    let id: PackId = "style".parse().unwrap();
    let ranges = BTreeMap::from([(id.clone(), parse_version_req("^1").unwrap())]);
    let v = |s: &str| s.parse::<Version>().unwrap();
    let available = BTreeMap::from([(id.clone(), vec![v("1.2.0"), v("1.3.0"), v("2.0.0")])]);
    assert_eq!(
        update_notices(&lock, &ranges, &available),
        vec![
            "plugin style: 1.3.0 is available (locked 1.2.0); run `slopvac plugins update`",
            "plugin style: 2.0.0 is available but outside the configured range; change the range to use it",
        ]
    );
    let none: BTreeMap<PackId, VersionReq> = BTreeMap::new();
    assert_eq!(
        update_notices(&lock, &none, &available),
        Vec::<String>::new()
    );
}

#[test]
fn available_versions_lists_semver_tags_in_order() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let c = client();
    let repo = Reference::parse(&format!("{}/acme/style:1.2.0", server.registry())).unwrap();
    let got: Vec<String> = available_versions(&c, &repo)
        .unwrap()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(got, ["1.0.0", "1.2.0", "1.3.0", "2.0.0-rc.1"]);
}
// ---- review round 1 ----

fn archive_entry(id: &str, url: &str, digest: &str) -> String {
    format!(
        "\n[[plugins]]\nid = \"{id}\"\nkind = \"data\"\nversion = \"1.2.0\"\nslopvac_api = 1\n\
         source = \"{url}\"\ndigest = \"{digest}\"\n"
    )
}

/// Write `files` as `dist/<name>.tar.gz` in the project and return its lock entry. When `files`
/// hold no manifest, the archive gets the manifest of the data plugin `id` 1.2.0 that the entry
/// locks.
fn local_archive(env: &Env, id: &str, files: &[(&str, &[u8])]) -> String {
    let manifest = common::plugin_manifest(id, "1.2.0", "data");
    let mut all: Vec<(&str, &[u8])> = Vec::new();
    if !files.iter().any(|(name, _)| *name == "slopvac-plugin.toml") {
        all.push(("slopvac-plugin.toml", manifest.as_bytes()));
    }
    all.extend_from_slice(files);
    let bytes = targz(&all);
    fs::create_dir_all(env.project.path().join("dist")).unwrap();
    fs::write(env.project.path().join(format!("dist/{id}.tar.gz")), &bytes).unwrap();
    archive_entry(
        id,
        &format!("dist/{id}.tar.gz"),
        &Digest::of(&bytes).to_string(),
    )
}

/// A lock whose one plugin pack has `source` and a placeholder digest.
fn git_pin_lock(source: &str) -> String {
    format!(
        "schema_version = 3\n\n[[plugins]]\nid = \"tagger\"\nkind = \"code\"\n\
         version = \"0.3.1\"\nslopvac_api = 1\nsource = \"{source}\"\n\
         digest = \"sha256:{}\"\n",
        "00".repeat(32)
    )
}

#[test]
fn tm31_a_full_lowercase_commit_hash_is_accepted_as_a_git_pin() {
    let pinned = "0123456789abcdef0123456789abcdef01234567";
    let lock = git_pin_lock(&format!("git+https://github.com/acme/tagger@{pinned}"));
    assert!(Lockfile::parse(&lock).is_ok(), "the control lock parses");
}

/// Each pin is not a full lowercase 40-digit commit hash.
#[rstest]
#[case::branch("main")]
#[case::tag("v1.2.0")]
#[case::head("HEAD")]
#[case::short_hash("0123456")]
#[case::thirty_nine_digits("0123456789abcdef0123456789abcdef0123456")]
#[case::forty_one_digits("0123456789abcdef0123456789abcdef012345670")]
#[case::uppercase("0123456789ABCDEF0123456789ABCDEF01234567")]
fn tm31_a_branch_or_short_name_is_refused_as_a_git_pin(#[case] pin: &str) {
    let err = Lockfile::parse(&git_pin_lock(&format!(
        "git+https://github.com/acme/tagger@{pin}"
    )))
    .unwrap_err();
    assert_eq!(err.pointer, "/plugins/0/source", "{pin}: {err}");
}

#[cfg(unix)]
#[test]
fn a_planted_trees_link_cannot_redirect_extraction_outside_the_store() {
    // CWE-59: `trees` is a link to a directory the attacker chose.
    let env = Env::new();
    let outside = support::scratch();
    fs::create_dir_all(env.data.path().join("slopvac")).unwrap();
    std::os::unix::fs::symlink(outside.path(), env.data.path().join("slopvac/trees")).unwrap();
    let lock = lock_text(&[local_archive(&env, "style", FILES)]);
    let err = run(&env, Network::Offline, &KeyPolicy::default(), &lock).unwrap_err();
    assert!(matches!(err, SyncError::Store(_)), "{err:?}");
    let entries: Vec<_> = fs::read_dir(outside.path()).unwrap().flatten().collect();
    assert!(entries.is_empty(), "wrote outside the store: {entries:?}");
}

#[cfg(unix)]
#[test]
fn a_path_source_through_a_link_is_refused() {
    let env = Env::new();
    let outside = support::scratch();
    fs::write(outside.path().join("pack.toml"), b"x").unwrap();
    fs::create_dir_all(env.project.path().join("plugins")).unwrap();
    std::os::unix::fs::symlink(outside.path(), env.project.path().join("plugins/link")).unwrap();
    let lock = lock_text(&[format!(
        "\n[[plugins]]\nid = \"local\"\nkind = \"data\"\nversion = \"0.0.1\"\nslopvac_api = 1\n\
         source = \"plugins/link\"\ndigest = \"sha256:{}\"\n",
        "00".repeat(32)
    )]);
    let err = run(&env, Network::Offline, &KeyPolicy::default(), &lock).unwrap_err();
    assert!(matches!(err, SyncError::PathLink { .. }), "{err:?}");
}

#[test]
fn a_second_sync_waits_for_the_store_lock_and_then_sees_the_first_result() {
    // E9: one process holds the store; another sync must not run in between.
    let env = Env::new();
    let lock = lock_text(&[local_archive(&env, "style", FILES)]);
    let store = env.store();
    let held = store.lock().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let pol = KeyPolicy::default();
            let revs = env.revocations(NOW);
            let report = Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs)
                .sync(&lock)
                .unwrap();
            tx.send(report.packs[0].change.clone()).unwrap();
        });
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(400))
                .is_err(),
            "sync ran while the store lock was held"
        );
        drop(held);
        let change = rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
        assert_eq!(change, Change::Installed);
    });
}

#[test]
fn callers_that_race_to_create_the_lock_file_of_a_new_store_all_take_the_lock() {
    // E9: every caller reaches the lock. On macOS, an `openat` with `O_CREAT` that races
    // another one creating the same name can fail with ENOENT, so a fresh store must not
    // depend on that call.
    const ROUNDS: usize = 40;
    const CALLERS: usize = 8;
    let data = support::scratch();
    for round in 0..ROUNDS {
        let store = Store::new(data.path().join(format!("store-{round}")));
        let start = std::sync::Barrier::new(CALLERS);
        let errors: Vec<SyncError> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..CALLERS)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        store.lock().err()
                    })
                })
                .collect();
            handles
                .into_iter()
                .filter_map(|h| h.join().unwrap())
                .collect()
        });
        assert!(errors.is_empty(), "round {round}: {errors:?}");
    }
}

/// The environment variable that makes [`umask_child`] do its work. Its value is
/// `<umask>:<mode of the existing parent>[:tree]`, octal. With `tree` the ancestors of the
/// store exist already.
#[cfg(unix)]
const UMASK_CHILD: &str = "SLOPVAC_TEST_SYNC_UMASK_CHILD";

/// The child half of the tests below. It does nothing unless one of them runs it. It sets the
/// umask for its own process only, then syncs into a store whose parents are missing and sit
/// under an existing directory.
#[cfg(unix)]
#[test]
fn umask_child() {
    use std::os::unix::fs::PermissionsExt as _;
    let Some(spec) = std::env::var_os(UMASK_CHILD) else {
        return;
    };
    let spec = spec.to_string_lossy().into_owned();
    let mut parts = spec.split(':');
    let umask = rustix::fs::RawMode::from_str_radix(parts.next().unwrap(), 8).unwrap();
    let parent = u32::from_str_radix(parts.next().unwrap(), 8).unwrap();
    let env = Env::new();
    let lock = lock_text(&[local_archive(&env, "style", FILES)]);
    let existing = env.data.path().join("existing");
    fs::create_dir(&existing).unwrap();
    fs::set_permissions(&existing, fs::Permissions::from_mode(parent)).unwrap();
    let root = existing.join("xdg/share/slopvac");
    let tree = parts.next() == Some("tree");
    if tree {
        fs::create_dir_all(existing.join("xdg/share")).unwrap();
    }
    let store = Store::new(root.clone());
    let pol = KeyPolicy::default();
    let revs = env.revocations(NOW);
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(umask));
    let synced = Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs).sync(&lock);
    let mode_of = |dir: &Path| fs::metadata(dir).unwrap().permissions().mode() & 0o777;
    // The parent is never chmodded. A runner with DAC override can traverse it, so its mode
    // is asserted whatever the sync did.
    assert_eq!(
        mode_of(&existing),
        0o755,
        "an existing ancestor is untouched"
    );
    if tree {
        // The store root itself is made and restricted even when the sync cannot finish.
        assert_eq!(mode_of(&root), 0o700, "the store root is private");
        return;
    }
    // `xdg` was made 0600 by the umask and is never chmodded, whatever the sync did.
    assert_eq!(mode_of(&existing.join("xdg")), 0o600, "ancestor unchanged");
    // A runner with DAC override (root) can create entries inside a 0600 directory, so the
    // sync can finish there; the refusal is only required where that is not possible.
    let probe = env.data.path().join("probe");
    fs::create_dir(&probe).unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o600)).unwrap();
    let overrides = fs::create_dir(probe.join("x")).is_ok();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o700)).unwrap();
    if overrides {
        return;
    }
    let err = synced.expect_err("a hostile umask leaves the ancestors unusable");
    assert_eq!(err.exit_code(), 2);
    let shown = err.to_string();
    assert!(shown.contains("share"), "the error names the path: {shown}");
    assert!(!existing.join("xdg/share").exists());
}

/// Run [`umask_child`] with `spec` and require that it passed.
#[cfg(unix)]
fn run_umask_child(spec: &str) {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "umask_child", "--nocapture"])
        .env(UMASK_CHILD, spec)
        .output()
        .unwrap();
    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{shown}");
    assert!(shown.contains("1 passed"), "the child ran: {shown}");
}

#[cfg(unix)]
#[test]
fn a_fresh_store_under_umask_0177_with_missing_ancestors_is_refused_and_leaves_them_unchanged() {
    run_umask_child("177:755");
}

#[cfg(unix)]
#[test]
fn a_store_root_under_existing_ancestors_is_created_private_under_umask_0177() {
    run_umask_child("177:755:tree");
}

#[cfg(unix)]
#[test]
fn a_regular_file_at_the_store_path_is_refused_and_keeps_its_mode() {
    use std::os::unix::fs::PermissionsExt as _;
    let env = Env::new();
    let lock = lock_text(&[local_archive(&env, "style", FILES)]);
    let path = env.data.path().join("store-file");
    fs::write(&path, b"x").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let store = Store::new(path.clone());
    let pol = KeyPolicy::default();
    let revs = env.revocations(NOW);

    let synced = Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs).sync(&lock);

    assert!(synced.is_err(), "a file is not a store");
    let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o644, "the refused file keeps its mode");
}

#[cfg(unix)]
#[test]
fn a_symlink_to_a_directory_is_still_a_usable_store_path() {
    use std::os::unix::fs::PermissionsExt as _;
    let env = Env::new();
    let lock = lock_text(&[local_archive(&env, "style", FILES)]);
    let target = env.data.path().join("real");
    fs::create_dir(&target).unwrap();
    let link = env.data.path().join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let store = Store::new(link);
    let pol = KeyPolicy::default();
    let revs = env.revocations(NOW);

    Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs)
        .sync(&lock)
        .unwrap();

    let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
}

#[test]
fn concurrent_syncs_of_one_store_all_succeed_with_an_intact_tree() {
    let env = Env::new();
    let lock = lock_text(&[local_archive(&env, "style", FILES)]);
    let store = env.store();
    let pol = KeyPolicy::default();
    let revs = env.revocations(NOW);
    let changes: Vec<Change> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs)
                        .sync(&lock)
                        .unwrap()
                        .packs[0]
                        .change
                        .clone()
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let count = |wanted: Change| changes.iter().filter(|c| **c == wanted).count();
    assert_eq!(count(Change::Installed), 1, "{changes:?}");
    assert_eq!(count(Change::Unchanged), 3, "{changes:?}");
    let states = status(&store, env.project.path(), &lock).unwrap();
    assert!(states[0].is_recorded(), "{states:?}");
}

fn https_archive_lock(server: &Server, digest: &str) -> Lockfile {
    lock_text(&[archive_entry(
        "style",
        &format!("https://{}/p/style-1.2.0.tar.gz", server.registry()),
        digest,
    )])
}

#[test]
fn an_https_archive_is_downloaded_checked_installed_and_replayed_from_cache() {
    let archive = targz(FILES);
    let digest = Digest::of(&archive).to_string();
    let env = Env::new();
    let pol = KeyPolicy::default();
    let (lock, requests) = {
        let body = archive.clone();
        let server = Server::start(move |_| Response::new(200).body(body.clone()));
        let lock = https_archive_lock(&server, &digest);
        let c = client();
        let report = run(&env, Network::Online(&c), &pol, &lock).unwrap();
        assert_eq!(report.packs[0].change, Change::Installed);
        assert_eq!(
            fs::read(report.packs[0].tree.join("rules/a.yml")).unwrap(),
            b"rule: a\n"
        );
        (lock, server.requests().len())
    };
    assert_eq!(requests, 1);
    // The trees are removed and the server is not consulted: the cached download is enough.
    slopvac_plugins::extract::evict(&env.data.path().join("slopvac/trees")).unwrap();
    let again = run(&env, Network::Offline, &pol, &lock).unwrap();
    assert_eq!(again.packs[0].change, Change::Installed);
}

#[test]
fn an_https_archive_with_the_wrong_digest_installs_and_caches_nothing() {
    let archive = targz(FILES);
    let server = Server::start(move |_| Response::new(200).body(archive.clone()));
    let env = Env::new();
    let c = client();
    let pol = KeyPolicy::default();
    let wrong = format!("sha256:{}", "00".repeat(32));
    let lock = https_archive_lock(&server, &wrong);
    let err = run(&env, Network::Online(&c), &pol, &lock).unwrap_err();
    assert_eq!(err.code(), "digest-mismatch", "{err:?}");
    env.assert_no_trees();
    // Nothing was cached either: an offline run finds the pack missing.
    let err = run(&env, Network::Offline, &pol, &lock).unwrap_err();
    assert_eq!(err.code(), "offline-plugin-missing", "{err:?}");
}

#[test]
fn an_edited_record_cannot_make_sync_keep_another_tree() {
    // The record for `a` is rewritten to point at the intact tree of `b`.
    let env = Env::new();
    let lock = lock_text(&[
        local_archive(&env, "a", &[("pack.toml", b"a\n")]),
        local_archive(&env, "b", &[("pack.toml", b"b\n")]),
    ]);
    let pol = KeyPolicy::default();
    let first = run(&env, Network::Offline, &pol, &lock).unwrap();
    let (tree_a, tree_b) = (first.packs[0].tree.clone(), first.packs[1].tree.clone());
    let digest_a = lock.packs()[0].digest.to_string();
    let record = env
        .data
        .path()
        .join("slopvac/refs")
        .join(digest_a.trim_start_matches("sha256:"));
    let name_b = tree_b.file_name().unwrap().to_string_lossy().into_owned();
    fs::write(record, name_b.trim_start_matches("tree-")).unwrap();

    // Status only checks the record, and says so by name.
    let states = status(&env.store(), env.project.path(), &lock).unwrap();
    assert_eq!(states[0].state, PackState::Recorded(tree_b));

    // Sync re-derives the tree from the verified download.
    let again = run(&env, Network::Offline, &pol, &lock).unwrap();
    assert_eq!(again.packs[0].tree, tree_a);
    assert_eq!(again.packs[0].change, Change::Installed);
    let states = status(&env.store(), env.project.path(), &lock).unwrap();
    assert_eq!(states[0].state, PackState::Recorded(tree_a));
}

#[cfg(unix)]
#[test]
fn a_tampered_tree_too_large_to_delete_is_reported_as_quarantined_online() {
    use std::os::unix::fs::PermissionsExt;
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let pol = policy(&server.registry(), "acme", &[&key]);
    let lock = oci_lock(&server.registry(), &p);
    let first = run(&env, Network::Online(&c), &pol, &lock).unwrap();
    let tree = first.packs[0].tree.clone();
    // More than 20 000 nodes: past the bound the extractor never walks.
    fs::set_permissions(&tree, fs::Permissions::from_mode(0o755)).unwrap();
    let crowd = tree.join("crowd");
    fs::create_dir(&crowd).unwrap();
    for i in 0..20_001 {
        fs::write(crowd.join(format!("f{i}")), b"").unwrap();
    }
    let again = run(&env, Network::Online(&c), &pol, &lock).unwrap();
    assert_eq!(again.packs[0].change, Change::Reinstalled);
    let aside = again.packs[0].quarantined.clone().expect("quarantine path");
    assert!(aside.exists(), "{}", aside.display());
}
#[test]
fn a_signature_newer_than_the_one_the_lock_records_is_refused() {
    // Valid, pinned and newer than the lock's floor, so the verifier accepts it;
    // sync still installs only the signature the lock recorded.
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let entry = oci_entry("style", &server.registry(), &p.digest, &p.key_id)
        .replace(NOT_BEFORE, "2026-10-01T00:00:00Z");
    let err = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &lock_text(&[entry]),
    )
    .unwrap_err();
    assert!(
        matches!(err, SyncError::SignatureDiffersFromLock { .. }),
        "{err:?}"
    );
    assert_eq!(err.exit_code(), 2);
    env.assert_no_trees();
}
// ---- Revocation (threat model K5, K6; TM-26, TM-27) ----

#[test]
fn tm26_a_revoked_manifest_digest_fails_sync_before_any_request_for_it() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    env.revoke(&[], &[&p.digest]);
    let c = client();
    let err = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &oci_lock(&server.registry(), &p),
    )
    .unwrap_err();
    assert!(matches!(err, SyncError::Revoked { .. }), "{err:?}");
    assert_eq!(err.exit_code(), 2);
    assert_eq!(err.code(), "plugin-revoked");
    assert_eq!(server.requests().len(), 0);
    env.assert_no_trees();
}

#[test]
fn tm26_a_revoked_signing_key_fails_sync_and_extracts_nothing() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    env.revoke(&[&p.key_id], &[]);
    let c = client();
    let err = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &oci_lock(&server.registry(), &p),
    )
    .unwrap_err();
    assert!(matches!(err, SyncError::Revoked { .. }), "{err:?}");
    assert_eq!(err.exit_code(), 2);
    env.assert_no_trees();
}

#[test]
fn tm26_a_revocation_published_after_install_fails_the_next_sync() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let pol = policy(&server.registry(), "acme", &[&key]);
    let lock = oci_lock(&server.registry(), &p);
    run(&env, Network::Online(&c), &pol, &lock).unwrap();
    env.revoke(&[], &[&p.digest]);
    // Offline reads the cache, which still holds the old list (residual risk R3).
    run(&env, Network::Offline, &pol, &lock).unwrap();
    let err = run(&env, Network::Online(&c), &pol, &lock).unwrap_err();
    assert!(matches!(err, SyncError::Revoked { .. }), "{err:?}");
    // The online run cached the new list, so offline now refuses too.
    let err = run(&env, Network::Offline, &pol, &lock).unwrap_err();
    assert!(matches!(err, SyncError::Revoked { .. }), "{err:?}");
}

#[test]
fn a_list_that_names_other_artifacts_installs_normally() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let other = Digest::of(b"other").to_string();
    env.revoke(&["0000000000000000"], &[&other]);
    let c = client();
    let report = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &oci_lock(&server.registry(), &p),
    )
    .unwrap();
    assert_eq!(report.packs[0].change, Change::Installed);
    assert_eq!(report.notices, vec![]);
}
/// What the cached revocation list holds for the locked entry, in the load-time table below.
#[derive(Clone, Copy)]
enum Cached {
    /// A list that names the locked manifest digest.
    Digest,
    /// A list that names the key id the lock records for the signature.
    Key,
    /// A list that names another digest and another key.
    Neither,
    /// No list: one that names both is served, but none was ever fetched.
    Nothing,
    /// A list that no root key of the check signed.
    Unverified,
    /// A list in a file that cannot be read.
    Unreadable,
}

// A load reads only the cached list. It refuses an entry whose locked artifact or signing key
// the list names, for data and code plugins alike, loads every entry when no list was ever
// fetched (threat model R3), and stops on a damaged cache with its code alone, because the
// cache's detail names the state directory (policies section 1.7).
#[rstest]
#[case::data_named_by_digest("data", Cached::Digest)]
#[case::data_named_by_key("data", Cached::Key)]
#[case::data_named_by_neither("data", Cached::Neither)]
#[case::data_with_no_cached_list("data", Cached::Nothing)]
#[case::data_with_an_unverified_list("data", Cached::Unverified)]
#[case::data_with_an_unreadable_list("data", Cached::Unreadable)]
#[case::code_named_by_digest("code", Cached::Digest)]
#[case::code_named_by_key("code", Cached::Key)]
#[case::code_named_by_neither("code", Cached::Neither)]
#[case::code_with_no_cached_list("code", Cached::Nothing)]
#[case::code_with_an_unverified_list("code", Cached::Unverified)]
#[case::code_with_an_unreadable_list("code", Cached::Unreadable)]
fn a_load_refuses_an_entry_the_cached_list_names(#[case] kind: &str, #[case] cached: Cached) {
    use slopvac_messages::Catalog as _;

    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let state = env.data.path().join("state");
    let other = Digest::of(b"other").to_string();
    match cached {
        Cached::Digest => env.revoke(&[], &[&p.digest]),
        Cached::Key => env.revoke(&[&p.key_id], &[]),
        Cached::Nothing => env.revoke(&[&p.key_id], &[&p.digest]),
        Cached::Neither | Cached::Unverified | Cached::Unreadable => {
            env.revoke(&["0000000000000000"], &[&other]);
        }
    }
    let fetching = env.revocations(NOW);
    if !matches!(cached, Cached::Nothing) {
        fetching.refresh(&client()).unwrap();
    }
    let revocations = match cached {
        Cached::Unverified => Revocations::new(
            state.clone(),
            vec![Root::new().public()],
            env.list.source(),
            NOW,
        )
        .unwrap(),
        _ => fetching,
    };
    if matches!(cached, Cached::Unreadable) {
        // A directory at the cache path fails to read for every user, root included.
        let file = revocations.cache_file();
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
    }
    let fetched = env.list.server.requests().len();
    let entry = oci_entry("style", &server.registry(), &p.digest, &p.key_id)
        .replace("kind = \"data\"", &format!("kind = \"{kind}\""));
    let lock = lock_text(&[entry]);

    let result = refuse_revoked(&lock.packs()[0], &revocations);

    let revoked = |what: String| format!("plugin `style`: {what} is on the revocation list");
    let expected = match cached {
        Cached::Digest => Some(("plugin-revoked", revoked(format!("artifact {}", p.digest)))),
        Cached::Key => Some((
            "plugin-revoked",
            revoked(format!("publisher key {}", p.key_id)),
        )),
        Cached::Unverified | Cached::Unreadable => Some((
            "revocation-cache-invalid",
            "revocation-cache-invalid".to_owned(),
        )),
        Cached::Neither | Cached::Nothing => None,
    };
    match expected {
        Some((code, text)) => {
            let err = result.unwrap_err();
            let shown = err.to_string();
            assert_eq!(err.code(), code, "{shown}");
            // A damaged cache names no path: not the state directory, and no absolute one.
            assert!(!shown.contains(state.to_string_lossy().as_ref()), "{shown}");
            assert!(!shown.starts_with('/') && !shown.contains(" /"), "{shown}");
            assert_eq!(shown, text);
        }
        None => result.unwrap(),
    }
    // The check fetched neither the list nor the plugin.
    assert_eq!(env.list.server.requests().len(), fetched);
    assert_eq!(server.requests().len(), 0);
}

#[test]
fn tm27_a_forged_list_fails_online_sync_with_exit_2() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    env.list.serve(Some(Signed::by(
        &Root::new(),
        list_json("2026-11-10T00:00:00Z", "2026-12-10T00:00:00Z", &[], &[]),
    )));
    let c = client();
    let err = run(
        &env,
        Network::Online(&c),
        &policy(&server.registry(), "acme", &[&key]),
        &oci_lock(&server.registry(), &p),
    )
    .unwrap_err();
    assert!(
        matches!(err, SyncError::Revocation(RevocationError::BadSignature)),
        "{err:?}"
    );
    assert_eq!(err.exit_code(), 2);
    assert_eq!(err.code(), "revocation-list-invalid");
    env.assert_no_trees();
}

#[test]
fn tm27_a_stale_cache_offline_prints_a_notice_and_the_sync_runs() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let pol = policy(&server.registry(), "acme", &[&key]);
    let lock = oci_lock(&server.registry(), &p);
    run(&env, Network::Online(&c), &pol, &lock).unwrap();
    // NOW plus 31 days.
    let report = run_at(&env, Network::Offline, &pol, &lock, "2026-12-15T00:00:00Z").unwrap();
    assert_eq!(report.packs[0].change, Change::Unchanged);
    let codes: Vec<&str> = report.notices.iter().map(RevocationNotice::code).collect();
    assert_eq!(codes, vec!["revocation-list-stale"]);
}

#[test]
fn an_offline_sync_that_never_fetched_a_list_runs_with_a_notice() {
    let env = Env::new();
    let lock = lock_text(&[local_archive(&env, "style", FILES)]);
    let report = run(&env, Network::Offline, &KeyPolicy::default(), &lock).unwrap();
    let codes: Vec<&str> = report.notices.iter().map(RevocationNotice::code).collect();
    assert_eq!(codes, vec!["revocation-list-missing"]);
}

#[test]
fn k6_an_online_sync_fails_when_the_list_is_withheld() {
    let env = Env::new();
    env.list.serve(None);
    let lock = lock_text(&[local_archive(&env, "style", FILES)]);
    let c = client();
    let err = run(&env, Network::Online(&c), &KeyPolicy::default(), &lock).unwrap_err();
    assert!(
        matches!(err, SyncError::Revocation(RevocationError::Fetch(_))),
        "{err:?}"
    );
    assert_eq!(err.exit_code(), 2);
    env.assert_no_trees();
}

#[test]
fn k6_an_online_sync_fails_when_the_served_list_has_expired() {
    let env = Env::new();
    // The empty list the source serves expires 2026-12-01.
    let lock = lock_text(&[local_archive(&env, "style", FILES)]);
    let c = client();
    let err = run_at(
        &env,
        Network::Online(&c),
        &KeyPolicy::default(),
        &lock,
        "2026-12-01T00:00:01Z",
    )
    .unwrap_err();
    assert!(
        matches!(err, SyncError::Revocation(RevocationError::Expired { .. })),
        "{err:?}"
    );
    assert_eq!(err.exit_code(), 2);
    env.assert_no_trees();
}
/// Failures at the I/O boundary of a store whose path holds a soft hyphen, a
/// literal backslash and a legacy runner command. The message must show each of
/// them escaped once: a second escape would turn `\u{ad}` into `\\u{ad}`.
#[cfg(unix)]
mod io_boundary {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// The store root's last component, and how a message shows it.
    const ROOT_NAME: &str = "s\u{ad}\\n##[e]";
    const ROOT_SHOWN: &str = "s\\u{ad}\\\\n\\u{23}#[e]";

    struct Installed {
        env: Env,
        store: Store,
        lock: Lockfile,
        pol: KeyPolicy,
        tree: PathBuf,
        _server: Server,
    }

    fn installed() -> Installed {
        let key = Key::primary();
        let p = publish(&key, "acme", FILES);
        let server = registry(&[&p]);
        let env = Env::new();
        let store = Store::new(env.data.path().join(ROOT_NAME));
        let c = client();
        let pol = policy(&server.registry(), "acme", &[&key]);
        let lock = oci_lock(&server.registry(), &p);
        let revs = env.revocations(NOW);
        let report = Syncer::new(&store, Network::Online(&c), &pol, env.project.path(), &revs)
            .sync(&lock)
            .unwrap();
        let tree = report.packs[0].tree.clone();
        Installed {
            env,
            store,
            lock,
            pol,
            tree,
            _server: server,
        }
    }

    fn sync_offline(i: &Installed) -> SyncError {
        let revs = i.env.revocations(NOW);
        Syncer::new(
            &i.store,
            Network::Offline,
            &i.pol,
            i.env.project.path(),
            &revs,
        )
        .sync(&i.lock)
        .unwrap_err()
    }

    #[test]
    fn an_unreadable_file_with_a_hostile_name_is_escaped_once_by_inspect_and_sync() {
        let i = installed();
        fs::set_permissions(&i.tree, fs::Permissions::from_mode(0o755)).unwrap();
        // The soft hyphen and `##[` pass the name check; the open fails.
        let planted = i.tree.join("a\u{ad}b##[x]");
        fs::write(&planted, b"x").unwrap();
        fs::set_permissions(&planted, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::File::open(&planted).is_ok() {
            return; // running as root: mode 000 does not stop the read
        }
        let want =
            "data directory: reading `a\\u{ad}b\\u{23}#[x]`: Permission denied (os error 13)";
        let direct = i
            .store
            .inspect_as(
                &i.lock.packs()[0].digest,
                slopvac_plugins::extract::ExecSource::Listed,
            )
            .unwrap_err();
        assert_eq!(direct.to_string(), want);
        assert_eq!(sync_offline(&i).to_string(), want);
    }

    #[test]
    fn a_tree_that_cannot_be_removed_names_its_hostile_path_escaped_once() {
        let i = installed();
        // A regular file where the tree directory belongs: verification calls it
        // tampered, and removing it as a directory fails with ENOTDIR.
        let trees = i.tree.parent().unwrap().to_owned();
        // The tree is installed sealed (read-only); some systems refuse to move a
        // read-only directory, so unseal it and its parent first.
        for dir in [&i.tree, &trees] {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::rename(&i.tree, trees.join("moved")).unwrap();
        fs::write(&i.tree, b"x").unwrap();
        let msg = sync_offline(&i).to_string();
        let name = i.tree.file_name().unwrap().to_string_lossy().into_owned();
        let tail = format!("/{ROOT_SHOWN}/trees/{name}: Not a directory (os error 20)");
        assert!(msg.starts_with("data directory: removing "), "{msg}");
        assert!(msg.ends_with(&tail), "{msg}");
    }
}

/// Managed Python environments (bead 8l4.9.34), built with a scripted fake uv.
#[cfg(unix)]
mod python {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::common::fake_uv::{Fake, fake_uv};
    use slopvac_plugins::extract::{TreeHash, tree_hash_as};
    use slopvac_plugins::pyenv::{EnvStore, PyEnvError};
    use slopvac_plugins::sync::{PythonBuild, PythonState, status_with_python};

    const PLUGIN_MANIFEST: &str = "schema_version = 3\nid = \"py\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"code\"\n\n[plugin]\ncommand = \"plugin.py\"\nruntime = \"python\"\npython = \"3.12\"\nnetwork = false\nhooks = []\nfeatures = { required = [], optional = [] }\n";
    const EMPTY_LOCK: &str = "lock-version = \"1.0\"\ncreated-by = \"test\"\n";

    /// A project with one in-place plugin `py`, a fake uv and an environment store.
    struct Setup {
        env: Env,
        hash: TreeHash,
        lock: Lockfile,
        uv: PathBuf,
        envs: EnvStore,
    }

    impl Setup {
        fn new(fake: &Fake<'_>, files: &[(&str, &str)]) -> Self {
            let env = Env::new();
            let dir = env.project.path().join("packs/py");
            fs::create_dir_all(&dir).unwrap();
            for (name, text) in files {
                fs::write(dir.join(name), text).unwrap();
            }
            let hash = tree_hash_as(&dir, slopvac_plugins::extract::ExecSource::Modes).unwrap();
            let lock = lock_text(&[format!(
                "\n[[plugins]]\nid = \"py\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
                 source = \"packs/py\"\ndigest = \"{hash}\"\n"
            )]);
            let uv = fake_uv(&env.data.path().join("uv-bin"), fake);
            let envs = EnvStore::open(env.data.path().join("envs"), env.project.path());
            Self {
                env,
                hash,
                lock,
                uv,
                envs,
            }
        }

        fn python(files: &[(&str, &str)]) -> Self {
            Self::new(&Fake::real(), files)
        }

        fn build(&self) -> PythonBuild<'_> {
            PythonBuild {
                envs: &self.envs,
                uv: &self.uv,
                python_install_dir: Path::new("/nonexistent/uv-python"),
                manifests: &crate::common::FixtureManifests,
            }
        }

        fn sync(
            &self,
            network: Network<'_>,
            with_python: bool,
        ) -> Result<slopvac_plugins::sync::SyncReport, SyncError> {
            let (store, revs) = (self.env.store(), self.env.revocations(NOW));
            let pol = KeyPolicy::default();
            let syncer = Syncer::new(&store, network, &pol, self.env.project.path(), &revs);
            let syncer = if with_python {
                syncer.with_python(self.build())
            } else {
                syncer
            };
            syncer.sync(&self.lock)
        }

        fn uv_log(&self) -> String {
            fs::read_to_string(self.env.data.path().join("uv-bin/uv.log")).unwrap_or_default()
        }
    }

    const PLUGIN_FILES: [(&str, &str); 3] = [
        ("slopvac-plugin.toml", PLUGIN_MANIFEST),
        ("plugin.py", "print('plugin')\n"),
        ("pylock.toml", EMPTY_LOCK),
    ];

    /// An artifact whose signed type names another kind than the lock fails at verification:
    /// nothing is extracted and no environment is built, even for a Python code plugin.
    #[rstest]
    #[case::locked_data_signed_code("data", signed_fixture::CODE_TYPE)]
    #[case::locked_code_signed_data("code", signed_fixture::DATA_TYPE)]
    fn an_artifact_whose_type_names_another_kind_than_the_lock_builds_no_environment(
        #[case] kind: &str,
        #[case] artifact_type: &str,
    ) {
        let key = Key::primary();
        let files: Vec<(&str, &[u8])> = PLUGIN_FILES
            .iter()
            .map(|(name, text)| (*name, text.as_bytes()))
            .collect();
        let p = signed_fixture::publish_as(
            artifact_type,
            &key,
            "acme",
            "style",
            "1.2.0",
            NOT_BEFORE,
            &files,
        );
        let server = registry(&[&p]);
        let env = Env::new();
        let uv = fake_uv(&env.data.path().join("uv-bin"), &Fake::real());
        let envs_dir = env.data.path().join("envs");
        let envs = EnvStore::open(&envs_dir, env.project.path());
        let (store, revs) = (env.store(), env.revocations(NOW));
        let pol = policy(&server.registry(), "acme", &[&key]);
        let lock = lock_text(&[oci_entry_of_kind(kind, &server.registry(), &p)]);
        let c = client();
        let build = PythonBuild {
            envs: &envs,
            uv: &uv,
            python_install_dir: Path::new("/nonexistent/uv-python"),
            manifests: &crate::common::FixtureManifests,
        };

        let syncer = Syncer::new(&store, Network::Online(&c), &pol, env.project.path(), &revs);
        let err = syncer.with_python(build).sync(&lock).unwrap_err();

        assert!(
            matches!(
                &err,
                SyncError::Sign {
                    source: SignError::Mismatch(_),
                    ..
                }
            ),
            "{err:?}"
        );
        assert_eq!(err.code(), "signature-invalid");
        assert_eq!(err.exit_code(), 2);
        assert_eq!(
            err.to_string(),
            "plugin `style`: signature check failed: the signed statement does not match the \
             manifest: the artifact type differs"
        );
        env.assert_no_trees();
        assert!(!envs_dir.exists(), "an environment directory was made");
        assert_eq!(
            fs::read_to_string(env.data.path().join("uv-bin/uv.log")).unwrap_or_default(),
            "",
            "uv ran"
        );
    }

    /// A tree whose manifest declares another kind than the lock is refused after extraction
    /// with `plugin-manifest-mismatch`, and no environment is built.
    #[rstest]
    #[case::locked_data_declares_code("data", PLUGIN_MANIFEST.to_owned())]
    #[case::locked_code_declares_data(
        "code",
        PLUGIN_MANIFEST.replace("kind = \"code\"", "kind = \"data\"")
    )]
    fn a_manifest_of_another_kind_than_the_lock_is_refused_before_any_environment(
        #[case] locked: &str,
        #[case] manifest: String,
    ) {
        let mut t = Setup::python(&[
            ("slopvac-plugin.toml", manifest.as_str()),
            ("plugin.py", "print('plugin')\n"),
            ("pylock.toml", EMPTY_LOCK),
        ]);
        t.lock = Lockfile::parse(
            &t.lock
                .to_toml()
                .replace("kind = \"code\"", &format!("kind = \"{locked}\"")),
        )
        .unwrap();

        let err = t.sync(Network::Offline, true).unwrap_err();

        assert!(
            matches!(&err, SyncError::ManifestMismatch { .. }),
            "{err:?}"
        );
        assert_eq!(err.code(), "plugin-manifest-mismatch");
        assert_eq!(err.exit_code(), 2);
        assert_eq!(
            err.to_string(),
            "plugin `py`: the manifest has another kind than the lock"
        );
        assert!(
            !t.env.data.path().join("envs").exists(),
            "an environment directory was made"
        );
        assert_eq!(t.uv_log(), "", "uv ran");
    }

    #[test]
    fn sync_and_status_find_a_manifest_under_the_name_the_contract_gives() {
        // The literal file name from docs/contract/plugins.md, not the reader's constant.
        let t = Setup::python(&[
            ("slopvac-plugin.toml", PLUGIN_MANIFEST),
            ("plugin.py", "print('plugin')\n"),
            ("pylock.toml", EMPTY_LOCK),
        ]);
        let report = t.sync(Network::Offline, true).unwrap();
        let key = EnvStore::key(&t.hash, "3.12");
        assert_eq!(report.packs[0].python_env, Some(key.clone()));
        assert_eq!(python_states(&t), [PythonState::Verified(key)]);
    }

    #[test]
    fn sync_builds_the_manifest_selected_environment_without_the_network() {
        // The fake exits 99 on any uv call that could download.
        let t = Setup::new(
            &Fake {
                offline_only: true,
                ..Fake::real()
            },
            &PLUGIN_FILES,
        );
        let report = t.sync(Network::Offline, true).unwrap();
        assert_eq!(
            report.packs[0].python_env,
            Some(EnvStore::key(&t.hash, "3.12"))
        );
        assert!(t.envs.load(&t.hash, "3.12").unwrap().is_some());
        assert!(t.uv_log().contains("ARGS venv"), "uv built the environment");
    }

    #[test]
    fn sync_passes_uv_the_pep_440_form_of_a_semver_requirement() {
        let caret = PLUGIN_MANIFEST.replace("python = \"3.12\"", "python = \"^3.12\"");
        let t = Setup::python(&[
            ("slopvac-plugin.toml", caret.as_str()),
            ("plugin.py", "print('plugin')\n"),
            ("pylock.toml", EMPTY_LOCK),
        ]);
        let report = t.sync(Network::Offline, true).unwrap();
        let log = t.uv_log();
        assert!(
            log.contains("--python >=3.12,<4\n") || log.contains("--python >=3.12,<4 "),
            "{log}"
        );
        assert!(!log.contains("^3.12"), "{log}");
        let key = EnvStore::key(&t.hash, ">=3.12,<4");
        assert_eq!(report.packs[0].python_env, Some(key.clone()));
        // Status finds the same environment, and a second sync reuses it.
        assert_eq!(python_states(&t), [PythonState::Verified(key)]);
        t.sync(Network::Offline, true).unwrap();
        assert_eq!(t.uv_log(), log, "uv ran again");
    }

    #[test]
    fn a_repeated_sync_keeps_a_sound_environment() {
        let t = Setup::python(&PLUGIN_FILES);
        t.sync(Network::Offline, true).unwrap();
        let after_first = t.uv_log();
        assert_ne!(after_first, "");
        t.sync(Network::Offline, true).unwrap();
        assert_eq!(t.uv_log(), after_first, "uv ran again");
    }

    /// Reads the manifest as the fixture reader does, then swaps the archive that sync accepted
    /// for a directory symlink, as another process could once sync accepted and installed it.
    #[cfg(unix)]
    #[derive(Debug)]
    struct SwapAfterAccept {
        path: PathBuf,
    }

    #[cfg(unix)]
    impl slopvac_plugins::pyenv::ManifestReader for SwapAfterAccept {
        fn python_runtime(
            &self,
            manifest: &[u8],
        ) -> slopvac_plugins::pyenv::RuntimeResult<Option<slopvac_plugins::pyenv::PythonRuntime>>
        {
            let dir = self.path.with_file_name("elsewhere");
            fs::create_dir_all(&dir).unwrap();
            fs::remove_file(&self.path).unwrap();
            std::os::unix::fs::symlink(&dir, &self.path).unwrap();
            crate::common::FixtureManifests.python_runtime(manifest)
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_path_archive_swapped_for_a_directory_link_after_sync_accepted_it_still_builds() {
        let env = Env::new();
        let files: Vec<(&str, &[u8])> = PLUGIN_FILES
            .iter()
            .map(|(name, text)| (*name, text.as_bytes()))
            .collect();
        let archive = targz(&files);
        fs::create_dir_all(env.project.path().join("dist")).unwrap();
        let path = env.project.path().join("dist/py.tar.gz");
        fs::write(&path, &archive).unwrap();
        let lock = lock_text(&[format!(
            "\n[[plugins]]\nid = \"py\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"dist/py.tar.gz\"\ndigest = \"{}\"\n",
            Digest::of(&archive)
        )]);
        let uv = fake_uv(&env.data.path().join("uv-bin"), &Fake::real());
        let envs = EnvStore::open(env.data.path().join("envs"), env.project.path());
        let swap = SwapAfterAccept { path };
        let (store, revs) = (env.store(), env.revocations(NOW));
        let pol = KeyPolicy::default();

        let report = Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs)
            .with_python(PythonBuild {
                envs: &envs,
                uv: &uv,
                python_install_dir: Path::new("/nonexistent/uv-python"),
                manifests: &swap,
            })
            .sync(&lock)
            .unwrap();

        assert!(report.packs[0].python_env.is_some());
    }

    #[test]
    fn sync_builds_no_environment_for_a_pack_that_is_not_a_python_plugin() {
        let data_manifest = "schema_version = 3\nid = \"py\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n";
        let mut t = Setup::python(&[("slopvac-plugin.toml", data_manifest)]);
        // The lock records the kind that the manifest declares.
        t.lock = Lockfile::parse(
            &t.lock
                .to_toml()
                .replace("kind = \"code\"", "kind = \"data\""),
        )
        .unwrap();
        let report = t.sync(Network::Offline, true).unwrap();
        assert_eq!(report.packs[0].python_env, None);
        assert_eq!(t.uv_log(), "");
    }

    #[test]
    fn sync_without_a_python_build_configured_builds_nothing() {
        let t = Setup::python(&PLUGIN_FILES);
        let report = t.sync(Network::Offline, false).unwrap();
        assert_eq!(report.packs[0].python_env, None);
        assert_eq!(t.uv_log(), "");
    }

    #[test]
    fn a_failed_environment_build_fails_the_sync() {
        let sdist = format!(
            "lock-version = \"1.0\"\n\n[[packages]]\nname = \"demo\"\nversion = \"1.0\"\nsdist = {{ path = \"demo-1.0.tar.gz\", hashes = {{ sha256 = \"{}\" }} }}\n",
            "ab".repeat(32)
        );
        let t = Setup::python(&[
            ("slopvac-plugin.toml", PLUGIN_MANIFEST),
            ("plugin.py", "x\n"),
            ("pylock.toml", &sdist),
        ]);
        let err = t.sync(Network::Offline, true).unwrap_err();
        assert!(
            matches!(
                &err,
                SyncError::PythonEnv {
                    source: PyEnvError::SourceOnly { .. },
                    ..
                }
            ),
            "{err:?}"
        );
        assert_eq!(err.exit_code(), 2);
        assert_eq!(t.uv_log(), "", "uv never ran");
    }

    #[test]
    fn offline_sync_without_an_installed_interpreter_fails_instead_of_downloading() {
        let t = Setup::new(
            &Fake {
                find_exit: 1,
                ..Fake::real()
            },
            &PLUGIN_FILES,
        );
        let err = t.sync(Network::Offline, true).unwrap_err();
        assert!(
            matches!(&err, SyncError::PythonEnv { source: PyEnvError::OfflinePythonMissing(r), .. } if r == "3.12"),
            "{err:?}"
        );
    }

    /// A store that rewrites the manifest of the in-place plugin right after the pass that
    /// accepted the tree, with a manifest that asks for another Python.
    fn rewriting_store(t: &Setup) -> slopvac_plugins::sync::Store {
        let dir = t.env.project.path().join("packs/py");
        let swapped = PLUGIN_MANIFEST.replace("python = \"3.12\"", "python = \"3.11\"");
        t.env
            .store()
            .with_read_observer(std::sync::Arc::new(move |path: &Path| {
                if path == dir {
                    fs::write(path.join("slopvac-plugin.toml"), &swapped).unwrap();
                }
            }))
    }

    #[test]
    fn sync_selects_the_runtime_from_the_manifest_bytes_that_were_accepted() {
        let t = Setup::python(&PLUGIN_FILES);
        let store = rewriting_store(&t);
        let revs = t.env.revocations(NOW);
        let pol = KeyPolicy::default();

        let result = Syncer::new(&store, Network::Offline, &pol, t.env.project.path(), &revs)
            .with_python(t.build())
            .sync(&t.lock);

        // The accepted manifest asks for 3.12 and the tree hashed to `t.hash`. The tree on disk
        // no longer matches that hash, so the environment is refused as tampered. A sync that
        // read the manifest again would build the environment of the swapped bytes instead.
        let err = result.unwrap_err();
        assert!(
            matches!(
                &err,
                SyncError::PythonEnv {
                    source: PyEnvError::Tree(
                        slopvac_plugins::extract::ExtractError::Tampered { .. }
                    ),
                    ..
                }
            ),
            "{err:?}"
        );
        assert!(t.envs.load(&t.hash, "3.12").unwrap().is_none());
    }

    #[test]
    fn an_extracted_archive_is_built_from_the_manifest_that_was_accepted() {
        let env = Env::new();
        let files: Vec<(&str, &[u8])> = PLUGIN_FILES
            .iter()
            .map(|(name, text)| (*name, text.as_bytes()))
            .collect();
        let archive = targz(&files);
        fs::create_dir_all(env.project.path().join("dist")).unwrap();
        fs::write(env.project.path().join("dist/py.tar.gz"), &archive).unwrap();
        let lock = lock_text(&[format!(
            "\n[[plugins]]\nid = \"py\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"dist/py.tar.gz\"\ndigest = \"{}\"\n",
            Digest::of(&archive)
        )]);
        let uv = fake_uv(&env.data.path().join("uv-bin"), &Fake::real());
        let envs = EnvStore::open(env.data.path().join("envs"), env.project.path());
        let swapped = PLUGIN_MANIFEST.replace("python = \"3.12\"", "python = \"3.11\"");
        // Right after the archive is extracted, the manifest in the stored tree changes.
        let store = env
            .store()
            .with_read_observer(std::sync::Arc::new(move |path: &Path| {
                let is_tree = path
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("tree-"));
                let manifest = path.join("slopvac-plugin.toml");
                if is_tree && manifest.exists() {
                    fs::set_permissions(&manifest, fs::Permissions::from_mode(0o644)).unwrap();
                    fs::write(&manifest, &swapped).unwrap();
                }
            }));
        let revs = env.revocations(NOW);
        let pol = KeyPolicy::default();

        let err = Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs)
            .with_python(PythonBuild {
                envs: &envs,
                uv: &uv,
                python_install_dir: Path::new("/nonexistent/uv-python"),
                manifests: &crate::common::FixtureManifests,
            })
            .sync(&lock)
            .unwrap_err();

        // The accepted manifest asks for 3.12 and the accepted hash is that of the archive; the
        // changed tree does not verify against it. A sync that read the manifest again would
        // build the environment of the changed bytes.
        assert!(
            matches!(
                &err,
                SyncError::PythonEnv {
                    source: PyEnvError::Tree(
                        slopvac_plugins::extract::ExtractError::Tampered { .. }
                    ),
                    ..
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn status_keeps_the_typed_cause_of_a_pass_that_could_not_finish() {
        // A manifest over 1 MiB: the tree hashes, but its manifest cannot be kept.
        let big = format!("{PLUGIN_MANIFEST}# {}\n", "x".repeat(1 << 20));
        let t = Setup::python(&[
            ("slopvac-plugin.toml", big.as_str()),
            ("plugin.py", "print('plugin')\n"),
            ("pylock.toml", EMPTY_LOCK),
        ]);

        let err = status_with_python(
            &t.env.store(),
            &t.envs,
            &crate::common::FixtureManifests,
            t.env.project.path(),
            &t.lock,
        )
        .unwrap_err();

        assert!(
            matches!(
                &err,
                SyncError::Extract {
                    source: slopvac_plugins::extract::ExtractError::CaptureLimit { .. },
                    ..
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn status_checks_the_environment_of_the_manifest_bytes_that_were_accepted() {
        let t = Setup::python(&PLUGIN_FILES);
        t.sync(Network::Offline, true).unwrap();
        let store = rewriting_store(&t);

        let states: Vec<PythonState> = status_with_python(
            &store,
            &t.envs,
            &crate::common::FixtureManifests,
            t.env.project.path(),
            &t.lock,
        )
        .unwrap()
        .into_iter()
        .map(|p| p.python)
        .collect();

        assert_eq!(
            states,
            [PythonState::Verified(EnvStore::key(&t.hash, "3.12"))]
        );
    }

    fn python_states(t: &Setup) -> Vec<PythonState> {
        status_with_python(
            &t.env.store(),
            &t.envs,
            &crate::common::FixtureManifests,
            t.env.project.path(),
            &t.lock,
        )
        .unwrap()
        .into_iter()
        .map(|p| p.python)
        .collect()
    }

    #[test]
    fn status_verifies_a_built_environment_with_the_full_check() {
        let t = Setup::python(&PLUGIN_FILES);
        t.sync(Network::Offline, true).unwrap();
        assert_eq!(
            python_states(&t),
            [PythonState::Verified(EnvStore::key(&t.hash, "3.12"))]
        );
        let plain = status(&t.env.store(), t.env.project.path(), &t.lock).unwrap();
        assert_eq!(plain[0].python, PythonState::NotChecked);
    }

    #[test]
    fn status_reports_a_missing_environment() {
        let t = Setup::python(&PLUGIN_FILES);
        t.sync(Network::Offline, false).unwrap();
        assert_eq!(python_states(&t), [PythonState::Missing]);
    }

    #[test]
    fn status_reports_an_edit_that_only_the_full_check_sees() {
        let t = Setup::python(&PLUGIN_FILES);
        t.sync(Network::Offline, true).unwrap();
        let env = t.envs.load(&t.hash, "3.12").unwrap().unwrap();
        let file = env.root().join("pyvenv.cfg");
        let (before, text) = (
            fs::metadata(&file).unwrap(),
            fs::read_to_string(&file).unwrap(),
        );
        // Same size, same modification time: a different first letter.
        let edited = format!("H{}", &text[1..]);
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&file, edited).unwrap();
        let f = fs::File::options().write(true).open(&file).unwrap();
        f.set_modified(before.modified().unwrap()).unwrap();
        drop(f);
        fs::set_permissions(&file, before.permissions()).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().len(), before.len());

        env.check_quick().unwrap();
        let states = python_states(&t);
        assert!(
            matches!(&states[..], [PythonState::Failed(why)] if why.contains("pyvenv.cfg")),
            "{states:?}"
        );
    }

    #[test]
    fn status_does_not_look_for_an_environment_of_a_pack_that_is_not_a_python_plugin() {
        let t = Setup::python(&[(
            "slopvac-plugin.toml",
            PLUGIN_MANIFEST
                .replace("runtime = \"python\"\npython = \"3.12\"\n", "")
                .as_str(),
        )]);
        t.sync(Network::Offline, true).unwrap();
        assert_eq!(python_states(&t), [PythonState::NotChecked]);
    }
}

fn locked_style(lock: &Lockfile) -> &slopvac_plugins::lock::LockedPack {
    lock.get(&"style".parse::<PackId>().unwrap()).unwrap()
}

#[test]
fn an_online_syncer_with_a_cache_miss_checks_the_cache_only_and_makes_no_request() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    // The client counts each request it is asked to send, before it refuses the URL, and the
    // revocation source counts each use, before it touches the cache or the network.
    let attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let touched = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c = Client::counting_for_tests(Box::new(Anonymous), std::sync::Arc::clone(&attempts));
    let pol = policy(&server.registry(), "acme", &[&key]);
    let lock = oci_lock(&server.registry(), &p);
    let store = env.store();
    let revs = env
        .revocations(NOW)
        .with_access_counter_for_tests(std::sync::Arc::clone(&touched));

    let err = Syncer::new(&store, Network::Online(&c), &pol, env.project.path(), &revs)
        .verify_cached_signature(locked_style(&lock))
        .unwrap_err();

    // The counters come first: a fetch the client refuses would otherwise show up only as a
    // different error code.
    assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(touched.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(err.code(), "offline-plugin-missing");
    assert!(server.requests().is_empty(), "{:?}", server.requests());
    assert!(
        env.list.server.requests().is_empty(),
        "the revocation source was asked"
    );
    assert!(
        !env.data.path().join("slopvac/blobs").exists(),
        "the check wrote into the cache"
    );
}

#[test]
fn a_cached_manifest_swapped_after_its_digest_check_does_not_change_what_is_verified() {
    let key = Key::primary();
    let p = publish(&key, "acme", FILES);
    let server = registry(&[&p]);
    let env = Env::new();
    let c = client();
    let pol = policy(&server.registry(), "acme", &[&key]);
    let lock = oci_lock(&server.registry(), &p);
    run(&env, Network::Online(&c), &pol, &lock).unwrap();
    let manifest = env
        .data
        .path()
        .join("slopvac/blobs")
        .join(p.digest.split_once(':').unwrap().1);
    // Right after the store has checked the manifest against its digest, replace the file.
    let target = manifest.clone();
    let store = env
        .store()
        .with_read_observer(std::sync::Arc::new(move |path: &Path| {
            if path == target {
                fs::write(path, b"{}").unwrap();
            }
        }));
    let revs = env.revocations(NOW);

    let verified = Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs)
        .verify_cached_signature(locked_style(&lock));

    assert!(verified.is_ok(), "{verified:?}");
    // The observer ran: the file holds the replacement, so the test would fail if it never did.
    assert_eq!(fs::read(&manifest).unwrap(), b"{}");
}
/// Reads of the cache by a loader (`Store::verified_tree`) and by sync.
#[cfg(unix)]
mod cache_reads {
    use std::fs::OpenOptions;
    use std::os::unix::fs::PermissionsExt;

    use slopvac_plugins::extract::Limits;
    use slopvac_plugins::oci::MAX_MANIFEST_BYTES;
    use slopvac_plugins::sync::{CacheCause, MEDIA_PACK_LAYER, VerifiedTree};

    use super::*;

    /// A store that an online sync filled: the manifest and the layer sit in `blobs/`.
    struct Cached {
        env: Env,
        lock: Lockfile,
        published: Published,
        policy: KeyPolicy,
        _server: Server,
        manifest: PathBuf,
        layer: PathBuf,
        statement: PathBuf,
        signature: PathBuf,
        layer_bytes: Vec<u8>,
    }

    fn cached() -> Cached {
        let key = Key::primary();
        let published = publish(&key, "acme", FILES);
        let server = registry(&[&published]);
        let env = Env::new();
        let policy = policy(&server.registry(), "acme", &[&key]);
        let lock = oci_lock(&server.registry(), &published);
        run(&env, Network::Online(&client()), &policy, &lock).unwrap();
        let blobs = env.data.path().join("slopvac/blobs");
        let parsed: Manifest = serde_json::from_slice(&published.manifest).unwrap();
        let layer = parsed
            .layers
            .iter()
            .find(|l| l.media_type == MEDIA_PACK_LAYER)
            .unwrap();
        let by_type = |media: &str| {
            parsed
                .layers
                .iter()
                .find(|l| l.media_type == media)
                .unwrap()
                .digest
                .clone()
        };
        Cached {
            manifest: blobs.join(published.digest.trim_start_matches("sha256:")),
            layer: blobs.join(layer.digest.hex()),
            statement: blobs.join(by_type(MEDIA_STATEMENT).hex()),
            signature: blobs.join(by_type(MEDIA_MINISIG).hex()),
            layer_bytes: published.blobs[&layer.digest.to_string()].clone(),
            env,
            lock,
            published,
            policy,
            _server: server,
        }
    }

    impl Cached {
        fn blob(&self, manifest: bool) -> &Path {
            if manifest {
                &self.manifest
            } else {
                &self.layer
            }
        }

        fn online(&self) -> Result<slopvac_plugins::sync::SyncReport, SyncError> {
            run(
                &self.env,
                Network::Online(&client()),
                &self.policy,
                &self.lock,
            )
        }

        /// What `plugins trust` calls: the cached signature check, which reads the cache only.
        fn cached_signature(&self) -> Result<Option<String>, SyncError> {
            let store = self.env.store();
            let revs = self.env.revocations(NOW);
            Syncer::new(
                &store,
                Network::Offline,
                &self.policy,
                self.env.project.path(),
                &revs,
            )
            .verify_cached_signature(&self.lock.packs()[0])
        }

        fn verified(&self, limits: Limits) -> Result<Option<VerifiedTree>, SyncError> {
            self.env
                .store()
                .verified_tree(&self.lock.packs()[0], limits)
        }
    }

    /// Replace the bytes of a cached blob, whatever its mode.
    fn swap(path: &Path, bytes: &[u8]) {
        fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn an_oversize_cached_archive_is_too_large_and_is_left_in_place() {
        let c = cached();
        let limits = Limits {
            compressed_bytes: 1 << 20,
            ..Limits::default()
        };
        // Sparse, so it costs no disk: four times the limit, and not a gzip stream.
        fs::set_permissions(&c.layer, fs::Permissions::from_mode(0o644)).unwrap();
        let file = OpenOptions::new().write(true).open(&c.layer).unwrap();
        file.set_len(4 << 20).unwrap();

        let err = c.verified(limits).unwrap_err();

        assert!(
            matches!(
                &err,
                SyncError::CacheUnreadable {
                    cause: CacheCause::TooLarge { cap },
                    ..
                } if *cap == 1 << 20
            ),
            "{err:?}"
        );
        assert!(c.layer.exists(), "a read-only lookup deleted the blob");
    }

    /// `blobs` is replaced with a link to a copy of itself. The store refuses the link, rather than
    /// following it to blobs it never checked the place of (slopvac-8l4.9.111, item 3).
    #[test]
    fn a_blobs_directory_replaced_by_a_link_is_refused_not_followed() {
        let c = cached();
        let blobs = c.env.data.path().join("slopvac/blobs");
        let elsewhere = c.env.data.path().join("elsewhere");
        fs::rename(&blobs, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &blobs).unwrap();

        let err = c.verified(Limits::default()).unwrap_err();

        assert!(
            matches!(
                &err,
                SyncError::CacheUnreadable {
                    cause: CacheCause::NotRegular,
                    ..
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn an_oversize_cached_manifest_is_too_large_and_is_left_in_place() {
        let c = cached();
        fs::set_permissions(&c.manifest, fs::Permissions::from_mode(0o644)).unwrap();
        let file = OpenOptions::new().write(true).open(&c.manifest).unwrap();
        file.set_len(MAX_MANIFEST_BYTES as u64 + 1).unwrap();

        let err = c.verified(Limits::default()).unwrap_err();

        assert!(
            matches!(
                &err,
                SyncError::CacheUnreadable {
                    cause: CacheCause::TooLarge { cap },
                    ..
                } if *cap == MAX_MANIFEST_BYTES as u64
            ),
            "{err:?}"
        );
        assert!(c.manifest.exists(), "a read-only lookup deleted the blob");
    }

    #[rstest]
    #[case::manifest(true)]
    #[case::layer(false)]
    fn a_swapped_cached_blob_is_a_mismatch_that_a_read_only_lookup_leaves_in_place(
        #[case] manifest: bool,
    ) {
        let c = cached();
        swap(c.blob(manifest), b"{}");

        let err = c.verified(Limits::default()).unwrap_err();

        assert!(matches!(err, SyncError::DigestMismatch { .. }), "{err:?}");
        assert_eq!(fs::read(c.blob(manifest)).unwrap(), b"{}");
    }

    #[test]
    fn offline_sync_removes_a_swapped_cached_manifest_and_reports_it_missing() {
        let c = cached();
        swap(&c.manifest, b"{}");

        let err = run(&c.env, Network::Offline, &c.policy, &c.lock).unwrap_err();

        assert_eq!(err.code(), "offline-plugin-missing", "{err:?}");
        assert!(!c.manifest.exists(), "sync leaves the swapped blob");
    }

    #[test]
    fn online_sync_replaces_a_swapped_cached_manifest_with_the_fetched_one() {
        let c = cached();
        swap(&c.manifest, b"{}");

        run(&c.env, Network::Online(&client()), &c.policy, &c.lock).unwrap();

        assert_eq!(fs::read(&c.manifest).unwrap(), c.published.manifest);
    }

    #[test]
    fn status_leaves_a_tampered_tree_in_place() {
        let c = cached();
        let tree = c.env.trees().pop().unwrap();
        tamper_edit(&tree);

        let states = status(&c.env.store(), c.env.project.path(), &c.lock).unwrap();

        assert!(
            matches!(states[0].state, PackState::Tampered(_)),
            "{states:?}"
        );
        assert_eq!(fs::read(tree.join("rules/a.yml")).unwrap(), b"rule: evil\n");
    }

    #[rstest]
    #[case::manifest(true)]
    #[case::layer(false)]
    fn a_blob_the_cache_does_not_hold_is_absent(#[case] manifest: bool) {
        let c = cached();
        fs::remove_file(c.blob(manifest)).unwrap();

        let found = c.verified(Limits::default()).unwrap();

        assert!(found.is_none(), "{found:?}");
    }

    /// The cause without the OS code, which differs by platform.
    fn same_cause(a: &CacheCause, b: &CacheCause) -> bool {
        match (a, b) {
            (CacheCause::Io { kind: x, .. }, CacheCause::Io { kind: y, .. }) => x == y,
            _ => a == b,
        }
    }

    fn make_directory(path: &Path) -> bool {
        fs::remove_file(path).unwrap();
        fs::create_dir(path).unwrap();
        true
    }

    fn make_link(path: &Path) -> bool {
        let real = path.with_extension("real");
        fs::rename(path, &real).unwrap();
        std::os::unix::fs::symlink(&real, path).unwrap();
        true
    }

    /// A blob that mode 000 hides. False when the process ignores modes (root).
    /// Removes all access to a directory and gives it back when dropped, also when the test
    /// panics, so the scratch directory can be deleted.
    struct NoAccess {
        dir: PathBuf,
        restored: bool,
    }

    impl NoAccess {
        fn new(dir: &Path) -> Self {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o000)).unwrap();
            Self {
                dir: dir.to_owned(),
                restored: false,
            }
        }

        /// Give the access back and report a failure to do so. A test calls it on its way out.
        fn restore(mut self) -> std::io::Result<()> {
            self.restored = true;
            fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o755))
        }
    }

    /// The restore for a test that panics. It cannot report, so it tries once and goes on.
    impl Drop for NoAccess {
        fn drop(&mut self) {
            if !self.restored {
                let _best_effort =
                    fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o755));
            }
        }
    }

    fn make_unreadable(path: &Path) -> bool {
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
        fs::File::open(path).is_err()
    }

    #[rstest]
    #[case::manifest_directory(true, make_directory, CacheCause::NotRegular)]
    #[case::layer_directory(false, make_directory, CacheCause::NotRegular)]
    #[case::manifest_link(true, make_link, CacheCause::NotRegular)]
    #[case::layer_link(false, make_link, CacheCause::NotRegular)]
    #[case::manifest_unreadable(
        true,
        make_unreadable,
        CacheCause::Io { kind: std::io::ErrorKind::PermissionDenied, os_code: None }
    )]
    #[case::layer_unreadable(
        false,
        make_unreadable,
        CacheCause::Io { kind: std::io::ErrorKind::PermissionDenied, os_code: None }
    )]
    fn a_blob_that_exists_but_cannot_be_read_is_an_error_and_not_absence(
        #[case] manifest: bool,
        #[case] corrupt: fn(&Path) -> bool,
        #[case] expected: CacheCause,
    ) {
        let c = cached();
        if !corrupt(c.blob(manifest)) {
            return;
        }

        let err = c.verified(Limits::default()).unwrap_err();

        assert!(
            matches!(&err, SyncError::CacheUnreadable { cause, .. } if same_cause(cause, &expected)),
            "{err:?}"
        );
        assert_eq!(err.code(), "plugin-store-unreadable");
    }

    /// Sync on `c`, which holds a cached file that sync must remove and fetch again.
    fn repaired(c: &Cached) -> slopvac_plugins::sync::SyncReport {
        let result = c.online();
        assert!(
            result.is_ok(),
            "sync must remove the wrong cached file, fetch it again and succeed: {result:?}"
        );
        result.unwrap()
    }

    /// Make `path` a sparse file of `len` bytes, whatever its mode.
    fn grow(path: &Path, len: u64) {
        fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
        OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_len(len)
            .unwrap();
    }

    #[test]
    fn an_oversize_cached_manifest_is_repaired_by_sync_and_the_repair_is_reported() {
        let c = cached();
        grow(&c.manifest, MAX_MANIFEST_BYTES as u64 + 1);

        let report = repaired(&c);

        assert!(report.packs[0].repaired, "{report:?}");
        assert_eq!(report.packs[0].change, Change::Unchanged);
        assert_eq!(fs::read(&c.manifest).unwrap(), c.published.manifest);
    }

    #[rstest]
    #[case::statement(true)]
    #[case::signature(false)]
    fn an_oversize_cached_signature_blob_is_repaired_by_sync_and_the_repair_is_reported(
        #[case] statement: bool,
    ) {
        let c = cached();
        let blob = if statement {
            &c.statement
        } else {
            &c.signature
        };
        let original = fs::read(blob).unwrap();
        grow(blob, 16 << 20);

        let report = repaired(&c);

        assert!(report.packs[0].repaired, "{report:?}");
        assert_eq!(fs::read(blob).unwrap(), original);
    }

    #[rstest]
    #[case::manifest(0)]
    #[case::statement(1)]
    #[case::signature(2)]
    fn trust_leaves_a_swapped_cached_file_in_place_and_reports_the_tamper_code(
        #[case] which: usize,
    ) {
        let c = cached();
        let blob = [&c.manifest, &c.statement, &c.signature][which];
        swap(blob, b"swapped");

        let err = c.cached_signature().unwrap_err();

        assert_eq!(err.code(), "digest-mismatch", "{err:?}");
        assert_eq!(
            fs::read(blob).unwrap(),
            b"swapped",
            "trust rewrote the file"
        );
    }

    #[rstest]
    #[case::manifest(0)]
    #[case::statement(1)]
    #[case::signature(2)]
    fn trust_leaves_an_oversize_cached_file_in_place(#[case] which: usize) {
        let c = cached();
        let blob = [&c.manifest, &c.statement, &c.signature][which];
        grow(blob, 16 << 20);

        let err = c.cached_signature().unwrap_err();

        assert!(matches!(err, SyncError::CacheUnreadable { .. }), "{err:?}");
        assert_eq!(
            fs::metadata(blob).unwrap().len(),
            16 << 20,
            "trust removed or rewrote it"
        );
    }

    /// Sync on a cache whose archive blob is in a state that it cannot repair.
    #[rstest]
    #[case::unreadable(make_unreadable, CacheCause::Io { kind: std::io::ErrorKind::PermissionDenied, os_code: None })]
    #[case::directory(make_directory, CacheCause::NotRegular)]
    fn sync_refuses_an_archive_blob_it_cannot_read_and_leaves_it_untouched(
        #[case] corrupt: fn(&Path) -> bool,
        #[case] expected: CacheCause,
    ) {
        let c = cached();
        if !corrupt(&c.layer) {
            return;
        }

        let err = c.online().unwrap_err();

        assert!(
            matches!(&err, SyncError::CacheUnreadable { cause, .. } if same_cause(cause, &expected)),
            "{err:?}"
        );
        assert_eq!(err.code(), "plugin-store-unreadable");
        assert!(
            fs::symlink_metadata(&c.layer).is_ok(),
            "sync removed the entry"
        );
    }

    #[test]
    fn sync_repairs_an_oversize_archive_blob_and_reports_it() {
        let c = cached();
        grow(&c.layer, c.layer_bytes.len() as u64 + 1);

        let report = repaired(&c);

        assert!(report.packs[0].repaired, "{report:?}");
        assert_eq!(fs::read(&c.layer).unwrap(), c.layer_bytes);
    }

    #[test]
    fn sync_repairs_an_archive_blob_with_the_wrong_digest_and_reports_it() {
        let c = cached();
        swap(&c.layer, b"swapped");

        let report = repaired(&c);

        assert!(report.packs[0].repaired, "{report:?}");
        assert_eq!(fs::read(&c.layer).unwrap(), c.layer_bytes);
    }

    #[test]
    fn an_unreadable_cached_file_names_no_absolute_path_in_display_debug_or_its_chain() {
        let c = cached();
        if !make_unreadable(&c.manifest) {
            return;
        }

        let err = c.verified(Limits::default()).unwrap_err();

        let data = c.env.data.path().to_str().unwrap().to_owned();
        let mut shown = vec![err.to_string(), format!("{err:?}")];
        let mut source = std::error::Error::source(&err);
        while let Some(e) = source {
            shown.push(e.to_string());
            shown.push(format!("{e:?}"));
            source = e.source();
        }
        for text in shown {
            assert!(!text.contains(&data), "{text}");
        }
        // The source is the scrubbed cause itself: its kind and its raw OS code (EACCES).
        let cause = std::error::Error::source(&err)
            .and_then(|e| e.downcast_ref::<CacheCause>())
            .expect("the error has the scrubbed cause as its source");
        assert_eq!(
            *cause,
            CacheCause::Io {
                kind: std::io::ErrorKind::PermissionDenied,
                os_code: Some(13),
            }
        );
    }

    #[test]
    fn a_tree_directory_that_cannot_be_inspected_is_an_error_and_not_absence() {
        let c = cached();
        let trees = c.env.data.path().join("slopvac/trees");
        let guard = NoAccess::new(&trees);
        let blocked = fs::read_dir(&trees).is_err();

        let result = c.verified(Limits::default());

        guard
            .restore()
            .expect("the permissions of the trees directory are restored");

        if !blocked {
            return; // the test runs with rights that ignore modes
        }
        let err = result.unwrap_err();
        assert!(
            matches!(
                &err,
                SyncError::CacheUnreadable {
                    cause: CacheCause::Io { .. },
                    ..
                }
            ),
            "{err:?}"
        );
    }

    /// The loader parses the manifest of a cached archive, which decides the executable set,
    /// only once the archive matches the digest that the lock pins (threat model E8).
    #[test]
    fn a_swapped_archive_is_a_digest_mismatch_and_its_manifest_is_never_parsed() {
        let c = cached();
        let manifest = crate::common::plugin_manifest("style", "1.2.0", "code");
        swap(
            &c.layer,
            &targz(&[
                ("slopvac-plugin.toml", manifest.as_bytes()),
                ("plugin", b"#!/bin/sh\n"),
            ]),
        );
        let before = slopvac_plugins::extract::manifest_reads();

        let err = c.verified(Limits::default()).unwrap_err();

        assert!(matches!(err, SyncError::DigestMismatch { .. }), "{err:?}");
        assert_eq!(slopvac_plugins::extract::manifest_reads(), before);
    }

    #[test]
    fn hashing_an_oversize_archive_reads_no_more_than_the_limit_plus_one_byte() {
        let c = cached();
        let limits = Limits {
            compressed_bytes: 1 << 20,
            ..Limits::default()
        };
        grow(&c.layer, 4 << 20);
        let counter = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let store = c
            .env
            .store()
            .with_archive_byte_counter(std::sync::Arc::clone(&counter));

        let result = store.verified_tree(&c.lock.packs()[0], limits);

        assert!(result.is_err(), "{result:?}");
        let consumed = counter.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(consumed, (1 << 20) + 1, "bytes consumed, drain included");
    }

    /// An archive that is swapped right after the store checked it must not be what is installed:
    /// the bytes that were hashed are the bytes that are extracted.
    #[test]
    fn an_archive_swapped_after_its_digest_check_is_not_what_sync_installs() {
        let env = Env::new();
        let manifest = crate::common::plugin_manifest("a", "1.0.0", "data");
        let good = targz(&[
            ("slopvac-plugin.toml", manifest.as_bytes()),
            ("a.txt", b"honest"),
        ]);
        let evil = targz(&[
            ("slopvac-plugin.toml", manifest.as_bytes()),
            ("evil.txt", b"evil"),
        ]);
        fs::create_dir_all(env.project.path().join("dist")).unwrap();
        fs::write(env.project.path().join("dist/a.tar.gz"), &good).unwrap();
        let lock = lock_text(&[format!(
            "\n[[plugins]]\nid = \"a\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"dist/a.tar.gz\"\ndigest = \"{}\"\n",
            Digest::of(&good)
        )]);
        let revs = env.revocations(NOW);
        let pol = KeyPolicy::default();
        // The first sync fills the cache with the archive.
        Syncer::new(
            &env.store(),
            Network::Offline,
            &pol,
            env.project.path(),
            &revs,
        )
        .sync(&lock)
        .unwrap();
        let blob = env
            .data
            .path()
            .join("slopvac/blobs")
            .join(Digest::of(&good).hex());
        let target = blob.clone();
        let store = env
            .store()
            .with_read_observer(std::sync::Arc::new(move |path: &Path| {
                if path == target {
                    fs::remove_file(path).unwrap();
                    fs::write(path, &evil).unwrap();
                }
            }));

        let result =
            Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs).sync(&lock);

        // Either sync refuses, or what it installed is the archive that was checked.
        if let Ok(report) = result {
            let tree = &report.packs[0].tree;
            assert!(
                !tree.join("evil.txt").exists(),
                "the swapped archive was installed"
            );
            assert!(
                tree.join("a.txt").exists(),
                "the checked archive was not installed"
            );
        }
    }

    /// A path-source data plugin `id` 1.0.0 whose archive is its manifest and `files`, written
    /// to `dist/<id>.tar.gz`.
    fn archive_entry(env: &Env, id: &str, files: &[(&str, &[u8])]) -> (String, Vec<u8>) {
        let manifest = crate::common::plugin_manifest(id, "1.0.0", "data");
        let mut all: Vec<(&str, &[u8])> = vec![("slopvac-plugin.toml", manifest.as_bytes())];
        all.extend_from_slice(files);
        let archive = targz(&all);
        fs::create_dir_all(env.project.path().join("dist")).unwrap();
        fs::write(
            env.project.path().join(format!("dist/{id}.tar.gz")),
            &archive,
        )
        .unwrap();
        let entry = format!(
            "\n[[plugins]]\nid = \"{id}\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"dist/{id}.tar.gz\"\ndigest = \"{}\"\n",
            Digest::of(&archive)
        );
        (entry, archive)
    }

    /// A failed sync must leave no repair behind: the next sync on the same store reports only
    /// what it repaired itself.
    #[test]
    fn a_repair_of_a_failed_sync_is_not_reported_by_the_next_sync_on_the_same_store() {
        let env = Env::new();
        let (a, archive) = archive_entry(&env, "a", &[("a.txt", b"honest")]);
        let first = lock_text(std::slice::from_ref(&a));
        let store = env.store();
        let revs = env.revocations(NOW);
        let pol = KeyPolicy::default();
        Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs)
            .sync(&first)
            .unwrap();
        let blob = env
            .data
            .path()
            .join("slopvac/blobs")
            .join(Digest::of(&archive).hex());
        fs::set_permissions(&blob, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&blob, b"swapped").unwrap();
        // `b` points at a file that does not exist, so the sync fails after it repaired `a`.
        let missing = format!(
            "\n[[plugins]]\nid = \"b\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"dist/none.tar.gz\"\ndigest = \"{}\"\n",
            Digest::of(b"x")
        );
        let broken = lock_text(&[a, missing]);
        let failed =
            Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs).sync(&broken);
        assert!(failed.is_err(), "the second plugin has no archive");

        let report = Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs)
            .sync(&first)
            .unwrap();

        assert!(!report.packs[0].repaired, "{report:?}");
    }

    #[test]
    fn a_tree_that_cannot_be_inspected_is_an_error_and_not_absent_for_status() {
        let c = cached();
        let trees = c.env.data.path().join("slopvac/trees");
        let guard = NoAccess::new(&trees);
        let blocked = fs::read_dir(&trees).is_err();

        let result = c.env.store().inspect_as(
            &c.lock.packs()[0].digest,
            slopvac_plugins::extract::ExecSource::Listed,
        );

        guard
            .restore()
            .expect("the permissions of the trees directory are restored");

        if !blocked {
            return; // the test runs with rights that ignore modes
        }
        assert!(result.is_err(), "{result:?}");
    }

    /// Every file or directory in the staging area of the store.
    fn staged(env: &Env) -> Vec<String> {
        let dir = env.data.path().join("slopvac/blobs/.tmp");
        match fs::read_dir(dir) {
            Ok(entries) => entries
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    /// The second pack is swapped after its check. Sync verifies every pack before it extracts
    /// the first, so a pack that cannot be installed leaves the store as it was.
    #[test]
    fn a_pack_swapped_after_its_check_leaves_no_tree_of_the_packs_before_it() {
        let env = Env::new();
        let (b, b_archive) = archive_entry(&env, "b", &[("b.txt", b"honest")]);
        let revs = env.revocations(NOW);
        let pol = KeyPolicy::default();
        // `b` is installed and cached; `a` is new in the second run.
        Syncer::new(
            &env.store(),
            Network::Offline,
            &pol,
            env.project.path(),
            &revs,
        )
        .sync(&lock_text(std::slice::from_ref(&b)))
        .unwrap();
        let (a, a_archive) = archive_entry(&env, "a", &[("a.txt", b"honest")]);
        let b_manifest = crate::common::plugin_manifest("b", "1.0.0", "data");
        let evil = targz(&[
            ("slopvac-plugin.toml", b_manifest.as_bytes()),
            ("evil.txt", b"evil"),
        ]);
        let target = env
            .data
            .path()
            .join("slopvac/blobs")
            .join(Digest::of(&b_archive).hex());
        let store = env
            .store()
            .with_read_observer(std::sync::Arc::new(move |path: &Path| {
                if path == target {
                    fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
                    fs::write(path, &evil).unwrap();
                }
            }));
        let both = lock_text(&[a, b]);

        let result =
            Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs).sync(&both);

        match result {
            Err(_) => {
                let state = env
                    .store()
                    .inspect_as(
                        &both.packs()[0].digest,
                        slopvac_plugins::extract::ExecSource::Listed,
                    )
                    .unwrap();
                assert_eq!(
                    state,
                    slopvac_plugins::sync::TreeState::Absent,
                    "the tree of the first pack was installed before the second was refused"
                );
            }
            Ok(report) => {
                for pack in &report.packs {
                    assert!(!pack.tree.join("evil.txt").exists(), "{report:?}");
                }
            }
        }
        let _ = a_archive;
    }

    #[test]
    fn no_staged_copy_is_left_after_a_sync_that_succeeds_or_is_refused() {
        let env = Env::new();
        let (a, _) = archive_entry(&env, "a", &[("a.txt", b"honest")]);
        let revs = env.revocations(NOW);
        let pol = KeyPolicy::default();
        Syncer::new(
            &env.store(),
            Network::Offline,
            &pol,
            env.project.path(),
            &revs,
        )
        .sync(&lock_text(std::slice::from_ref(&a)))
        .unwrap();
        assert_eq!(
            staged(&env),
            Vec::<String>::new(),
            "after a sync that succeeded"
        );

        let missing = format!(
            "\n[[plugins]]\nid = \"z\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"dist/none.tar.gz\"\ndigest = \"{}\"\n",
            Digest::of(b"x")
        );
        let refused = Syncer::new(
            &env.store(),
            Network::Offline,
            &pol,
            env.project.path(),
            &revs,
        )
        .sync(&lock_text(&[a, missing]));

        assert!(refused.is_err());
        assert_eq!(
            staged(&env),
            Vec::<String>::new(),
            "after a sync that was refused"
        );
    }

    /// A path-source plugin that a first sync installed, and its lock.
    fn installed_archive(env: &Env, id: &str) -> (Lockfile, Vec<u8>) {
        let (entry, archive) = archive_entry(env, id, &[("a.txt", b"honest")]);
        let lock = lock_text(&[entry]);
        let revs = env.revocations(NOW);
        let pol = KeyPolicy::default();
        Syncer::new(
            &env.store(),
            Network::Offline,
            &pol,
            env.project.path(),
            &revs,
        )
        .sync(&lock)
        .unwrap();
        (lock, archive)
    }

    /// Sync A repairs a cached file and is held after its install, with the store lock. Sync B,
    /// on a clone of the same store, asks for the lock and waits. A's report must still show its
    /// repair: B must not drop the marks before it holds the lock.
    #[test]
    fn a_second_sync_waiting_for_the_lock_does_not_erase_the_repair_marks_of_the_first() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::mpsc::channel;
        use std::time::Duration;
        let wait = Duration::from_secs(60);
        let env = Env::new();
        let (lock, archive) = installed_archive(&env, "a");
        let blob = env
            .data
            .path()
            .join("slopvac/blobs")
            .join(Digest::of(&archive).hex());
        fs::set_permissions(&blob, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&blob, b"swapped").unwrap();

        let (held_tx, held_rx) = channel::<()>();
        let (go_tx, go_rx) = channel::<()>();
        let (waiting_tx, waiting_rx) = channel::<()>();
        let go_rx = std::sync::Mutex::new(go_rx);
        let held_tx = std::sync::Mutex::new(held_tx);
        let waiting_tx = std::sync::Mutex::new(waiting_tx);
        let paused = AtomicBool::new(false);
        let lock_calls = AtomicUsize::new(0);
        let paused = std::sync::Arc::new(paused);
        let lock_calls = std::sync::Arc::new(lock_calls);
        let go_rx = std::sync::Arc::new(go_rx);
        let held_tx = std::sync::Arc::new(held_tx);
        let waiting_tx = std::sync::Arc::new(waiting_tx);
        // The first tree that is installed holds sync A until B is waiting for the lock.
        let store = env
            .store()
            .with_read_observer({
                let (paused, go_rx, held_tx) = (
                    std::sync::Arc::clone(&paused),
                    std::sync::Arc::clone(&go_rx),
                    std::sync::Arc::clone(&held_tx),
                );
                std::sync::Arc::new(move |path: &Path| {
                    let is_tree = path
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with("tree-"));
                    if is_tree && !paused.swap(true, Ordering::SeqCst) {
                        held_tx.lock().unwrap().send(()).unwrap();
                        // Held until the coordinator releases it, or drops its end of the channel.
                        let _ = go_rx.lock().unwrap().recv();
                    }
                })
            })
            .with_lock_hook({
                let (lock_calls, waiting_tx) = (
                    std::sync::Arc::clone(&lock_calls),
                    std::sync::Arc::clone(&waiting_tx),
                );
                std::sync::Arc::new(move || {
                    // The first call is A's. Every later call is B's, and B is about to wait.
                    if lock_calls.fetch_add(1, Ordering::SeqCst) >= 1 {
                        let _ = waiting_tx.lock().unwrap().send(());
                    }
                })
            });
        let revs = env.revocations(NOW);
        let pol = KeyPolicy::default();

        let (a, b) = std::thread::scope(|scope| {
            let sync = || {
                Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs).sync(&lock)
            };
            // Dropping this end releases sync A on every exit of the coordinator, including a
            // failed assertion, before the scope joins the threads.
            let release = go_tx;
            let a = scope.spawn(sync);
            assert!(
                matches!(held_rx.recv_timeout(wait), Ok(())),
                "sync A never reached its install"
            );
            let b = scope.spawn(sync);
            let waiting = waiting_rx.recv_timeout(wait);
            release.send(()).unwrap();
            assert_eq!(waiting, Ok(()), "sync B never asked for the lock");
            (a.join().unwrap(), b.join().unwrap())
        });

        let a = a.unwrap();
        b.unwrap();
        assert!(
            a.packs[0].repaired,
            "sync B erased the repair of sync A: {a:?}"
        );
    }

    #[test]
    fn a_failed_write_to_a_staged_copy_keeps_its_kind_and_os_code_and_names_no_path() {
        let env = Env::new();
        let (lock, _) = installed_archive(&env, "a");
        let revs = env.revocations(NOW);
        let pol = KeyPolicy::default();
        // 28 is ENOSPC: the disk of the staging area is full.
        let store = env.store().with_staging_write_fault(28);

        let err = Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs)
            .sync(&lock)
            .unwrap_err();

        let data = env.data.path().to_str().unwrap().to_owned();
        let mut shown = vec![err.to_string(), format!("{err:?}")];
        let mut source = std::error::Error::source(&err);
        while let Some(e) = source {
            shown.push(e.to_string());
            shown.push(format!("{e:?}"));
            source = e.source();
        }
        for text in shown {
            assert!(!text.contains(&data), "{text}");
        }
        let cause = std::error::Error::source(&err).and_then(|e| e.downcast_ref::<CacheCause>());
        assert_eq!(
            cause,
            Some(&CacheCause::Io {
                kind: std::io::ErrorKind::StorageFull,
                os_code: Some(28),
            }),
            "{err:?}"
        );
    }

    #[test]
    fn a_failed_rewind_of_a_staged_copy_keeps_its_kind_and_os_code_and_names_no_path() {
        use sha2::Digest as _;
        use std::fmt::Write as _;
        let env = Env::new();
        let (lock, archive) = installed_archive(&env, "a");
        let revs = env.revocations(NOW);
        let pol = KeyPolicy::default();
        // 29 is ESPIPE: the staged copy cannot seek.
        let store = env.store().with_staging_seek_fault(29);

        let err = Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs)
            .sync(&lock)
            .unwrap_err();

        // No rendering of the chain holds an absolute path: not the data directory, not the
        // project directory and not the temporary-directory root that both sit under.
        let temp = std::env::temp_dir();
        let mut roots = Vec::new();
        for dir in [env.data.path(), env.project.path(), temp.as_path()] {
            roots.push(dir.to_str().unwrap().to_owned());
            roots.push(dir.canonicalize().unwrap().to_str().unwrap().to_owned());
        }
        let mut shown = vec![err.to_string(), format!("{err:?}")];
        let mut source = std::error::Error::source(&err);
        while let Some(e) = source {
            shown.push(e.to_string());
            shown.push(format!("{e:?}"));
            source = e.source();
        }
        for text in &shown {
            for root in &roots {
                assert!(!text.contains(root.as_str()), "{root} in {text}");
            }
        }
        assert!(matches!(&err, SyncError::CacheUnreadable { .. }), "{err:?}");
        // The error names the cached blob the copy was made from, and the store names a blob by
        // the SHA-256 of its bytes, so the file name is worked out here from the archive.
        let name = sha2::Sha256::digest(&archive)
            .iter()
            .fold(String::new(), |mut hex, b| {
                write!(hex, "{b:02x}").unwrap();
                hex
            });
        let expected = format!(
            "plugin `a`: cannot read the cached file <external>/{name}: {}",
            "seek on unseekable file"
        );
        assert_eq!(err.to_string(), expected);
        let cause = std::error::Error::source(&err).and_then(|e| e.downcast_ref::<CacheCause>());
        assert_eq!(
            cause,
            Some(&CacheCause::Io {
                kind: std::io::ErrorKind::NotSeekable,
                os_code: Some(29),
            }),
            "{err:?}"
        );
    }

    /// Packs whose archives the store caches but whose trees are gone, so a sync copies each
    /// archive to the staging area again, and the lock that names them.
    fn cached_but_not_installed(env: &Env, count: usize) -> Lockfile {
        let entries: Vec<String> = (0..count)
            .map(|i| archive_entry(env, &format!("p{i}"), &[("a.txt", b"honest")]).0)
            .collect();
        let lock = lock_text(&entries);
        let revs = env.revocations(NOW);
        let pol = KeyPolicy::default();
        Syncer::new(
            &env.store(),
            Network::Offline,
            &pol,
            env.project.path(),
            &revs,
        )
        .sync(&lock)
        .unwrap();
        slopvac_plugins::extract::evict(&env.data.path().join("slopvac/trees")).unwrap();
        lock
    }

    /// `blobs/.tmp` is replaced with a link to a directory outside the store after the sync has
    /// prepared the store. The copies after that are still made in the staging area the sync
    /// opened, and none is created through the link (slopvac-8l4.9.111, item 4).
    #[test]
    fn a_staging_area_replaced_by_a_link_takes_no_copy_out_of_the_store() {
        use std::sync::Mutex;
        let env = Env::new();
        let lock = cached_but_not_installed(&env, 3);
        let blobs = env.data.path().join("slopvac/blobs");
        let outside = env.project.path().join("outside");
        fs::create_dir(&outside).unwrap();
        let seen: std::sync::Arc<Mutex<Vec<usize>>> = std::sync::Arc::default();
        let store = env.store().with_read_observer({
            let (blobs, outside, seen) =
                (blobs.clone(), outside.clone(), std::sync::Arc::clone(&seen));
            std::sync::Arc::new(move |path: &Path| {
                if !path.starts_with(&blobs) {
                    return;
                }
                let mut seen = seen.lock().unwrap();
                if seen.is_empty() {
                    fs::rename(blobs.join(".tmp"), blobs.join(".tmp-held")).unwrap();
                    std::os::unix::fs::symlink(&outside, blobs.join(".tmp")).unwrap();
                }
                seen.push(fs::read_dir(&outside).unwrap().count());
            })
        });
        let revs = env.revocations(NOW);
        let pol = KeyPolicy::default();
        let result =
            Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs).sync(&lock);
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen, vec![0, 0, 0], "copies made outside the store");
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        result.unwrap();
    }

    /// A sync holds no open descriptor per staged archive until install: the number of open
    /// descriptors is about the same after the last copy as after the first. A lock that names
    /// hundreds of plugins would otherwise pass the default limit of 256 on macOS
    /// (slopvac-8l4.9.111, item 5).
    #[test]
    fn staged_archives_hold_no_descriptor_until_install() {
        use std::sync::Mutex;
        const PACKS: usize = 48;
        let env = Env::new();
        let lock = cached_but_not_installed(&env, PACKS);
        let blobs = env.data.path().join("slopvac/blobs");
        let open: std::sync::Arc<Mutex<Vec<usize>>> = std::sync::Arc::default();
        let store = env.store().with_read_observer({
            let (blobs, open) = (blobs.clone(), std::sync::Arc::clone(&open));
            std::sync::Arc::new(move |path: &Path| {
                if path.starts_with(&blobs) {
                    let count = fs::read_dir("/dev/fd").unwrap().count();
                    open.lock().unwrap().push(count);
                }
            })
        });
        let revs = env.revocations(NOW);
        let pol = KeyPolicy::default();
        Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs)
            .sync(&lock)
            .unwrap();
        let open = open.lock().unwrap().clone();
        assert_eq!(open.len(), PACKS, "{open:?}");
        let (first, last) = (open[0], open[PACKS - 1]);
        assert!(
            last < first + PACKS / 2,
            "{first} descriptors after the first copy, {last} after the last"
        );
    }

    /// The staged copies in `staging`.
    fn copies_in(staging: &Path) -> Vec<PathBuf> {
        fs::read_dir(staging)
            .map(|entries| {
                entries
                    .map(|e| e.unwrap().path())
                    .filter(|p| {
                        p.file_name()
                            .unwrap()
                            .to_string_lossy()
                            .starts_with(".copy-")
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A staged copy is replaced by a FIFO after it was made. The install reopens it without
    /// blocking and refuses it as not a regular file, instead of hanging with the store lock
    /// held (#924 review).
    #[test]
    fn a_fifo_in_place_of_a_staged_copy_is_refused_without_hanging() {
        use std::sync::mpsc::channel;
        let env = Env::new();
        let lock = cached_but_not_installed(&env, 1);
        let blobs = env.data.path().join("slopvac/blobs");
        let store = env.store().with_read_observer({
            let blobs = blobs.clone();
            std::sync::Arc::new(move |path: &Path| {
                if !path.starts_with(&blobs) {
                    return;
                }
                for copy in copies_in(&blobs.join(".tmp")) {
                    fs::remove_file(&copy).unwrap();
                    let made = std::process::Command::new("mkfifo")
                        .arg(&copy)
                        .status()
                        .unwrap();
                    assert!(made.success());
                }
            })
        });
        let (done_tx, done_rx) = channel();
        let project = env.project.path().to_owned();
        let revs = env.revocations(NOW);
        std::thread::spawn(move || {
            let pol = KeyPolicy::default();
            let result = Syncer::new(&store, Network::Offline, &pol, &project, &revs).sync(&lock);
            let _ = done_tx.send(result.map(drop));
        });

        let result = done_rx
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("the sync hung on a FIFO");

        assert!(
            matches!(
                &result,
                Err(SyncError::CacheUnreadable {
                    cause: CacheCause::NotRegular,
                    ..
                })
            ),
            "{result:?}"
        );
    }

    /// A staged copy whose bytes change after it was checked is refused at install.
    #[test]
    fn a_staged_copy_changed_after_its_check_is_refused() {
        let env = Env::new();
        let lock = cached_but_not_installed(&env, 1);
        let blobs = env.data.path().join("slopvac/blobs");
        let store = env.store().with_read_observer({
            let blobs = blobs.clone();
            std::sync::Arc::new(move |path: &Path| {
                if path.starts_with(&blobs) {
                    for copy in copies_in(&blobs.join(".tmp")) {
                        fs::write(&copy, b"swapped").unwrap();
                    }
                }
            })
        });
        let revs = env.revocations(NOW);
        let pol = KeyPolicy::default();

        let result =
            Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs).sync(&lock);

        assert!(
            matches!(&result, Err(SyncError::DigestMismatch { .. })),
            "{result:?}"
        );
        assert_eq!(copies_in(&blobs.join(".tmp")), Vec::<PathBuf>::new());
    }

    /// Sync A has made its first copy when `blobs/.tmp` is moved aside and made again, and
    /// sync B, on a clone of the same store, then prepares the store and is about to block on the
    /// store lock. A's later copies still go into the staging directory that A opened under its
    /// lock, never into the one B would open, and A removes every copy from where it made it. B
    /// finishes once A releases the lock (#924 review).
    #[test]
    fn each_sync_stages_only_through_the_staging_handle_of_its_own_lock() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc::channel;
        use std::sync::{Arc, Mutex};
        type Joined = std::thread::JoinHandle<Result<(), String>>;
        let env = Env::new();
        let lock = cached_but_not_installed(&env, 3);
        let blobs = env.data.path().join("slopvac/blobs");
        let (aside, fresh) = (blobs.join(".tmp-a"), blobs.join(".tmp"));
        let a_thread = std::thread::current().id();
        let (asked_tx, asked_rx) = channel::<()>();
        let asked_tx = Arc::new(Mutex::new(asked_tx));
        let moved = Arc::new(AtomicBool::new(false));
        let in_fresh: Arc<Mutex<Vec<usize>>> = Arc::default();
        let b_thread: Arc<Mutex<Option<Joined>>> = Arc::default();
        // Called after the store is prepared, right before the call that blocks on the lock.
        let base = env.store().with_lock_hook({
            let asked_tx = Arc::clone(&asked_tx);
            Arc::new(move || {
                if std::thread::current().id() != a_thread {
                    let _ = asked_tx.lock().unwrap().send(());
                }
            })
        });
        // B is a clone of the same store, made before A's observer is added.
        let b_slot = Mutex::new(Some(base.clone()));
        let store = base.with_read_observer({
            let (blobs, aside, fresh) = (blobs.clone(), aside.clone(), fresh.clone());
            let (moved, in_fresh) = (Arc::clone(&moved), Arc::clone(&in_fresh));
            let b_thread = Arc::clone(&b_thread);
            let project = env.project.path().to_owned();
            let revs = env.revocations(NOW);
            let lock = lock.clone();
            let asked_rx = Mutex::new(Some(asked_rx));
            Arc::new(move |path: &Path| {
                if std::thread::current().id() != a_thread || !path.starts_with(&blobs) {
                    return;
                }
                if moved.swap(true, Ordering::SeqCst) {
                    in_fresh.lock().unwrap().push(copies_in(&fresh).len());
                    return;
                }
                fs::rename(&fresh, &aside).unwrap();
                fs::create_dir(&fresh).unwrap();
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    fs::set_permissions(&fresh, fs::Permissions::from_mode(0o700)).unwrap();
                }
                let b = b_slot.lock().unwrap().take().expect("sync B's store");
                let (project, revs, lock) = (project.clone(), revs.clone(), lock.clone());
                *b_thread.lock().unwrap() = Some(std::thread::spawn(move || {
                    let pol = KeyPolicy::default();
                    Syncer::new(&b, Network::Offline, &pol, &project, &revs)
                        .sync(&lock)
                        .map(drop)
                        .map_err(|e| format!("{e:?}"))
                }));
                // B has prepared the store and is about to block on the lock A holds.
                let rx = asked_rx.lock().unwrap().take().unwrap();
                rx.recv_timeout(std::time::Duration::from_secs(60)).unwrap();
            })
        });
        let revs = env.revocations(NOW);
        let pol = KeyPolicy::default();

        Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs)
            .sync(&lock)
            .unwrap();
        let b = b_thread.lock().unwrap().take().expect("sync B was started");
        let b = b.join().unwrap();

        assert_eq!(
            *in_fresh.lock().unwrap(),
            vec![0, 0],
            "copies went into B's staging"
        );
        assert_eq!(
            copies_in(&aside),
            Vec::<PathBuf>::new(),
            "A left copies behind"
        );
        assert_eq!(b, Ok(()), "sync B failed after A released the lock");
    }

    /// The store root is replaced by a copy of itself while the sync waits for the store lock.
    /// The sync stages and reads blobs through the root it locked, never through the new one
    /// (#924 review), and refuses to write a tree into the new root.
    #[test]
    fn a_store_root_replaced_while_waiting_for_the_lock_takes_no_copy_into_the_new_root() {
        use std::sync::{Arc, Mutex};
        let env = Env::new();
        let lock = cached_but_not_installed(&env, 3);
        let root = env.data.path().join("slopvac");
        let old = env.data.path().join("slopvac-old");
        let seen: Arc<Mutex<Vec<(usize, usize)>>> = Arc::default();
        let store = env
            .store()
            .with_lock_hook({
                let (root, old) = (root.clone(), old.clone());
                Arc::new(move || {
                    fs::rename(&root, &old).unwrap();
                    let copied = std::process::Command::new("cp")
                        .arg("-Rp")
                        .arg(&old)
                        .arg(&root)
                        .status()
                        .unwrap();
                    assert!(copied.success());
                })
            })
            .with_read_observer({
                let (root, old, seen) = (root.clone(), old.clone(), Arc::clone(&seen));
                Arc::new(move |path: &Path| {
                    if path.starts_with(root.join("blobs")) {
                        seen.lock().unwrap().push((
                            copies_in(&root.join("blobs/.tmp")).len(),
                            copies_in(&old.join("blobs/.tmp")).len(),
                        ));
                    }
                })
            });
        let revs = env.revocations(NOW);
        let pol = KeyPolicy::default();

        let result =
            Syncer::new(&store, Network::Offline, &pol, env.project.path(), &revs).sync(&lock);

        let err = result.unwrap_err();
        assert!(
            err.to_string()
                .contains("was replaced while sync held its lock"),
            "{err}"
        );
        assert_eq!(
            *seen.lock().unwrap(),
            vec![(0, 1), (0, 2), (0, 3)],
            "(copies in the new root, copies in the locked root) at each blob read"
        );
    }
}

/// The executable set of an archive source comes from the manifest in the same archive
/// (threat model E5, TM-43 and TM-46).
#[cfg(unix)]
mod executable_set {
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A `.tar.gz` of `files`, each with the mode its tar header gives it.
    fn archive(files: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (name, data, mode) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(*mode);
            header.set_entry_type(tar::EntryType::Regular);
            builder.append_data(&mut header, name, *data).unwrap();
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&builder.into_inner().unwrap()).unwrap();
        gz.finish().unwrap()
    }

    const NATIVE: &str = "[plugin]\ncommand = \"bin/run\"\nnetwork = false\nhooks = []\n\
        features = { required = [], optional = [] }\n";
    const PYTHON: &str = "[plugin]\nruntime = \"python\"\npython = \"3.12\"\ncommand = \"bin/run\"\n\
        network = false\nhooks = []\nfeatures = { required = [], optional = [] }\n";
    const ABSENT: &str = "[plugin]\ncommand = \"bin/absent\"\nnetwork = false\nhooks = []\n\
        features = { required = [], optional = [] }\n";

    /// Sync, offline, the archive plugin `style` of `kind` whose manifest ends in `plugin`. The
    /// tar headers give `bin/run` and `lib/tool` mode 0755. Returns the lock and the tree.
    fn sync_plugin(env: &Env, kind: &str, plugin: &str) -> (Lockfile, PathBuf) {
        let manifest = format!(
            "schema_version = 3\nid = \"style\"\nversion = \"1.2.0\"\nslopvac_api = 1\n\
             kind = \"{kind}\"\n{plugin}"
        );
        let bytes = archive(&[
            ("slopvac-plugin.toml", manifest.as_bytes(), 0o644),
            ("bin/run", b"#!/bin/sh\n", 0o755),
            ("lib/tool", b"#!/bin/sh\n", 0o755),
        ]);
        fs::create_dir_all(env.project.path().join("dist")).unwrap();
        fs::write(env.project.path().join("dist/style.tar.gz"), &bytes).unwrap();
        let lock = lock_text(&[format!(
            "\n[[plugins]]\nid = \"style\"\nkind = \"{kind}\"\nversion = \"1.2.0\"\nslopvac_api = 1\n\
             source = \"dist/style.tar.gz\"\ndigest = \"{}\"\n",
            Digest::of(&bytes)
        )]);
        let report = run(env, Network::Offline, &KeyPolicy::default(), &lock).unwrap();
        (lock, report.packs[0].tree.clone())
    }

    /// The permission bits of every file under `dir`, by relative path.
    fn modes(dir: &Path) -> BTreeMap<String, u32> {
        fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, u32>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let meta = fs::symlink_metadata(&path).unwrap();
                if meta.is_dir() {
                    walk(base, &path, out);
                } else {
                    let rel = path
                        .strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    out.insert(rel, meta.permissions().mode() & 0o7777);
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(dir, dir, &mut out);
        out
    }

    /// Only the `command` of a native code plugin becomes 0555, and the executable list names
    /// it. A Python or data plugin, or a command that names no file of the archive, gives no
    /// executable, and sync still installs the tree. Archive modes count for nothing.
    #[rstest]
    #[case::native("code", NATIVE, true)]
    #[case::python("code", PYTHON, false)]
    #[case::data("data", "", false)]
    #[case::missing("code", ABSENT, false)]
    fn sync_makes_only_the_native_command_of_an_archive_executable(
        #[case] kind: &str,
        #[case] plugin: &str,
        #[case] executable: bool,
    ) {
        let env = Env::new();
        let (_, tree) = sync_plugin(&env, kind, plugin);

        let mut want = BTreeMap::from([
            ("bin/run".to_owned(), if executable { 0o555 } else { 0o444 }),
            ("lib/tool".to_owned(), 0o444),
            ("slopvac-plugin.toml".to_owned(), 0o444),
        ]);
        if executable {
            want.insert(".slopvac-exec".to_owned(), 0o444);
        }
        assert_eq!(modes(&tree), want);
        if executable {
            assert_eq!(fs::read(tree.join(".slopvac-exec")).unwrap(), b"bin/run\n");
        }
    }

    /// TM-46: a native command that lost its execute bit is not the locked tree, so an offline
    /// sync refuses it.
    #[test]
    fn tm46_a_command_that_lost_its_execute_bit_is_a_tampered_tree() {
        let env = Env::new();
        let (lock, tree) = sync_plugin(&env, "code", NATIVE);
        fs::set_permissions(tree.join("bin/run"), fs::Permissions::from_mode(0o444)).unwrap();

        let err = run(&env, Network::Offline, &KeyPolicy::default(), &lock).unwrap_err();

        assert_eq!(err.code(), "cache-tampered", "{err:?}");
    }
}

#[test]
fn a_path_source_that_cannot_be_read_keeps_a_scrubbed_io_cause() {
    // The rendered text stays; the typed source is the I/O kind and raw OS code, never a path.
    let env = Env::new();
    let lock = lock_text(&[format!(
        "\n[[plugins]]\nid = \"local\"\nkind = \"data\"\nversion = \"0.0.1\"\nslopvac_api = 1\n\
         source = \"plugins/missing\"\ndigest = \"sha256:{}\"\n",
        "00".repeat(32)
    )]);
    let err = run(&env, Network::Offline, &KeyPolicy::default(), &lock).unwrap_err();
    assert!(matches!(err, SyncError::Source { .. }), "{err:?}");
    let cause = std::error::Error::source(&err)
        .and_then(|s| s.downcast_ref::<std::io::Error>())
        .expect("Source keeps an io::Error cause");
    assert_eq!(cause.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(cause.raw_os_error(), Some(2));
    assert!(!cause.to_string().contains("plugins"), "{cause}");
}

#[test]
#[cfg(unix)]
fn an_in_place_path_that_cannot_be_inspected_keeps_a_scrubbed_io_cause() {
    // A regular file stands where a parent directory should be, so the metadata read of the
    // in-place check fails with ENOTDIR, not NotFound.
    let env = Env::new();
    fs::write(env.project.path().join("plugins"), b"not a directory").unwrap();
    let lock = lock_text(&[format!(
        "\n[[plugins]]\nid = \"local\"\nkind = \"data\"\nversion = \"0.0.1\"\nslopvac_api = 1\n\
         source = \"plugins/x\"\ndigest = \"sha256:{}\"\n",
        "00".repeat(32)
    )]);
    let pack = lock.packs().first().expect("one pack");
    let err = env
        .store()
        .installed_tree(
            env.project.path(),
            pack,
            slopvac_plugins::extract::Limits::default(),
        )
        .unwrap_err();
    assert!(matches!(err, SyncError::Source { .. }), "{err:?}");
    let cause = std::error::Error::source(&err)
        .and_then(|s| s.downcast_ref::<std::io::Error>())
        .expect("Source keeps an io::Error cause");
    assert_eq!(cause.kind(), std::io::ErrorKind::NotADirectory);
    assert_eq!(cause.raw_os_error(), Some(20));
    assert!(!cause.to_string().contains("plugins"), "{cause}");
}

/// The tree that a load reads in place is hashed from the handle that resolved it, so an
/// ancestor swapped for a link out of the project after the resolve is not followed (bead
/// slopvac-8l4.9.134).
#[test]
#[cfg(unix)]
fn an_in_place_tree_is_hashed_from_its_handle_after_an_ancestor_is_swapped() {
    let env = Env::new();
    let outside = support::scratch();
    let packs = env.project.path().join("packs");
    for (dir, rule) in [
        (packs.join("local"), "inside"),
        (outside.path().join("packs/local"), "outside"),
    ] {
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("rule.yml"), rule).unwrap();
    }
    let hash = slopvac_plugins::extract::tree_hash_as(
        &packs.join("local"),
        slopvac_plugins::extract::ExecSource::Modes,
    )
    .unwrap();
    let lock = lock_text(&[format!(
        "\n[[plugins]]\nid = \"local\"\nkind = \"data\"\nversion = \"0.0.1\"\nslopvac_api = 1\n\
         source = \"packs/local\"\ndigest = \"{}\"\n",
        hash.as_str()
    )]);
    let pack = lock.packs().first().expect("one pack");
    let tree = env
        .store()
        .installed_tree(
            env.project.path(),
            pack,
            slopvac_plugins::extract::Limits::default(),
        )
        .unwrap()
        .expect("an in-place tree");
    assert!(tree.opened.is_some());
    fs::rename(&packs, env.project.path().join("packs.real")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("packs"), &packs).unwrap();
    let (seen, files) = tree.hash_capturing_files(1 << 20).unwrap();
    assert_eq!(seen, hash);
    assert_eq!(files["rule.yml"], b"inside");
    let (seen, _) = tree.hash_capturing("rule.yml").unwrap();
    assert_eq!(seen, hash);
}
