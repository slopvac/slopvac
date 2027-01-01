//! Synced plugins load from the config list, the lock and the store.
//!
//! The store is built by hand in the layout its documentation gives (`trees/tree-<hex>` and
//! `refs/<digest hex>`), so the tests need no registry and no signing.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::{Path, PathBuf};

use proptest::prelude::*;
use rstest::rstest;
use slopvac_config::Presets;
use slopvac_model::{ApiVersion, PluginId};
use slopvac_plugin_loader::{
    Budget, Limits, LoadedPlugin, PluginLoadError, Plugins, Reference, RuleFault, Source,
    SourceError, SyncedError, TooLargePart, Trust, TrustQuery, TrustQueryError, TrustSubject,
    check_installed_data, core_source, load_synced, load_synced_within,
};
use slopvac_plugins::extract::{TreeHash, tree_hash_as};
use slopvac_plugins::lock::Lockfile;
use slopvac_plugins::provenance::{ProvenanceError, ProvenanceStore};
use slopvac_plugins::revoke::Revocations;
use slopvac_plugins::sign::{KeyPolicy, PublicKey};
use slopvac_plugins::sync::Store;
use slopvac_rules::PluginBudget;

const MIB: usize = 1024 * 1024;

use crate::trust_conformance;

/// A trust store double: the installation recorded as trusted for each plugin id, as its root,
/// the fingerprint of the key that signed it and its tree hash. Trust covers one installation
/// and one signer, so a plugin with no record at this root and signer, or with another hash, is untrusted. A failing store answers nothing.
struct Recorded {
    records: Vec<(String, PathBuf, Option<String>, TreeHash)>,
    fails: bool,
    /// Whether every data plugin is trusted, as for a user who trusted each one they list.
    data: bool,
}

/// The fingerprint of the key that signed `subject`, if any.
fn signer_of(subject: &TrustSubject<'_>) -> Option<String> {
    subject.signer.map(PublicKey::fingerprint)
}

impl Recorded {
    const fn none() -> Self {
        Self {
            records: Vec::new(),
            fails: false,
            data: true,
        }
    }

    /// No trust recorded for any plugin, data plugins included.
    const fn nothing() -> Self {
        Self {
            records: Vec::new(),
            fails: false,
            data: false,
        }
    }

    fn trusting(id: &str, root: &Path, tree: TreeHash) -> Self {
        Self {
            records: vec![(id.to_owned(), root.to_owned(), None, tree)],
            fails: false,
            data: true,
        }
    }

    const fn failing() -> Self {
        Self {
            records: Vec::new(),
            fails: true,
            data: true,
        }
    }
}

impl TrustQuery for Recorded {
    fn trust(&self, subject: &TrustSubject<'_>) -> Result<Trust, TrustQueryError> {
        if self.data && subject.locked.kind == slopvac_plugins::lock::PluginKind::Data {
            return Ok(Trust::Trusted);
        }
        if self.fails {
            return Err(TrustQueryError::StoreUnreadable);
        }
        let id = subject.locked.id.as_str();
        let signer = signer_of(subject);
        let record = self
            .records
            .iter()
            .find(|(known, root, key, _)| known == id && root == subject.root && *key == signer);
        Ok(match record {
            // A record holds no path or tree hash, so another tree is an unrecorded one.
            Some((.., tree)) if tree == subject.tree => Trust::Trusted,
            _ => Trust::Untrusted,
        })
    }
}

/// [`Recorded`] as a store the shared trust cases can fill.
struct RecordedStore;

impl trust_conformance::TrustStore for RecordedStore {
    fn trusting(&self, trusted: &[TrustSubject<'_>]) -> Box<dyn TrustQuery> {
        Box::new(Recorded {
            records: trusted
                .iter()
                .map(|s| {
                    (
                        s.locked.id.to_string(),
                        s.root.to_owned(),
                        signer_of(s),
                        s.tree.clone(),
                    )
                })
                .collect(),
            fails: false,
            data: false,
        })
    }

    fn failing(&self) -> Box<dyn TrustQuery> {
        Box::new(Recorded::failing())
    }
}

#[rstest]
#[case::trusted(trust_conformance::trusted)]
#[case::untrusted(trust_conformance::untrusted)]
#[case::another_root(trust_conformance::another_root)]
#[case::signer(trust_conformance::signer)]
#[case::store_error(trust_conformance::store_error)]
fn the_recorded_double_answers_the_shared_trust_cases(
    #[case] case: fn(&dyn trust_conformance::TrustStore),
) {
    case(&RecordedStore);
}

/// No trust recorded for any code plugin, and every data plugin trusted.
const NO_TRUST: &Recorded = &Recorded::none();

/// A revocation cache with no list in it, as on a machine that never fetched one: every plugin
/// passes the check (threat model R3). Its directory does not exist, and a load never writes.
fn no_list() -> Revocations {
    let source =
        slopvac_plugins::oci::Reference::parse(slopvac_plugins::revoke::DEFAULT_SOURCE).unwrap();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/no-revocation-list");
    Revocations::new(dir, Vec::new(), source, "2026-11-29T00:00:00Z").unwrap()
}

/// A provenance record that does not exist, as on a machine that never ran a verified sync:
/// no entry has a floor (threat model R26). Its directory does not exist, and a load never
/// writes.
fn no_floors() -> ProvenanceStore {
    ProvenanceStore::open(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/no-provenance-record"))
}

/// One plugin to install: its manifest values and extra files.
struct Spec {
    id: &'static str,
    version: &'static str,
    /// The `slopvac_api` in the installed manifest.
    api: u32,
    /// The `slopvac_api` in the lock entry.
    locked_api: u32,
    /// `(id, version requirement)` in the manifest.
    requires: Vec<(&'static str, &'static str)>,
    /// Ids in the lock entry's `requires`.
    locked_requires: Vec<&'static str>,
    provides: String,
    files: Vec<(&'static str, String)>,
    /// Files whose bytes need not be UTF-8.
    raw_files: Vec<(&'static str, Vec<u8>)>,
    /// The `kind` in the installed manifest.
    kind: &'static str,
    /// The `kind` in the lock entry.
    locked_kind: &'static str,
}

impl Spec {
    fn new(id: &'static str) -> Self {
        Self {
            id,
            version: "1.0.0",
            api: 1,
            locked_api: 1,
            requires: Vec::new(),
            locked_requires: Vec::new(),
            provides: String::new(),
            files: Vec::new(),
            raw_files: Vec::new(),
            kind: "data",
            locked_kind: "data",
        }
    }

    fn requires(mut self, id: &'static str) -> Self {
        self.requires.push((id, ">=1"));
        self.locked_requires.push(id);
        self
    }

    fn genre(mut self, name: &'static str, body: &str) -> Self {
        self.provides = "genres = [\"genres/g.yaml\"]".into();
        self.files.push((
            "genres/g.yaml",
            format!("schema_version: 3\nid: {name}\n{body}"),
        ));
        self
    }

    /// A category file with one pattern rule for each pattern.
    fn rules(mut self, patterns: &[&str]) -> Self {
        let rules: Vec<String> = patterns
            .iter()
            .enumerate()
            .map(|(i, pattern)| {
                format!(
                    r#"{{"id":"r{i}","name":"N","message":"m","match":{{"kind":"pattern","pattern":"{pattern}"}},"citation":{{"source":"s"}}}}"#
                )
            })
            .collect();
        self.provides = "categories = [\"categories/c.json\"]".into();
        self.files.push((
            "categories/c.json",
            format!(
                r#"{{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{}]}}"#,
                rules.join(",")
            ),
        ));
        self
    }

    fn manifest(&self) -> String {
        let mut text = format!(
            "schema_version = 3\nid = \"{}\"\nversion = \"{}\"\nslopvac_api = {}\nkind = \"{}\"\n\n[provides]\n{}\n",
            self.id, self.version, self.api, self.kind, self.provides
        );
        if self.kind == "code" {
            text.push_str(
                "\n[plugin]\ncommand = \"bin/acme\"\nnetwork = false\nhooks = []\nfeatures = { required = [], optional = [] }\n",
            );
        }
        let requires = self
            .requires
            .iter()
            .map(|(id, req)| format!("\n[[requires]]\nid = \"{id}\"\nversion = \"{req}\"\n"));
        text.extend(requires);
        text
    }
}

struct World {
    tmp: tempfile::TempDir,
    entries: Vec<String>,
    count: u32,
}

impl World {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        for dir in ["store/trees", "store/refs", "stage"] {
            fs::create_dir_all(tmp.path().join(dir)).unwrap();
        }
        Self {
            tmp,
            entries: Vec::new(),
            count: 0,
        }
    }

    fn store(&self) -> Store {
        Store::new(self.tmp.path().join("store"))
    }

    /// Install a plugin the way sync leaves it, and add its lock entry. Returns the tree.
    fn install(&mut self, spec: &Spec) -> PathBuf {
        let tree = self.write_tree(spec);
        // The lock pins the digest of the archive that sync cached, and the loader derives the
        // tree hash from that archive. The store's record is only a hint.
        let archive = targz_of_dir(&tree);
        let digest = slopvac_plugins::oci::Digest::of(&archive);
        let blobs = self.tmp.path().join("store/blobs");
        fs::create_dir_all(&blobs).unwrap();
        fs::write(blobs.join(digest.hex()), &archive).unwrap();
        self.count += 1;
        self.lock_entry_with(spec, digest.hex());
        let hash = tree_hash_as(&tree, slopvac_plugins::extract::ExecSource::Modes).unwrap();
        let dest = self
            .tmp
            .path()
            .join("store/trees")
            .join(format!("tree-{}", hash.hex()));
        fs::rename(&tree, &dest).unwrap();
        fs::write(
            self.tmp.path().join("store/refs").join(digest.hex()),
            hash.hex(),
        )
        .unwrap();
        dest
    }

    /// Install a plugin the way sync extracts an archive, and add its lock entry. Returns the tree.
    fn install_extracted(&mut self, spec: &Spec) -> PathBuf {
        let archive = targz_of_dir(&self.write_tree(spec));
        let digest = slopvac_plugins::oci::Digest::of(&archive);
        let blobs = self.tmp.path().join("store/blobs");
        fs::create_dir_all(&blobs).unwrap();
        fs::write(blobs.join(digest.hex()), &archive).unwrap();
        self.count += 1;
        self.lock_entry_with(spec, digest.hex());
        slopvac_plugins::extract::extract_targz(
            archive.as_slice(),
            &self.tmp.path().join("store/trees"),
            slopvac_plugins::extract::Limits::default(),
        )
        .unwrap()
        .root
    }

    fn write_tree(&self, spec: &Spec) -> PathBuf {
        let tree = self.tmp.path().join("stage").join(spec.id);
        fs::create_dir_all(&tree).unwrap();
        fs::write(tree.join("slopvac-plugin.toml"), spec.manifest()).unwrap();
        let raw = spec.raw_files.iter().map(|(n, b)| (*n, b.as_slice()));
        let text = spec.files.iter().map(|(n, t)| (*n, t.as_bytes()));
        for (name, bytes) in text.chain(raw) {
            let target = tree.join(name);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, bytes).unwrap();
        }
        tree
    }

    fn digest_hex(&self) -> String {
        format!("{:064x}", self.count)
    }

    /// A lock entry for `spec` with a digest of its own, whether or not the store holds it.
    fn lock_entry(&mut self, spec: &Spec) {
        self.count += 1;
        let digest = self.digest_hex();
        self.lock_entry_with(spec, &digest);
    }

    fn lock_entry_with(&mut self, spec: &Spec, digest_hex: &str) {
        let requires = spec
            .locked_requires
            .iter()
            .map(|r| format!("\"{r}\""))
            .collect::<Vec<_>>()
            .join(", ");
        self.entries.push(format!(
            "\n[[plugins]]\nid = \"{}\"\nkind = \"{}\"\nversion = \"{}\"\nslopvac_api = {}\nsource = \"dist/{}.tar.gz\"\ndigest = \"sha256:{}\"\nrequires = [{requires}]\n",
            spec.id,
            spec.locked_kind,
            spec.version,
            spec.locked_api,
            spec.id,
            digest_hex,
        ));
    }

    fn lock(&self) -> Lockfile {
        Lockfile::parse(&format!("schema_version = 3\n{}", self.entries.concat())).unwrap()
    }

    fn load(&self, requested: &[&str]) -> Result<Vec<LoadedPlugin>, SyncedError> {
        self.load_trusting(requested, NO_TRUST)
    }

    fn load_trusting(
        &self,
        requested: &[&str],
        trust: &dyn TrustQuery,
    ) -> Result<Vec<LoadedPlugin>, SyncedError> {
        load_synced(
            &ids(requested),
            &self.lock(),
            self.tmp.path(),
            &self.store(),
            trust,
            &KeyPolicy::default(),
            &no_list(),
            &no_floors(),
        )
    }
}

/// A `.tar.gz` of the files under `root`, in path order.
fn targz_of_dir(root: &Path) -> Vec<u8> {
    use std::io::Write as _;
    fn walk(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, base, out);
            } else {
                out.push(path.strip_prefix(base).unwrap().to_path_buf());
            }
        }
    }
    let mut files = Vec::new();
    walk(root, root, &mut files);
    files.sort();
    let mut tar = tar::Builder::new(Vec::new());
    for rel in files {
        let bytes = fs::read(root.join(&rel)).unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, &rel, bytes.as_slice())
            .unwrap();
    }
    // Stored, not compressed: the fixtures hold huge repeated files that the ratio limit refuses.
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::none());
    gz.write_all(&tar.into_inner().unwrap()).unwrap();
    gz.finish().unwrap()
}

fn ids(requested: &[&str]) -> Vec<PluginId> {
    requested
        .iter()
        .map(|r| PluginId::new(*r).unwrap())
        .collect()
}

fn loaded_ids(plugins: &[LoadedPlugin]) -> Vec<String> {
    plugins
        .iter()
        .map(|p| p.manifest().id.as_str().to_owned())
        .collect()
}

/// Make a tree writable again and change a file, as an attacker with the user's rights could.
fn tamper(tree: &Path) {
    let file = tree.join("slopvac-plugin.toml");
    let mut text = fs::read_to_string(&file).unwrap();
    text.push_str("# changed\n");
    fs::write(file, text).unwrap();
}

#[test]
fn a_listed_plugin_loads_after_the_plugins_it_requires() {
    let mut w = World::new();
    w.install(&Spec::new("top").requires("mid"));
    w.install(&Spec::new("mid").requires("base"));
    w.install(&Spec::new("base"));

    let plugins = w.load(&["top"]).unwrap();

    assert_eq!(loaded_ids(&plugins), ["base", "mid", "top"]);
}

#[test]
fn a_plugin_two_plugins_require_loads_once() {
    let mut w = World::new();
    w.install(&Spec::new("a").requires("shared"));
    w.install(&Spec::new("b").requires("shared"));
    w.install(&Spec::new("shared"));

    let plugins = w.load(&["a", "b"]).unwrap();

    assert_eq!(loaded_ids(&plugins), ["shared", "a", "b"]);
}

#[test]
fn a_data_plugin_loads_the_rule_file_its_hash_covered_not_the_one_on_disk() {
    let mut w = World::new();
    let tree = w.install(&Spec::new("acme").rules(&["alpha"]));
    // After the file is hashed, the file on disk gains two rules. A load that opened it a second
    // time would see three rules; the load keeps the one rule the hash covered.
    let swapped = Spec::new("acme").rules(&["alpha", "beta", "gamma"]);
    let replacement = swapped
        .files
        .iter()
        .find(|(name, _)| *name == "categories/c.json")
        .map(|(_, text)| text.clone())
        .unwrap();
    let mut seen = Vec::new();
    let mut swap = |rel: &str, path: &Path| {
        seen.push(rel.to_owned());
        if rel == "categories/c.json" {
            fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
            fs::write(path, &replacement).unwrap();
        }
    };

    let plugins = slopvac_plugin_loader::load_synced_observed(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &mut Budget::default(),
        &mut swap,
    )
    .unwrap();

    assert!(seen.iter().any(|r| r == "categories/c.json"), "{seen:?}");
    assert_eq!(
        fs::read_to_string(tree.join("categories/c.json")).unwrap(),
        replacement
    );
    assert_eq!(plugins[0].rules().len(), 1);
}

#[test]
fn a_tampered_plugin_tree_fails_the_load_with_a_typed_error() {
    let mut w = World::new();
    let tree = w.install(&Spec::new("acme"));
    tamper(&tree);
    let before = tree_contents(&tree);

    let err = w.load(&["acme"]).unwrap_err();

    assert!(matches!(err, SyncedError::Tampered { .. }), "{err}");
    assert_eq!(err.code(), Some("plugin-tampered"));
    // A load removes nothing: every entry of the tree is still there, byte for byte.
    assert_eq!(tree_contents(&tree), before, "a load changed the tree");
}

/// One entry of a tree, read without following links.
#[derive(Debug, PartialEq, Eq)]
enum Entry {
    File(Vec<u8>),
    Dir,
    Link(PathBuf),
}

/// Every entry under `dir` by relative path. A link is recorded with its target and never
/// followed, so swapping a file for a link to the same bytes shows.
fn tree_contents(dir: &Path) -> std::collections::BTreeMap<PathBuf, Entry> {
    let mut out = std::collections::BTreeMap::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in fs::read_dir(&current).unwrap() {
            let path = entry.unwrap().path();
            let rel = path.strip_prefix(dir).unwrap().to_path_buf();
            let kind = fs::symlink_metadata(&path).unwrap().file_type();
            if kind.is_symlink() {
                out.insert(rel, Entry::Link(fs::read_link(&path).unwrap()));
            } else if kind.is_dir() {
                out.insert(rel, Entry::Dir);
                pending.push(path);
            } else {
                out.insert(rel, Entry::File(fs::read(&path).unwrap()));
            }
        }
    }
    out
}

