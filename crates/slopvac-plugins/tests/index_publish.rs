//! The plugin index that `scripts/plugin_index.py` produces, read back through the index
//! reader and the signed-index verifier (plugin-index.md, sections 1 and 5.1). The fixture
//! is the producer's committed output; `tests/test_plugin_index.py` rebuilds it and holds
//! it byte for byte.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

mod oci_server;
mod revocations;

use std::path::{Path, PathBuf};

use revocations::Root;
use slopvac_plugins::index::{
    ARTIFACT_TYPE_INDEX, INDEX_ARTIFACT_ID, Index, IndexArtifact, IndexKey, MEDIA_PLUGIN_INDEX,
    verify_index,
};
use slopvac_plugins::oci::{Descriptor, Manifest};
use slopvac_plugins::revoke::VerifiedRevocations;
use slopvac_plugins::sign::{
    ANNOTATION_VERSION, FIRST_PARTY_NAMESPACE, MEDIA_MINISIG, MEDIA_STATEMENT, Statement,
};

const REG: &str = "ghcr.io";

fn fixture(name: &str) -> Vec<u8> {
    let dir: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "tests",
        "fixtures",
        "plugin-index",
    ]
    .iter()
    .collect();
    std::fs::read(Path::new(&dir).join(name)).unwrap()
}

fn manifest() -> Manifest {
    serde_json::from_slice(&fixture("manifest.json")).unwrap()
}

/// The manifest without its two signature layers: what the statement covers.
fn unsigned(manifest: &Manifest) -> Manifest {
    let mut m = manifest.clone();
    m.layers
        .retain(|l| l.media_type != MEDIA_STATEMENT && l.media_type != MEDIA_MINISIG);
    m
}

fn statement_for(manifest: &Manifest, key_id: &str) -> Statement {
    let produced: Statement = serde_json::from_slice(&fixture("statement.json")).unwrap();
    Statement::for_manifest(
        FIRST_PARTY_NAMESPACE,
        INDEX_ARTIFACT_ID,
        &manifest.annotations[ANNOTATION_VERSION],
        key_id,
        &produced.not_before,
        &unsigned(manifest),
    )
}

fn signed_empty() -> VerifiedRevocations {
    let root = Root::new();
    let bytes = revocations::list_json("2026-10-30T00:00:00Z", "2026-11-29T00:00:00Z", &[], &[]);
    VerifiedRevocations::for_tests(&bytes, &root.sign(&bytes), &root.public()).unwrap()
}

#[test]
fn the_produced_document_is_what_the_canonical_writer_writes() {
    let document = fixture("plugin-index.json");
    let index = Index::parse(&document).unwrap();
    assert_eq!(index.to_json().as_bytes(), document.as_slice());
    let ids: Vec<&str> = index.entries().iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["alpha", "beta"]);
}

#[test]
fn the_produced_statement_is_the_canonical_statement_for_its_manifest() {
    let manifest = manifest();
    let produced = fixture("statement.json");
    let key_id = serde_json::from_slice::<Statement>(&produced)
        .unwrap()
        .key_id;
    assert_eq!(
        statement_for(&manifest, &key_id).canonical_bytes(),
        produced
    );
    assert_eq!(manifest.artifact_type.as_deref(), Some(ARTIFACT_TYPE_INDEX));
    let document = Descriptor::for_bytes(MEDIA_PLUGIN_INDEX, &fixture("plugin-index.json"));
    assert_eq!(manifest.layers[0], document);
    assert_eq!(
        manifest.layers[1],
        Descriptor::for_bytes(MEDIA_STATEMENT, &produced)
    );
}

#[test]
fn the_produced_artifact_verifies_once_signed() {
    // The fixture carries no real signature, so a test key signs the produced manifest's
    // statement. The previous test shows that only the key id differs from the fixture.
    let signer = Root::new();
    let produced = manifest();
    let statement = statement_for(&produced, &signer.public().key_id()).canonical_bytes();
    let minisig = signer.sign(&statement);
    let mut manifest = unsigned(&produced);
    manifest
        .layers
        .push(Descriptor::for_bytes(MEDIA_STATEMENT, &statement));
    manifest
        .layers
        .push(Descriptor::for_bytes(MEDIA_MINISIG, minisig.as_bytes()));
    let document = fixture("plugin-index.json");
    let artifact = IndexArtifact {
        manifest: &manifest,
        statement: &statement,
        minisig: &minisig,
        document: &document,
    };
    let key = IndexKey::for_tests(signer.public());
    let verified = verify_index(&artifact, &key, REG, None, Some(&signed_empty())).unwrap();
    assert_eq!(verified.index(), &Index::parse(&document).unwrap());
    assert_eq!(verified.floor().version(), "1.0.7");
    assert_eq!(verified.floor().not_before(), "2026-12-05T10:00:00Z");
}
