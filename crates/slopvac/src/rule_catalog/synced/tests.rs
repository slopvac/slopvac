//! A rotation that another process commits after a load took its policy snapshot decides the
//! pin check of a signed plugin, through the production load of `lint` and of the language
//! server. Only the directories and the moment of the rotation come from the test.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use slopvac_plugins::extract::{Limits, extract_targz};
use slopvac_plugins::sign::PinScope;
use slopvac_plugins::trust::TrustStore;

use super::{test_seam, test_trust};
use crate::engine::{EngineLinter, LintRequest, Linter as _};
use crate::env::MapEnv;
use crate::plugin_loader::signed_fixture::{self as fixture, Key};

const REGISTRY: &str = "registry.example";
const NOT_BEFORE: &str = "2026-11-01T00:00:00Z";
const MANIFEST: &str = "schema_version = 3\nid = \"rulepack\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
    kind = \"data\"\n\n[provides]\ncategories = [\"categories/c.json\"]\n";
const CATEGORY: &str = r#"{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{"id":"r0","name":"N","message":"m","match":{"kind":"pattern","pattern":"zorblax"},"citation":{"source":"s"}}]}"#;
const FILES: [(&str, &[u8]); 2] = [
    ("slopvac-plugin.toml", MANIFEST.as_bytes()),
    ("categories/c.json", CATEGORY.as_bytes()),
];

/// A project whose config lists the data plugin `rulepack`, synced from an OCI registry and
/// signed by a key that the user's trust store pins for its namespace, with the plugin store
/// and the trust store in per-user directories of their own.
struct Project {
    dir: tempfile::TempDir,
    digest: String,
}

impl Project {
    fn signed_by(key: &Key) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let project = Self {
            dir,
            digest: String::new(),
        };
        let published = fixture::publish(key, "acme", "rulepack", "1.0.0", NOT_BEFORE, &FILES);
        let store = project.store();
        published.cache_into(&store);
        let done = extract_targz(
            &fixture::targz(&FILES)[..],
            &project.dir.path().join("scratch"),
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
        let root = project.root();
        fs::create_dir_all(root.join(".slopvac")).unwrap();
        fs::write(
            root.join("slopvac.toml"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"rulepack\"\n\
                 source = \"oci://{REGISTRY}/acme/rulepack:1.0.0\"\n"
            ),
        )
        .unwrap();
        fs::write(
            root.join(".slopvac/plugins.lock"),
            format!(
                "schema_version = 3\n[[plugins]]\nid = \"rulepack\"\nkind = \"data\"\n\
                 version = \"1.0.0\"\nslopvac_api = 1\n\
                 source = \"oci://{REGISTRY}/acme/rulepack:1.0.0\"\ndigest = \"{}\"\n\
                 [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{NOT_BEFORE}\"\n",
                published.digest,
                key.public().key_id()
            ),
        )
        .unwrap();
        fs::write(root.join("notes.md"), "Plain words.\n").unwrap();
        TrustStore::open(project.state())
            .pin_key(&scope(), &key.public(), NOT_BEFORE)
            .unwrap();
        Self {
            digest: published.digest,
            ..project
        }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    /// The plugin store: the data directory of `XDG_DATA_HOME`.
    fn store(&self) -> PathBuf {
        self.dir.path().join("data/slopvac")
    }

    /// The trust store's directory: the state directory of `XDG_STATE_HOME`.
    fn state(&self) -> PathBuf {
        self.dir.path().join("state/slopvac")
    }

    fn env(&self) -> MapEnv {
        let path = |p: &str| self.dir.path().join(p).display().to_string();
        MapEnv::new(
            &[
                ("XDG_DATA_HOME", &path("data")),
                ("XDG_STATE_HOME", &path("state")),
                ("HOME", &path("home")),
            ],
            false,
        )
    }

    /// Run `f` in this project's directories, with the data plugin trusted as a user trusts
    /// the plugins they list, and `after_snapshot` run once after the load took its policy.
    fn run<T>(&self, after_snapshot: Option<Box<dyn FnOnce()>>, f: impl FnOnce() -> T) -> T {
        let trust = slopvac_plugins::trust::data_trust_hash("rulepack", &self.digest).to_string();
        test_seam::with(self.env(), after_snapshot, || test_trust::with(&trust, f))
    }

    /// The codes of the errors that left a lint run of the project incomplete.
    fn lint_codes(&self, after_snapshot: Option<Box<dyn FnOnce()>>) -> Vec<&'static str> {
        let root = self.root();
        let request = LintRequest {
            root: root.clone(),
            targets: vec![root.join("notes.md")],
            ..LintRequest::default()
        };
        let outcome = self.run(after_snapshot, || EngineLinter.lint(&request));
        outcome.incomplete.iter().map(|e| e.code).collect()
    }