/// The one cached archive that `install` left in the store.
fn only_blob(w: &World) -> PathBuf {
    let mut blobs = fs::read_dir(w.tmp.path().join("store/blobs")).unwrap();
    let blob = blobs.next().unwrap().unwrap().path();
    assert!(blobs.next().is_none(), "more than one cached archive");
    blob
}

#[test]
fn a_link_planted_in_an_installed_tree_is_a_store_failure_and_not_tampering() {
    let mut w = World::new();
    let tree = w.install(&Spec::new("acme"));
    std::os::unix::fs::symlink("slopvac-plugin.toml", tree.join("link")).unwrap();

    let err = w.load(&["acme"]).unwrap_err();

    assert!(matches!(err, SyncedError::StoreUnreadable { .. }), "{err}");
    assert_eq!(err.code(), Some("plugin-store-unreadable"));
}

/// The project directory `plugins/acme` of the data plugin `acme`, with its manifest and the
/// sparse file `big.bin` that brings the tree to `tree_bytes` bytes, and its lock entry.
fn in_place_data_plugin_of(w: &mut World, tree_bytes: u64) -> PathBuf {
    let spec = Spec::new("acme");
    let dir = w.tmp.path().join("plugins/acme");
    fs::create_dir_all(&dir).unwrap();
    let manifest = spec.manifest();
    fs::write(dir.join("slopvac-plugin.toml"), &manifest).unwrap();
    let big = dir.join("big.bin");
    fs::File::create(&big)
        .unwrap()
        .set_len(tree_bytes - manifest.len() as u64)
        .unwrap();
    w.entries.push(
        "\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         source = \"plugins/acme\"\n"
            .to_owned(),
    );
    big
}

/// A data plugin read in place from a project directory is read in one pass under the load's
/// 32 MiB cap, not first walked under the 256 MiB budget of extraction: a file over the cap, or
/// past both, is `plugin-too-large` (policies.md, section 1.9), and the pass refuses it from its
/// size without opening it, so the big file has no read permission (bead slopvac-8l4.9.238). The
/// file is over the cap on its own, so the refusal does not depend on the order in which the walk
/// visits the directory. A process that opens the file anyway, such as root, could not tell an
/// open from none, so the test skips there with a message rather than pass without checking.
#[rstest]
#[case::over_the_load_cap((32 << 20) + 4096)]
#[case::past_the_extraction_budget((256 << 20) + 1)]
fn an_in_place_data_plugin_with_a_file_over_the_load_cap_is_too_large_and_it_is_not_opened(
    #[case] tree_bytes: u64,
) {
    use std::os::unix::fs::PermissionsExt as _;
    let mut w = World::new();
    let big = in_place_data_plugin_of(&mut w, tree_bytes);
    assert!(fs::metadata(&big).unwrap().len() > 32 << 20);
    fs::set_permissions(&big, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&big).is_ok() {
        eprintln!("skipped: needs a user that file permissions apply to, not root");
        return;
    }

    let err = w.load(&["acme"]).unwrap_err();

    fs::set_permissions(&big, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(err.code(), Some("plugin-too-large"), "{err}");
    assert_eq!(
        err.to_string(),
        "the installed tree of plugin `acme` is over the 33554432 byte limit for a load"
    );
}

/// A data plugin read in place whose files are each under the load's 32 MiB cap but together one
/// byte over it is `plugin-too-large`. The walk may read the big file before it reaches the
/// manifest, so the file is readable.
#[test]
fn an_in_place_data_plugin_one_byte_over_the_load_cap_is_too_large() {
    let mut w = World::new();
    in_place_data_plugin_of(&mut w, (32 << 20) + 1);

    let err = w.load(&["acme"]).unwrap_err();

    assert_eq!(err.code(), Some("plugin-too-large"), "{err}");
    assert_eq!(
        err.to_string(),
        "the installed tree of plugin `acme` is over the 33554432 byte limit for a load"
    );
}

/// A data plugin read in place whose tree is exactly the load's 32 MiB cap loads: the cap is the
/// most a tree may hold, not the first size refused.
#[test]
fn an_in_place_data_plugin_at_the_load_cap_loads() {
    let mut w = World::new();
    in_place_data_plugin_of(&mut w, 32 << 20);

    let plugins = w.load(&["acme"]).unwrap();

    assert_eq!(plugins.len(), 1);
    assert_eq!(plugins[0].manifest().id.as_str(), "acme");
}

/// The check that `plugins trust` runs before it records a directory plugin reads the tree it is
/// given, through the handle that the walk from the project root opened, and never opens the path
/// again: after the path is pointed at another directory, the tree that was opened still decides
/// (bead slopvac-8l4.9.238). The check takes no path, so it has nothing to open.
#[test]
fn the_data_check_reads_the_opened_tree_and_never_the_path_again() {
    let mut w = World::new();
    let plugins = w.tmp.path().join("plugins");
    let write = |dir: &Path, spec: &Spec| {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("slopvac-plugin.toml"), spec.manifest()).unwrap();
    };
    let valid = Spec::new("acme");
    let other_version = Spec {
        version: "9.9.9",
        ..Spec::new("acme")
    };
    write(&plugins.join("acme"), &other_version);
    w.entries.push(
        "\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         source = \"plugins/acme\"\n"
            .to_owned(),
    );
    let lock = w.lock();
    let plugin = &lock.plugins()[0];
    let opened = |w: &World| {
        w.store()
            .installed_tree(
                w.tmp.path(),
                plugin,
                slopvac_plugins::extract::Limits::default(),
            )
            .unwrap()
            .unwrap()
    };
    let refused = opened(&w);
    fs::rename(plugins.join("acme"), plugins.join("moved")).unwrap();
    write(&plugins.join("acme"), &valid);
    let accepted = opened(&w);

    let err = check_installed_data(plugin, &refused).unwrap_err();
    let checked = check_installed_data(plugin, &accepted);

    assert_eq!(err.code(), Some("plugin-manifest-mismatch"), "{err}");
    assert_eq!(checked.ok(), Some(()));
    // The check takes the tree and nothing it could open a directory from.
    let _: fn(
        &slopvac_plugins::lock::LockedPlugin,
        &slopvac_plugins::sync::VerifiedTree,
    ) -> Result<(), SyncedError> = check_installed_data;
}

/// A tree over the cap is refused before any file is parsed, and the message names the tree.
#[test]
fn a_data_plugin_tree_over_32_mib_says_the_installed_tree_is_too_large() {
    let mut w = World::new();
    let tree = w.install(&Spec::new("acme"));
    fs::write(tree.join("big.bin"), vec![0_u8; (32 << 20) + 1]).unwrap();

    let err = w.load(&["acme"]).unwrap_err();

    assert_eq!(err.code(), Some("plugin-too-large"));
    assert_eq!(
        err.to_string(),
        "the installed tree of plugin `acme` is over the 33554432 byte limit for a load"
    );
}

/// A data plugin's manifest counts against the tree budget like any other file, so when a
/// payload of exactly 32 MiB is visited first and a small manifest then crosses the budget, the
/// tree is over, never the manifest (policies.md, section 1.9).
#[test]
fn a_data_plugin_manifest_that_crosses_the_tree_budget_says_the_tree_is_too_large() {
    let mut w = World::new();
    let tree = w.install(&Spec::new("acme"));
    write_before_the_manifest(&tree, &vec![0_u8; 32 << 20]);

    let err = w.load(&["acme"]).unwrap_err();

    assert_eq!(err.code(), Some("plugin-too-large"));
    assert_eq!(
        err.to_string(),
        "the installed tree of plugin `acme` is over the 33554432 byte limit for a load"
    );
}

/// Write `bytes` to a new file of `tree` that the walk visits before the manifest, the tree's
/// only other file. The walk takes the directory's own order, so this tries a few names, and
/// writes the manifest again for a directory that lists newer entries last.
fn write_before_the_manifest(tree: &Path, bytes: &[u8]) {
    let manifest = tree.join("slopvac-plugin.toml");
    let text = fs::read(&manifest).unwrap();
    let order = || -> Vec<String> {
        fs::read_dir(tree)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect()
    };
    for i in 0..64 {
        let name = format!("payload-{i}.bin");
        fs::write(tree.join(&name), bytes).unwrap();
        for _ in 0..2 {
            if order() == [name.as_str(), "slopvac-plugin.toml"] {
                return;
            }
            fs::remove_file(&manifest).unwrap();
            fs::write(&manifest, &text).unwrap();
        }
        fs::remove_file(tree.join(&name)).unwrap();
    }
    panic!("no payload name the directory lists before the manifest");
}
/// 32 MiB cap of a data plugin's tree is hashed as a stream, never kept, and the plugin loads.
#[test]
fn heavy_a_code_plugin_whose_program_is_over_32_mib_loads() {
    let mut w = World::new();
    let mut spec = code_plugin(&["a"]);
    spec.raw_files
        .push(("bin/program", vec![0_u8; (32 << 20) + 1]));
    let tree = w.install(&spec);
    let record = Recorded::trusting(
        "acme",
        &tree,
        tree_hash_as(&tree, slopvac_plugins::extract::ExecSource::Modes).unwrap(),
    );

    let plugins = w.load_trusting(&["acme"], &record).unwrap();

    assert_eq!(loaded_ids(&plugins), ["acme"]);
}

/// A code plugin's manifest has its own 1 MiB capture cap (policies.md, section 1.9). At the
/// cap the load keeps it and the manifest parser decides; one byte over, the load refuses it as
/// too large and names the manifest.
#[rstest]
#[case::at_the_cap(0)]
#[case::one_byte_over(1)]
fn a_code_plugin_manifest_is_capped_at_1_mib(#[case] over: usize) {
    let mut w = World::new();
    let mut spec = code_plugin(&["a"]);
    let mut manifest = spec.manifest().into_bytes();
    manifest.push(b'#');
    manifest.resize((1 << 20) + over - 1, b' ');
    manifest.push(b'\n');
    spec.raw_files.push(("slopvac-plugin.toml", manifest));
    let tree = w.install(&spec);
    let record = Recorded::trusting(
        "acme",
        &tree,
        tree_hash_as(&tree, slopvac_plugins::extract::ExecSource::Modes).unwrap(),
    );

    let err = w.load_trusting(&["acme"], &record).unwrap_err();

    if over == 0 {
        assert_ne!(err.code(), Some("plugin-too-large"), "{err}");
    } else {
        assert_eq!(err.code(), Some("plugin-too-large"), "{err}");
        assert_eq!(
            err.to_string(),
            "the manifest `slopvac-plugin.toml` of plugin `acme` is over the 1048576 byte limit for a load"
        );
    }
}

/// A file of a code plugin over the rule-file cap is not kept, and a `provides` entry that names
/// it is refused as too large for its kind, as a read of its bytes would be.
#[test]
fn a_code_plugin_category_over_the_rule_file_cap_is_refused_as_too_large() {
    let mut w = World::new();
    let mut spec = code_plugin(&["a"]);
    spec.provides = "categories = [\"categories/c.json\", \"categories/big.json\"]".into();
    let cap = usize::try_from(slopvac_rules::MAX_RULE_FILE_BYTES).unwrap();
    spec.raw_files
        .push(("categories/big.json", vec![b' '; cap + 1]));
    let tree = w.install(&spec);
    let record = Recorded::trusting(
        "acme",
        &tree,
        tree_hash_as(&tree, slopvac_plugins::extract::ExecSource::Modes).unwrap(),
    );

    let err = w.load_trusting(&["acme"], &record).unwrap_err();

    assert_eq!(err.code(), Some("rules-file-too-large"), "{err}");
}

#[test]
fn a_swapped_cached_archive_is_tampering_and_a_load_leaves_it_in_place() {
    let mut w = World::new();
    w.install(&Spec::new("acme"));
    let blob = only_blob(&w);
    fs::write(&blob, b"swapped").unwrap();

    let err = w.load(&["acme"]).unwrap_err();

    assert!(matches!(err, SyncedError::Tampered { .. }), "{err}");
    assert_eq!(err.code(), Some("plugin-tampered"));
    assert_eq!(
        fs::read(&blob).unwrap(),
        b"swapped",
        "a load deleted the blob"
    );
}

