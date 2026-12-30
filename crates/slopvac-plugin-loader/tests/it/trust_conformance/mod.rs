//! The cases every [`TrustQuery`] answers the same way, for any store behind it.
//!
//! Each case builds real installed trees in temporary directories, with canonical roots and
//! hashes measured from the files, and runs through a [`TrustStore`] that records trust for
//! the installations the case names. The test double and the store adapter run the same cases.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::{Path, PathBuf};

use slopvac_plugin_loader::{
    MANIFEST_FILE, Manifest, Trust, TrustQuery, TrustQueryError, TrustSubject,
};
use slopvac_plugins::extract::{TreeHash, tree_hash_as};
use slopvac_plugins::lock::{LockedPlugin, Lockfile};
use slopvac_plugins::sign::PublicKey;

/// A trust store that a case can fill.
pub(crate) trait TrustStore {
    /// A store that records trust for each installation in `trusted`, and for nothing else.
    fn trusting(&self, trusted: &[TrustSubject<'_>]) -> Box<dyn TrustQuery>;
    /// A store that cannot be read.
    fn failing(&self) -> Box<dyn TrustQuery>;
}

const MANIFEST: &str = "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"code\"\n\n[provides]\n\n[plugin]\ncommand = \"bin/acme\"\nnetwork = false\nhooks = []\nfeatures = { required = [], optional = [] }\n";

/// A public key made for tests only; it verifies nothing outside them.
const KEY: &str = "RWRxKYFmhTOTlF4dZfQiksjUwa9hMA1yuN35jOIAQKIimPtv5bjRXTEY";

/// One code plugin, `acme`, installed with the same files at two roots.
struct Installs {
    _dirs: [tempfile::TempDir; 2],
    locked: LockedPlugin,
    manifest: Manifest,
    roots: [PathBuf; 2],
    hashes: [TreeHash; 2],
    key: PublicKey,
}

impl Installs {
    fn new() -> Self {
        let lock = Lockfile::parse(&format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\nsource = \"dist/acme.tar.gz\"\ndigest = \"sha256:{}\"\nrequires = []\n",
            "1".repeat(64)
        ))
        .unwrap();
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let roots = dirs.each_ref().map(|dir| {
            let root = fs::canonicalize(dir.path()).unwrap().join("tree");
            fs::create_dir_all(root.join("bin")).unwrap();
            fs::write(root.join(MANIFEST_FILE), MANIFEST).unwrap();
            fs::write(root.join("bin/acme"), "#!/bin/sh\n").unwrap();
            root
        });
        let hashes = roots
            .each_ref()
            .map(|root| tree_hash_as(root, slopvac_plugins::extract::ExecSource::Modes).unwrap());
        assert_eq!(hashes[0], hashes[1], "the same content at both roots");
        Self {
            _dirs: dirs,
            locked: lock.plugins()[0].clone(),
            manifest: Manifest::parse(MANIFEST).unwrap(),
            roots,
            hashes,
            key: PublicKey::from_base64(KEY).unwrap(),
        }
    }

    /// The installation at root `root`, with the hash measured from its files, and no signer.
    fn at(&self, root: usize) -> TrustSubject<'_> {
        self.signed(root, None)
    }

    /// The installation at root `root`, signed with the test key.
    fn signed_at(&self, root: usize) -> TrustSubject<'_> {
        self.signed(root, Some(&self.key))
    }

    fn signed<'s>(&'s self, root: usize, signer: Option<&'s PublicKey>) -> TrustSubject<'s> {
        TrustSubject::new(
            &self.locked,
            Path::new(&self.roots[root]),
            &self.hashes[root],
            MANIFEST.as_bytes(),
            &self.manifest,
            signer,
        )
    }
}

/// An installation the store trusts is trusted.
pub(crate) fn trusted(store: &dyn TrustStore) {
    let installs = Installs::new();
    let query = store.trusting(&[installs.at(0)]);
    assert_eq!(query.trust(&installs.at(0)), Ok(Trust::Trusted));
}

/// An installation of a plugin the store has no record for is untrusted.
pub(crate) fn untrusted(store: &dyn TrustStore) {
    let installs = Installs::new();
    let query = store.trusting(&[]);
    assert_eq!(query.trust(&installs.at(0)), Ok(Trust::Untrusted));
}

/// The trusted content at another root is untrusted: trust covers one installation.
pub(crate) fn another_root(store: &dyn TrustStore) {
    let installs = Installs::new();
    let query = store.trusting(&[installs.at(0)]);
    assert_eq!(query.trust(&installs.at(1)), Ok(Trust::Untrusted));
}

/// Trust binds the key that signed the installation: a signed installation the store trusts is
/// trusted, and the same tree without its signer is untrusted.
pub(crate) fn signer(store: &dyn TrustStore) {
    let installs = Installs::new();
    let query = store.trusting(&[installs.signed_at(0)]);
    assert_eq!(
        (
            query.trust(&installs.signed_at(0)),
            query.trust(&installs.at(0))
        ),
        (Ok(Trust::Trusted), Ok(Trust::Untrusted))
    );
}

/// A store that cannot be read answers with an error, never with a missing approval.
pub(crate) fn store_error(store: &dyn TrustStore) {
    let installs = Installs::new();
    let query = store.failing();
    assert_eq!(
        query.trust(&installs.at(0)),
        Err(TrustQueryError::StoreUnreadable)
    );
}