    /// The code of the failure that the language server shows at start, when it has one.
    fn lsp_code(&self, after_snapshot: Option<Box<dyn FnOnce()>>) -> Option<String> {
        let root = self.root();
        self.run(after_snapshot, || {
            crate::lsp_project::project_linter(&root)
                .failures
                .into_iter()
                .next()
                .map(|f| f.code)
        })
    }
}

fn scope() -> PinScope {
    PinScope::new(REGISTRY, "acme")
}

/// Rotate the pin of `acme` in the trust store at `state` from `old` to `new`, as
/// `slopvac plugins rotate` commits it.
pub(crate) fn rotate_pin(state: &Path, scope: &PinScope, old: &Key, new: &Key) {
    let statement = format!(
        "{{\"namespace\":\"acme\",\"newKey\":\"{}\",\"newKeyId\":\"{}\",\"notBefore\":\"2026-11-10T00:00:00Z\",\"oldKeyId\":\"{}\",\"schema_version\":1,\"type\":\"rotation\"}}",
        new.public().to_base64(),
        new.public().key_id(),
        old.public().key_id()
    );
    let (old_signature, new_signature) = (
        old.sign(statement.as_bytes()),
        new.sign(statement.as_bytes()),
    );
    let new_key = new.public();
    TrustStore::open(state)
        .rotate_key(
            scope,
            &slopvac_plugins::sign::RotationProof {
                statement: statement.as_bytes(),
                old_signature: &old_signature,
                new_signature: &new_signature,
                new_key: &new_key,
            },
            &slopvac_plugins::revoke::RevocationList::default(),
            "2026-11-14T00:00:00Z",
        )
        .unwrap();
}

/// The rotation of the plugin's pin, committed once the load has taken its policy.
fn rotation(project: &Project) -> Box<dyn FnOnce()> {
    let state = project.state();
    Box::new(move || {
        rotate_pin(&state, &scope(), &Key::primary(), &Key::secondary());
    })
}

/// `lint` loads the plugin under the pinned key. A rotation committed after the run took its
/// policy refuses it with `signature-invalid`.
#[test]
fn lint_refuses_the_old_keys_plugin_after_a_rotation_past_its_snapshot() {
    let project = Project::signed_by(&Key::primary());
    assert_eq!(
        project.lint_codes(None),
        Vec::<&str>::new(),
        "the plugin loads before the rotation"
    );

    let codes = project.lint_codes(Some(rotation(&project)));

    assert_eq!(codes, ["signature-invalid"]);
}

/// The language server loads the plugin under the pinned key. A rotation committed after the
/// load took its policy refuses it with `signature-invalid`.
#[test]
fn the_language_server_refuses_the_old_keys_plugin_after_a_rotation_past_its_snapshot() {
    let project = Project::signed_by(&Key::primary());
    assert_eq!(
        project.lsp_code(None),
        None,
        "the plugin loads before the rotation"
    );

    let code = project.lsp_code(Some(rotation(&project)));

    assert_eq!(code.as_deref(), Some("signature-invalid"));
}

/// A set reads its lock once: a lock that is replaced after the first read changes nothing for
/// that set, so the notices of the set and its load see the same lock.
#[test]
fn a_set_reads_its_lock_once() {
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join(".slopvac/plugins.lock");
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    fs::write(&lock, slopvac_plugins::lock::Lockfile::default().to_toml()).unwrap();
    let plugins = super::RunPlugins {
        root: dir.path().to_owned(),
        ..super::RunPlugins::default()
    };
    let first = plugins.lock().unwrap();

    fs::write(&lock, "not a lock").unwrap();

    assert_eq!(plugins.lock(), Ok(first));
}