#[test]
fn an_unreadable_cached_archive_is_a_store_failure_and_not_a_missing_plugin() {
    let mut w = World::new();
    w.install(&Spec::new("acme"));
    let blob = only_blob(&w);
    fs::set_permissions(&blob, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
    if fs::File::open(&blob).is_ok() {
        return; // the test runs with rights that ignore modes
    }

    let err = w.load(&["acme"]).unwrap_err();

    assert!(matches!(err, SyncedError::StoreUnreadable { .. }), "{err}");
    assert_eq!(err.code(), Some("plugin-store-unreadable"));
}

#[test]
fn a_tampered_dependency_stops_the_load_of_the_plugin_that_requires_it() {
    let mut w = World::new();
    w.install(&Spec::new("top").requires("base"));
    let tree = w.install(&Spec::new("base"));
    tamper(&tree);

    let err = w.load(&["top"]).unwrap_err();

    assert!(
        matches!(err, SyncedError::Tampered { ref id } if id == "base"),
        "{err}"
    );
}

#[rstest]
#[case::listed_plugin(&["ghost"])]
#[case::required_plugin(&["top"])]
fn a_plugin_the_lock_does_not_pin_is_refused(#[case] request: &[&str]) {
    let mut w = World::new();
    w.install(&Spec::new("top").requires("ghost"));

    let err = w.load(request).unwrap_err();

    assert!(
        matches!(err, SyncedError::NotLocked { ref id } if id == "ghost"),
        "{err}"
    );
    assert_eq!(err.code(), Some("plugin-not-locked"));
}

#[test]
fn a_plugin_in_the_store_but_not_in_the_lock_is_not_loaded() {
    let mut w = World::new();
    w.install(&Spec::new("acme"));
    let lock = Lockfile::parse("schema_version = 3\nplugins = []\n").unwrap();

    let err = load_synced(
        &ids(&["acme"]),
        &lock,
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
    )
    .unwrap_err();

    assert!(matches!(err, SyncedError::NotLocked { .. }), "{err}");
}

#[test]
fn a_locked_plugin_with_no_stored_tree_is_not_installed() {
    let mut w = World::new();
    w.lock_entry(&Spec::new("acme"));

    let err = w.load(&["acme"]).unwrap_err();

    assert!(matches!(err, SyncedError::NotInstalled { .. }), "{err}");
    assert_eq!(err.code(), Some("plugin-not-installed"));
}

#[test]
fn a_requires_cycle_is_an_error_that_names_the_cycle() {
    let mut w = World::new();
    w.install(&Spec::new("a").requires("b"));
    w.install(&Spec::new("b").requires("c"));
    w.install(&Spec::new("c").requires("a"));

    let err = w.load(&["a"]).unwrap_err();

    assert!(
        matches!(&err, SyncedError::RequiresCycle { cycle } if cycle == &["a", "b", "c", "a"]),
        "{err}"
    );
    assert!(err.to_string().ends_with("a -> b -> c -> a"), "{err}");
    assert_eq!(err.code(), Some("plugin-requires-cycle"));
}

#[test]
fn a_plugin_that_requires_itself_is_a_cycle() {
    let mut w = World::new();
    w.install(&Spec::new("a").requires("a"));

    let err = w.load(&["a"]).unwrap_err();

    assert!(
        matches!(&err, SyncedError::RequiresCycle { cycle } if cycle == &["a", "a"]),
        "{err}"
    );
}

#[test]
fn a_manifest_that_differs_from_its_lock_entry_is_refused() {
    // The lock pins 1.0.0; the tree behind its digest says 1.1.0.
    let mut w = World::new();
    w.install(&Spec {
        version: "1.1.0",
        ..Spec::new("acme")
    });
    w.entries = w
        .entries
        .iter()
        .map(|e| e.replace("version = \"1.1.0\"", "version = \"1.0.0\""))
        .collect();

    let err = w.load(&["acme"]).unwrap_err();

    assert!(
        matches!(
            err,
            SyncedError::ManifestMismatch {
                field: "version",
                ..
            }
        ),
        "{err}"
    );
}

/// The lock keeps the ids that the manifest requires. A lock entry that lists other ids is
/// refused, naming `requires`.
#[rstest]
#[case::manifest_requires_more(vec![("base", ">=1")], vec![])]
#[case::lock_requires_more(vec![], vec!["base"])]
fn a_lock_entry_whose_requires_differ_from_the_manifest_is_refused(
    #[case] requires: Vec<(&'static str, &'static str)>,
    #[case] locked_requires: Vec<&'static str>,
) {
    let mut w = World::new();
    w.install(&Spec::new("base"));
    w.install(&Spec {
        requires,
        locked_requires,
        ..Spec::new("top")
    });

    let err = w.load(&["top"]).unwrap_err();

    assert!(
        matches!(
            err,
            SyncedError::ManifestMismatch {
                ref id,
                field: "requires"
            } if id == "top"
        ),
        "{err}"
    );
    assert_eq!(err.code(), Some("plugin-manifest-mismatch"));
}

#[rstest]
#[case::data_locked_code_installed("data", "code")]
#[case::code_locked_data_installed("code", "data")]
fn a_manifest_kind_that_differs_from_its_lock_entry_is_refused(
    #[case] locked_kind: &'static str,
    #[case] kind: &'static str,
) {
    let mut w = World::new();
    w.install(&Spec {
        kind,
        locked_kind,
        ..Spec::new("acme")
    });

    let err = w.load(&["acme"]).unwrap_err();

    assert!(
        matches!(
            err,
            SyncedError::ManifestMismatch {
                ref id,
                field: "kind"
            } if id == "acme"
        ),
        "{err}"
    );
    assert_eq!(err.code(), Some("plugin-manifest-mismatch"));
}

#[rstest]
#[case::data_locked_code_installed("data", "code")]
#[case::code_locked_data_installed("code", "data")]
fn a_manifest_kind_that_differs_from_its_lock_entry_is_refused_before_any_file_compiles(
    #[case] locked_kind: &'static str,
    #[case] kind: &'static str,
) {
    // The pattern does not compile. A load that compiled the files first would report that.
    let mut w = World::new();
    w.install(&Spec {
        kind,
        locked_kind,
        ..Spec::new("acme").rules(&["("])
    });

    let err = w.load(&["acme"]).unwrap_err();

    assert!(
        matches!(err, SyncedError::ManifestMismatch { field: "kind", .. }),
        "{err}"
    );
}

/// The bytes a load of `spec` reads: its manifest and each file it ships.
fn bytes_of(spec: &Spec) -> u64 {
    let files: usize = spec.files.iter().map(|(_, text)| text.len()).sum();
    (spec.manifest().len() + files) as u64
}

#[rstest]
#[case::rules(|_: &Spec, l: &mut Limits| l.run_rules = 1)]
#[case::bytes(|next: &Spec, l: &mut Limits| l.run_bytes = bytes_of(next))]
fn a_manifest_kind_that_differs_from_its_lock_entry_charges_nothing_to_the_run_budget(
    #[case] fit: fn(&Spec, &mut Limits),
) {
    let mut w = World::new();
    w.install(&Spec {
        kind: "code",
        locked_kind: "data",
        ..Spec::new("acme").rules(&["a"])
    });
    let next = Spec::new("next").rules(&["b"]);
    w.install(&next);
    // The run budget holds `next` alone, so any charge for `acme` leaves too little for it.
    let mut budget = Budget::new(small(|l| fit(&next, l)));

    let refused = load_synced_within(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &mut budget,
    );
    let loaded = load_synced_within(
        &ids(&["next"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &mut budget,
    );

    assert!(
        matches!(
            refused,
            Err(SyncedError::ManifestMismatch { field: "kind", .. })
        ),
        "{refused:?}"
    );
    assert_eq!(loaded_ids(&loaded.unwrap()), ["next"]);
}

/// A code plugin `acme` with one rule for each pattern.
fn code_plugin(patterns: &[&str]) -> Spec {
    Spec {
        kind: "code",
        locked_kind: "code",
        ..Spec::new("acme").rules(patterns)
    }
}

/// A data plugin's rules change lint results, so its content hash needs trust too
/// (plugins.md, section 5): with no record, the load refuses it before any file compiles.
#[test]
fn a_data_plugin_without_trust_is_refused_before_any_file_compiles() {
    let mut w = World::new();
    w.install(&Spec::new("acme").rules(&["("]));

    let err = w
        .load_trusting(&["acme"], &Recorded::nothing())
        .unwrap_err();

    assert!(
        matches!(
            &err,
            SyncedError::Untrusted { id, configured: Some(listed) }
                if id == "acme" && listed.as_str() == "acme"
        ),
        "{err:?}"
    );
    assert_eq!(err.code(), Some("plugin-untrusted"));
    assert!(
        err.to_string().ends_with("`slopvac plugins trust acme`"),
        "a listed plugin's refusal names its trust command: {err}"
    );
}

/// A plugin that the config does not list but a listed plugin requires is refused when it has no
/// trust, and the refusal names no trust command: the user did not ask for that plugin.
#[test]
fn an_untrusted_dependency_is_refused_without_naming_a_trust_command() {
    let mut w = World::new();
    let root = w.install(&Spec::new("app").requires("base").rules(&["alpha"]));
    w.install(&Spec::new("base").rules(&["beta"]));
    let tree = tree_hash_as(&root, slopvac_plugins::extract::ExecSource::Modes).unwrap();
    let record = Recorded {
        data: false,
        ..Recorded::trusting("app", &root, tree)
    };

    let err = w.load_trusting(&["app"], &record).unwrap_err();

    assert!(
        matches!(&err, SyncedError::Untrusted { id, configured: None } if id == "base"),
        "{err:?}"
    );
    assert_eq!(err.code(), Some("plugin-untrusted"));
    let text = err.to_string();
    assert!(text.contains("base"), "{text}");
    assert!(!text.contains("plugins trust"), "{text}");
}

/// A data plugin whose content hash is trusted at its installed root loads its rules.
#[test]
fn a_data_plugin_trusted_at_its_tree_hash_loads() {
    let mut w = World::new();
    let root = w.install(&Spec::new("acme").rules(&["alpha"]));
    let tree = tree_hash_as(&root, slopvac_plugins::extract::ExecSource::Modes).unwrap();
    let record = Recorded {
        data: false,
        ..Recorded::trusting("acme", &root, tree)
    };

    let plugins = w.load_trusting(&["acme"], &record).unwrap();

    assert_eq!(loaded_ids(&plugins), ["acme"]);
}

/// A store that cannot answer for a data plugin refuses it, as for a code plugin.
#[test]
fn a_data_plugin_whose_store_cannot_answer_is_refused() {
    let mut w = World::new();
    w.install(&Spec::new("acme").rules(&["alpha"]));
    let failing = Recorded {
        data: false,
        ..Recorded::failing()
    };

    let err = w.load_trusting(&["acme"], &failing).unwrap_err();

    assert!(matches!(err, SyncedError::TrustUnchecked { .. }), "{err:?}");
}

/// What the trust store records for `acme` in each refusal case. Only `Untrusted` is one.
fn untrusted_record(trust: &Trust, _root: &Path) -> Recorded {
    match trust {
        Trust::Untrusted => Recorded::none(),
        other => panic!("{other:?} is not a refusal"),
    }
}

fn refused_for_trust(err: &SyncedError, trust: &Trust) -> bool {
    match (err, trust) {
        (SyncedError::Untrusted { id, .. }, Trust::Untrusted) => id == "acme",
        _ => false,
    }
}

#[rstest]
#[case::untrusted(Trust::Untrusted, "plugin-untrusted")]
fn a_code_plugin_without_trust_for_its_tree_contributes_no_rule(
    #[case] trust: Trust,
    #[case] code: &str,
) {
    let mut w = World::new();
    let root = w.install(&code_plugin(&["a"]));

    let err = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        &untrusted_record(&trust, &root),
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap_err();

    assert!(refused_for_trust(&err, &trust), "{err:?}");
    assert_eq!(err.code(), Some(code));
}

#[rstest]
#[case::untrusted(Trust::Untrusted)]
fn a_code_plugin_without_trust_is_refused_before_any_file_compiles(#[case] trust: Trust) {
    // The pattern does not compile. A load that compiled the files first would report that.
    let mut w = World::new();
    let root = w.install(&code_plugin(&["("]));

    let err = w
        .load_trusting(&["acme"], &untrusted_record(&trust, &root))
        .unwrap_err();

    assert!(refused_for_trust(&err, &trust), "{err:?}");
}

#[rstest]
#[case::untrusted_rules(Trust::Untrusted, |_: &Spec, l: &mut Limits| l.run_rules = 1)]
#[case::untrusted_bytes(Trust::Untrusted, |next: &Spec, l: &mut Limits| l.run_bytes = bytes_of(next))]
fn a_code_plugin_without_trust_charges_nothing_to_the_run_budget(
    #[case] trust: Trust,
    #[case] fit: fn(&Spec, &mut Limits),
) {
    let mut w = World::new();
    let root = w.install(&code_plugin(&["a"]));
    let next = Spec::new("next").rules(&["b"]);
    w.install(&next);
    let record = untrusted_record(&trust, &root);
    // The run budget holds `next` alone, so any charge for `acme` leaves too little for it.
    let mut budget = Budget::new(small(|l| fit(&next, l)));

    let refused = load_synced_within(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        &record,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &mut budget,
    );
    let loaded = load_synced_within(
        &ids(&["next"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        &record,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &mut budget,
    );

    let err = refused.unwrap_err();
    assert!(refused_for_trust(&err, &trust), "{err:?}");
    assert_eq!(loaded_ids(&loaded.unwrap()), ["next"]);
}

#[test]
fn a_code_plugin_trusted_at_its_tree_hash_loads_its_rules() {
    let mut w = World::new();
    let tree = w.install(&code_plugin(&["a", "b"]));
    let record = Recorded::trusting(
        "acme",
        &tree,
        tree_hash_as(&tree, slopvac_plugins::extract::ExecSource::Modes).unwrap(),
    );

    let sets = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        &record,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap()
    .shared_rule_sets();

    let got: Vec<(String, usize)> = sets[1..]
        .iter()
        .map(|s| (s.plugin().to_string(), s.rules().count()))
        .collect();
    assert_eq!(got, [("acme".to_owned(), 2)]);
}

/// Sync makes the native command of an archive executable, and the load derives the same
/// executable set from the cached archive, so the tree that sync extracted is the locked tree.
#[test]
fn a_native_code_plugin_that_sync_extracted_loads() {
    let mut w = World::new();
    let mut spec = code_plugin(&["a"]);
    spec.files.push(("bin/acme", "#!/bin/sh\n".to_owned()));
    let tree = w.install_extracted(&spec);
    let record = Recorded::trusting(
        "acme",
        &tree,
        tree_hash_as(&tree, slopvac_plugins::extract::ExecSource::Modes).unwrap(),
    );

    let loaded = w.load_trusting(&["acme"], &record).unwrap();

    assert_eq!(loaded_ids(&loaded), ["acme"]);
}

#[test]
fn trust_for_one_installation_does_not_cover_the_same_content_at_another_root() {
    let mut first = World::new();
    let trusted_root = first.install(&code_plugin(&["a"]));
    let mut second = World::new();
    let other_root = second.install(&code_plugin(&["a"]));
    assert_ne!(trusted_root, other_root);
    let record = Recorded::trusting(
        "acme",
        &trusted_root,
        tree_hash_as(&trusted_root, slopvac_plugins::extract::ExecSource::Modes).unwrap(),
    );

    let err = second.load_trusting(&["acme"], &record).unwrap_err();

    assert!(refused_for_trust(&err, &Trust::Untrusted), "{err:?}");
    assert_eq!(err.code(), Some("plugin-untrusted"));
}

/// A trust query that trusts every installation and keeps the manifest bytes of each subject.
#[derive(Default)]
struct SeenManifests(std::cell::RefCell<Vec<Vec<u8>>>);

impl TrustQuery for SeenManifests {
    fn trust(&self, subject: &TrustSubject<'_>) -> Result<Trust, TrustQueryError> {
        self.0.borrow_mut().push(subject.manifest_bytes.to_vec());
        Ok(Trust::Trusted)
    }
}

#[test]
fn the_trust_query_sees_the_manifest_bytes_the_hash_covered_not_the_ones_on_disk() {
    let mut w = World::new();
    let spec = code_plugin(&["a"]);
    let captured = spec.manifest();
    w.install(&spec);
    // After the manifest is hashed, the file on disk changes. A load that opened it a second
    // time would hand the query the changed bytes.
    let mut swap = |rel: &str, path: &Path| {
        if rel == "slopvac-plugin.toml" {
            fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
            fs::write(path, format!("{captured}# changed\n")).unwrap();
        }
    };
    let seen = SeenManifests::default();

    slopvac_plugin_loader::load_synced_observed(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        &seen,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &mut Budget::default(),
        &mut swap,
    )
    .unwrap();

    assert_eq!(seen.0.into_inner(), [captured.into_bytes()]);
}

fn refused_for_store_failure(err: &SyncedError) -> bool {
    matches!(
        err,
        SyncedError::TrustUnchecked {
            id,
            source: TrustQueryError::StoreUnreadable,
        } if id == "acme"
    )
}

#[test]
fn a_trust_store_that_cannot_answer_stops_the_load_before_any_file_compiles() {
    // The pattern does not compile. A load that compiled the files first would report that.
    let mut w = World::new();
    w.install(&code_plugin(&["("]));

    let err = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        &Recorded::failing(),
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap_err();

    assert!(refused_for_store_failure(&err), "{err:?}");
    assert_eq!(err.code(), Some("plugins-store-failed"));
}

#[rstest]
#[case::rules(|_: &Spec, l: &mut Limits| l.run_rules = 1)]
#[case::bytes(|next: &Spec, l: &mut Limits| l.run_bytes = bytes_of(next))]
fn a_trust_store_that_cannot_answer_charges_nothing_to_the_run_budget(
    #[case] fit: fn(&Spec, &mut Limits),
) {
    let mut w = World::new();
    w.install(&code_plugin(&["a"]));
    let next = Spec::new("next").rules(&["b"]);
    w.install(&next);
    let failing = Recorded::failing();
    // The run budget holds `next` alone, so any charge for `acme` leaves too little for it.
    let mut budget = Budget::new(small(|l| fit(&next, l)));

    let refused = load_synced_within(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        &failing,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &mut budget,
    );
    let loaded = load_synced_within(
        &ids(&["next"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        &failing,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &mut budget,
    );

    let err = refused.unwrap_err();
    assert!(refused_for_store_failure(&err), "{err:?}");
    assert_eq!(loaded_ids(&loaded.unwrap()), ["next"]);
}

/// A code plugin `acme` whose category file is not JSON.
fn code_plugin_with_unparseable_rules() -> Spec {
    let mut spec = code_plugin(&[]);
    spec.files = vec![("categories/c.json", "{ not json".to_owned())];
    spec
}

#[test]
fn an_unparseable_rule_file_in_a_trusted_code_plugin_is_a_file_error() {
    let mut w = World::new();
    let root = w.install(&code_plugin_with_unparseable_rules());
    let record = Recorded::trusting(
        "acme",
        &root,
        tree_hash_as(&root, slopvac_plugins::extract::ExecSource::Modes).unwrap(),
    );

    let err = w.load_trusting(&["acme"], &record).unwrap_err();

    match err {
        SyncedError::Plugin(PluginLoadError::Rules { problems }) => {
            assert_eq!(problems.len(), 1, "{problems:?}");
            assert_eq!(problems[0].file, "categories/c.json");
            assert!(
                matches!(problems[0].fault, RuleFault::Parse),
                "{problems:?}"
            );
        }
        other => panic!("{other:?}"),
    }
}

/// A misspelled optional rule key keeps its line, its column and the nearest valid key, and
/// the refusal text leaves out the key as written.
#[test]
fn a_misspelled_rule_key_in_a_plugin_keeps_its_column_and_the_nearest_key() {
    let mut w = World::new();
    let mut spec = code_plugin(&[]);
    spec.files = vec![(
        "categories/c.json",
        "{\n  \"schema_version\": 3,\n  \"id\": \"c\",\n  \"title\": \"T\",\n  \"description\": \"D\",\n  \"rules\": [\n    {\n      \"id\": \"r\",\n      \"name\": \"N\",\n      \"message\": \"M\",\n        \"severty\": \"warning\",\n      \"match\": {\"kind\": \"tokens\", \"tokens\": [\"x\"]},\n      \"citation\": {\"source\": \"s\"}\n    }\n  ]\n}\n"
            .to_owned(),
    )];
    let root = w.install(&spec);
    let record = Recorded::trusting(
        "acme",
        &root,
        tree_hash_as(&root, slopvac_plugins::extract::ExecSource::Modes).unwrap(),
    );

    let err = w.load_trusting(&["acme"], &record).unwrap_err();

    match &err {
        SyncedError::Plugin(PluginLoadError::Rules { problems }) => {
            assert_eq!(problems.len(), 1, "{problems:?}");
            assert_eq!(
                (problems[0].line, problems[0].column),
                (Some(11), Some(9)),
                "{problems:?}"
            );
            assert_eq!(
                problems[0].fault,
                RuleFault::UnknownKey {
                    nearest: Some("severity".to_owned())
                }
            );
            assert_eq!(
                problems[0].to_string(),
                "categories/c.json:11:9: a key is not one the schema defines; the nearest valid key is `severity`"
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(!err.to_string().contains("severty"), "{err}");
}

#[rstest]
#[case::untrusted(Trust::Untrusted)]
fn a_code_plugin_without_trust_is_refused_before_its_rule_file_parses(#[case] trust: Trust) {
    let mut w = World::new();
    let root = w.install(&code_plugin_with_unparseable_rules());

    let err = w
        .load_trusting(&["acme"], &untrusted_record(&trust, &root))
        .unwrap_err();

    assert!(refused_for_trust(&err, &trust), "{err:?}");
}

/// A data plugin that the user trusted loads its rules; [`NO_TRUST`] trusts every data plugin.
#[test]
fn a_trusted_data_plugin_loads_its_rules() {
    let mut w = World::new();
    w.install(&Spec::new("acme").rules(&["a"]));

    let sets = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap()
    .shared_rule_sets();

    let got: Vec<(String, usize)> = sets[1..]
        .iter()
        .map(|s| (s.plugin().to_string(), s.rules().count()))
        .collect();
    assert_eq!(got, [("acme".to_owned(), 1)]);
}

#[test]
fn a_required_version_the_lock_does_not_provide_is_refused() {
    let mut w = World::new();
    let spec = Spec {
        requires: vec![("base", ">=2")],
        locked_requires: vec!["base"],
        ..Spec::new("top")
    };
    w.install(&spec);
    w.install(&Spec::new("base"));

    let err = w.load(&["top"]).unwrap_err();

    assert!(matches!(err, SyncedError::RequirementUnmet { .. }), "{err}");
    assert_eq!(err.code(), Some("plugin-requirement-unmet"));
}

#[test]
fn a_synced_plugin_registers_its_taggers_after_the_core_ones() {
    let mut w = World::new();
    let mut spec = Spec::new("acme");
    spec.provides = "taggers = [\"taggers/t.yaml\"]".into();
    spec.files.push((
        "taggers/t.yaml",
        "schema_version: 3\nid: t\ntag: acme-tag\nmatch:\n  - pattern: 'a'\n".to_owned(),
    ));
    w.install(&spec);

    let plugins = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap();

    let ids: Vec<&str> = plugins.taggers().map(|t| t.id.as_str()).collect();
    assert_eq!(ids.len(), Plugins::core().unwrap().taggers().count() + 1);
    assert_eq!(ids.last(), Some(&"t"));

    // The run's registry holds the engine's built-in taggers, then the plugin's, by bare id.
    let registry = plugins.tag_registry().unwrap();
    let built_in = slopvac_context::builtin_registry().unwrap();
    let mut expected = built_in.ids();
    expected.push("t");
    assert_eq!(registry.ids(), expected);
    assert!(registry.emitted_tags().contains(&"acme-tag"));
}

/// A run over the core alone gets the engine's built-in taggers.
#[test]
fn the_core_alone_gives_the_built_in_taggers() {
    let plugins = Plugins::core().unwrap();

    assert_eq!(
        plugins.tag_registry().unwrap().ids(),
        slopvac_context::builtin_registry().unwrap().ids()
    );
}

// Policies section 1.9: an authored tagger pattern over 8,192 bytes is refused with the code
// `tagger-pattern-too-long`, whichever plugin supplies it. The text names the length and the cap.
#[test]
fn a_synced_tagger_over_the_pattern_cap_is_refused() {
    let mut w = World::new();
    let mut spec = Spec::new("acme");
    spec.provides = "taggers = [\"taggers/t.yaml\"]".into();
    spec.files.push((
        "taggers/t.yaml",
        format!(
            "schema_version: 3\nid: t\ntag: acme-tag\nmatch:\n  - pattern: '{}'\n",
            "a".repeat(8_193)
        ),
    ));
    w.install(&spec);

    let err = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap_err();

    assert_eq!(err.code(), Some("tagger-pattern-too-long"), "{err}");
    assert!(
        err.to_string()
            .ends_with("pattern is 8193 bytes, over the 8192-byte limit"),
        "{err}"
    );
}

#[test]
fn a_bare_genre_name_that_a_synced_plugin_shares_with_the_core_is_ambiguous() {
    let mut w = World::new();
    w.install(&Spec::new("acme").genre("consumer", "profile: strict\n"));
    let plugins = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap();
    let at = Reference::new("docs/config.toml", 4, 9);

    let err = plugins.resolve_genre("consumer", &at).unwrap_err();

    let shown = err.to_string();
    assert_eq!(err.code(), Some("plugin-name-ambiguous"));
    assert!(
        shown.starts_with("plugin-name-ambiguous at docs/config.toml:4:9: "),
        "{shown}"
    );
    assert!(
        shown.contains("`acme:consumer`") && shown.contains("`core:consumer`"),
        "{shown}"
    );
}

#[test]
fn a_qualified_genre_name_resolves_to_the_plugin_that_supplies_it() {
    let mut w = World::new();
    w.install(&Spec::new("acme").genre("consumer", "rules:\n  r: \"off\"\n"));
    let plugins = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap();
    let at = Reference::new("docs/config.toml", 4, 9);

    let (spec, from) = plugins.resolve_genre("acme:consumer", &at).unwrap();

    assert_eq!(
        (spec.id.as_str(), from.plugin.as_str()),
        ("consumer", "acme")
    );
    let chain = plugins.genre_chain("acme:consumer");
    assert!(
        chain
            .iter()
            .flatten()
            .any(|s| s.path == ["rules", "acme:r"] && s.value == "off"),
        "{chain:?}"
    );
}

#[test]
fn a_bare_genre_name_only_a_synced_plugin_defines_resolves() {
    let mut w = World::new();
    w.install(&Spec::new("acme").genre("memo", ""));
    let plugins = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap();

    let (_, from) = plugins
        .resolve_genre("memo", &Reference::new("c.toml", 1, 1))
        .unwrap();

    assert_eq!(from.plugin.as_str(), "acme");
}

proptest! {
    /// Whatever acyclic requirements the lock holds, a plugin loads after every plugin it requires,
    /// and each plugin loads once.
    #[test]
    fn nightly_dependencies_always_load_before_their_dependents(
        edges in proptest::collection::vec(proptest::collection::vec(any::<bool>(), 5), 5),
        request in proptest::sample::subsequence(vec![0usize, 1, 2, 3, 4], 1..=5),
        shuffle in any::<proptest::sample::Index>(),
    ) {
        const NAMES: [&str; 5] = ["p0", "p1", "p2", "p3", "p4"];
        let mut w = World::new();
        // Plugin i may require plugin j only when j < i, so the graph has no cycle.
        let required = |i: usize| -> Vec<&'static str> {
            (0..i).filter(|&j| edges[i][j]).map(|j| NAMES[j]).collect()
        };
        for (i, name) in NAMES.iter().enumerate() {
            let mut spec = Spec::new(name);
            for r in required(i) {
                spec = spec.requires(r);
            }
            w.install(&spec);
        }
        let mut order = request.clone();
        let len = order.len();
        order.rotate_left(shuffle.index(len));
        let wanted: Vec<&str> = order.iter().map(|&i| NAMES[i]).collect();

        let loaded = loaded_ids(&w.load(&wanted).unwrap());

        let mut sorted = loaded.clone();
        sorted.sort();
        sorted.dedup();
        prop_assert_eq!(sorted.len(), loaded.len());
        for (at, id) in loaded.iter().enumerate() {
            let i = NAMES.iter().position(|n| n == id).unwrap();
            for r in required(i) {
                let before = loaded.iter().position(|l| l == r);
                prop_assert!(before.is_some_and(|b| b < at), "{id} before {r}: {loaded:?}");
            }
        }
        for name in wanted {
            prop_assert!(loaded.iter().any(|l| l == name));
        }
    }
}

fn small(limits: impl FnOnce(&mut Limits)) -> Limits {
    let mut l = Limits::default();
    limits(&mut l);
    l
}

/// Two plugins: `base` is installed, `top` requires it and is locked but never installed, so a
/// load that read past `base` would fail with `NotInstalled` instead of a budget error.
fn base_then_unread_top(base: &Spec) -> World {
    let mut w = World::new();
    w.lock_entry(&Spec::new("top").requires("base"));
    w.install(base);
    w
}

fn run_error(w: &World, limits: Limits) -> PluginLoadError {
    let mut budget = Budget::new(limits);
    match load_synced_within(
        &ids(&["top"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &mut budget,
    ) {
        Err(SyncedError::Plugin(e)) => e,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_run_byte_budget_stops_the_load_before_the_next_plugin_is_read() {
    let w = base_then_unread_top(&Spec::new("base").genre("memo", ""));

    let e = run_error(&w, small(|l| l.run_bytes = 10));

    assert!(
        matches!(
            e,
            PluginLoadError::Budget {
                budget: PluginBudget::RunBytes,
                limit: 10,
                ..
            }
        ),
        "{e}"
    );
    assert_eq!(e.code(), Some("rules-budget-exceeded"));
}

#[test]
fn the_plugin_byte_budget_names_the_plugin() {
    let w = base_then_unread_top(&Spec::new("base").genre("memo", ""));

    let e = run_error(&w, small(|l| l.plugin_bytes = 10));

    assert!(
        matches!(
            &e,
            PluginLoadError::Budget {
                budget: PluginBudget::Bytes,
                limit: 10,
                ..
            }
        ),
        "{e}"
    );
    assert_eq!(e.code(), Some("rules-budget-exceeded"));
}

#[test]
fn the_run_rule_budget_is_checked_before_a_pattern_compiles() {
    // The second pattern does not compile. A load that compiled first would report that.
    let w = base_then_unread_top(&Spec::new("base").rules(&["a", "("]));

    let e = run_error(&w, small(|l| l.run_rules = 1));

    assert!(
        matches!(
            e,
            PluginLoadError::Budget {
                budget: PluginBudget::RunRules,
                limit: 1,
                ..
            }
        ),
        "{e}"
    );
}

#[test]
fn the_compiled_pattern_budget_stops_the_load_after_a_plugin_compiles() {
    let w = base_then_unread_top(&Spec::new("base").rules(&["abcdef"]));

    let e = run_error(&w, small(|l| l.run_pattern_bytes = 5));

    assert!(
        matches!(
            e,
            PluginLoadError::Budget {
                budget: PluginBudget::RunPatternBytes,
                limit: 5,
                ..
            }
        ),
        "{e}"
    );
}

#[test]
fn the_core_plugin_counts_toward_the_run_budget() {
    let mut w = World::new();
    w.install(&Spec::new("acme"));

    let err = Plugins::with_synced_within(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        small(|l| l.run_rules = 1),
        &[],
        &[],
    )
    .unwrap_err();

    assert!(
        matches!(
            err,
            SyncedError::Plugin(PluginLoadError::Budget {
                budget: PluginBudget::RunRules,
                ..
            })
        ),
        "{err}"
    );
}

#[test]
fn a_synced_load_takes_the_core_that_the_presets_already_compiled() {
    let mut w = World::new();
    w.install(&Spec::new("acme"));
    let presets = Plugins::core().unwrap();

    let run = Plugins::with_synced_within(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        Limits::default(),
        &[],
        &[],
    )
    .unwrap();

    assert!(std::sync::Arc::ptr_eq(
        &presets.shared_rule_sets()[0],
        &run.shared_rule_sets()[0]
    ));
    assert_eq!(run.plugins().len(), 2);
}

#[rstest]
#[case::bytes(|l: &mut Limits| l.run_bytes = 10, PluginBudget::RunBytes)]
#[case::rules(|l: &mut Limits| l.run_rules = 1, PluginBudget::RunRules)]
#[case::patterns(|l: &mut Limits| l.run_pattern_bytes = 5, PluginBudget::RunPatternBytes)]
fn registering_plugins_applies_the_same_budgets_as_loading_them(
    #[case] set: fn(&mut Limits),
    #[case] what: PluginBudget,
) {
    let mut w = World::new();
    w.install(&Spec::new("acme").rules(&["abcdef", "ghi"]));
    // Loaded under the default limits, then registered under small ones.
    let plugins = load_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
    )
    .unwrap();

    let err = Plugins::new_within(plugins, small(set), &[]).unwrap_err();

    assert!(
        matches!(err, PluginLoadError::Budget { budget, .. } if budget == what),
        "{err}"
    );
}

#[test]
fn manifests_alone_exhaust_the_run_byte_budget() {
    // Neither plugin lists a file, so only the manifests are counted.
    let mut w = World::new();
    w.install(&Spec::new("top").requires("base"));
    w.install(&Spec::new("base"));
    // One manifest fits and two do not.
    let manifest_len = Spec::new("base").manifest().len() as u64;

    let e = run_error(&w, small(|l| l.run_bytes = manifest_len));

    assert!(
        matches!(
            e,
            PluginLoadError::Budget {
                budget: PluginBudget::RunBytes,
                ..
            }
        ),
        "{e}"
    );
}

#[test]
fn a_manifest_counts_toward_the_plugin_byte_budget() {
    let w = base_then_unread_top(&Spec::new("base"));

    let e = run_error(&w, small(|l| l.plugin_bytes = 10));

    assert!(
        matches!(
            e,
            PluginLoadError::Budget {
                budget: PluginBudget::Bytes,
                ..
            }
        ),
        "{e}"
    );
}

#[test]
fn a_pattern_is_charged_its_compiled_size_not_its_source_size() {
    // The source is about twenty bytes and passes a limit of 500, but ab repeated a thousand
    // times compiles to several kilobytes.
    let w = base_then_unread_top(&Spec::new("base").rules(&["(?:ab){1000}"]));

    let e = run_error(&w, small(|l| l.run_pattern_bytes = 500));

    assert!(
        matches!(
            e,
            PluginLoadError::Budget {
                budget: PluginBudget::RunPatternBytes,
                limit: 500,
                ..
            }
        ),
        "{e}"
    );
}

#[test]
fn an_exhausted_pattern_budget_compiles_nothing() {
    // The pattern does not compile. A load that compiled it would report a rules problem.
    let w = base_then_unread_top(&Spec::new("base").rules(&["("]));

    let e = run_error(&w, small(|l| l.run_pattern_bytes = 0));

    assert!(
        matches!(
            e,
            PluginLoadError::Budget {
                budget: PluginBudget::RunPatternBytes,
                limit: 0,
                ..
            }
        ),
        "{e}"
    );
}

#[rstest]
#[case::files(PluginBudget::Files, "plugin-files")]
#[case::bytes(PluginBudget::Bytes, "plugin-bytes")]
#[case::run_bytes(PluginBudget::RunBytes, "plugin-run-bytes")]
#[case::run_rules(PluginBudget::RunRules, "plugin-run-rules")]
#[case::run_pattern_bytes(PluginBudget::RunPatternBytes, "plugin-run-pattern-bytes")]
fn every_budget_refusal_has_one_code_and_names_its_budget(
    #[case] budget: PluginBudget,
    #[case] name: &str,
) {
    let error = PluginLoadError::Budget {
        budget,
        limit: 1,
        plugin: None,
        tree: None,
    };

    assert_eq!(error.code(), Some("rules-budget-exceeded"));
    assert!(error.to_string().contains(name), "{error}");
}

#[rstest]
#[case::files(PluginBudget::Files, 256, "plugin-files")]
#[case::bytes(PluginBudget::Bytes, 33_554_432, "plugin-bytes")]
#[case::run_bytes(PluginBudget::RunBytes, 134_217_728, "plugin-run-bytes")]
#[case::run_rules(PluginBudget::RunRules, 20_000, "plugin-run-rules")]
#[case::run_pattern_bytes(PluginBudget::RunPatternBytes, 67_108_864, "plugin-run-pattern-bytes")]
fn a_budget_refusal_exposes_its_budget_name_and_limit(
    #[case] budget: PluginBudget,
    #[case] limit: u64,
    #[case] name: &str,
) {
    let plugin = PluginLoadError::Budget {
        budget,
        limit,
        plugin: None,
        tree: None,
    };
    let synced = SyncedError::Plugin(PluginLoadError::Budget {
        budget,
        limit,
        plugin: None,
        tree: None,
    });

    for (got, code) in [
        (plugin.budget(), plugin.code()),
        (synced.budget(), synced.code()),
    ] {
        let (b, l) = got.unwrap();
        assert_eq!((b.as_str(), l), (name, limit));
        assert_eq!(code, Some("rules-budget-exceeded"));
    }
    assert!(PluginLoadError::NotCore.budget().is_none());
}

/// A synced load's budget refusal keeps the tree its load read for the caller only: the text,
/// every source in the chain and `Debug` name neither the absolute path nor its directory name
/// (policies.md, section 1.7).
#[test]
fn a_budget_refusal_renders_no_tree_path() {
    let dir = "/srv/elsewhere/slopvac-store/trees/tree-0f1e2d3c4b5a";
    let err = SyncedError::Plugin(PluginLoadError::Budget {
        budget: PluginBudget::RunBytes,
        limit: 134_217_728,
        plugin: Some("e".to_owned()),
        tree: Some(slopvac_plugin_loader::TreePath::new(dir)),
    });
    assert_eq!(err.budget_tree(), Some(std::path::Path::new(dir)));

    let mut texts = vec![err.to_string(), format!("{err:?}")];
    let mut source = std::error::Error::source(&err);
    while let Some(cause) = source {
        texts.push(cause.to_string());
        texts.push(format!("{cause:?}"));
        source = cause.source();
    }

    for text in &texts {
        assert!(!text.contains(dir), "{text}");
        assert!(!text.contains("tree-0f1e2d3c4b5a"), "{text}");
    }
}

#[rstest]
#[case::plugin_error(SyncedError::Plugin(PluginLoadError::Budget { budget: PluginBudget::Files, limit: 1, plugin: None, tree: None }), Some("rules-budget-exceeded"))]
#[case::plugin_glob(
    SyncedError::Plugin(PluginLoadError::GlobTooComplex),
    Some("plugin-glob-too-complex")
)]
#[case::plugin_link(SyncedError::Plugin(PluginLoadError::Source(slopvac_plugin_loader::SourceError::Link { path: "l".into() })), Some("plugin-file-link"))]
#[case::plugin_entries(
    SyncedError::Plugin(PluginLoadError::Source(
        slopvac_plugin_loader::SourceError::TooManyEntries
    )),
    Some("plugin-too-many-entries")
)]
#[case::plugin_tagger(
    SyncedError::Plugin(PluginLoadError::TaggerCollision { plugin: "a".into(), tagger: "t".into() }),
    Some("plugin-tagger-collision")
)]
#[case::plugin_without_code(SyncedError::Plugin(PluginLoadError::NotCore), None)]
#[case::not_locked(SyncedError::NotLocked { id: "a".into() }, Some("plugin-not-locked"))]
#[case::not_installed(SyncedError::NotInstalled { id: "a".into() }, Some("plugin-not-installed"))]
#[case::tampered(SyncedError::Tampered { id: "a".into() }, Some("plugin-tampered"))]
#[case::too_large(SyncedError::TooLarge { id: "a".into(), part: TooLargePart::Tree, cap: 7 }, Some("plugin-too-large"))]
#[case::api(SyncedError::ApiUnsupported { id: "a".into(), api: 9 }, Some("plugin-api-unsupported"))]
#[case::mismatch(SyncedError::ManifestMismatch { id: "a".into(), field: "id" }, Some("plugin-manifest-mismatch"))]
#[case::cycle(SyncedError::RequiresCycle { cycle: vec!["a".into(), "a".into()] }, Some("plugin-requires-cycle"))]
#[case::unmet(SyncedError::RequirementUnmet { id: "a".into(), needs: "b".into(), requirement: ">=1".into() }, Some("plugin-requirement-unmet"))]
#[case::untrusted(SyncedError::Untrusted { id: "a".into(), configured: None }, Some("plugin-untrusted"))]
#[case::no_trustable_launch(SyncedError::NoTrustableLaunch { id: "a".into() }, Some("plugin-untrusted"))]
#[case::trust_unchecked(SyncedError::TrustUnchecked { id: "a".into(), source: TrustQueryError::StoreUnreadable }, Some("plugins-store-failed"))]
fn every_error_reports_its_catalog_code(#[case] error: SyncedError, #[case] code: Option<&str>) {
    assert_eq!(error.code(), code);
}

/// A plugin that supplies one tagger file.
fn with_tagger(id: &'static str, tagger: &str) -> Spec {
    let mut spec = Spec::new(id);
    spec.provides = "taggers = [\"taggers/t.yaml\"]".into();
    spec.files.push(("taggers/t.yaml", tagger.to_owned()));
    spec
}

fn core_tagger() -> (String, String) {
    let plugins = Plugins::core().unwrap();
    let t = plugins.taggers().next().unwrap();
    (t.id.clone(), t.tag.clone())
}

#[test]
fn owned_rule_sets_list_the_core_first_then_each_plugin_in_load_order() {
    let mut w = World::new();
    w.install(&Spec::new("base").rules(&["a"]));
    w.install(&Spec::new("top").requires("base").rules(&["b", "c"]));

    let sets = Plugins::with_synced(
        &ids(&["top"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap()
    .shared_rule_sets();

    let got: Vec<(String, usize)> = sets
        .iter()
        .map(|s| (s.plugin().to_string(), s.rules().count()))
        .collect();
    assert_eq!(got[1..], [("base".to_owned(), 1), ("top".to_owned(), 2)]);
    assert_eq!(got[0].0, "core");
}

/// A tagger file whose pattern is `PATTERN`, so a test can check that no message quotes it.
fn tagger_yaml(id: &str, tag: &str) -> String {
    format!("schema_version: 3\nid: {id}\ntag: {tag}\nmatch:\n  - pattern: '{PATTERN}'\n")
}

/// A pattern text that no message of a refusal may hold (policies.md, section 1.7).
const PATTERN: &str = "zq-secret-pattern";

/// `err` is the stable tagger refusal for `tagger` of `plugin`: the code
/// `plugin-tagger-collision`, and a message that names both and never the pattern.
fn assert_tagger_collision(err: &PluginLoadError, plugin: &str, tagger: &str) {
    match err {
        PluginLoadError::TaggerCollision {
            plugin: got_plugin,
            tagger: got_tagger,
        } => {
            assert_eq!(got_plugin, plugin);
            assert_eq!(got_tagger, tagger);
        }
        other => panic!("not a tagger collision: {other:?}"),
    }
    assert_eq!(err.code(), Some("plugin-tagger-collision"), "{err}");
    let text = err.to_string();
    assert!(text.contains(&format!("plugin `{plugin}`")), "{text}");
    assert!(text.contains(&format!("tagger `{tagger}`")), "{text}");
    assert!(!text.contains(PATTERN), "{text}");
}

/// The synced load of `requested` from `w`, with `reserved` held back.
fn synced(w: &World, requested: &[&str], reserved: &[String]) -> Result<Plugins, SyncedError> {
    Plugins::with_synced(
        &ids(requested),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        reserved,
    )
}

/// The plugin refusal inside a synced refusal.
fn plugin_error(err: SyncedError) -> PluginLoadError {
    match err {
        SyncedError::Plugin(e) => e,
        other => panic!("not a pack refusal: {other:?}"),
    }
}

#[test]
fn a_synced_tagger_that_takes_a_core_tagger_id_is_refused() {
    let (id, _) = core_tagger();
    let mut w = World::new();
    w.install(&with_tagger("acme", &tagger_yaml(&id, "acme-tag")));

    let err = synced(&w, &["acme"], &[]).err().unwrap();

    assert_tagger_collision(&plugin_error(err), "acme", &id);
}

#[test]
fn a_synced_tagger_that_emits_a_core_tag_is_refused() {
    let (_, tag) = core_tagger();
    let mut w = World::new();
    w.install(&with_tagger("acme", &tagger_yaml("acme-t", &tag)));

    let err = synced(&w, &["acme"], &[]).err().unwrap();

    assert_tagger_collision(&plugin_error(err), "acme", "acme-t");
}

// Plugin tagger ids share one namespace: a plugin whose tagger takes the id of a tagger that an
// earlier plugin supplies is refused, and the error names the later plugin.
#[test]
fn a_synced_tagger_that_takes_an_earlier_plugin_tagger_id_is_refused() {
    let mut w = World::new();
    w.install(&with_tagger("base", &tagger_yaml("shared-t", "base-tag")));
    w.install(&with_tagger("top", &tagger_yaml("shared-t", "top-tag")).requires("base"));

    let err = synced(&w, &["top"], &[]).err().unwrap();

    assert_tagger_collision(&plugin_error(err), "top", "shared-t");
}

/// A plugin `acme` with two tagger files, `a.yaml` and `b.yaml`.
fn with_two_taggers(first: String, second: String) -> Spec {
    let mut spec = Spec::new("acme");
    spec.provides = "taggers = [\"taggers/a.yaml\", \"taggers/b.yaml\"]".into();
    spec.files.push(("taggers/a.yaml", first));
    spec.files.push(("taggers/b.yaml", second));
    spec
}

// Two tagger files in one plugin that declare the same id collide too: the second is refused.
#[test]
fn two_taggers_of_one_plugin_with_the_same_id_are_refused() {
    let mut w = World::new();
    w.install(&with_two_taggers(
        tagger_yaml("acme-t", "acme-one"),
        tagger_yaml("acme-t", "acme-two"),
    ));

    let err = synced(&w, &["acme"], &[]).err().unwrap();

    assert_tagger_collision(&plugin_error(err), "acme", "acme-t");
}

// Only ids collide among plugin taggers: two taggers may set the same context tag, in one
// plugin or across a plugin and the plugin it requires.
#[test]
fn plugin_taggers_that_share_a_context_tag_load() {
    let mut w = World::new();
    w.install(&with_two_taggers(
        tagger_yaml("acme-a", "acme-shared"),
        tagger_yaml("acme-b", "acme-shared"),
    ));
    w.install(&with_tagger("top", &tagger_yaml("top-t", "acme-shared")).requires("acme"));

    let plugins = synced(&w, &["top"], &[]);

    assert!(plugins.is_ok(), "{:?}", plugins.err());
}

// A tagger id and an emitted tag are two namespaces. A built-in tagger id reserves only ids and
// a built-in emitted tag reserves only tags, whether or not the core is loaded: `procedure-heading`
// is the id of a core tagger that emits `procedure`, and `change-note` is emitted by the lead-in
// tagger under the id `change-note-list-lead-in`.
#[rstest]
#[case::id_of_a_built_in_tagger("requirement", "acme-tag", true)]
#[case::tag_of_a_built_in_tagger("acme-t", "requirement", true)]
#[case::tag_a_rust_tagger_emits_under_another_id("acme-t", "change-note", true)]
#[case::tag_a_declarative_tagger_emits("acme-t", "procedure", true)]
#[case::id_of_a_declarative_tagger_used_as_a_tag("acme-t", "procedure-heading", false)]
#[case::fresh_id_and_tag("acme-t", "acme-tag", false)]
#[case::tag_of_a_declarative_tagger_used_as_an_id("procedure", "acme-tag", false)]
#[case::id_of_a_declarative_tagger("procedure-heading", "acme-tag", true)]
#[case::id_of_the_declared_context_tagger("declared-contexts", "acme-tag", true)]
#[case::tag_a_built_in_genre_declares("acme-t", "security", true)]
fn a_plugin_tagger_is_checked_against_built_in_ids_and_tags_separately(
    #[case] id: &str,
    #[case] tag: &str,
    #[case] refused: bool,
) {
    let mut w = World::new();
    w.install(&with_tagger("acme", &tagger_yaml(id, tag)));
    // The plugin loads on its own, so the refusal below is the assembly check.
    let loaded = w.load(&["acme"]).unwrap();

    let assembled = Plugins::new(loaded, &[]);

    match (refused, assembled) {
        (false, Ok(_)) => {}
        (true, Err(err)) => assert_tagger_collision(&err, "acme", id),
        (_, other) => panic!("refused={refused}: {:?}", other.err()),
    }
}

// The project's config can declare context tags for a genre. A plugin tagger must not emit one,
// for the same reason it must not emit a built-in genre's tag.
#[rstest]
#[case::tag_the_config_declares("config-ctx", true)]
#[case::tag_the_config_does_not_declare("acme-tag", false)]
fn a_plugin_tagger_is_checked_against_the_contexts_a_config_declares(
    #[case] tag: &str,
    #[case] refused: bool,
) {
    let genres = slopvac_context::builtin_genres().unwrap();
    let genre = genres.ids()[0].to_owned();
    let genres = genres.with_contexts(&genre, &["config-ctx"]).unwrap();
    let reserved = genres.declared_context_tags().unwrap();
    let mut w = World::new();
    w.install(&with_tagger("acme", &tagger_yaml("acme-t", tag)));
    let loaded = w.load(&["acme"]).unwrap();

    let assembled = Plugins::new(loaded, &reserved);

    match (refused, assembled) {
        (false, Ok(_)) => {}
        (true, Err(err)) => assert_tagger_collision(&err, "acme", "acme-t"),
        (_, other) => panic!("refused={refused}: {:?}", other.err()),
    }
}

// The synced constructors take the reserved set too, so a caller cannot omit it: a synced plugin
// tagger that emits a context the project's config declares is refused, with the core loaded.
#[rstest]
#[case::tag_the_config_declares("config-ctx", true)]
#[case::tag_the_config_does_not_declare("acme-tag", false)]
fn a_synced_plugin_tagger_is_checked_against_the_contexts_a_config_declares(
    #[case] tag: &str,
    #[case] refused: bool,
) {
    let reserved = vec!["config-ctx".to_owned()];
    let mut w = World::new();
    w.install(&with_tagger("acme", &tagger_yaml("acme-t", tag)));

    match (refused, synced(&w, &["acme"], &reserved)) {
        (false, Ok(_)) => {}
        (true, Err(err)) => assert_tagger_collision(&plugin_error(err), "acme", "acme-t"),
        (_, other) => panic!("refused={refused}: {:?}", other.err()),
    }
}

// A tagger pattern counts against the run's compiled-pattern budget (X3), like a rule pattern.
#[test]
fn a_tagger_pattern_is_charged_to_the_compiled_pattern_budget() {
    let w = base_then_unread_top(&with_tagger(
        "base",
        "schema_version: 3\nid: acme-t\ntag: acme-tag\nmatch:\n  - pattern: 'a'\n",
    ));

    let e = run_error(&w, small(|l| l.run_pattern_bytes = 1));

    assert!(
        matches!(
            e,
            PluginLoadError::Budget {
                budget: PluginBudget::RunPatternBytes,
                limit: 1,
                ..
            }
        ),
        "{e}"
    );
}

// A genre's heading and text signal patterns count against the run's compiled-pattern budget
// (X3), like a rule or tagger pattern, so oversized genre signals refuse the load.
#[rstest]
#[case::heading("heading")]
#[case::text("text")]
fn a_genre_signal_pattern_is_charged_to_the_compiled_pattern_budget(#[case] kind: &str) {
    let w = base_then_unread_top(&Spec::new("base").genre(
        "memo",
        &format!("detect:\n  signals:\n    - {{kind: {kind}, pattern: 'memo'}}\n"),
    ));

    let e = run_error(&w, small(|l| l.run_pattern_bytes = 1));

    assert!(
        matches!(
            e,
            PluginLoadError::Budget {
                budget: PluginBudget::RunPatternBytes,
                limit: 1,
                ..
            }
        ),
        "{e}"
    );
}

// Policies section 1.9: the cap of a rule or category file is 2 MiB, so a 1.5 MiB file reads
// and a file over the cap is refused with `rules-file-too-large`.
#[rstest]
#[case::one_and_a_half_mebibytes(1_536 * 1024, None)]
#[case::at_the_cap(2 * 1024 * 1024, None)]
#[case::one_byte_over(2 * 1024 * 1024 + 1, Some("rules-file-too-large"))]
fn the_directory_source_caps_a_file_at_two_mebibytes(
    #[case] len: usize,
    #[case] code: Option<&str>,
) {
    use slopvac_plugin_loader::{DirSource, PluginSource};
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac-plugin.toml"), "x".repeat(len)).unwrap();

    let read = DirSource::new(dir.path()).manifest_text();

    assert_eq!(
        read.as_ref()
            .err()
            .and_then(slopvac_plugin_loader::SourceError::code),
        code,
        "{read:?}"
    );
}

/// A plugin `acme` whose one style file `styles/s.toml` is `len` bytes: valid UTF-8 text, or
/// bytes that are not UTF-8.
fn plugin_with_style_of(len: usize, utf8: bool) -> World {
    let header = "schema_version = 3\ndescription = \"d\"\n";
    let mut spec = Spec::new("acme");
    spec.provides = "styles = [\"styles/s.toml\"]".into();
    if utf8 {
        // A comment line pads the header to exactly `len` bytes.
        let pad = len - header.len() - "# \n".len();
        spec.files
            .push(("styles/s.toml", format!("{header}# {}\n", "x".repeat(pad))));
    } else {
        spec.raw_files.push(("styles/s.toml", vec![0xff; len]));
    }
    let mut w = World::new();
    w.install(&spec);
    w
}

// Policies section 1.9: a style file is capped at 1 MiB, and a file of exactly the cap loads.
#[test]
fn a_plugin_style_of_exactly_one_mebibyte_loads() {
    let w = plugin_with_style_of(MIB, true);

    let loaded = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    );

    assert!(loaded.is_ok(), "{:?}", loaded.err());
}

// A plugin config has a 1 MiB cap. The loader checks the byte length, and only then decodes the text.
// A config over the cap gets `config-too-large`, whether it is not UTF-8 or over the 2 MiB file
// cap. It never gets a decode error or the file-cap code. Lint loads synced plugins through
// the same loader.
#[rstest]
#[case::one_byte_over(MIB + 1)]
#[case::one_and_a_half_mebibytes(MIB * 3 / 2)]
#[case::over_the_file_cap(2 * MIB + 1)]
fn a_plugin_config_over_one_mebibyte_is_refused_as_too_large(#[case] len: usize) {
    let mut spec = Spec::new("acme");
    spec.provides = "configs = [\"configs/c.toml\"]".into();
    spec.raw_files.push(("configs/c.toml", vec![0xff; len]));
    let mut w = World::new();
    w.install(&spec);

    let err = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap_err();

    let SyncedError::Plugin(PluginLoadError::Source(SourceError::ConfigTooLarge { path, cap })) =
        &err
    else {
        panic!("{err:?}");
    };
    assert_eq!((path.as_str(), *cap), ("configs/c.toml", 1_048_576));
    assert_eq!(err.code(), Some("config-too-large"));
}

// A file over the cap is refused with `style-too-large` where it is read, before its bytes are
// decoded as UTF-8, so a file that is not UTF-8 gets the size refusal, not a decode error. A
// rule or category file has the 2 MiB cap, so a 1.5 MiB style is over its own cap only.
#[rstest]
#[case::one_byte_over(MIB + 1, true)]
#[case::one_and_a_half_mebibytes(MIB * 3 / 2, true)]
#[case::not_utf8_one_byte_over(MIB + 1, false)]
fn a_plugin_style_over_one_mebibyte_is_refused_as_too_large(
    #[case] len: usize,
    #[case] utf8: bool,
) {
    let w = plugin_with_style_of(len, utf8);

    let err = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap_err();

    let SyncedError::Plugin(PluginLoadError::Source(SourceError::StyleTooLarge { style, cap })) =
        &err
    else {
        panic!("{err:?}");
    };
    assert_eq!((style.as_str(), *cap), ("s", 1_048_576));
    assert_eq!(err.code(), Some("style-too-large"));
}

#[test]
fn a_one_and_a_half_mebibyte_category_still_loads() {
    let mut spec = Spec::new("acme").rules(&["a"]);
    let (_, text) = spec.files.pop().unwrap();
    let padded = text.replacen(
        r#""rules":["#,
        &format!("{}\"rules\":[", " ".repeat(1_536 * 1024)),
        1,
    );
    spec.files.push(("categories/c.json", padded));
    let mut w = World::new();
    w.install(&spec);

    let loaded = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    );

    assert!(loaded.is_ok(), "{:?}", loaded.err());
}

// The 2 MiB cap applies before the bytes are decoded, so a category over the cap that is not
// valid UTF-8 gets the size refusal and not a decode error.
#[test]
fn an_oversized_category_that_is_not_utf8_is_refused_as_too_large() {
    let mut spec = Spec::new("acme");
    spec.provides = "categories = [\"categories/c.json\"]".into();
    spec.raw_files
        .push(("categories/c.json", vec![0xff; 2 * MIB + 1]));
    let mut w = World::new();
    w.install(&spec);

    let err = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap_err();

    let SyncedError::Plugin(PluginLoadError::Source(SourceError::TooLarge { cap })) = &err else {
        panic!("{err:?}");
    };
    assert_eq!(*cap, 2_097_152);
    assert_eq!(err.code(), Some("rules-file-too-large"));
}

// Rule ids are qualified by plugin (docs/contract/plugins.md, section 2), so two plugins that
// share a bare rule id are two rules: `base:c.r0` and `top:c.r0`.
#[test]
fn two_plugins_that_share_a_bare_rule_id_both_load() {
    let mut w = World::new();
    w.install(&Spec::new("base").rules(&["a"]));
    w.install(&Spec::new("top").requires("base").rules(&["b"]));

    let plugins = Plugins::with_synced(
        &ids(&["top"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap();

    let ids: Vec<String> = plugins
        .rule_sets()
        .flat_map(|s| s.rules().map(|r| r.id().to_string()))
        .filter(|id| id.ends_with(":c.r0"))
        .collect();
    assert_eq!(ids, ["base:c.r0", "top:c.r0"]);
}

/// A plugin `acme` whose one rule has the id of the first rule of the core plugin, and that id.
fn colliding_with_core() -> (Spec, String) {
    colliding_with_core_as("acme")
}

/// As [`colliding_with_core`], for the plugin `id`.
fn colliding_with_core_as(id: &'static str) -> (Spec, String) {
    let plugins = Plugins::core().unwrap();
    let core_rule = plugins.rule_sets().next().unwrap().rules().next().unwrap();
    colliding_with(id, core_rule.id().local())
}

/// A plugin `id` whose one rule has the local id `local` of a core rule, and that id.
fn colliding_with(id: &'static str, local: &str) -> (Spec, String) {
    let local = local.to_owned();
    let (category, rule) = local.split_once('.').unwrap();
    let text = format!(
        r#"{{"schema_version":3,"id":"{category}","title":"T","description":"D","rules":[{{"id":"{rule}","name":"N","message":"m","match":{{"kind":"pattern","pattern":"a"}},"citation":{{"source":"s"}}}}]}}"#
    );
    let mut spec = Spec::new(id);
    spec.provides = "categories = [\"categories/c.json\"]".into();
    spec.files.push(("categories/c.json", text));
    (spec, local)
}

#[test]
fn a_plugin_rule_with_a_core_rule_id_is_refused_with_its_own_code() {
    let (spec, local) = colliding_with_core();
    let mut w = World::new();
    w.install(&spec);

    let err = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap_err();

    assert_eq!(err.code(), Some("plugin-rule-id-collision"), "{err}");
    assert_eq!(
        err.to_string(),
        format!(
            "plugin `acme` is refused: its rule `{local}` has the id of a rule that another plugin supplies, and nothing from the plugin loads"
        )
    );
    assert!(err.to_string().contains(&format!("`{local}`")), "{err}");
}

/// A plugin `acme` whose category has the id of a core category and whose one rule has a fresh
/// id, and that category id.
fn colliding_category_with_a_fresh_rule() -> (Spec, String) {
    let plugins = Plugins::core().unwrap();
    let core_rule = plugins.rule_sets().next().unwrap().rules().next().unwrap();
    let category = core_rule.id().local().split_once('.').unwrap().0.to_owned();
    let text = format!(
        r#"{{"schema_version":3,"id":"{category}","title":"T","description":"D","rules":[{{"id":"zz-fresh-rule","name":"N","message":"m","match":{{"kind":"pattern","pattern":"a"}},"citation":{{"source":"s"}}}}]}}"#
    );
    let mut spec = Spec::new("acme");
    spec.provides = "categories = [\"categories/c.json\"]".into();
    spec.files.push(("categories/c.json", text));
    (spec, category)
}

// Categories are keyed by plugin and id, so a plugin category that shares only an id with a core
// category is legal. Both load, each with its own metadata.
#[test]
fn a_plugin_category_that_shares_an_id_with_a_core_category_loads_beside_it() {
    let (spec, category) = colliding_category_with_a_fresh_rule();
    let mut w = World::new();
    w.install(&spec);

    let plugins = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap();

    let shared: Vec<(String, String)> = plugins
        .rule_sets()
        .flat_map(|s| {
            s.categories()
                .iter()
                .filter(|c| c.id().as_str() == category)
                .map(|c| (s.plugin().to_string(), c.title().as_str().to_owned()))
                .collect::<Vec<_>>()
        })
        .collect();
    let plugins: Vec<&str> = shared.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(plugins, ["core", "acme"]);
    assert_eq!(shared[1].1, "T");
    assert_ne!(shared[0].1, "T");
}

// One plugin supplies a category that shares only an id with a core category, and a category
// that holds a rule with the id of a core rule. The rule clash decides the refusal, whichever
// category the plugin lists first.
#[rstest]
#[case::clash_first(true)]
#[case::clash_last(false)]
fn a_plugin_with_a_category_only_clash_and_a_rule_clash_is_refused_for_the_rule_in_either_order(
    #[case] rule_clash_first: bool,
) {
    let core = Plugins::core().unwrap();
    let locals: Vec<String> = core
        .rule_sets()
        .flat_map(|s| s.rules().map(|r| r.id().local().to_owned()))
        .collect();
    let (shared_rule_category, shared_rule) = locals[0].split_once('.').unwrap();
    let (category_only, _) = locals
        .iter()
        .map(|l| l.split_once('.').unwrap())
        .find(|(c, _)| *c != shared_rule_category)
        .unwrap();
    let category = |id: &str, rule: &str| {
        format!(
            r#"{{"schema_version":3,"id":"{id}","title":"T","description":"D","rules":[{{"id":"{rule}","name":"N","message":"m","match":{{"kind":"pattern","pattern":"a"}},"citation":{{"source":"s"}}}}]}}"#
        )
    };
    let clash = (
        "categories/rule-clash.json",
        category(shared_rule_category, shared_rule),
    );
    let only = (
        "categories/category-only.json",
        category(category_only, "zz-fresh-rule"),
    );
    let (first, second) = if rule_clash_first {
        (clash, only)
    } else {
        (only, clash)
    };
    let mut spec = Spec::new("acme");
    spec.provides = format!("categories = [\"{}\", \"{}\"]", first.0, second.0);
    spec.files.push(first);
    spec.files.push(second);
    let mut w = World::new();
    w.install(&spec);

    let err = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap_err();

    assert!(
        matches!(
            &err,
            SyncedError::Plugin(PluginLoadError::RuleIdCollision { plugin, rule })
                if plugin == "acme" && *rule == locals[0]
        ),
        "{err:?}"
    );
    assert_eq!(err.code(), Some("plugin-rule-id-collision"), "{err}");
}

// A repeated plugin listed before a different plugin that clashes with the core: the core clash
// is checked first, so the refusal names the clashing plugin and its rule. Both refusals carry
// one code, so the plugin and the rule tell them apart.
#[test]
fn a_core_clash_is_reported_before_a_repeated_plugin_listed_ahead_of_it() {
    let mut w = World::new();
    w.install(&Spec::new("acme").rules(&["a"]));
    let (clash, local) = colliding_with_core_as("other");
    w.install(&clash);
    let mut loaded = load_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
    )
    .unwrap();
    loaded.extend(
        load_synced(
            &ids(&["acme"]),
            &w.lock(),
            w.tmp.path(),
            &w.store(),
            NO_TRUST,
            &KeyPolicy::default(),
            &no_list(),
            &no_floors(),
        )
        .unwrap(),
    );
    loaded.extend(
        load_synced(
            &ids(&["other"]),
            &w.lock(),
            w.tmp.path(),
            &w.store(),
            NO_TRUST,
            &KeyPolicy::default(),
            &no_list(),
            &no_floors(),
        )
        .unwrap(),
    );
    loaded.push(LoadedPlugin::load(&core_source(), Source::Core).unwrap());

    let err = Plugins::new(loaded, &[]).unwrap_err();

    assert!(
        matches!(
            &err,
            PluginLoadError::RuleIdCollision { plugin, rule } if plugin == "other" && *rule == local
        ),
        "{err:?}"
    );
}

// Two categories of one plugin both clash with the core. The refusal names the lowest of the
// two rule ids, whichever category the plugin lists first.
#[rstest]
#[case::first_listed_is_lowest(true)]
#[case::first_listed_is_highest(false)]
fn two_core_clashes_in_one_plugin_name_the_lowest_rule_in_either_order(#[case] lowest_first: bool) {
    let core = Plugins::core().unwrap();
    let locals: Vec<String> = core
        .rule_sets()
        .flat_map(|s| s.rules().map(|r| r.id().local().to_owned()))
        .collect();
    let first = locals[0].clone();
    let second = locals
        .iter()
        .find(|l| l.split_once('.').unwrap().0 != first.split_once('.').unwrap().0)
        .unwrap()
        .clone();
    let (low, high) = if first < second {
        (first, second)
    } else {
        (second, first)
    };
    let category = |local: &str| {
        let (id, rule) = local.split_once('.').unwrap();
        format!(
            r#"{{"schema_version":3,"id":"{id}","title":"T","description":"D","rules":[{{"id":"{rule}","name":"N","message":"m","match":{{"kind":"pattern","pattern":"a"}},"citation":{{"source":"s"}}}}]}}"#
        )
    };
    let (a, b) = if lowest_first {
        (&low, &high)
    } else {
        (&high, &low)
    };
    let mut spec = Spec::new("acme");
    spec.provides = "categories = [\"categories/a.json\", \"categories/b.json\"]".into();
    spec.files.push(("categories/a.json", category(a)));
    spec.files.push(("categories/b.json", category(b)));
    let mut w = World::new();
    w.install(&spec);

    let err = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap_err();

    assert!(
        matches!(
            &err,
            SyncedError::Plugin(PluginLoadError::RuleIdCollision { plugin, rule })
                if plugin == "acme" && *rule == low
        ),
        "{err:?}"
    );
}

// The refusal is a function of the set of plugins, not of the order they are listed in. Three
// plugins clash with three different core rules and `beta` is listed twice. The lowest qualified
// id, `alpha:<category>.<rule>`, decides which plugin and rule the error names.
#[rstest]
#[case::alpha_first(&[0, 1, 2, 1])]
#[case::alpha_last(&[1, 2, 1, 0])]
#[case::beta_first(&[1, 1, 2, 0])]
#[case::gamma_first(&[2, 0, 1, 1])]
fn core_clashes_across_plugins_name_the_lowest_qualified_id_in_any_order(#[case] order: &[usize]) {
    let core = Plugins::core().unwrap();
    let locals: Vec<String> = core
        .rule_sets()
        .flat_map(|s| s.rules().map(|r| r.id().local().to_owned()))
        .collect();
    let mut w = World::new();
    let mut expected = String::new();
    for (name, local) in [
        ("alpha", &locals[2]),
        ("beta", &locals[0]),
        ("gamma", &locals[1]),
    ] {
        let (spec, local) = colliding_with(name, local);
        if name == "alpha" {
            expected = local;
        }
        w.install(&spec);
    }
    let mut loaded = Vec::new();
    for &i in order {
        let name = ["alpha", "beta", "gamma"][i];
        loaded.extend(
            load_synced(
                &ids(&[name]),
                &w.lock(),
                w.tmp.path(),
                &w.store(),
                NO_TRUST,
                &KeyPolicy::default(),
                &no_list(),
                &no_floors(),
            )
            .unwrap(),
        );
    }
    loaded.push(LoadedPlugin::load(&core_source(), Source::Core).unwrap());

    let err = Plugins::new(loaded, &[]).unwrap_err();

    assert!(
        matches!(
            &err,
            PluginLoadError::RuleIdCollision { plugin, rule } if plugin == "alpha" && *rule == expected
        ),
        "{err:?}"
    );
}

// With no core clash, the lowest duplicated qualified id decides. `acme:c.r0`, `beta:c.r0` and
// `beta:c.r1` are each supplied twice, in every listing order.
#[rstest]
#[case::acme_first(&["acme", "beta", "acme", "beta"])]
#[case::beta_first(&["beta", "beta", "acme", "acme"])]
#[case::interleaved(&["beta", "acme", "beta", "acme"])]
#[case::acme_last(&["acme", "beta", "beta", "acme"])]
fn duplicate_ids_name_the_lowest_qualified_id_in_any_order(#[case] order: &[&'static str]) {
    let mut w = World::new();
    w.install(&Spec::new("acme").rules(&["a"]));
    w.install(&Spec::new("beta").rules(&["a", "b"]));
    let mut loaded = Vec::new();
    for name in order {
        loaded.extend(
            load_synced(
                &ids(&[name]),
                &w.lock(),
                w.tmp.path(),
                &w.store(),
                NO_TRUST,
                &KeyPolicy::default(),
                &no_list(),
                &no_floors(),
            )
            .unwrap(),
        );
    }

    let err = Plugins::new(loaded, &[]).unwrap_err();

    assert!(
        matches!(
            &err,
            PluginLoadError::RuleIdCollision { plugin, rule } if plugin == "acme" && rule == "c.r0"
        ),
        "{err:?}"
    );
}

// The order is byte order on the whole qualified id, not a comparison of plugin, category and
// rule in turn. `acme-extra:...` sorts before `acme:...` because `-` (0x2d) is below `:` (0x3a),
// so the plugin `acme-extra` is named although `acme` is the shorter id.
#[rstest]
#[case::prefix_first(&["acme", "acme-extra", "acme", "acme-extra"])]
#[case::prefix_last(&["acme-extra", "acme", "acme-extra", "acme"])]
fn core_clashes_of_a_prefix_plugin_pair_follow_byte_order_of_the_whole_id(
    #[case] order: &[&'static str],
) {
    let core = Plugins::core().unwrap();
    let locals: Vec<String> = core
        .rule_sets()
        .flat_map(|s| s.rules().map(|r| r.id().local().to_owned()))
        .collect();
    let mut w = World::new();
    let (acme, _) = colliding_with("acme", &locals[0]);
    let (extra, expected) = colliding_with("acme-extra", &locals[1]);
    w.install(&acme);
    w.install(&extra);
    let mut loaded = Vec::new();
    for name in order {
        loaded.extend(
            load_synced(
                &ids(&[name]),
                &w.lock(),
                w.tmp.path(),
                &w.store(),
                NO_TRUST,
                &KeyPolicy::default(),
                &no_list(),
                &no_floors(),
            )
            .unwrap(),
        );
    }
    loaded.push(LoadedPlugin::load(&core_source(), Source::Core).unwrap());

    let err = Plugins::new(loaded, &[]).unwrap_err();

    assert!(
        matches!(
            &err,
            PluginLoadError::RuleIdCollision { plugin, rule }
                if plugin == "acme-extra" && *rule == expected
        ),
        "{err:?}"
    );
}

#[rstest]
#[case::prefix_first(&["acme", "acme-extra", "acme", "acme-extra"])]
#[case::prefix_last(&["acme-extra", "acme", "acme-extra", "acme"])]
fn duplicates_of_a_prefix_plugin_pair_follow_byte_order_of_the_whole_id(
    #[case] order: &[&'static str],
) {
    let mut w = World::new();
    w.install(&Spec::new("acme").rules(&["a"]));
    w.install(&Spec::new("acme-extra").rules(&["a"]));
    let mut loaded = Vec::new();
    for name in order {
        loaded.extend(
            load_synced(
                &ids(&[name]),
                &w.lock(),
                w.tmp.path(),
                &w.store(),
                NO_TRUST,
                &KeyPolicy::default(),
                &no_list(),
                &no_floors(),
            )
            .unwrap(),
        );
    }

    let err = Plugins::new(loaded, &[]).unwrap_err();

    assert!(
        matches!(
            &err,
            PluginLoadError::RuleIdCollision { plugin, rule }
                if plugin == "acme-extra" && rule == "c.r0"
        ),
        "{err:?}"
    );
}

#[test]
fn the_same_qualified_rule_id_supplied_twice_is_refused() {
    let mut w = World::new();
    w.install(&Spec::new("acme").rules(&["a"]));
    let mut loaded = load_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
    )
    .unwrap();
    loaded.extend(
        load_synced(
            &ids(&["acme"]),
            &w.lock(),
            w.tmp.path(),
            &w.store(),
            NO_TRUST,
            &KeyPolicy::default(),
            &no_list(),
            &no_floors(),
        )
        .unwrap(),
    );

    let err = Plugins::new(loaded, &[]).unwrap_err();

    assert_eq!(err.code(), Some("plugin-rule-id-collision"), "{err}");
}

// The refusal does not depend on where the core sits in the list.
#[test]
fn a_plugin_listed_before_the_core_is_still_checked_against_the_core_ids() {
    let (spec, _) = colliding_with_core();
    let mut w = World::new();
    w.install(&spec);
    let mut loaded = load_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
    )
    .unwrap();
    loaded.push(LoadedPlugin::load(&core_source(), Source::Core).unwrap());

    let err = Plugins::new(loaded, &[]).unwrap_err();

    assert_eq!(err.code(), Some("plugin-rule-id-collision"), "{err}");
}

// X3: a tagger stops compiling at the first pattern that crosses the run budget. The first
// pattern compiles to more bytes than the whole file holds, and the second does not compile, so
// a load that went on would report the second pattern, not the budget.
#[test]
fn a_tagger_stops_compiling_at_the_first_pattern_that_crosses_the_budget() {
    let text = format!(
        "schema_version: 3\nid: t\ntag: acme-tag\nmatch:\n  - pattern: '{}'\n  - pattern: '('\n",
        "a".repeat(200)
    );
    let w = base_then_unread_top(&with_tagger("base", &text));

    let e = run_error(&w, small(|l| l.run_pattern_bytes = text.len() as u64));

    assert!(
        matches!(
            e,
            PluginLoadError::Budget {
                budget: PluginBudget::RunPatternBytes,
                ..
            }
        ),
        "{e}"
    );
}

// X3: one rule may list at most 4,096 tokens (`rule-entries`). A rule with 4,097 is refused through
// the loader, and the refusal names the plugin whose load crossed it.
#[test]
fn a_rule_with_4097_tokens_is_refused_with_the_rule_entries_budget() {
    let tokens: Vec<String> = (0..4097).map(|i| format!("\"t{i}\"")).collect();
    let text = format!(
        r#"{{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{{"id":"r","name":"N","message":"m","match":{{"kind":"tokens","tokens":[{}]}},"citation":{{"source":"s"}}}}]}}"#,
        tokens.join(",")
    );
    let mut spec = Spec::new("acme");
    spec.provides = "categories = [\"categories/c.json\"]".into();
    spec.files.push(("categories/c.json", text));
    let mut w = World::new();
    w.install(&spec);

    let err = load_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
    )
    .unwrap_err();

    assert_eq!(err.code(), Some("rules-budget-exceeded"), "{err}");
    assert_eq!(
        err.budget(),
        Some((PluginBudget::RuleEntries, 4096)),
        "{err}"
    );
    let SyncedError::Plugin(plugin) = &err else {
        panic!("{err}");
    };
    assert_eq!(plugin.budget_plugin(), Some("acme"), "{err}");
}

#[test]
fn a_budget_refusal_names_the_plugin_whose_load_crossed_it() {
    let w = base_then_unread_top(&Spec::new("base").rules(&["a", "b"]));

    let e = run_error(&w, small(|l| l.run_rules = 1));

    assert_eq!(e.budget_plugin(), Some("base"), "{e}");
}

// The 2 MiB per-file cap is that of a rule or category file. A genre or tagger file from a source
// that has no file cap of its own has only the byte budgets as a limit. A config has its own cap.
#[test]
fn a_three_mebibyte_genre_from_an_embedded_source_loads() {
    use slopvac_plugin_loader::EmbeddedSource;
    let config: &'static str = Box::leak(
        format!("schema_version: 3\nid: g\n# {}\n", "x".repeat(3 * MIB)).into_boxed_str(),
    );
    let files: &'static [(&'static str, &'static str)] =
        Box::leak(Box::new([("c/big.yaml", config)]));
    let tables: &'static [&'static [(&'static str, &'static str)]] = Box::leak(Box::new([files]));
    let manifest = "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\n[provides]\ngenres = [\"c/big.yaml\"]\n";

    let loaded = LoadedPlugin::load(&EmbeddedSource::new(manifest, tables), Source::Data);

    assert!(loaded.is_ok(), "{:?}", loaded.err());
}

#[rstest]
#[case::toml_that_does_not_parse("schema_version = 3\nid = \"acme\nversion = [\n")]
#[case::a_key_the_contract_does_not_know(
    "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\nextra = 1\n\n[provides]\n"
)]
fn a_malformed_manifest_over_the_run_byte_allowance_is_a_run_byte_refusal(
    #[case] manifest: &'static str,
) {
    use slopvac_plugin_loader::EmbeddedSource;
    // The manifest fits the per-plugin cap and crosses the 10-byte run allowance.
    let mut budget = Budget::new(small(|l| l.run_bytes = 10));

    let e = LoadedPlugin::load_within(
        &EmbeddedSource::new(manifest, &[]),
        Source::Data,
        &mut budget,
    )
    .unwrap_err();

    assert!(
        matches!(
            e,
            PluginLoadError::Budget {
                budget: PluginBudget::RunBytes,
                limit: 10,
                plugin: None,
                tree: None
            }
        ),
        "{e:?}"
    );
}

#[test]
fn a_malformed_manifest_keeps_its_charge_so_the_next_plugin_crosses_the_run_byte_allowance() {
    use slopvac_plugin_loader::{EmbeddedSource, ManifestError};
    let malformed = "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\nextra = 1\n\n[provides]\n";
    let valid = "schema_version = 3\nid = \"next\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\n[provides]\n";
    // Each manifest fits alone. Both together cross the allowance by one byte.
    let limit = (malformed.len() + valid.len() - 1) as u64;
    let mut budget = Budget::new(small(|l| l.run_bytes = limit));

    let first = LoadedPlugin::load_within(
        &EmbeddedSource::new(malformed, &[]),
        Source::Data,
        &mut budget,
    );
    let second =
        LoadedPlugin::load_within(&EmbeddedSource::new(valid, &[]), Source::Data, &mut budget);

    assert!(
        matches!(
            &first,
            Err(PluginLoadError::Manifest(ManifestError::Invalid { pointer, message }))
                if pointer.is_empty() && message == "unknown key"
        ),
        "{first:?}"
    );
    assert!(
        matches!(
            second,
            Err(PluginLoadError::Budget {
                budget: PluginBudget::RunBytes,
                limit: l,
                plugin: None,
                tree: None
            }) if l == limit
        ),
        "{second:?}"
    );
}
/// A `.tar.gz` of one file.
fn targz_of(name: &str, bytes: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o644);
    tar.append_data(&mut header, name, bytes).unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&tar.into_inner().unwrap()).unwrap();
    gz.finish().unwrap()
}

/// The cache is untrusted: an attacker who writes a tree and a record that points at it must not
/// get that tree loaded. The tree to load is the one the lock digest names, through the cached
/// archive, so the swapped tree is refused.
#[test]
fn a_forged_record_and_a_swapped_tree_do_not_load_a_data_plugin() {
    let w = World::new();
    let honest_dir = w.write_tree(&Spec::new("acme"));
    let honest_manifest = fs::read(honest_dir.join("slopvac-plugin.toml")).unwrap();
    let honest_hash =
        tree_hash_as(&honest_dir, slopvac_plugins::extract::ExecSource::Modes).unwrap();
    let archive = targz_of("slopvac-plugin.toml", &honest_manifest);
    let digest = slopvac_plugins::oci::Digest::of(&archive);

    // The same plugin plus a comment, installed twice: where the honest tree belongs, and where
    // the forged record points.
    let mut evil_manifest = honest_manifest;
    evil_manifest.extend_from_slice(b"# evil\n");
    let trees = w.tmp.path().join("store/trees");
    let mut evil_hash = None;
    for (i, name) in ["swapped", "forged"].into_iter().enumerate() {
        let dir = w.tmp.path().join("stage").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("slopvac-plugin.toml"), &evil_manifest).unwrap();
        let hash = tree_hash_as(&dir, slopvac_plugins::extract::ExecSource::Modes).unwrap();
        let place = if i == 0 { &honest_hash } else { &hash };
        fs::rename(&dir, trees.join(format!("tree-{}", place.hex()))).unwrap();
        evil_hash = Some(hash);
    }
    let blobs = w.tmp.path().join("store/blobs");
    fs::create_dir_all(&blobs).unwrap();
    fs::write(blobs.join(digest.hex()), &archive).unwrap();
    fs::write(
        w.tmp.path().join("store/refs").join(digest.hex()),
        evil_hash.unwrap().hex(),
    )
    .unwrap();
    let lock = Lockfile::parse(&format!(
        "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\nversion = \"1.0.0\"\n\
         slopvac_api = 1\nsource = \"dist/acme.tar.gz\"\ndigest = \"{digest}\"\n"
    ))
    .unwrap();

    let err = load_synced(
        &ids(&["acme"]),
        &lock,
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
    )
    .unwrap_err();

    assert!(matches!(err, SyncedError::Tampered { .. }), "{err}");
    assert_eq!(err.code(), Some("plugin-tampered"));
}

/// The two fixed minisign public keys of the plugins test fixture.
const KEY_A: &str = "RWRxKYFmhTOTlF4dZfQiksjUwa9hMA1yuN35jOIAQKIimPtv5bjRXTEY";
const KEY_B: &str = "RWRRIIgHQg1gzQLcqtxsaLPEIESQOk6K95Uu4Hzms+lijW6eYTQpVaLv";

fn key(b64: &str) -> slopvac_plugins::sign::PublicKey {
    slopvac_plugins::sign::PublicKey::from_base64(b64).unwrap()
}

/// A policy that pins `keys` for `registry.example` and the namespace `acme`.
fn pinned(keys: &[&str]) -> KeyPolicy {
    KeyPolicy {
        pinned: std::collections::BTreeMap::from([(
            slopvac_plugins::sign::PinScope::new("registry.example", "acme"),
            keys.iter().map(|k| key(k)).collect(),
        )]),
        ..KeyPolicy::default()
    }
}

/// A data plugin `rulepack` with one rule, cached the way sync leaves an OCI entry signed by
/// `KEY_A`: the manifest and its layer in the blobs, the tree under its hash, and a lock entry
/// with the signature table.
fn signed_world() -> (World, Lockfile) {
    signed_world_from("oci://registry.example/acme/rulepack:1.0.0")
}

/// [`signed_world`] with the lock entry's source set to `source`.
fn signed_world_from(source: &str) -> (World, Lockfile) {
    let w = World::new();
    let spec = Spec::new("rulepack").rules(&["zorblax"]);
    let tree = w.write_tree(&spec);
    let archive = targz_of_dir(&tree);
    let layer = slopvac_plugins::oci::Digest::of(&archive);
    let manifest = format!(
        "{{\"schemaVersion\":2,\"mediaType\":\"application/vnd.oci.image.manifest.v1+json\",\
         \"config\":{{\"mediaType\":\"application/vnd.oci.empty.v1+json\",\"digest\":\"{}\",\"size\":2}},\
         \"layers\":[{{\"mediaType\":\"application/vnd.slopvac.plugin.layer.v1.tar+gzip\",\"digest\":\"{layer}\",\"size\":{}}}]}}",
        slopvac_plugins::oci::Digest::of(b"{}"),
        archive.len()
    );
    let manifest_digest = slopvac_plugins::oci::Digest::of(manifest.as_bytes());
    let blobs = w.tmp.path().join("store/blobs");
    fs::create_dir_all(&blobs).unwrap();
    fs::write(blobs.join(layer.hex()), &archive).unwrap();
    fs::write(blobs.join(manifest_digest.hex()), &manifest).unwrap();
    let hash = tree_hash_as(&tree, slopvac_plugins::extract::ExecSource::Modes).unwrap();
    let trees = w.tmp.path().join("store/trees");
    fs::rename(&tree, trees.join(format!("tree-{}", hash.hex()))).unwrap();
    let lock = Lockfile::parse(&format!(
        "schema_version = 3\n[[plugins]]\nid = \"rulepack\"\nkind = \"data\"\nversion = \"1.0.0\"\n\
         slopvac_api = 1\nsource = \"{source}\"\n\
         digest = \"{manifest_digest}\"\n[plugins.signature]\nkey_id = \"{}\"\n\
         not_before = \"2026-11-01T00:00:00Z\"\n",
        key(KEY_A).key_id()
    ))
    .unwrap();
    (w, lock)
}

/// A signed entry whose OCI source does not parse is refused as not installed, because sync
/// parses the source before it fetches anything. The refusal keeps the kind of the parse failure
/// as its source, and no text in its chain names the source or the registry.
#[test]
fn a_signed_data_plugin_whose_source_does_not_parse_keeps_the_kind_of_the_failure() {
    // No tag and no digest: the lock reader keeps the text, and a reference needs a target.
    let (w, lock) = signed_world_from("oci://registry.example/acme/rulepack");

    let err = load_synced(
        &ids(&["rulepack"]),
        &lock,
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &pinned(&[KEY_A]),
        &no_list(),
        &no_floors(),
    )
    .unwrap_err();

    assert_eq!(err.code(), Some("plugin-not-installed"));
    assert_eq!(
        err.to_string(),
        "plugin `rulepack` is locked but not installed; run `slopvac plugins sync`"
    );
    let source = std::error::Error::source(&err).expect("the refusal keeps its cause");
    assert_eq!(
        source.downcast_ref::<slopvac_plugin_loader::SourceCause>(),
        Some(&slopvac_plugin_loader::SourceCause::Invalid),
        "{source:?}"
    );
    let mut next: Option<&dyn std::error::Error> = Some(&err);
    while let Some(e) = next {
        let shown = format!("{e} {e:?}");
        for named in ["oci://", "registry.example", "acme/rulepack"] {
            assert!(!shown.contains(named), "{shown}");
        }
        next = e.source();
    }
}

/// The store of [`signed_world`] holds no cached statement or signature, so with the signing key
/// pinned the load has nothing to verify, and refuses the entry.
#[test]
fn a_signed_data_plugin_with_no_cached_signature_is_refused_while_its_key_is_pinned() {
    let (w, lock) = signed_world();

    let result = load_synced(
        &ids(&["rulepack"]),
        &lock,
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &pinned(&[KEY_A]),
        &no_list(),
        &no_floors(),
    );

    let loaded: Vec<String> = result.as_ref().map_or_default(|plugins| {
        plugins
            .iter()
            .map(|p| p.manifest().id.to_string())
            .collect()
    });
    assert_eq!(loaded, Vec::<String>::new(), "nothing from the entry loads");
    let err = result.unwrap_err();
    assert_eq!(err.code(), Some("signature-invalid"));
    assert_eq!(
        err.to_string(),
        "plugin `rulepack`: signature check failed: the artifact has no signature"
    );
}

/// Every file under `dir`, by path, with its bytes.
fn tree_bytes(dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, base: &Path, out: &mut std::collections::BTreeMap<String, Vec<u8>>) {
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
    let mut out = std::collections::BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// A policy that pins each `(registry, namespace, key)` of `pins`.
fn pinned_in(pins: &[(&str, &str, &str)]) -> KeyPolicy {
    let mut pinned: std::collections::BTreeMap<_, Vec<_>> = std::collections::BTreeMap::new();
    for (registry, namespace, k) in pins {
        pinned
            .entry(slopvac_plugins::sign::PinScope::new(registry, namespace))
            .or_default()
            .push(key(k));
    }
    KeyPolicy {
        pinned,
        ..KeyPolicy::default()
    }
}

/// A signed entry loads only while the policy pins its key for its pair. With no key for the
/// pair, the next step is to pin one, also when the signing key is pinned for another namespace
/// on the same registry, or for the same namespace on another registry. With another key for
/// the pair, as after a rotation, the next step is to update.
#[rstest]
#[case::unpinned(
    &[],
    "is not pinned for namespace `acme`; pin it with `slopvac plugins pin acme <fingerprint> --key <file> --registry registry.example`"
)]
#[case::rotated(
    &[("registry.example", "acme", KEY_B)],
    "is not pinned for namespace `acme`, which pins another key; run `slopvac plugins update` for a release that key signs"
)]
#[case::pinned_for_another_namespace(
    &[("registry.example", "other", KEY_A)],
    "is not pinned for namespace `acme`; pin it with `slopvac plugins pin acme <fingerprint> --key <file> --registry registry.example`"
)]
#[case::pinned_on_another_registry(
    &[("ghcr.io", "acme", KEY_A)],
    "is not pinned for namespace `acme`; pin it with `slopvac plugins pin acme <fingerprint> --key <file> --registry registry.example`"
)]
fn a_signed_data_plugin_whose_key_is_not_pinned_is_refused_and_loads_nothing(
    #[case] pins: &[(&str, &str, &str)],
    #[case] next_step: &str,
) {
    let (w, lock) = signed_world();
    let before = tree_bytes(&w.tmp.path().join("store"));

    let result = load_synced(
        &ids(&["rulepack"]),
        &lock,
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &pinned_in(pins),
        &no_list(),
        &no_floors(),
    );

    let loaded: Vec<String> = result.as_ref().map_or_default(|plugins| {
        plugins
            .iter()
            .map(|p| p.manifest().id.to_string())
            .collect()
    });
    assert_eq!(loaded, Vec::<String>::new(), "nothing from the entry loads");
    let err = result.unwrap_err();
    assert_eq!(err.code(), Some("signature-invalid"));
    assert_eq!(
        err.to_string(),
        format!(
            "plugin `rulepack`: signature check failed: key {} {next_step}",
            key(KEY_A).key_id()
        )
    );
    assert_eq!(
        tree_bytes(&w.tmp.path().join("store")),
        before,
        "the load changed the store"
    );
}

/// A plugin `acme` of `kind` whose `prime` list is `entries` and whose files are `files`.
fn prime_plugin(kind: &'static str, entries: &str, files: Vec<(&'static str, String)>) -> Spec {
    let mut spec = Spec {
        kind,
        locked_kind: kind,
        ..Spec::new("acme")
    };
    spec.provides = format!("prime = [{entries}]");
    spec.files = files;
    spec
}

fn prime_load(w: &World, trust: &dyn TrustQuery) -> Result<Plugins, SyncedError> {
    Plugins::with_synced_for_prime(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        trust,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
}

// The prime command's load expands a `prime` glob in sorted order and reads each snippet.
// A run's load reads none.
#[test]
fn the_prime_load_expands_a_glob_and_reads_each_snippet() {
    let mut w = World::new();
    w.install(&prime_plugin(
        "data",
        "\"prime/*.md\"",
        vec![
            ("prime/b.md", "B\n".to_owned()),
            ("prime/a.md", "A\n".to_owned()),
            ("other/c.md", "C\n".to_owned()),
        ],
    ));

    let plugins = prime_load(&w, NO_TRUST).unwrap();
    let got: Vec<(String, &str, &str)> = plugins
        .prime_snippets()
        .map(|s| (s.plugin.to_string(), s.path, s.text))
        .collect();
    assert_eq!(
        got,
        [
            ("acme".to_owned(), "prime/a.md", "A\n"),
            ("acme".to_owned(), "prime/b.md", "B\n"),
        ]
    );

    let run = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    )
    .unwrap();
    assert_eq!(run.prime_snippets().count(), 0);
}

// A `prime` glob the prime load cannot use refuses the plugin there, with the glob codes of
// every other list. A run's load leaves the list alone, so the same plugin loads for lint.
#[rstest]
#[case::does_not_parse("\"prime/[a.md\"", None)]
#[case::too_complex("\"prime/{{{{{{{{{a}}}}}}}}}.md\"", Some("plugin-glob-too-complex"))]
fn a_refused_prime_glob_stops_only_the_prime_load(#[case] entry: &str, #[case] code: Option<&str>) {
    let mut w = World::new();
    w.install(&prime_plugin(
        "data",
        entry,
        vec![("prime/a.md", "A\n".to_owned())],
    ));

    let err = prime_load(&w, NO_TRUST).err().unwrap();
    assert!(
        matches!(
            err,
            SyncedError::Plugin(PluginLoadError::Glob { .. } | PluginLoadError::GlobTooComplex)
        ),
        "{err:?}"
    );
    assert_eq!(err.code(), code, "{err}");

    let run = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    );
    assert!(run.is_ok(), "{:?}", run.err());
}

// Snippets count toward the per-plugin file cap in the prime load: one past the cap is
// refused with `rules-budget-exceeded` for `plugin-files`, and exactly the cap loads.
#[rstest]
#[case::at_the_cap(slopvac_plugin_loader::MAX_PLUGIN_FILES, true)]
#[case::one_over(slopvac_plugin_loader::MAX_PLUGIN_FILES + 1, false)]
fn prime_snippets_count_toward_the_file_cap(#[case] count: usize, #[case] loads: bool) {
    let files: Vec<(&'static str, String)> = (0..count)
        .map(|n| {
            let path: &'static str = Box::leak(format!("prime/n{n}.md").into_boxed_str());
            (path, "x\n".to_owned())
        })
        .collect();
    let mut w = World::new();
    w.install(&prime_plugin("data", "\"prime/*.md\"", files));

    match prime_load(&w, NO_TRUST) {
        Ok(plugins) => {
            assert!(loads, "loaded past the cap");
            assert_eq!(plugins.prime_snippets().count(), count);
        }
        Err(err) => {
            assert!(!loads, "{err}");
            assert_eq!(err.code(), Some("rules-budget-exceeded"), "{err}");
            assert_eq!(
                err.budget().map(|(b, _)| b),
                Some(PluginBudget::Files),
                "{err}"
            );
        }
    }
}

// A code plugin that provides only snippets needs no trust for a run, which reads none of
// them. The prime load reads them, so it refuses the untrusted plugin with `plugin-untrusted`.
#[test]
fn the_prime_load_refuses_an_untrusted_code_plugin_with_snippets() {
    let mut w = World::new();
    w.install(&prime_plugin(
        "code",
        "\"prime/a.md\"",
        vec![("prime/a.md", "A\n".to_owned())],
    ));

    let err = prime_load(&w, NO_TRUST).err().unwrap();
    assert!(matches!(err, SyncedError::Untrusted { .. }), "{err:?}");
    assert_eq!(err.code(), Some("plugin-untrusted"));

    let run = Plugins::with_synced(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &[],
    );
    assert!(run.is_ok(), "{:?}", run.err());
}

#[test]
fn the_prime_load_reads_the_snippets_of_a_trusted_code_plugin() {
    let mut w = World::new();
    let tree = w.install(&prime_plugin(
        "code",
        "\"prime/a.md\"",
        vec![("prime/a.md", "A\n".to_owned())],
    ));
    let record = Recorded::trusting(
        "acme",
        &tree,
        tree_hash_as(&tree, slopvac_plugins::extract::ExecSource::Modes).unwrap(),
    );

    let plugins = prime_load(&w, &record).unwrap();

    assert_eq!(
        plugins.prime_snippets().map(|s| s.text).collect::<Vec<_>>(),
        ["A\n"]
    );
}

// ---- the provenance floor of each entry the load reads (threat model K15, TM-97) ----

/// A provenance record in `w`'s state directory that holds a floor for each of `ids` in the
/// project at `w.tmp`, as a verified sync of `oci://registry.example/acme/<id>` signed by
/// `KEY_A` leaves it. Returns the record and the path of its file.
fn floored(w: &World, ids: &[&str]) -> (ProvenanceStore, PathBuf) {
    let state = w.tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    let project = fs::canonicalize(w.tmp.path()).unwrap();
    let floors: Vec<serde_json::Value> = ids
        .iter()
        .map(|id| {
            serde_json::json!({
                "project": project.to_str().unwrap(),
                "id": id,
                "source_kind": "oci",
                "registry": "registry.example",
                "namespace": "acme",
                "key_id": key(KEY_A).key_id().as_str(),
            })
        })
        .collect();
    let path = state.join("provenance.json");
    fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({ "schema_version": 1, "floors": floors })).unwrap(),
    )
    .unwrap();
    (ProvenanceStore::open(state), path)
}

/// The `rulepack` entry of `lock` from [`signed_world`] with `source`, and with its signature
/// table or without one.
fn rulepack_entry(lock: &Lockfile, source: &str, signed: bool) -> String {
    let digest = &lock.plugins()[0].digest;
    let signature = if signed {
        format!(
            "[plugins.signature]\nkey_id = \"{}\"\nnot_before = \"2026-11-01T00:00:00Z\"\n",
            key(KEY_A).key_id()
        )
    } else {
        String::new()
    };
    format!(
        "[[plugins]]\nid = \"rulepack\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         source = \"{source}\"\ndigest = \"{digest}\"\n{signature}"
    )
}

fn lock_of(entries: &[String]) -> Lockfile {
    Lockfile::parse(&format!("schema_version = 3\n{}", entries.concat())).unwrap()
}

fn floored_load(
    w: &World,
    lock: &Lockfile,
    floors: &ProvenanceStore,
) -> Result<Vec<LoadedPlugin>, SyncedError> {
    load_synced(
        &ids(&["rulepack"]),
        lock,
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &pinned(&[KEY_A]),
        &no_list(),
        floors,
    )
}

// The prime command's load shares the floor check. The signed entry that set the floor passes
// it and reaches the pin check, which refuses it here because the store holds no cached
// signature. The same entry with its signature deleted is refused with
// `lock-provenance-downgrade`, not `sync-unsigned`, because the floor runs before the pin
// check. The record is unchanged.
#[test]
fn the_prime_load_refuses_an_entry_that_drops_the_signature_its_floor_recorded() {
    let (w, lock) = signed_world();
    let (floors, record) = floored(&w, &["rulepack"]);
    let before = fs::read(&record).unwrap();
    let prime = |lock: &Lockfile| {
        Plugins::with_synced_for_prime(
            &ids(&["rulepack"]),
            lock,
            w.tmp.path(),
            &w.store(),
            NO_TRUST,
            &pinned(&[KEY_A]),
            &no_list(),
            &floors,
            &[],
        )
    };

    let Err(pin) = prime(&lock) else {
        panic!("an entry with no cached signature loaded");
    };
    assert_eq!(pin.code(), Some("signature-invalid"), "the floor passes it");
    let unsigned = lock_of(&[rulepack_entry(
        &lock,
        "oci://registry.example/acme/rulepack:1.0.0",
        false,
    )]);
    let Err(err) = prime(&unsigned) else {
        panic!("an entry below its floor loaded");
    };

    assert!(matches!(err, SyncedError::Provenance { .. }), "{err:?}");
    assert!(
        matches!(
            std::error::Error::source(&err).and_then(|s| s.downcast_ref::<ProvenanceError>()),
            Some(ProvenanceError::Downgrade { .. })
        ),
        "the refusal keeps the typed error: {err:?}"
    );
    assert_eq!(err.code(), Some("lock-provenance-downgrade"));
    assert!(err.to_string().contains("`rulepack`"), "{err}");
    assert_eq!(fs::read(&record).unwrap(), before);
}

// An entry moved to a path source is refused before the load reads its tree: the directory it
// names does not exist, and the refusal is the floor's, not `plugin-not-installed`.
#[test]
fn a_load_refuses_a_floored_entry_moved_to_a_path_source_before_it_reads_the_tree() {
    let (w, lock) = signed_world();
    let (floors, _) = floored(&w, &["rulepack"]);
    let moved = lock_of(&[rulepack_entry(&lock, "plugins/rulepack", false)]);

    let err = floored_load(&w, &moved, &floors).unwrap_err();

    assert!(matches!(err, SyncedError::Provenance { .. }), "{err:?}");
    assert!(
        matches!(
            std::error::Error::source(&err).and_then(|s| s.downcast_ref::<ProvenanceError>()),
            Some(ProvenanceError::Downgrade { .. })
        ),
        "the refusal keeps the typed error: {err:?}"
    );
    assert_eq!(err.code(), Some("lock-provenance-downgrade"));
}

// A record that does not parse refuses the load with `plugins-store-failed`, and the text
// names the record as an external file and quotes nothing from it.
#[test]
fn a_damaged_provenance_record_refuses_the_load_with_plugins_store_failed() {
    let (w, lock) = signed_world();
    let (floors, record) = floored(&w, &["rulepack"]);
    fs::write(&record, b"{\"secret-text\": [").unwrap();

    let err = floored_load(&w, &lock, &floors).unwrap_err();

    assert!(matches!(err, SyncedError::Provenance { .. }), "{err:?}");
    assert!(
        matches!(
            std::error::Error::source(&err).and_then(|s| s.downcast_ref::<ProvenanceError>()),
            Some(ProvenanceError::Damaged { .. })
        ),
        "the refusal keeps the typed error: {err:?}"
    );
    assert_eq!(err.code(), Some("plugins-store-failed"));
    let text = err.to_string();
    assert!(text.contains("provenance.json"), "{text}");
    assert!(!text.contains("secret-text"), "{text}");
}

// Only the entries the load reads are checked: an entry below its floor that nothing requests
// does not stop the plugin that the run lists.
#[test]
fn the_load_checks_the_floor_of_the_entries_it_loads_only() {
    let mut w = World::new();
    w.install(&Spec::new("acme"));
    let (floors, _) = floored(&w, &["rulepack"]);
    let (_, signed) = signed_world();
    let mut entries = w.entries.clone();
    entries.push(rulepack_entry(&signed, "plugins/rulepack", false));
    let both = lock_of(&entries);

    let loaded = load_synced(
        &ids(&["acme"]),
        &both,
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &floors,
    )
    .unwrap();

    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].manifest().id.as_str(), "acme");
}

/// Load `acme` from `w`, with `root` as the project root, against `floors`.
fn load_acme_at(
    w: &World,
    root: &Path,
    floors: &ProvenanceStore,
) -> Result<Vec<LoadedPlugin>, SyncedError> {
    load_synced(
        &ids(&["acme"]),
        &lock_of(&w.entries),
        root,
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        floors,
    )
}

// A project root whose canonical path is not UTF-8 can hold no floor, because recording one
// fails closed. So the floor of another project in the record does not stop its load: the root
// matches no stored key. Linux only, because macOS refuses a file name that is not UTF-8.
#[cfg(target_os = "linux")]
#[test]
fn a_project_root_that_is_not_utf8_loads_past_the_floor_of_another_project() {
    use std::os::unix::ffi::OsStrExt;
    let mut w = World::new();
    w.install(&Spec::new("acme"));
    let (floors, _) = floored(&w, &["acme"]);
    let root = w
        .tmp
        .path()
        .join(std::ffi::OsStr::from_bytes(b"project-\xff"));
    fs::create_dir(&root).unwrap();

    let loaded = load_acme_at(&w, &root, &floors).unwrap();

    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].manifest().id.as_str(), "acme");
}

// A project root that does not resolve cannot be matched against the record, so a record that
// holds any floor refuses the load with `plugins-store-failed`.
#[test]
fn a_project_root_that_does_not_resolve_refuses_the_load_when_the_record_holds_a_floor() {
    let mut w = World::new();
    w.install(&Spec::new("acme"));
    let (floors, _) = floored(&w, &["rulepack"]);

    let err = load_acme_at(&w, &w.tmp.path().join("missing"), &floors).unwrap_err();

    assert_eq!(err.code(), Some("plugins-store-failed"), "{err:?}");
}

/// The JIT flag and JIT code size of each rule of the plugin `acme`, which installs the
/// patterns `abc`, `abx` and `aby`, loaded under `limits`.
fn acme_jit(limits: Limits) -> Vec<(bool, usize)> {
    let mut w = World::new();
    w.install(&Spec::new("acme").rules(&["abc", "abx", "aby"]));
    let plugins = load_synced_within(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &mut Budget::new(limits),
    )
    .unwrap();
    plugins[0]
        .rules()
        .categories()
        .iter()
        .flat_map(slopvac_rules::LoadedCategory::rules)
        .filter_map(|r| r.matcher())
        .map(|m| (m.is_jit(), m.jit_size()))
        .collect()
}

/// Under the default limits a run compiles plugin patterns for the JIT, where the target has
/// one: a JIT that gives up is redone on the interpreter (threat-model.md, X1).
#[test]
fn a_run_compiles_plugin_patterns_for_the_jit_where_the_target_has_one() {
    let flags = acme_jit(Limits::default());

    assert_eq!(flags.len(), 3);
    let on_jit = flags.iter().filter(|(jit, _)| *jit).count();
    assert!(on_jit == 0 || on_jit == 3, "{flags:?}");
    assert!(flags.iter().all(|(jit, size)| *jit == (*size > 0)));
}

/// The JIT budget counts the JIT code of each pattern. A pattern whose JIT code would cross it
/// compiles for the interpreter, and the plugin still loads. A budget of zero asks for no JIT.
#[rstest]
#[case::none(|_| 0, 0)]
#[case::one_pattern(|one| one, 1)]
#[case::two_patterns(|one| 2 * one, 2)]
fn patterns_past_the_jit_budget_compile_for_the_interpreter(
    #[case] budget: fn(u64) -> u64,
    #[case] on_jit: usize,
) {
    let one = acme_jit(Limits::default())[0].1 as u64;
    // A target without a JIT has no JIT code to count.
    if one == 0 {
        return;
    }

    let flags = acme_jit(small(|l| l.run_jit_bytes = budget(one)));

    assert_eq!(flags.len(), 3, "the JIT budget refuses no pattern");
    assert_eq!(
        flags.iter().filter(|(jit, _)| *jit).count(),
        on_jit,
        "{flags:?}"
    );
    assert!(flags.iter().take(on_jit).all(|(jit, _)| *jit), "{flags:?}");
}

/// Registration counts JIT code again under its own limits: plugins that `load_synced_within`
/// compiled for the JIT under a roomy budget lose their JIT code when `Plugins::new_within`
/// registers them under a zero JIT budget (slopvac-8l4.14.95).
#[test]
fn registration_under_a_zero_jit_budget_compiles_loaded_plugin_patterns_for_the_interpreter() {
    let mut w = World::new();
    w.install(&Spec::new("acme").rules(&["abc", "abx", "aby"]));
    let plugins = load_synced_within(
        &ids(&["acme"]),
        &w.lock(),
        w.tmp.path(),
        &w.store(),
        NO_TRUST,
        &KeyPolicy::default(),
        &no_list(),
        &no_floors(),
        &mut Budget::new(Limits::default()),
    )
    .unwrap();
    let jit_flags = |rules: &slopvac_rules::RuleSet| -> Vec<bool> {
        rules
            .categories()
            .iter()
            .flat_map(slopvac_rules::LoadedCategory::rules)
            .filter_map(|r| r.matcher())
            .map(slopvac_rules::LexicalMatcher::is_jit)
            .collect()
    };
    // A target without a JIT has no JIT code to drop.
    if !jit_flags(plugins[0].rules()).iter().all(|jit| *jit) {
        return;
    }

    let registered = Plugins::new_within(plugins, small(|l| l.run_jit_bytes = 0), &[]).unwrap();

    let flags: Vec<bool> = registered.rule_sets().flat_map(jit_flags).collect();
    assert_eq!(flags, [false, false, false]);
    let set = registered.rule_sets().next().unwrap();
    let matcher = set.rules().next().unwrap().matcher().unwrap();
    assert_eq!(matcher.jit_size(), 0);
    assert_eq!(
        matcher.is_match("xabcx").map_err(|e| e.to_string()),
        Ok(true)
    );
}

/// An installed data plugin whose rule names a scope its check does not read is refused with
/// the loader's stable code, not with a code-less plugin error that a caller reports as
/// `plugin-not-loaded`.
#[test]
fn an_installed_rule_of_the_wrong_scope_keeps_the_refusal_code() {
    let mut w = World::new();
    let mut spec = Spec::new("acme");
    spec.provides = "categories = [\"categories/c.json\"]".into();
    spec.files.push((
        "categories/c.json",
        r#"{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{"id":"r","name":"N","message":"m","scope":"diagram-label","match":{"kind":"structure","check":"diagram-meta-reference"},"citation":{"source":"s"}}]}"#
            .to_owned(),
    ));
    w.install(&spec);

    let err = w.load(&["acme"]).unwrap_err();

    assert!(
        matches!(err, SyncedError::Plugin(PluginLoadError::Rules { .. })),
        "{err}"
    );
    assert_eq!(err.code(), Some("rules-prose-check-scope"), "{err}");
}

/// Conformance test V5 (policies.md section 4): a plugin for an unsupported extension API stays
/// unloaded, and the refusal names the rejected and the supported API.
mod conformance {
    use super::*;

    /// Conformance: V5
    #[rstest]
    #[case::locked_entry(ApiVersion::highest_supported().get() + 1, 1)]
    #[case::installed_manifest(1, ApiVersion::highest_supported().get() + 1)]
    fn a_plugin_for_a_newer_api_is_refused(#[case] locked_api: u32, #[case] manifest_api: u32) {
        let mut w = World::new();
        let spec = Spec {
            locked_api,
            api: manifest_api,
            ..Spec::new("acme")
        };
        w.install(&spec);

        let err = w.load(&["acme"]).unwrap_err();

        assert!(matches!(err, SyncedError::ApiUnsupported { .. }), "{err}");
        assert_eq!(err.code(), Some("plugin-api-unsupported"));
        let supported = ApiVersion::SUPPORTED.map(|api| api.to_string()).join(", ");
        assert_eq!(
            err.to_string(),
            format!(
                "plugin `acme` targets extension API {}, which this slopvac does not implement; \
                 it implements extension API {supported}",
                ApiVersion::highest_supported().get() + 1
            )
        );
    }
}
