//! The `slopvac plugins` command group through its public `command()` and `run()`.
//!
//! The network, the revocation source and the plugin loader are the boundaries the project
//! owns, so they are fakes here: a local registry server, a local revocation-list server and a
//! loader over a temporary tree.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;
use crate::log_capture;
use crate::oci_server;
use crate::plugins_output;
use crate::revocations;
use crate::signed_fixture;
use crate::support;
use slopvac_fs::fork_fence::FencedCommand as _;

use clap::error::{ContextKind, ContextValue, ErrorKind};
use std::collections::BTreeMap;
use std::error::Error as _;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use oci_server::{RefusedHelper, Response, Server};
use revocations::{ListServer, Root, Signed, list_json};
use slopvac_plugins::extract::tree_hash_as;
use slopvac_plugins::lock::{
    ConfiguredPlugin, ConfiguredSource, LockedPlugin, PluginId, parse_version_req,
};
use slopvac_plugins::oci::{Anonymous, Client};
use slopvac_plugins::pyenv::EnvStore;
use slopvac_plugins::revoke::Revocations;
use slopvac_plugins::sign::{KeyPolicy, PinScope};
use slopvac_plugins::sync::{Network, PythonBuild};
use slopvac_plugins::trust::{DeclSummary, TrustGate, TrustRecord, TrustStore, VerifiedPlugin};
use slopvac_plugins::{
    Dirs, LoadError, PluginLoader, PluginSpec, RunError, Runner, SpawnGate, command, run, run_json,
    run_with_notices,
};

const NOW: &str = "2026-11-22T00:00:00Z";
const HASH: &str = "sha256:fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
const OTHER_HASH: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A project, a cache, a state directory and a revocation source, each in its own place.
struct Fixture {
    base: support::Scratch,
    root: Root,
    list: ListServer,
}

/// What `run` printed and returned.
struct Ran {
    result: Result<u8, RunError>,
    out: String,
}

/// What `run_with_notices` printed and returned.
struct Noticed {
    result: Result<u8, RunError>,
    out: String,
    notices: String,
}

impl Fixture {
    /// Run `slopvac plugins <args>` online with a client that is refused its credential
    /// helper, and return what `run_with_notices` wrote to `out` and to the notice stream.
    fn run_refused(&self, args: &[&str], setup: impl FnOnce(Setup<'_>) -> Setup<'_>) -> Noticed {
        let mut notices = Vec::new();
        let (result, out) =
            self.run_refused_into(args, setup, RefusedHelper("<external>/bin"), &mut notices);
        Noticed {
            result,
            out,
            notices: String::from_utf8(notices).unwrap(),
        }
    }

    /// [`Fixture::run_refused`] with `--format json`: the notices go into the one JSON document
    /// on `out`, and nothing goes to a notice stream.
    fn run_refused_json(&self, args: &[&str], setup: impl FnOnce(Setup<'_>) -> Setup<'_>) -> Ran {
        let setup = setup(Setup::default());
        let policy = setup.policy.unwrap_or_default();
        let revocations = self.revocations();
        let c = Client::with_loopback_http_for_tests(Box::new(RefusedHelper("<external>/bin")));
        let dirs = Dirs::new(self.project(), self.cache(), self.state());
        let runner = Runner::new(dirs, Network::Online(&c), &policy, &revocations, NOW)
            .with_configured_plugins(setup.plugins)
            .with_core_version("3.0.0");
        let words = std::iter::once("plugins").chain(args.iter().copied());
        let matches = command().try_get_matches_from(words).unwrap();
        let mut out = Vec::new();
        let result = run_json(&matches, &runner, &mut out, str::to_owned);
        Ran {
            result,
            out: String::from_utf8(out).unwrap(),
        }
    }

    /// [`Fixture::run_refused`] with `helper` as the credential source and the notices
    /// written to `notices`; returns the result and what the command wrote to `out`.
    fn run_refused_into(
        &self,
        args: &[&str],
        setup: impl FnOnce(Setup<'_>) -> Setup<'_>,
        helper: RefusedHelper,
        notices: &mut dyn std::io::Write,
    ) -> (Result<u8, RunError>, String) {
        let setup = setup(Setup::default());
        let policy = setup.policy.unwrap_or_default();
        let revocations = self.revocations();
        let c = Client::with_loopback_http_for_tests(Box::new(helper));
        let dirs = Dirs::new(self.project(), self.cache(), self.state());
        let runner = Runner::new(dirs, Network::Online(&c), &policy, &revocations, NOW)
            .with_configured_plugins(setup.plugins)
            .with_core_version("3.0.0");
        let words = std::iter::once("plugins").chain(args.iter().copied());
        let matches = command().try_get_matches_from(words).unwrap();
        let mut out = Vec::new();
        let result = run_with_notices(&matches, &runner, &mut out, notices);
        (result, String::from_utf8(out).unwrap())
    }
}

impl Fixture {
    /// A fixture whose machine has fetched an empty revocation list before.
    fn new() -> Self {
        let fixture = Self::uncached();
        fixture.revocations().refresh(&client()).unwrap();
        fixture
    }

    /// A fixture whose machine never fetched a revocation list.
    fn uncached() -> Self {
        let root = Root::new();
        let empty = Signed::by(
            &root,
            list_json("2026-11-01T00:00:00Z", "2026-12-01T00:00:00Z", &[], &[]),
        );
        let fixture = Self {
            base: support::scratch(),
            root,
            list: ListServer::start(Some(empty)),
        };
        fs::create_dir_all(fixture.project().join(".slopvac")).unwrap();
        fixture
    }

    fn project(&self) -> PathBuf {
        self.base.path().join("project")
    }

    fn cache(&self) -> PathBuf {
        self.base.path().join("cache")
    }

    fn state(&self) -> PathBuf {
        self.base.path().join("state")
    }

    fn write_lock(&self, entries: &[String]) {
        let text = format!("schema_version = 3\n{}", entries.concat());
        fs::write(self.project().join(".slopvac/plugins.lock"), text).unwrap();
    }

    fn revocations(&self) -> Revocations {
        Revocations::new(
            self.state(),
            vec![self.root.public()],
            self.list.source(),
            NOW,
        )
        .unwrap()
    }

    /// Serve a list that revokes `digests`, and cache it, as an earlier online run would.
    fn revoke(&self, digests: &[&str]) {
        self.list.serve(Some(Signed::by(
            &self.root,
            list_json("2026-11-10T00:00:00Z", "2026-12-10T00:00:00Z", &[], digests),
        )));
        self.revocations().refresh(&client()).unwrap();
    }

    /// Run `slopvac plugins <args>` with the given network mode.
    fn run<'a>(
        &self,
        args: &[&str],
        online: bool,
        setup: impl FnOnce(Setup<'a>) -> Setup<'a>,
    ) -> Ran {
        let mut out = Vec::new();
        let result = self.run_into(args, online, setup, &mut out);
        Ran {
            result,
            out: String::from_utf8(out).unwrap(),
        }
    }

    /// [`Fixture::run`] writing to `out`.
    fn run_into<'a>(
        &self,
        args: &[&str],
        online: bool,
        setup: impl FnOnce(Setup<'a>) -> Setup<'a>,
        out: &mut dyn std::io::Write,
    ) -> Result<u8, RunError> {
        self.run_as(false, args, online, setup, out)
    }

    /// [`Fixture::run`] with `--format json`: `out` holds the one JSON document.
    fn run_json<'a>(
        &self,
        args: &[&str],
        online: bool,
        setup: impl FnOnce(Setup<'a>) -> Setup<'a>,
    ) -> Ran {
        let mut out = Vec::new();
        let result = self.run_as(true, args, online, setup, &mut out);
        Ran {
            result,
            out: String::from_utf8(out).unwrap(),
        }
    }

    /// Run `slopvac plugins <args>`, through [`run_json`] when `json` is set.
    fn run_as<'a>(
        &self,
        json: bool,
        args: &[&str],
        online: bool,
        setup: impl FnOnce(Setup<'a>) -> Setup<'a>,
        out: &mut dyn std::io::Write,
    ) -> Result<u8, RunError> {
        let setup = setup(Setup::default());
        let policy = setup.policy.unwrap_or_default();
        let revocations = self.revocations();
        let c = client();
        let network = if online {
            Network::Online(&c)
        } else {
            Network::Offline
        };
        let dirs = Dirs::new(self.project(), self.cache(), self.state());
        let mut runner = Runner::new(dirs, network, &policy, &revocations, NOW)
            .with_configured_plugins(setup.plugins)
            .with_core_version("3.0.0");
        if let Some(loader) = &setup.loader {
            runner = runner.with_loader(loader.as_ref());
        }
        if let Some(envs) = setup.envs {
            runner = runner.with_envs(envs, &crate::common::FixtureManifests);
        }
        if let Some(python) = setup.python {
            runner = runner.with_python(python);
        }
        if let Some(detail) = setup.index_cache_unavailable {
            runner = runner.with_index_cache_unavailable(detail);
        }
        runner = runner.with_locked(setup.locked);
        if let Some(api) = setup.host_api {
            runner = runner.with_host_api(api);
        }
        if setup.lock_write_fault {
            runner = runner.with_update_lock_write_fault();
        }
        if let Some(observer) = setup.status_observer {
            runner = runner.with_status_observer_for_tests(observer);
        }
        if let Some(hooks) = setup.provenance_hooks {
            runner = runner.with_provenance_hooks(hooks);
        }
        if let Some(hooks) = setup.trust_hooks {
            runner = runner.with_trust_hooks(hooks);
        }
        let words = std::iter::once("plugins").chain(args.iter().copied());
        let matches = command().try_get_matches_from(words).unwrap();
        if json {
            run_json(&matches, &runner, out, str::to_owned)
        } else {
            run(&matches, &runner, out)
        }
    }
}

#[derive(Default)]
struct Setup<'a> {
    plugins: Vec<ConfiguredPlugin>,
    loader: Option<Box<dyn PluginLoader + 'a>>,
    policy: Option<KeyPolicy>,
    envs: Option<&'a EnvStore>,
    python: Option<PythonBuild<'a>>,
    locked: bool,
    host_api: Option<u64>,
    lock_write_fault: bool,
    provenance_hooks: Option<slopvac_plugins::provenance::ProvenanceHooks>,
    trust_hooks: Option<slopvac_plugins::trust::TrustStoreHooks>,
    index_cache_unavailable: Option<&'static str>,
    status_observer: Option<StatusObserver>,
}

/// What `status` calls with each tree right after it inspected it.
type StatusObserver = std::sync::Arc<dyn Fn(&Path) + Send + Sync>;

impl<'a> Setup<'a> {
    /// The binary could not resolve the index cache directory, for `detail`.
    fn index_cache_unavailable(mut self, detail: &'static str) -> Self {
        self.index_cache_unavailable = Some(detail);
        self
    }

    fn locked(mut self) -> Self {
        self.locked = true;
        self
    }

    fn envs(mut self, envs: &'a EnvStore) -> Self {
        self.envs = Some(envs);
        self
    }

    fn python(mut self, python: PythonBuild<'a>) -> Self {
        self.python = Some(python);
        self
    }

    /// A configured `id` with the version requirement `req`.
    fn range(self, id: &str, req: &str) -> Self {
        self.plugin(id, Some(req))
    }

    /// Configured entries for `ids`, with no version requirement.
    fn configured(self, ids: &[&str]) -> Self {
        ids.iter().fold(self, |s, id| s.plugin(id, None))
    }

    /// A configured entry for `id` from the OCI repository `r.example/acme/<id>`.
    fn plugin(mut self, id: &str, range: Option<&str>) -> Self {
        let root = Path::new("/work/project");
        let source =
            ConfiguredSource::parse(&format!("oci://r.example/acme/{id}"), root, root).unwrap();
        self.plugins.push(ConfiguredPlugin::new(
            id.parse().unwrap(),
            source,
            range.map(|r| parse_version_req(r).unwrap()),
        ));
        self
    }

    /// `status` calls `observer` with each tree right after it inspected it.
    fn status_observer(mut self, observer: impl Fn(&Path) + Send + Sync + 'static) -> Self {
        self.status_observer = Some(std::sync::Arc::new(observer));
        self
    }

    fn loader(mut self, loader: impl PluginLoader + 'a) -> Self {
        self.loader = Some(Box::new(loader));
        self
    }

    fn policy(mut self, policy: KeyPolicy) -> Self {
        self.policy = Some(policy);
        self
    }

    fn host_api(mut self, api: u64) -> Self {
        self.host_api = Some(api);
        self
    }

    /// `update` fails to write the lock, as a full disk would make it.
    fn lock_write_fault(mut self) -> Self {
        self.lock_write_fault = true;
        self
    }

    /// Run `hooks` at the provenance record's guard: after a check under it, and when another
    /// command holds it.
    fn provenance_hooks(mut self, hooks: slopvac_plugins::provenance::ProvenanceHooks) -> Self {
        self.provenance_hooks = Some(hooks);
        self
    }

    /// Run `hooks` around the pins that the trust store holds.
    fn trust_hooks(mut self, hooks: slopvac_plugins::trust::TrustStoreHooks) -> Self {
        self.trust_hooks = Some(hooks);
        self
    }
}

/// A setup step that gives the run a loader for the code plugin `fake`.
fn with_loader<'a>(f: &Fixture) -> impl FnOnce(Setup<'a>) -> Setup<'a> {
    let loader = TreeLoader::new(f.base.path(), "fake");
    move |s| s.loader(loader)
}

fn client() -> Client {
    Client::with_loopback_http_for_tests(Box::new(Anonymous))
}

/// A loader that hands out one plugin whose tree is a temporary directory.
struct TreeLoader {
    id: String,
    root: PathBuf,
    manifest_digest: Option<String>,
}

impl TreeLoader {
    fn new(base: &Path, id: &str) -> Self {
        let root = base.join(format!("tree-{id}"));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("plugin.py"), "print('x')\n").unwrap();
        Self {
            id: id.to_owned(),
            root,
            manifest_digest: Some(OTHER_HASH.to_owned()),
        }
    }
}

impl PluginLoader for TreeLoader {
    fn load(&self, locked: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        if locked.id.as_str() != self.id {
            return Err("no such plugin tree".to_owned().into());
        }
        let manifest = common::manifest_of(&self.root);
        let vp = VerifiedPlugin {
            exec: slopvac_plugins::extract::ExecSource::Listed,
            name: self.id.clone(),
            version: Some("1.0.0".into()),
            source: "test".into(),
            runtime: Ok(loaded_runtime(&manifest)?),
            manifest,
            root: self.root.clone(),
            tree: tree_hash_as(&self.root, slopvac_plugins::extract::ExecSource::Modes).unwrap(),
            manifest_digest: self.manifest_digest.clone(),
            key_fingerprint: None,
            key_id: None,
            in_place: None,
        };
        let spec = PluginSpec {
            name: self.id.clone(),
            program: self.root.join("plugin.py"),
            args: vec![],
            cwd: self.root.clone(),
            declaration: common::decl(),
            path_env: std::env::temp_dir().to_string_lossy().into_owned(),
            env: vec![],
        };
        Ok((vp, spec))
    }
}

/// The runtime that a loader sets from the manifest bytes it captured. A manifest that cannot
/// select one is a load refusal, as in the plugin loader.
fn loaded_runtime(
    manifest: &[u8],
) -> Result<Option<slopvac_plugins::pyenv::PythonRuntime>, LoadError> {
    use slopvac_plugins::pyenv::ManifestReader as _;
    common::FixtureManifests
        .python_runtime(manifest)
        .map_err(|e| LoadError::from(e.to_string()))
}

/// A lock entry for an OCI source.
fn oci_entry(id: &str, kind: &str, version: &str, registry: &str, digest: &str) -> String {
    format!(
        "\n[[plugins]]\nid = \"{id}\"\nkind = \"{kind}\"\nversion = \"{version}\"\n\
         slopvac_api = 1\nsource = \"oci://{registry}/acme/{id}:{version}\"\ndigest = \"{digest}\"\n"
    )
}

/// A lock entry for the code plugin `fake` that comes from the project, so `plugins trust` has
/// no cached signature to check for it.
fn fake_code_entry() -> String {
    code_path_entry("fake", "plugins/fake", OTHER_HASH)
}

/// A lock entry for a project directory.
fn path_entry(id: &str, version: &str, dir: &str, digest: &str) -> String {
    format!(
        "\n[[plugins]]\nid = \"{id}\"\nkind = \"data\"\nversion = \"{version}\"\n\
         slopvac_api = 1\nsource = \"{dir}\"\ndigest = \"{digest}\"\n"
    )
}

/// A registry that lists these tags for `acme/style` and has nothing else.
fn tag_registry(tags: &'static [&str]) -> Server {
    Server::start(move |req| {
        if req.path.starts_with("/v2/acme/style/tags/list") {
            Response::new(200).json(&serde_json::json!({ "tags": tags }))
        } else {
            Response::new(404)
        }
    })
}

fn record(name: &str, hash: &str) -> TrustRecord {
    TrustRecord {
        hash: hash.into(),
        name: name.into(),
        version: None,
        source: "test".into(),
        key_fingerprint: None,
        manifest_digest: None,
        key_id: None,
        trust_key_id: None,
        declaration: DeclSummary::of(&common::decl()),
        recorded_at: NOW.into(),
    }
}

fn names_in_chain(err: &RunError) -> String {
    let mut text = err.to_string();
    let mut next = err.source();
    while let Some(e) = next {
        text.push('\n');
        text.push_str(&e.to_string());
        next = e.source();
    }
    text
}

// ---- the command tree ---------------------------------------------------------------

#[test]
fn the_group_lists_the_contract_subcommands() {
    let names: std::collections::BTreeSet<String> = command()
        .get_subcommands()
        .map(|c| c.get_name().to_owned())
        .collect();
    let expected: std::collections::BTreeSet<String> = [
        "list", "add", "search", "sync", "status", "outdated", "update", "trust", "untrust", "pin",
        "rotate", "new", "validate", "test", "build", "publish",
    ]
    .map(String::from)
    .into();
    assert_eq!(names, expected);
}

#[test]
fn the_help_names_every_subcommand_with_its_text() {
    let help = command().render_help().to_string();
    assert!(
        help.contains("Record trust for an installed plugin, after checking it against the lock and its provenance"),
        "{help}"
    );
    assert!(help.contains("untrust"), "{help}");
}

#[test]
fn pin_takes_a_namespace_a_fingerprint_a_key_file_and_an_optional_registry() {
    let m = command()
        .try_get_matches_from([
            "plugins",
            "pin",
            "acme",
            &"a".repeat(64),
            "--key",
            "acme.pub",
            "--registry",
            "r.io",
        ])
        .unwrap();
    let (name, pin) = m.subcommand().unwrap();
    assert_eq!(name, "pin");
    assert_eq!(pin.get_one::<String>("namespace").unwrap(), "acme");
    assert_eq!(pin.get_one::<String>("registry").unwrap(), "r.io");
    assert_eq!(
        pin.get_one::<PathBuf>("key").unwrap(),
        &PathBuf::from("acme.pub")
    );
}

// ---- `plugins pin` and `plugins rotate` ----

const ROTATION: &[u8] = include_bytes!("../fixtures/revoke/rotation.json");
const ROTATION_OLD_SIG: &str = include_str!("../fixtures/revoke/rotation.old.minisig");
const ROTATION_NEW_SIG: &str = include_str!("../fixtures/revoke/rotation.new.minisig");
const OLD_PUB: &str = include_str!("../fixtures/revoke/old.pub");
const NEW_PUB: &str = include_str!("../fixtures/revoke/new.pub");

fn pub_key(file: &str) -> slopvac_plugins::sign::PublicKey {
    slopvac_plugins::sign::PublicKey::from_pub_file(file).unwrap()
}

impl Fixture {
    /// Write `file` (a `minisign.pub` text) as `name` in the fixture and return its path.
    fn key_file(&self, name: &str, file: &str) -> String {
        let path = self.base.path().join(name);
        fs::write(&path, file).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn pinned(&self) -> Vec<(String, String, String)> {
        let mut pins: Vec<_> = slopvac_plugins::trust::TrustStore::open(self.state())
            .pinned_map()
            .unwrap()
            .into_iter()
            .flat_map(|(scope, keys)| {
                keys.into_iter().map(move |k| {
                    (
                        scope.registry().to_owned(),
                        scope.namespace().to_owned(),
                        k.fingerprint(),
                    )
                })
            })
            .collect();
        pins.sort();
        pins
    }
}

#[test]
fn k10_pin_pins_the_key_file_on_ghcr_io_by_default() {
    let f = Fixture::new();
    let key = f.key_file("old.pub", OLD_PUB);
    let fp = pub_key(OLD_PUB).fingerprint();
    let ran = f.run(&["pin", "acme", &fp, "--key", &key], false, |s| s);
    assert_eq!(ran.result.unwrap(), 0);
    assert_eq!(
        ran.out,
        format!("pinned key {fp} for namespace `acme` on ghcr.io\n")
    );
    assert_eq!(f.pinned(), [("ghcr.io".to_owned(), "acme".to_owned(), fp)]);
}

#[test]
fn k14_pin_with_a_registry_binds_the_namespace_on_that_host_only() {
    let f = Fixture::new();
    let (old, new) = (
        f.key_file("old.pub", OLD_PUB),
        f.key_file("new.pub", NEW_PUB),
    );
    let (old_fp, new_fp) = (
        pub_key(OLD_PUB).fingerprint(),
        pub_key(NEW_PUB).fingerprint(),
    );
    let first = f.run(&["pin", "acme", &old_fp, "--key", &old], false, |s| s);
    assert_eq!(first.result.unwrap(), 0);
    let other_host = f.run(
        &[
            "pin",
            "acme",
            &new_fp,
            "--key",
            &new,
            "--registry",
            "registry.example",
        ],
        false,
        |s| s,
    );
    assert_eq!(other_host.result.unwrap(), 0);
    let bound = f.run(&["pin", "acme", &new_fp, "--key", &new], false, |s| s);
    let err = bound.result.unwrap_err();
    assert_eq!((err.code(), err.exit_code()), ("namespace-bound", 2));
    assert_eq!(
        f.pinned(),
        [
            ("ghcr.io".to_owned(), "acme".to_owned(), old_fp),
            ("registry.example".to_owned(), "acme".to_owned(), new_fp),
        ]
    );
}

#[rstest::rstest]
#[case::uppercase_fingerprint(&["pin", "acme", &"A".repeat(64), "--key", "k.pub"], ErrorKind::ValueValidation, "<fingerprint>")]
#[case::short_fingerprint(&["pin", "acme", &"a".repeat(63), "--key", "k.pub"], ErrorKind::ValueValidation, "<fingerprint>")]
#[case::no_key(&["pin", "acme", &"a".repeat(64)], ErrorKind::MissingRequiredArgument, "--key <FILE>")]
#[case::capital_namespace(&["pin", "Acme", &"a".repeat(64), "--key", "k.pub"], ErrorKind::ValueValidation, "<namespace>")]
#[case::bad_registry(&["pin", "acme", &"a".repeat(64), "--key", "k.pub", "--registry", "a b"], ErrorKind::ValueValidation, "--registry <HOST>")]
#[case::trailing_dot_registry(&["pin", "acme", &"a".repeat(64), "--key", "k.pub", "--registry", "ghcr.io."], ErrorKind::ValueValidation, "--registry <HOST>")]
#[case::rotate_without_a_signature(&["rotate", "acme", &"a".repeat(64), "--statement", "s", "--old-signature", "o"], ErrorKind::MissingRequiredArgument, "--new-signature <FILE>")]
fn k15_a_malformed_pin_or_rotate_is_a_usage_error(
    #[case] args: &[&str],
    #[case] kind: ErrorKind,
    #[case] argument: &str,
) {
    let words = std::iter::once("plugins").chain(args.iter().copied());
    let err = command().try_get_matches_from(words).unwrap_err();
    assert_eq!(err.kind(), kind, "{err}");
    assert_eq!(err.exit_code(), 2, "{err}");
    let named = match err.get(ContextKind::InvalidArg) {
        Some(ContextValue::String(arg)) => vec![arg.clone()],
        Some(ContextValue::Strings(args)) => args.clone(),
        other => panic!("{other:?}: {err}"),
    };
    assert_eq!(named, [argument.to_owned()], "{err}");
}

#[rstest::rstest]
#[case::pin_core(&["pin", "core", &"a".repeat(64), "--key", "missing.pub"])]
#[case::pin_slopvac(&["pin", "slopvac", &"a".repeat(64), "--key", "missing.pub"])]
#[case::rotate_core(&["rotate", "core", &"a".repeat(64), "--statement", "m", "--old-signature", "m", "--new-signature", "m"])]
#[case::rotate_slopvac(&["rotate", "slopvac", &"a".repeat(64), "--statement", "m", "--old-signature", "m", "--new-signature", "m"])]
fn k13_pin_and_rotate_refuse_the_reserved_namespaces(#[case] args: &[&str]) {
    let f = Fixture::uncached();
    let err = f.run(args, false, |s| s).result.unwrap_err();
    assert_eq!((err.code(), err.exit_code()), ("namespace-reserved", 2));
    assert_eq!(f.pinned(), Vec::<(String, String, String)>::new());
}

/// `pin --key` given a FIFO refuses it at once, without waiting for a writer, and tells the
/// user to save the key to a regular file. The run happens on its own thread, so a read that
/// blocks fails the deadline instead of hanging the test.
#[test]
fn pin_refuses_a_key_path_that_is_a_fifo_at_once() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let f = Fixture::uncached();
        let fifo = f.base.path().join("acme.fifo");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status_fenced()
            .unwrap();
        assert!(made.success(), "mkfifo");
        let (fp, key) = (
            pub_key(OLD_PUB).fingerprint(),
            fifo.to_string_lossy().into_owned(),
        );
        let err = f
            .run(&["pin", "acme", &fp, "--key", &key], false, |s| s)
            .result
            .unwrap_err();
        // The receiver is gone only when the deadline has already failed the test.
        let _ = tx.send((err.code(), err.exit_code(), err.to_string(), f.pinned()));
    });
    let (code, exit, text, pinned) = rx
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("pin finished within 20 s");
    assert_eq!((code, exit), ("key-invalid", 2));
    assert_eq!(
        text,
        "the key file <external>/acme.fifo cannot be used: it is not a regular file; save it to a regular file and pass that path"
    );
    assert_eq!(pinned, Vec::<(String, String, String)>::new());
}

impl Fixture {
    /// Pin the fixture's old key for `acme` on ghcr.io and write the rotation files. Returns
    /// the `rotate` arguments.
    fn rotation(&self) -> Vec<String> {
        let key = self.key_file("old.pub", OLD_PUB);
        let fp = pub_key(OLD_PUB).fingerprint();
        let ran = self.run(&["pin", "acme", &fp, "--key", &key], false, |s| s);
        assert_eq!(ran.result.unwrap(), 0);
        let dir = self.base.path();
        fs::write(dir.join("rotation.json"), ROTATION).unwrap();
        fs::write(dir.join("old.minisig"), ROTATION_OLD_SIG).unwrap();
        fs::write(dir.join("new.minisig"), ROTATION_NEW_SIG).unwrap();
        let path = |n: &str| dir.join(n).to_string_lossy().into_owned();
        vec![
            "rotate".into(),
            "acme".into(),
            pub_key(NEW_PUB).fingerprint(),
            "--statement".into(),
            path("rotation.json"),
            "--old-signature".into(),
            path("old.minisig"),
            "--new-signature".into(),
            path("new.minisig"),
        ]
    }
}

#[test]
fn k16_rotate_replaces_the_pin_and_names_both_fingerprints() {
    let f = Fixture::new();
    let args = f.rotation();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let ran = f.run(&words, false, |s| s);
    assert_eq!(ran.result.unwrap(), 0);
    let (old, new) = (
        pub_key(OLD_PUB).fingerprint(),
        pub_key(NEW_PUB).fingerprint(),
    );
    assert_eq!(
        ran.out,
        format!("rotated the key for namespace `acme` on ghcr.io from {old} to {new}\n")
    );
    assert_eq!(f.pinned(), [("ghcr.io".to_owned(), "acme".to_owned(), new)]);
}

/// A rotation runs from local files alone (threat-model.md, section 5.3): online, with a cached
/// revocation list, it asks neither the registry of the pin nor the revocation source.
#[test]
fn an_online_rotate_sends_no_request() {
    let f = Fixture::new();
    let registry = Server::start(|_| Response::new(404));
    let key = f.key_file("old.pub", OLD_PUB);
    let fp = pub_key(OLD_PUB).fingerprint();
    let pinned = f.run(
        &[
            "pin",
            "acme",
            &fp,
            "--key",
            &key,
            "--registry",
            &registry.registry(),
        ],
        false,
        |s| s,
    );
    assert_eq!(pinned.result.unwrap(), 0, "{}", pinned.out);
    let dir = f.base.path();
    fs::write(dir.join("rotation.json"), ROTATION).unwrap();
    fs::write(dir.join("old.minisig"), ROTATION_OLD_SIG).unwrap();
    fs::write(dir.join("new.minisig"), ROTATION_NEW_SIG).unwrap();
    let path = |n: &str| dir.join(n).to_string_lossy().into_owned();
    let new = pub_key(NEW_PUB).fingerprint();
    let fetched = f.list.fetches();

    let ran = f.run(
        &[
            "rotate",
            "acme",
            &new,
            "--registry",
            &registry.registry(),
            "--statement",
            &path("rotation.json"),
            "--old-signature",
            &path("old.minisig"),
            "--new-signature",
            &path("new.minisig"),
        ],
        true,
        |s| s,
    );

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(f.pinned(), [(registry.registry(), "acme".to_owned(), new)]);
    assert_eq!(
        (registry.requests().len(), f.list.fetches()),
        (0, fetched),
        "the rotation sent a request"
    );
}

/// `rotate` with a statement that cannot be a rotation reports the fixed cause from the
/// catalog, with the code `rotation-invalid`. The statement holds the marker `LEAKME`, and no
/// output and no `source()` text quotes it.
#[rstest::rstest]
#[case::not_canonical(
    ("{\"namespace\"", "{\"zLEAKME\":1,\"namespace\""),
    "rotation refused: the signed statement is not canonical JSON: re-encoding differs"
)]
#[case::unknown_field(
    ("{\"namespace\"", "{\"LEAKME\":1,\"namespace\""),
    "rotation refused: the signed statement is invalid: not a version 1 rotation statement"
)]
#[case::malformed_new_key(
    ("RWQgs2tDrY1ip2l9SfL958lf2hmUP8UvS/k8OgururPoo9yB2P0Sidyx", "LEAKME"),
    "rotation refused: the signed statement is invalid: newKey is not a minisign public key"
)]
fn rotate_reports_a_statement_that_is_not_a_rotation_with_a_fixed_cause(
    #[case] (from, to): (&str, &str),
    #[case] text: &str,
) {
    let f = Fixture::new();
    let args = f.rotation();
    let rotation = std::str::from_utf8(ROTATION).unwrap();
    assert_eq!(rotation.matches(from).count(), 1, "{from}");
    fs::write(
        f.base.path().join("rotation.json"),
        rotation.replacen(from, to, 1),
    )
    .unwrap();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let ran = f.run(&words, false, |s| s);
    let err = ran.result.unwrap_err();
    assert_eq!((err.code(), err.exit_code()), ("rotation-invalid", 2));
    assert_eq!(err.to_string(), text);
    let mut shown = vec![ran.out.clone(), format!("{err:?}")];
    let mut next: Option<&dyn std::error::Error> = Some(&err);
    while let Some(e) = next {
        shown.push(e.to_string());
        next = e.source();
    }
    for s in shown {
        assert!(!s.contains("LEAKME"), "{s}");
    }
    let old = pub_key(OLD_PUB).fingerprint();
    assert_eq!(f.pinned(), [("ghcr.io".to_owned(), "acme".to_owned(), old)]);
}

/// Damage that a read of only the pin a change touches does not see.
#[derive(Debug, Clone, Copy)]
enum Hidden {
    /// A trust record whose hash is not a content hash.
    RecordHash,
    /// A pin for `registry.example/other` whose key is not a minisign public key.
    PinKeyInAnotherScope,
}

/// Add `damage` to the fixture's store, and return the bytes the store file then holds.
fn damage_store(f: &Fixture, damage: Hidden) -> Vec<u8> {
    let file = f.state().join("trust.json");
    let mut doc: serde_json::Value = fs::read(&file).map_or_else(
        |_| serde_json::json!({"schema_version": 2}),
        |b| serde_json::from_slice(&b).unwrap(),
    );
    let (list, entry) = match damage {
        Hidden::RecordHash => (
            "records",
            serde_json::json!({
                "hash": "sha256:not-a-content-hash",
                "name": "fmt",
                "version": null,
                "source": "test",
                "key_fingerprint": null,
                "declaration": {
                    "network": false,
                    "hooks": [],
                    "required_features": [],
                    "optional_features": []
                },
                "recorded_at": "2026-11-01T00:00:00Z"
            }),
        ),
        Hidden::PinKeyInAnotherScope => (
            "pins",
            serde_json::json!({
                "registry": "registry.example",
                "namespace": "other",
                "fingerprint": "0".repeat(64),
                "key": "not-a-minisign-key",
                "pinned_at": "2026-11-01T00:00:00Z"
            }),
        ),
    };
    doc.as_object_mut()
        .unwrap()
        .entry(list)
        .or_insert_with(|| serde_json::json!([]))
        .as_array_mut()
        .unwrap()
        .push(entry);
    let bytes = serde_json::to_vec(&doc).unwrap();
    fs::create_dir_all(f.state()).unwrap();
    fs::write(&file, &bytes).unwrap();
    bytes
}

/// `pin` and `rotate` read the whole store before they change it. Damage outside the pair they
/// change refuses the change as a damaged store, with the fixed phrase of the damage, and the
/// file keeps its bytes.
#[rstest::rstest]
#[case::pin_record_hash(
    false,
    Hidden::RecordHash,
    "a trust record holds a hash that is not a content hash"
)]
#[case::pin_key_in_another_scope(
    false,
    Hidden::PinKeyInAnotherScope,
    "a key pin holds a key that is not a minisign public key"
)]
#[case::rotate_record_hash(
    true,
    Hidden::RecordHash,
    "a trust record holds a hash that is not a content hash"
)]
#[case::rotate_key_in_another_scope(
    true,
    Hidden::PinKeyInAnotherScope,
    "a key pin holds a key that is not a minisign public key"
)]
fn pin_and_rotate_refuse_a_store_that_is_damaged_elsewhere(
    #[case] rotate: bool,
    #[case] damage: Hidden,
    #[case] phrase: &str,
) {
    let f = Fixture::new();
    let args: Vec<String> = if rotate {
        f.rotation()
    } else {
        let key = f.key_file("old.pub", OLD_PUB);
        vec![
            "pin".into(),
            "acme".into(),
            pub_key(OLD_PUB).fingerprint(),
            "--key".into(),
            key,
        ]
    };
    let before = damage_store(&f, damage);

    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let err = f.run(&words, false, |s| s).result.unwrap_err();

    assert_eq!((err.code(), err.exit_code()), ("plugins-store-failed", 2));
    assert_eq!(
        err.to_string(),
        format!("the trust store <external>/trust.json is damaged: {phrase}")
    );
    assert_eq!(fs::read(f.state().join("trust.json")).unwrap(), before);
}

#[test]
fn k20_rotate_on_a_machine_that_never_fetched_a_revocation_list_is_refused() {
    let f = Fixture::uncached();
    let args = f.rotation();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let err = f.run(&words, false, |s| s).result.unwrap_err();
    assert_eq!(
        (err.code(), err.exit_code()),
        ("rotation-revocations-missing", 2)
    );
    let old = pub_key(OLD_PUB).fingerprint();
    assert_eq!(f.pinned(), [("ghcr.io".to_owned(), "acme".to_owned(), old)]);
}

#[rstest::rstest]
#[case::new(&["new", "style"], "new")]
#[case::validate(&["validate"], "validate")]
#[case::run_tests(&["test"], "test")]
#[case::build(
    &["build", "--to", "oci://ghcr.io/acme/x", "--key-id", "0123456789ABCDEF"],
    "build"
)]
fn a_subcommand_without_an_implementation_refuses_with_exit_2(
    #[case] args: &[&str],
    #[case] name: &str,
) {
    let f = Fixture::new();
    let ran = f.run(args, false, |s| s);
    let err = ran.result.unwrap_err();
    assert_eq!(err.code(), "command-not-wired");
    assert_eq!(err.exit_code(), 2);
    assert_eq!(
        err.to_string(),
        format!("`slopvac plugins {name}` is not available in this build yet.")
    );
    assert_eq!(ran.out, "");
}

// ---- status -------------------------------------------------------------------------

#[test]
fn status_with_no_lock_reports_nothing_and_passes() {
    let f = Fixture::new();
    let ran = f.run(&["status"], false, |s| s);
    assert_eq!(ran.result.unwrap(), 0);
    assert_eq!(ran.out, "");
}

#[test]
fn status_names_the_kind_and_says_a_plugin_is_not_installed() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    let ran = f.run(&["status"], false, |s| s);
    assert_eq!(ran.result.unwrap(), 2);
    assert_eq!(
        ran.out,
        "style 1.2.0 (data): not installed; run `slopvac plugins sync`; \
         not trusted; run `slopvac plugins trust style`\n"
    );
}

#[test]
fn status_flags_a_plugin_that_the_revocation_list_names() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    f.revoke(&[OTHER_HASH]);
    let ran = f.run(&["status"], false, |s| s);
    assert_eq!(ran.result.unwrap(), 2);
    assert_eq!(
        ran.out,
        "style 1.2.0 (data): not installed; run `slopvac plugins sync`; revoked; trust revoked\n"
    );
}

#[test]
fn status_says_a_code_plugin_is_not_trusted_until_trust_is_recorded() {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    let before = f.run(&["status"], false, with_loader(&f));
    assert_eq!(before.result.unwrap(), 2);
    assert_eq!(
        before.out,
        "fake 1.0.0 (code): not installed; run `slopvac plugins sync`; \
         not trusted; run `slopvac plugins trust fake`\n"
    );
    f.run(&["trust", "fake"], false, with_loader(&f))
        .result
        .unwrap();
    let after = f.run(&["status"], false, with_loader(&f));
    assert_eq!(
        after.out,
        "fake 1.0.0 (code): not installed; run `slopvac plugins sync`; trusted\n"
    );
}

#[test]
fn status_names_an_unreadable_lock_and_keeps_the_cause() {
    let f = Fixture::new();
    f.write_lock(&["not a lock".to_owned()]);
    let err = f.run(&["status"], false, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "plugins-lock-invalid");
    assert_eq!(err.exit_code(), 2);
    assert!(err.source().is_some(), "{err:?}");
}

/// A path source below a linked ancestor is refused with the plugin and the path it names, so
/// the user sees which path to fix.
#[cfg(unix)]
#[test]
fn status_names_the_plugin_and_the_path_source_that_goes_through_a_link() {
    let f = Fixture::new();
    let outside = support::scratch();
    std::os::unix::fs::symlink(outside.path(), f.project().join("plugins")).unwrap();
    f.write_lock(&[path_entry("style", "1.0.0", "plugins/style", OTHER_HASH)]);
    let err = f.run(&["status"], false, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "sync-failed");
    assert_eq!(
        err.to_string(),
        "plugin `style`: path source `plugins/style` goes through a link"
    );
}

// ---- list ---------------------------------------------------------------------------

/// `list` refuses as `status` does when a locked plugin's in-place source goes through a link:
/// the whole command exits 2 with `sync-failed`, which names the plugin and its source, and lists
/// no plugin, so it never reports the state of the tree behind the link.
#[cfg(unix)]
#[test]
fn list_refuses_a_locked_path_source_that_goes_through_a_link() {
    let f = Fixture::new();
    let outside = support::scratch();
    std::os::unix::fs::symlink(outside.path(), f.project().join("plugins")).unwrap();
    f.write_lock(&[path_entry("style", "1.0.0", "plugins/style", OTHER_HASH)]);
    let ran = f.run(&["list"], false, |s| s.configured(&["style", "extra"]));
    let err = ran.result.unwrap_err();
    assert_eq!(err.code(), "sync-failed");
    assert_eq!(err.exit_code(), 2);
    assert_eq!(
        err.to_string(),
        "plugin `style`: path source `plugins/style` goes through a link"
    );
    assert_eq!(ran.out, "core 3.0.0: built in\n");
}

#[test]
fn list_shows_the_core_each_locked_plugin_and_each_configured_one_not_locked() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    let ran = f.run(&["list"], false, |s| s.configured(&["style", "extra"]));
    assert_eq!(ran.result.unwrap(), 0);
    assert_eq!(
        ran.out,
        "core 3.0.0: built in\n\
         style 1.2.0 (data): not installed; run `slopvac plugins sync`\n\
         extra: named in the config, not locked; save its entry, remove it, run `slopvac plugins add extra` with its `--source` and `--version`, and restore any root `env` list\n"
    );
}

// ---- sync ---------------------------------------------------------------------------

fn in_place_project(f: &Fixture) -> String {
    let dir = f.project().join("plugins/style");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("slopvac-plugin.toml"),
        common::plugin_manifest("style", "1.0.0", "data"),
    )
    .unwrap();
    fs::write(dir.join("rules.yml"), "a: b\n").unwrap();
    tree_hash_as(&dir, slopvac_plugins::extract::ExecSource::Modes)
        .unwrap()
        .to_string()
}

#[test]
fn sync_installs_the_lock_and_tells_a_missing_revocation_list() {
    let f = Fixture::uncached();
    let digest = in_place_project(&f);
    f.write_lock(&[path_entry("style", "1.0.0", "plugins/style", &digest)]);
    let ran = f.run(&["sync"], false, |s| s);
    assert_eq!(ran.result.unwrap(), 0);
    assert!(
        ran.out.starts_with("style 1.0.0: in place\n"),
        "{}",
        ran.out
    );
    assert!(
        ran.out.contains("notice[revocation-list-missing]:"),
        "{}",
        ran.out
    );
}

/// A directory's lock digest is never read, so a list that names the digest an older lock still
/// holds for it stops neither sync, which reaches its ignored-digest notice, nor `status`, which
/// says nothing of a revocation (plugins.md, section 7). The load's side is the directory case of
/// `a_path_entry_is_revocable_by_its_digest_unless_its_directory_is_read_in_place` in the
/// `slopvac` suite, which runs the real loader.
#[test]
fn a_revoked_legacy_digest_of_a_directory_plugin_stops_neither_sync_nor_status() {
    let f = Fixture::new();
    let digest = in_place_project(&f);
    f.write_lock(&[path_entry("style", "1.0.0", "plugins/style", &digest)]);
    f.revoke(&[&digest]);

    let synced = f.run(&["sync"], false, |s| s);
    assert_eq!(synced.result.unwrap(), 0, "{}", synced.out);
    assert!(
        synced
            .out
            .contains("notice[plugins-sync-path-digest-ignored]:"),
        "{}",
        synced.out
    );

    let status = f.run(&["status"], false, |s| s);
    let env_hash = slopvac_plugins::trust::data_env_hash_in_place("style", "plugins/style");
    assert_eq!(
        status.out,
        format!(
            "style 1.0.0 (data): installed; not trusted; run `slopvac plugins trust style`; \
             SLOPVAC_TRUST hash: {env_hash}\n"
        )
    );
}

/// A writer that replaces the project file `archive` with a directory at the first write, which is
/// sync's first report line: after sync acquired the archive, before it warns of anything.
struct ReplacingWriter {
    archive: std::path::PathBuf,
    out: Vec<u8>,
}

impl std::io::Write for ReplacingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.archive.is_file() {
            fs::remove_file(&self.archive)?;
            fs::create_dir(&self.archive)?;
        }
        self.out.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The ignored-digest warning follows what sync did, not what is at the path afterwards: sync
/// verified this archive's digest, so it does not say it ignored it (plugins.md, section 7).
#[test]
fn sync_does_not_call_a_verified_digest_ignored_once_a_directory_takes_the_archives_place() {
    let f = Fixture::new();
    let manifest = common::plugin_manifest("style", "1.0.0", "data");
    let archive = signed_fixture::targz(&[
        ("slopvac-plugin.toml", manifest.as_bytes()),
        ("rules.yml", b"a: b\n"),
    ]);
    fs::create_dir_all(f.project().join("dist")).unwrap();
    let path = f.project().join("dist/style.tar.gz");
    fs::write(&path, &archive).unwrap();
    let digest = slopvac_plugins::oci::Digest::of(&archive).to_string();
    f.write_lock(&[path_entry("style", "1.0.0", "dist/style.tar.gz", &digest)]);
    let mut writer = ReplacingWriter {
        archive: path.clone(),
        out: Vec::new(),
    };

    let synced = f.run_into(&["sync"], false, |s| s, &mut writer);

    let out = String::from_utf8(writer.out).unwrap();
    assert_eq!(synced.unwrap(), 0, "{out}");
    assert!(path.is_dir(), "{out}");
    assert!(!out.contains("plugins-sync-path-digest-ignored"), "{out}");
}

/// A path entry that names no directory is read from an archive: the project file at the path, or
/// the cached archive of its digest once nothing is there. Only a directory opened in place is
/// exempt from the revocation list, so a list that names that archive stops sync with the file
/// present, and `status` reports the plugin revoked once the file is gone, also when its trust was
/// recorded (plugins.md, section 7).
#[test]
fn a_revoked_archive_behind_a_path_entry_stops_sync_and_status_reports_it_revoked() {
    let f = Fixture::new();
    let manifest = common::plugin_manifest("style", "1.0.0", "data");
    let archive = signed_fixture::targz(&[
        ("slopvac-plugin.toml", manifest.as_bytes()),
        ("rules.yml", b"a: b\n"),
    ]);
    fs::create_dir_all(f.project().join("dist")).unwrap();
    fs::write(f.project().join("dist/style.tar.gz"), &archive).unwrap();
    let digest = slopvac_plugins::oci::Digest::of(&archive).to_string();
    f.write_lock(&[path_entry("style", "1.0.0", "dist/style.tar.gz", &digest)]);
    assert_eq!(f.run(&["sync"], false, |s| s).result.unwrap(), 0);
    assert_eq!(f.run(&["trust", "style"], false, |s| s).result.unwrap(), 0);
    let trusted = f.run(&["status"], false, |s| s);
    assert_eq!(trusted.out, "style 1.0.0 (data): installed; trusted\n");
    f.revoke(&[&digest]);

    let synced = f.run(&["sync"], false, |s| s).result.unwrap_err();
    fs::remove_file(f.project().join("dist/style.tar.gz")).unwrap();
    let status = f.run(&["status"], false, |s| s);

    assert_eq!(synced.code(), "plugin-revoked");
    assert_eq!(
        synced.to_string(),
        format!("plugin `style`: artifact {digest} is on the revocation list")
    );
    assert_eq!(
        status.out,
        "style 1.0.0 (data): installed; revoked; trust revoked\n"
    );
}

/// A loader that changes the project before it loads: `before` runs first, then the plugin is
/// resolved as the binary's loader resolves it, through [`Store::installed_tree`], so a load
/// after the change reads whichever tree the store then finds.
struct ChangingLoader<F: Fn()> {
    id: String,
    project: PathBuf,
    cache: PathBuf,
    before: F,
}

impl<F: Fn()> ChangingLoader<F> {
    /// The plugin of the tree at `root`, whose pass gave `tree` and `manifest`, as the binary's
    /// loader builds it.
    fn built(
        &self,
        root: &Path,
        tree: slopvac_plugins::extract::TreeHash,
        manifest: Vec<u8>,
        in_place: bool,
        locked: &LockedPlugin,
    ) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        let in_place = in_place.then(|| slopvac_plugins::sync::InPlace {
            project_root: self.project.clone(),
            id: locked.id.clone(),
            rel: "plugins/fake".to_owned(),
        });
        let vp = VerifiedPlugin {
            exec: slopvac_plugins::extract::ExecSource::Listed,
            name: self.id.clone(),
            version: Some("1.0.0".into()),
            source: "test".into(),
            runtime: Ok(loaded_runtime(&manifest)?),
            manifest,
            root: root.to_path_buf(),
            tree,
            // A path source has no manifest digest or key id: the list names it through the lock.
            manifest_digest: None,
            key_fingerprint: None,
            key_id: None,
            in_place,
        };
        let spec = PluginSpec {
            name: self.id.clone(),
            program: root.join("plugin"),
            args: vec![],
            cwd: root.to_path_buf(),
            declaration: common::decl(),
            path_env: std::env::temp_dir().to_string_lossy().into_owned(),
            env: vec![],
        };
        Ok((vp, spec))
    }
}

impl<F: Fn()> PluginLoader for ChangingLoader<F> {
    fn load(&self, locked: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        (self.before)();
        if locked.id.as_str() != self.id {
            return Err("no such plugin tree".to_owned().into());
        }
        let tree = slopvac_plugins::sync::Store::new(&self.cache)
            .installed_tree(
                &self.project,
                locked,
                slopvac_plugins::extract::Limits::default(),
            )
            .unwrap()
            .expect("an installed tree");
        let hash = tree_hash_as(&tree.dir, slopvac_plugins::extract::ExecSource::Modes).unwrap();
        let manifest = common::manifest_of(&tree.dir);
        self.built(&tree.dir, hash, manifest, tree.opened.is_some(), locked)
    }

    /// As the binary's loader: the plugin is built from the inspection's pass and reads nothing.
    fn load_inspected(
        &self,
        locked: &LockedPlugin,
        inspected: &slopvac_plugins::sync::InspectedDir,
    ) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        (self.before)();
        if locked.id.as_str() != self.id {
            return Err("no such plugin tree".to_owned().into());
        }
        let manifest = inspected.manifest.clone().unwrap_or_default();
        self.built(
            &inspected.dir,
            inspected.hash.clone(),
            manifest,
            true,
            locked,
        )
    }
}

/// The inert code plugin `fake` as an archive, and its digest.
fn fake_code_archive() -> (Vec<u8>, String) {
    let manifest = common::plugin_manifest("fake", "1.0.0", "code");
    let archive = signed_fixture::targz(&[
        ("slopvac-plugin.toml", manifest.as_bytes()),
        ("plugin", b"#!/bin/sh\nexit 0\n"),
    ]);
    let digest = slopvac_plugins::oci::Digest::of(&archive).to_string();
    (archive, digest)
}

/// `plugins trust` of a code plugin takes the revocation exemption of a directory from the tree
/// that its load read, not from an earlier look at the path. The directory is there when the
/// command starts and gone when the loader resolves the entry, so the load reads the cached,
/// revoked archive: trust is refused and nothing is recorded (plugins.md, section 7).
#[test]
fn trust_refuses_a_revoked_archive_that_the_load_reads_once_the_directory_is_gone() {
    let f = Fixture::new();
    let (archive, digest) = fake_code_archive();
    let path = f.project().join("plugins/fake");
    fs::create_dir_all(f.project().join("plugins")).unwrap();
    fs::write(&path, &archive).unwrap();
    f.write_lock(&[code_path_entry("fake", "plugins/fake", &digest)]);
    assert_eq!(f.run(&["sync"], false, |s| s).result.unwrap(), 0);
    fs::remove_file(&path).unwrap();
    fs::create_dir_all(&path).unwrap();
    fs::write(
        path.join("slopvac-plugin.toml"),
        common::plugin_manifest("fake", "1.0.0", "code"),
    )
    .unwrap();
    f.revoke(&[&digest]);
    let loader = ChangingLoader {
        id: "fake".to_owned(),
        project: f.project(),
        cache: f.cache(),
        before: || fs::remove_dir_all(&path).unwrap(),
    };

    let err = f
        .run(&["trust", "fake"], false, |s| s.loader(loader))
        .result
        .unwrap_err();

    assert_eq!(err.code(), "plugins-trust-revoked-plugin");
    assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 0);
}

/// `plugins status` takes the revocation exemption of a directory from the tree that it
/// inspected, not from a later look at the path. `style` is read from its cached, revoked archive;
/// its directory appears right after that inspection, so `style` is still reported revoked and the
/// exit is 2 (plugins.md, section 7). The look that ends the entry finds the directory, so the
/// archive's trust state is not given: the line says the source changed (slopvac-8l4.32).
#[test]
fn status_reports_a_revoked_archive_that_it_inspected_before_a_directory_appears() {
    let f = Fixture::new();
    let manifest = common::plugin_manifest("style", "1.0.0", "data");
    let archive = signed_fixture::targz(&[
        ("slopvac-plugin.toml", manifest.as_bytes()),
        ("rules.yml", b"a: b\n"),
    ]);
    let style = f.project().join("plugins/style");
    fs::create_dir_all(f.project().join("plugins")).unwrap();
    fs::write(&style, &archive).unwrap();
    let digest = slopvac_plugins::oci::Digest::of(&archive).to_string();
    f.write_lock(&[path_entry("style", "1.0.0", "plugins/style", &digest)]);
    assert_eq!(f.run(&["sync"], false, |s| s).result.unwrap(), 0);
    fs::remove_file(&style).unwrap();
    f.revoke(&[&digest]);
    let appear = move |_: &Path| {
        if !style.exists() {
            fs::create_dir_all(&style).unwrap();
            fs::write(style.join("slopvac-plugin.toml"), &manifest).unwrap();
        }
    };

    let ran = f.run(&["status"], false, |s| s.status_observer(appear));

    assert_eq!(ran.result.unwrap(), 2, "{}", ran.out);
    assert_eq!(
        ran.out,
        "style 1.0.0 (data): installed; revoked; trust state unknown: the source changed while \
         status read it; run `slopvac plugins status` again\n"
    );
    assert!(f.project().join("plugins/style").is_dir());
}

/// `plugins status` keys the trust of a data plugin on the tree that it inspected. `style` is an
/// untrusted directory when the status reads it; the directory is gone right after that
/// inspection, and the cached archive of the lock digest is trusted. The trust of that archive is
/// not the directory's, so `style` is not reported trusted (plugins.md, section 8).
#[test]
fn status_keys_a_data_plugin_on_the_directory_it_inspected_once_the_directory_is_gone() {
    let f = Fixture::new();
    let manifest = common::plugin_manifest("style", "1.0.0", "data");
    let archive = signed_fixture::targz(&[
        ("slopvac-plugin.toml", manifest.as_bytes()),
        ("rules.yml", b"a: b\n"),
    ]);
    let style = f.project().join("plugins/style");
    fs::create_dir_all(f.project().join("plugins")).unwrap();
    fs::write(&style, &archive).unwrap();
    let digest = slopvac_plugins::oci::Digest::of(&archive).to_string();
    f.write_lock(&[path_entry("style", "1.0.0", "plugins/style", &digest)]);
    assert_eq!(f.run(&["sync"], false, |s| s).result.unwrap(), 0);
    assert_eq!(f.run(&["trust", "style"], false, |s| s).result.unwrap(), 0);
    assert_eq!(
        f.run(&["status"], false, |s| s).out,
        "style 1.0.0 (data): installed; trusted\n"
    );
    fs::remove_file(&style).unwrap();
    fs::create_dir_all(&style).unwrap();
    fs::write(style.join("slopvac-plugin.toml"), &manifest).unwrap();
    let removed = style.clone();
    let remove = move |_: &Path| {
        if removed.exists() {
            fs::remove_dir_all(&removed).unwrap();
        }
    };

    let ran = f.run(&["status"], false, |s| s.status_observer(remove));

    assert!(
        ran.out
            .starts_with("style 1.0.0 (data): installed; trust state unknown: "),
        "{}",
        ran.out
    );
    assert!(!style.exists());
}

/// `plugins status` takes the trust state of a code plugin read in place from the directory that
/// it inspected, not from a second read of the path. `fake` is an untrusted directory when the
/// status reads it, and gone when its trust is looked up, while the cached archive of the lock
/// digest is trusted. The trust of that archive is not reported for the directory: the trust hash
/// of the inspected tree covers its location, which no longer resolves, so the trust state is
/// unknown (plugins.md, section 8).
#[test]
fn status_reports_the_code_directory_it_inspected_once_the_directory_is_gone() {
    let f = Fixture::new();
    let (archive, digest) = fake_code_archive();
    let path = f.project().join("plugins/fake");
    fs::create_dir_all(f.project().join("plugins")).unwrap();
    fs::write(&path, &archive).unwrap();
    f.write_lock(&[code_path_entry("fake", "plugins/fake", &digest)]);
    assert_eq!(f.run(&["sync"], false, |s| s).result.unwrap(), 0);
    let unchanged = ChangingLoader {
        id: "fake".to_owned(),
        project: f.project(),
        cache: f.cache(),
        before: || {},
    };
    let trusted = f.run(&["trust", "fake"], false, |s| s.loader(unchanged));
    assert_eq!(trusted.result.unwrap(), 0, "{}", trusted.out);
    fs::remove_file(&path).unwrap();
    fs::create_dir_all(&path).unwrap();
    fs::write(
        path.join("slopvac-plugin.toml"),
        common::plugin_manifest("fake", "1.0.0", "code"),
    )
    .unwrap();
    let removing = ChangingLoader {
        id: "fake".to_owned(),
        project: f.project(),
        cache: f.cache(),
        before: || fs::remove_dir_all(&path).unwrap(),
    };

    let ran = f.run(&["status"], false, |s| s.loader(removing));

    assert_eq!(
        ran.out,
        "fake 1.0.0 (code): installed; trust state unknown: plugins-trust-inputs-failed: \
         resolving the plugin tree: entity not found\n"
    );
    assert_eq!(ran.result.unwrap(), 0);

    // A link to nothing that takes the directory's place leaves the trust state unknown too,
    // but the look that ends the entry refuses the link, as the inspection does.
    fs::create_dir_all(&path).unwrap();
    fs::write(
        path.join("slopvac-plugin.toml"),
        common::plugin_manifest("fake", "1.0.0", "code"),
    )
    .unwrap();
    let linking = ChangingLoader {
        id: "fake".to_owned(),
        project: f.project(),
        cache: f.cache(),
        before: || {
            fs::remove_dir_all(&path).unwrap();
            std::os::unix::fs::symlink("nothing", &path).unwrap();
        },
    };

    let ran = f.run(&["status"], false, |s| s.loader(linking));

    assert_eq!(ran.out, "");
    assert_eq!(ran.result.unwrap_err().code(), "sync-failed");
}

/// `plugins status` takes the trust state of a code plugin read in place from the revision of the
/// directory that it inspected. Revision B of `plugins/fake` is trusted; revision A, which is not,
/// is there when the status reads the directory, and B is back when its trust is looked up. The
/// line gives A's state, never B's trust (plugins.md, section 8).
#[test]
fn status_reports_the_code_revision_it_inspected_when_the_directory_changes_before_its_trust() {
    let f = Fixture::new();
    let path = f.project().join("plugins/fake");
    let write_revision = |program: &str| {
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("slopvac-plugin.toml"),
            common::plugin_manifest("fake", "1.0.0", "code"),
        )
        .unwrap();
        fs::write(path.join("plugin"), program).unwrap();
    };
    let revision_a = "#!/bin/sh\nexit 1\n";
    let revision_b = "#!/bin/sh\nexit 0\n";
    write_revision(revision_b);
    f.write_lock(&[code_path_entry("fake", "plugins/fake", OTHER_HASH)]);
    assert_eq!(f.run(&["sync"], false, |s| s).result.unwrap(), 0);
    let unchanged = ChangingLoader {
        id: "fake".to_owned(),
        project: f.project(),
        cache: f.cache(),
        before: || {},
    };
    let trusted = f.run(&["trust", "fake"], false, |s| s.loader(unchanged));
    assert_eq!(trusted.result.unwrap(), 0, "{}", trusted.out);
    write_revision(revision_a);
    let back_to_b = ChangingLoader {
        id: "fake".to_owned(),
        project: f.project(),
        cache: f.cache(),
        before: || write_revision(revision_b),
    };

    let ran = f.run(&["status"], false, |s| s.loader(back_to_b));

    assert_eq!(
        ran.out,
        "fake 1.0.0 (code): installed; not trusted; run `slopvac plugins trust fake`\n"
    );
    assert_eq!(ran.result.unwrap(), 0);
}

/// `plugins status` gives no trust state for a code plugin whose load read a directory in place
/// where the inspection read the cached archive. `fake` is installed from its archive when the
/// status reads it; a directory appears at its path before the load, so the load reads that
/// directory. Its trust is not reported for the archive: the line says the source changed and the
/// exit is 2 (plugins.md, section 8).
#[test]
fn status_reports_a_code_plugin_whose_directory_appeared_before_its_load_as_incomplete() {
    let f = Fixture::new();
    let (archive, digest) = fake_code_archive();
    let path = f.project().join("plugins/fake");
    fs::create_dir_all(f.project().join("plugins")).unwrap();
    fs::write(&path, &archive).unwrap();
    f.write_lock(&[code_path_entry("fake", "plugins/fake", &digest)]);
    assert_eq!(f.run(&["sync"], false, |s| s).result.unwrap(), 0);
    fs::remove_file(&path).unwrap();
    let appearing = ChangingLoader {
        id: "fake".to_owned(),
        project: f.project(),
        cache: f.cache(),
        before: || {
            fs::create_dir_all(&path).unwrap();
            fs::write(
                path.join("slopvac-plugin.toml"),
                common::plugin_manifest("fake", "1.0.0", "code"),
            )
            .unwrap();
        },
    };

    let ran = f.run(&["status"], false, |s| s.loader(appearing));

    assert_eq!(
        ran.out,
        "fake 1.0.0 (code): installed; trust state unknown: the source changed while status read \
         it; run `slopvac plugins status` again\n"
    );
    assert_eq!(ran.result.unwrap(), 2);
}

/// A loader that changes the project with `before` and then fails, as the binary's loader fails
/// on a directory that is not a complete plugin tree.
struct RefusingLoader<F: Fn()>(F);

impl<F: Fn()> PluginLoader for RefusingLoader<F> {
    fn load(&self, _: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        (self.0)();
        Err("the plugin tree is incomplete".to_owned().into())
    }
}

/// A directory that appears over a code plugin's archive before its load, and that the load
/// refuses, is still a source change: the line says so in place of the load's failure and the
/// exit is 2 (plugins.md, section 8; slopvac-8l4.32).
#[test]
fn status_reports_an_incomplete_directory_that_appeared_before_the_load_as_a_source_change() {
    let f = Fixture::new();
    let (archive, digest) = fake_code_archive();
    let path = f.project().join("plugins/fake");
    fs::create_dir_all(f.project().join("plugins")).unwrap();
    fs::write(&path, &archive).unwrap();
    f.write_lock(&[code_path_entry("fake", "plugins/fake", &digest)]);
    assert_eq!(f.run(&["sync"], false, |s| s).result.unwrap(), 0);
    fs::remove_file(&path).unwrap();
    let appearing = RefusingLoader(|| fs::create_dir_all(&path).unwrap());

    let ran = f.run(&["status"], false, |s| s.loader(appearing));

    assert_eq!(
        ran.out,
        "fake 1.0.0 (code): installed; trust state unknown: the source changed while status read \
         it; run `slopvac plugins status` again\n"
    );
    assert_eq!(ran.result.unwrap(), 2);
}

/// A code plugin's directory that another directory replaces after the status inspected it is
/// reported as a source change, not with the trust of the tree that is gone: `fake` is trusted
/// when the status reads it, and an untrusted tree takes its path before its trust is looked up
/// (slopvac-8l4.32).
#[test]
fn status_reports_a_code_directory_replaced_after_the_inspection_as_a_source_change() {
    let f = Fixture::new();
    let path = f.project().join("plugins/fake");
    let write_revision = |program: &str| {
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("slopvac-plugin.toml"),
            common::plugin_manifest("fake", "1.0.0", "code"),
        )
        .unwrap();
        fs::write(path.join("plugin"), program).unwrap();
    };
    write_revision("#!/bin/sh\nexit 0\n");
    f.write_lock(&[code_path_entry("fake", "plugins/fake", OTHER_HASH)]);
    assert_eq!(f.run(&["sync"], false, |s| s).result.unwrap(), 0);
    let unchanged = ChangingLoader {
        id: "fake".to_owned(),
        project: f.project(),
        cache: f.cache(),
        before: || {},
    };
    let trusted = f.run(&["trust", "fake"], false, |s| s.loader(unchanged));
    assert_eq!(trusted.result.unwrap(), 0, "{}", trusted.out);
    let moved = f.project().join("plugins/fake.old");
    let replacing = ChangingLoader {
        id: "fake".to_owned(),
        project: f.project(),
        cache: f.cache(),
        before: || {
            if !moved.exists() {
                fs::rename(&path, &moved).unwrap();
                write_revision("#!/bin/sh\nexit 1\n");
            }
        },
    };

    let ran = f.run(&["status"], false, |s| s.loader(replacing));

    assert_eq!(
        ran.out,
        "fake 1.0.0 (code): installed; trust state unknown: the source changed while status read \
         it; run `slopvac plugins status` again\n"
    );
    assert_eq!(ran.result.unwrap(), 2);
}

/// A loader that loads with `inner` and then changes the project with `after` before it returns.
struct ChangedAfterLoad<L, F: Fn()> {
    inner: L,
    after: F,
}

impl<L: PluginLoader, F: Fn()> PluginLoader for ChangedAfterLoad<L, F> {
    fn load(&self, locked: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        let loaded = self.inner.load(locked);
        (self.after)();
        loaded
    }
}

/// A code plugin whose load read its cached archive is reported as a source change when a
/// directory appears at its path before the load returns: the archive's trust state is not given
/// for the directory now there, and the exit is 2 (plugins.md, section 8; slopvac-8l4.32).
#[test]
fn status_reports_a_directory_that_appeared_after_the_archive_load_as_a_source_change() {
    let f = Fixture::new();
    let (archive, digest) = fake_code_archive();
    let path = f.project().join("plugins/fake");
    fs::create_dir_all(f.project().join("plugins")).unwrap();
    fs::write(&path, &archive).unwrap();
    f.write_lock(&[code_path_entry("fake", "plugins/fake", &digest)]);
    assert_eq!(f.run(&["sync"], false, |s| s).result.unwrap(), 0);
    fs::remove_file(&path).unwrap();
    let appearing = ChangedAfterLoad {
        inner: ChangingLoader {
            id: "fake".to_owned(),
            project: f.project(),
            cache: f.cache(),
            before: || {},
        },
        after: || fs::create_dir_all(&path).unwrap(),
    };

    let ran = f.run(&["status"], false, |s| s.loader(appearing));

    assert_eq!(
        ran.out,
        "fake 1.0.0 (code): installed; trust state unknown: the source changed while status read \
         it; run `slopvac plugins status` again\n"
    );
    assert_eq!(ran.result.unwrap(), 2);
}

/// A link that takes the place of a code plugin's archive path before a load that fails is
/// refused as the inspection refuses it, with `sync-failed` naming the plugin and its source, not
/// taken for a directory (slopvac-8l4.32).
#[cfg(unix)]
#[test]
fn status_refuses_a_link_that_appeared_before_a_failed_load_as_the_inspection_does() {
    let f = Fixture::new();
    let (archive, digest) = fake_code_archive();
    let path = f.project().join("plugins/fake");
    fs::create_dir_all(f.project().join("plugins")).unwrap();
    fs::write(&path, &archive).unwrap();
    f.write_lock(&[code_path_entry("fake", "plugins/fake", &digest)]);
    assert_eq!(f.run(&["sync"], false, |s| s).result.unwrap(), 0);
    fs::remove_file(&path).unwrap();
    let outside = support::scratch();
    let linking = RefusingLoader(|| std::os::unix::fs::symlink(outside.path(), &path).unwrap());

    let ran = f.run(&["status"], false, |s| s.loader(linking));

    let err = ran.result.unwrap_err();
    assert_eq!(err.code(), "sync-failed");
    assert_eq!(
        err.to_string(),
        "plugin `fake`: path source `plugins/fake` goes through a link"
    );
    assert_eq!(ran.out, "");
}

#[test]
fn sync_reports_a_repaired_cache_file_by_plugin_and_without_a_path() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let manifest = common::plugin_manifest("style", "1.0.0", "data");
    let archive = signed_fixture::targz(&[
        ("slopvac-plugin.toml", manifest.as_bytes()),
        ("rules.yml", b"a: b\n"),
    ]);
    fs::create_dir_all(f.project().join("dist")).unwrap();
    fs::write(f.project().join("dist/style.tar.gz"), &archive).unwrap();
    let digest = slopvac_plugins::oci::Digest::of(&archive);
    f.write_lock(&[path_entry(
        "style",
        "1.0.0",
        "dist/style.tar.gz",
        &digest.to_string(),
    )]);
    assert_eq!(f.run(&["sync"], false, |s| s).result.unwrap(), 0);
    let blob = f.cache().join("blobs").join(digest.hex());
    fs::set_permissions(&blob, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(&blob, b"swapped").unwrap();

    let ran = f.run(&["sync"], false, |s| s);

    assert_eq!(ran.result.unwrap(), 0);
    assert!(
        ran.out.contains(
            "style: a cached file was not what it should be; it was removed and fetched again\n"
        ),
        "{}",
        ran.out
    );
    assert!(
        !ran.out.contains(f.base.path().to_str().unwrap()),
        "{}",
        ran.out
    );
}

#[test]
fn sync_keeps_its_verification_a_revoked_digest_stops_it_with_the_cause() {
    let f = Fixture::new();
    // Only an OCI, archive or git digest is revocable; the list is checked before any fetch.
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    f.revoke(&[OTHER_HASH]);
    let err = f.run(&["sync"], true, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "plugin-revoked");
    assert!(err.to_string().contains("revocation list"), "{err}");
}

// ---- lock errors and CI ----------------------------------------------------------------

#[test]
fn a_lock_that_does_not_parse_reports_where_and_never_what_it_said() {
    let f = Fixture::new();
    // A rejected value that a message could echo, under a key that is not a lock key.
    f.write_lock(&[
        "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         source = \"plugins/style\"\ndigest = \"SECRET-VALUE\"\n"
            .to_owned(),
    ]);
    let err = f.run(&["status"], false, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "plugins-lock-invalid");
    assert_eq!(err.to_string(), "invalid value at /plugins/0/digest");
}

#[test]
fn a_lock_that_does_not_parse_carries_none_of_its_text_in_the_error_chain() {
    let f = Fixture::new();
    f.write_lock(&[
        "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         source = \"plugins/style\"\ndigest = \"SECRET-VALUE\"\n"
            .to_owned(),
    ]);
    let err = f.run(&["status"], false, |s| s).result.unwrap_err();
    let mut chain = vec![err.to_string()];
    let mut next = std::error::Error::source(&err);
    while let Some(cause) = next {
        chain.push(cause.to_string());
        next = cause.source();
    }
    assert!(chain.len() > 1, "the error keeps a cause: {chain:?}");
    assert!(
        chain.iter().all(|link| !link.contains("SECRET-VALUE")),
        "{chain:?}"
    );
}

#[test]
fn sync_in_ci_without_a_lock_fails_and_outside_ci_passes() {
    let f = Fixture::new();
    assert_eq!(f.run(&["sync"], false, |s| s).result.unwrap(), 0);
    let err = f.run(&["sync"], false, Setup::locked).result.unwrap_err();
    assert_eq!(err.code(), "plugins-lock-unreadable");
}

#[test]
fn sync_in_ci_refuses_a_configured_plugin_that_is_not_locked() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    let err = f
        .run(&["sync"], false, |s| {
            s.locked().configured(&["style", "extra"])
        })
        .result
        .unwrap_err();
    assert_eq!(err.code(), "lock-mismatch");
    assert!(
        err.to_string()
            .contains("unlocked: extra is configured but not in the lock"),
        "{err}"
    );
}

#[test]
fn sync_in_ci_refuses_a_locked_plugin_that_is_no_longer_configured() {
    let f = Fixture::new();
    f.write_lock(&[
        oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH),
        oci_entry("old", "data", "1.0.0", "r.example", HASH),
    ]);
    let err = f
        .run(&["sync"], false, |s| s.locked().configured(&["style"]))
        .result
        .unwrap_err();
    assert_eq!(err.code(), "lock-mismatch");
    assert!(
        err.to_string()
            .contains("removed: old is locked but was not resolved"),
        "{err}"
    );
}

/// The configured entries are the one list of configured plugins: a caller that passes only
/// them gets the same id check as from the config, so a configured and locked plugin is not
/// reported as no longer needed.
#[test]
fn sync_in_ci_reads_the_configured_ids_from_the_configured_entries() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    let err = f
        .run(&["sync"], false, |s| {
            s.locked().plugin("style", Some("^1.2"))
        })
        .result
        .unwrap_err();
    // The drift check passes, so sync goes on to the entry itself, which `oci_entry` locks
    // with no signature record.
    assert_eq!(err.code(), "sync-unsigned", "{err}");
}

// ---- outdated and update ------------------------------------------------------------

#[test]
fn outdated_lists_a_newer_version_from_the_registry() {
    let f = Fixture::new();
    let server = tag_registry(&["1.2.0", "1.3.0"]);
    f.write_lock(&[oci_entry(
        "style",
        "data",
        "1.2.0",
        &server.registry(),
        OTHER_HASH,
    )]);
    let ran = f.run(&["outdated"], true, |s| s.range("style", "^1.2"));
    assert_eq!(ran.result.unwrap(), 0);
    assert!(
        ran.out.contains("style") && ran.out.contains("1.3.0"),
        "{}",
        ran.out
    );
}

/// A registry that needs a token for `acme/style` and gives an anonymous one to any request.
fn authed_tag_registry(tags: &'static [&str]) -> Server {
    Server::start(oci_server::with_auth("reg", None, move |_| {
        Response::new(200).json(&serde_json::json!({ "tags": tags }))
    }))
}

#[test]
fn a_refused_helper_with_anonymous_access_prints_one_coded_notice_and_exits_zero() {
    let f = Fixture::new();
    let server = authed_tag_registry(&["1.2.0", "1.3.0"]);
    f.write_lock(&[oci_entry(
        "style",
        "data",
        "1.2.0",
        &server.registry(),
        OTHER_HASH,
    )]);
    let ran = f.run_refused(&["outdated"], |s| s.range("style", "^1.2"));
    assert_eq!(ran.result.unwrap(), 0);
    assert!(ran.out.contains("1.3.0"), "{}", ran.out);
    assert!(!ran.out.contains("notice["), "{}", ran.out);
    let lines: Vec<&str> = ran.notices.lines().collect();
    assert_eq!(lines.len(), 1, "{}", ran.notices);
    let line = lines[0];
    assert!(
        line.starts_with("notice[credential-helper-anonymous]: "),
        "{line}"
    );
    assert!(line.contains(&server.registry()), "{line}");
    assert!(line.contains("docker-credential-x"), "{line}");
    assert!(line.contains("<external>/bin"), "{line}");
    assert!(line.contains("Tighten the permissions"), "{line}");
}

#[test]
fn update_json_lists_the_unchanged_plugin_and_no_notice() {
    let f = Fixture::new();
    let server = tag_registry(&["1.2.0"]);
    f.write_lock(&[oci_entry(
        "style",
        "data",
        "1.2.0",
        &server.registry(),
        OTHER_HASH,
    )]);
    let ran = f.run_json(&["update"], true, |s| s.range("style", "^1.2"));
    assert_eq!(ran.result.unwrap(), 0);
    let doc = plugins_output::document(&ran.out);
    assert_eq!(doc["command"], "update");
    assert_eq!(doc["slopvac_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        doc["result"]["updates"],
        serde_json::json!([{"id": "style", "locked": "1.2.0", "outcome": "unchanged"}])
    );
    assert_eq!(doc["notices"], serde_json::json!([]));
    assert!(doc.get("error").is_none(), "{}", ran.out);
}

#[test]
fn update_json_with_a_refused_helper_holds_the_refusal_and_one_anonymous_notice() {
    let f = Fixture::new();
    let server = authed_tag_registry(&["1.2.0", "1.3.0"]);
    f.write_lock(&[oci_entry(
        "style",
        "data",
        "1.2.0",
        &server.registry(),
        OTHER_HASH,
    )]);
    let ran = f.run_refused_json(&["update"], |s| s.range("style", "^1.2"));
    assert_eq!(ran.result.unwrap(), 2);
    assert!(!ran.out.contains("notice["), "{}", ran.out);
    let doc = plugins_output::document(&ran.out);
    let update = &doc["result"]["updates"][0];
    assert_eq!(update["outcome"], "refused", "{}", ran.out);
    assert!(update["refused"].is_string(), "{}", ran.out);
    assert_eq!(
        plugins_output::notice_codes(&doc),
        ["credential-helper-anonymous"]
    );
    let notice = &doc["notices"][0];
    assert_eq!(notice["level"], "warning");
    let message = notice["message"].as_str().unwrap();
    assert!(message.contains(&server.registry()), "{message}");
    assert!(message.contains("<external>/bin"), "{message}");
}

#[test]
fn an_offline_update_json_prints_the_error_with_its_code_and_keeps_the_exit() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    let ran = f.run_json(&["update"], false, |s| s);
    let err = ran.result.unwrap_err();
    assert_eq!(err.exit_code(), 2);
    let doc = plugins_output::document(&ran.out);
    assert_eq!(doc["error"]["code"], "offline-network-needed");
    assert_eq!(doc["error"]["message"], err.to_string());
    assert!(doc.get("result").is_none(), "{}", ran.out);
}

#[test]
fn outdated_json_lists_the_update_and_holds_its_notice() {
    let f = Fixture::new();
    let server = tag_registry(&["1.2.0", "1.3.0", "2.0.0"]);
    f.write_lock(&[oci_entry(
        "style",
        "data",
        "1.2.0",
        &server.registry(),
        OTHER_HASH,
    )]);
    let ran = f.run_json(&["outdated"], true, |s| s.range("style", "^1.2"));
    assert_eq!(ran.result.unwrap(), 0);
    let doc = plugins_output::document(&ran.out);
    assert_eq!(doc["command"], "outdated");
    assert_eq!(
        doc["result"],
        serde_json::json!({
            "plugins": [{
                "id": "style",
                "locked": "1.2.0",
                "update": "1.3.0",
                "outside_range": "2.0.0"
            }],
            "failed": []
        })
    );
    assert_eq!(
        plugins_output::notice_codes(&doc),
        ["plugins-sync-notice-update", "plugins-sync-notice-outside"]
    );
    assert!(
        doc["notices"][0]["message"]
            .as_str()
            .unwrap()
            .contains("1.3.0"),
        "{}",
        ran.out
    );
}

/// A stable version that the range allows is never `outside_range`, also when the update is a
/// later prerelease in range.
#[test]
fn outdated_json_keeps_a_stable_version_in_range_out_of_outside_range() {
    let f = Fixture::new();
    let server = tag_registry(&["1.8.0", "1.9.0", "2.0.0-rc.1"]);
    f.write_lock(&[oci_entry(
        "style",
        "data",
        "1.8.0",
        &server.registry(),
        OTHER_HASH,
    )]);
    let ran = f.run_json(&["outdated"], true, |s| {
        s.range("style", ">=1.0.0, <2.0.0-rc.2")
    });
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    let doc = plugins_output::document(&ran.out);
    assert_eq!(
        doc["result"]["plugins"],
        serde_json::json!([{ "id": "style", "locked": "1.8.0", "update": "2.0.0-rc.1" }]),
        "{}",
        ran.out
    );
    assert_eq!(
        plugins_output::notice_codes(&doc),
        ["plugins-sync-notice-update"],
        "{}",
        ran.out
    );
}

#[test]
fn outdated_json_with_a_refused_helper_holds_the_update_and_then_the_anonymous_notice() {
    let f = Fixture::new();
    let server = authed_tag_registry(&["1.2.0", "1.3.0"]);
    f.write_lock(&[oci_entry(
        "style",
        "data",
        "1.2.0",
        &server.registry(),
        OTHER_HASH,
    )]);
    let ran = f.run_refused_json(&["outdated"], |s| s.range("style", "^1.2"));
    assert_eq!(ran.result.unwrap(), 0);
    assert!(!ran.out.contains("notice["), "{}", ran.out);
    let doc = plugins_output::document(&ran.out);
    assert_eq!(doc["result"]["plugins"][0]["update"], "1.3.0");
    assert_eq!(
        plugins_output::notice_codes(&doc),
        ["plugins-sync-notice-update", "credential-helper-anonymous"]
    );
}

#[test]
fn outdated_json_lists_a_plugin_it_could_not_check_by_its_code_and_exits_2() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry(
        "style",
        "data",
        "1.2.0",
        "127.0.0.1:1",
        OTHER_HASH,
    )]);
    let ran = f.run_json(&["outdated"], true, |s| s.range("style", "^1.2"));
    assert_eq!(ran.result.unwrap(), 2);
    let doc = plugins_output::document(&ran.out);
    let failed = &doc["result"]["failed"][0];
    assert_eq!(failed["id"], "style", "{}", ran.out);
    assert!(failed["code"].is_string(), "{}", ran.out);
    assert!(failed["reason"].is_string(), "{}", ran.out);
    assert!(!ran.out.contains("127.0.0.1"), "{}", ran.out);
}

#[test]
fn an_offline_outdated_json_prints_the_error_and_keeps_the_exit() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    let ran = f.run_json(&["outdated"], false, |s| s);
    let err = ran.result.unwrap_err();
    assert_eq!(err.exit_code(), 2);
    let doc = plugins_output::document(&ran.out);
    assert_eq!(doc["command"], "outdated");
    assert_eq!(doc["error"]["code"], "offline-network-needed");
    assert!(doc.get("result").is_none(), "{}", ran.out);
}

#[test]
fn an_offline_search_json_without_a_cache_prints_the_error() {
    let f = Fixture::new();
    let ran = f.run_json(&["search", "acme"], false, |s| s);
    let err = ran.result.unwrap_err();
    assert_eq!(err.exit_code(), 2);
    let doc = plugins_output::document(&ran.out);
    assert_eq!(doc["command"], "search");
    assert_eq!(doc["error"]["code"], "offline-network-needed");
}

#[test]
fn the_text_commands_ignore_the_json_entry() {
    let f = Fixture::new();
    let text = f.run(&["status"], false, |s| s);
    let json = f.run_json(&["status"], false, |s| s);
    assert_eq!(text.out, json.out);
}

/// A notice stream that fails every write.
struct FailingWriter;

impl std::io::Write for FailingWriter {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
    }
}

#[test]
fn a_notice_that_cannot_be_written_leaves_a_successful_command_at_exit_zero() {
    let f = Fixture::new();
    let server = authed_tag_registry(&["1.2.0", "1.3.0"]);
    f.write_lock(&[oci_entry(
        "style",
        "data",
        "1.2.0",
        &server.registry(),
        OTHER_HASH,
    )]);
    let capture = log_capture::Capture::default();
    let (result, out) = tracing::subscriber::with_default(capture.clone(), || {
        f.run_refused_into(
            &["outdated"],
            |s| s.range("style", "^1.2"),
            RefusedHelper("<external>/bin"),
            &mut FailingWriter,
        )
    });
    assert_eq!(result.unwrap(), 0);
    assert!(out.contains("1.3.0"), "{out}");
    let debug: Vec<_> = capture
        .events()
        .into_iter()
        .filter(|(level, fields)| {
            *level == tracing::Level::DEBUG
                && fields
                    .iter()
                    .any(|(_, v)| v.contains("notice") && v.contains("not written"))
        })
        .collect();
    assert_eq!(debug.len(), 1, "{:?}", capture.events());
    // The event names the failure, not the registry login it is about.
    let text = format!("{debug:?}");
    assert!(text.contains("credential-helper-anonymous"), "{text}");
    assert!(!text.contains("Bearer") && !text.contains("reg|"), "{text}");
}

/// The directory as a message shows it: the text between `it exists only in ` and the
/// sentence end.
fn shown_dir(text: &str) -> &str {
    let start = text.find("it exists only in ").expect(text) + "it exists only in ".len();
    let len = text[start..].find(". Tighten").expect(text);
    &text[start..start + len]
}

#[test]
fn a_notice_shows_a_helper_directory_as_the_refusal_error_does() {
    const DIR: &str = "<external>/we\\ird";
    let f = Fixture::new();
    let open = authed_tag_registry(&["1.2.0", "1.3.0"]);
    f.write_lock(&[oci_entry(
        "style",
        "data",
        "1.2.0",
        &open.registry(),
        OTHER_HASH,
    )]);
    let mut notices = Vec::new();
    let (result, _) = f.run_refused_into(
        &["outdated"],
        |s| s.range("style", "^1.2"),
        RefusedHelper(DIR),
        &mut notices,
    );
    assert_eq!(result.unwrap(), 0);
    let notice = String::from_utf8(notices).unwrap();
    // The refusal error that a registry needing the login reports.
    let error = slopvac_plugins::oci::OciError::HelperUntrusted {
        program: "docker-credential-x".into(),
        dir: DIR.into(),
    }
    .to_string();
    assert_eq!(shown_dir(&notice), shown_dir(&error), "{notice}\n{error}");
    assert_eq!(shown_dir(&error), "<external>/we\\\\ird", "{error}");
}

#[test]
fn a_refused_helper_that_the_registry_does_not_need_prints_no_notice() {
    let f = Fixture::new();
    let server = tag_registry(&["1.2.0", "1.3.0"]);
    f.write_lock(&[oci_entry(
        "style",
        "data",
        "1.2.0",
        &server.registry(),
        OTHER_HASH,
    )]);
    let ran = f.run_refused(&["outdated"], |s| s.range("style", "^1.2"));
    assert_eq!(ran.result.unwrap(), 0);
    assert_eq!(ran.notices, "");
}

#[test]
fn outdated_names_the_failure_by_its_code_and_never_echoes_the_registry() {
    let f = Fixture::new();
    // Nothing listens on this port, so the listing fails at connect.
    f.write_lock(&[oci_entry(
        "style",
        "data",
        "1.2.0",
        "127.0.0.1:1",
        OTHER_HASH,
    )]);
    let ran = f.run(&["outdated"], true, |s| s.range("style", "^1.2"));
    assert_eq!(ran.result.unwrap(), 2);
    assert!(
        ran.out
            .starts_with("style: cannot check for newer versions: "),
        "{}",
        ran.out
    );
    assert!(!ran.out.contains("127.0.0.1"), "{}", ran.out);
}

#[test]
fn outdated_offline_needs_the_network_and_says_so_with_the_shared_code() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    let err = f.run(&["outdated"], false, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "offline-network-needed");
    assert_eq!(
        err.to_string(),
        "offline: plugins outdated needs the network"
    );
}

#[test]
fn update_with_nothing_newer_leaves_the_lock_and_passes() {
    let f = Fixture::new();
    let server = tag_registry(&["1.2.0"]);
    f.write_lock(&[oci_entry(
        "style",
        "data",
        "1.2.0",
        &server.registry(),
        OTHER_HASH,
    )]);
    let ran = f.run(&["update"], true, |s| s.range("style", "^1.2"));
    assert_eq!(ran.result.unwrap(), 0);
    assert_eq!(ran.out, "style: unchanged at 1.2.0\n");
}

#[test]
fn update_refuses_a_newer_version_it_cannot_fetch_and_exits_2() {
    let f = Fixture::new();
    let server = tag_registry(&["1.2.0", "1.3.0"]);
    f.write_lock(&[oci_entry(
        "style",
        "data",
        "1.2.0",
        &server.registry(),
        OTHER_HASH,
    )]);
    let ran = f.run(&["update"], true, |s| s.range("style", "^1.2"));
    assert_eq!(ran.result.unwrap(), 2);
    assert!(ran.out.starts_with("style: refused: "), "{}", ran.out);
    // The line names the code of the retained cause and no free text.
    let reason = ran.out.trim_end().strip_prefix("style: refused: ").unwrap();
    // The fixture answers 404 for the candidate manifest, so the retained cause is a failed fetch.
    assert_eq!(reason, "sync-fetch");
}

#[test]
fn update_offline_fails_with_the_update_error_as_its_cause() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    let err = f.run(&["update"], false, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "offline-network-needed");
    assert_eq!(err.to_string(), "offline: plugins update needs the network");
}

/// A registry that serves the signed `style` 1.3.0 in `p` and lists the tags 1.2.0 and 1.3.0.
fn style_registry(p: &signed_fixture::Published) -> Server {
    let digest = p.digest.clone();
    let manifest = p.manifest.clone();
    let blobs = p.blobs.clone();
    Server::start(move |req| {
        let Some(rest) = req.path.strip_prefix("/v2/acme/style/") else {
            return Response::new(404);
        };
        if rest.starts_with("tags/list") {
            return Response::new(200).json(&serde_json::json!({ "tags": ["1.2.0", "1.3.0"] }));
        }
        if let Some(reference) = rest.strip_prefix("manifests/") {
            return if reference == "1.3.0" || reference == digest {
                Response::new(200)
                    .header("Content-Type", slopvac_plugins::oci::MEDIA_MANIFEST)
                    .body(manifest.clone())
            } else {
                Response::new(404)
            };
        }
        let wanted = rest.rsplit('/').next().unwrap_or_default();
        blobs.get(wanted).map_or_else(
            || Response::new(404),
            |b| Response::new(200).body(b.clone()),
        )
    })
}

/// `style` 1.3.0, signed by the primary key, whose manifest targets extension API 2 and
/// requires `b`.
fn style_130() -> (signed_fixture::Key, signed_fixture::Published) {
    let key = signed_fixture::Key::primary();
    let manifest = format!(
        "{}\n[[requires]]\nid = \"b\"\nversion = \"^1\"\n",
        common::plugin_manifest("style", "1.3.0", "data")
            .replace("slopvac_api = 1", "slopvac_api = 2")
    );
    let p = signed_fixture::publish(
        &key,
        "acme",
        "style",
        "1.3.0",
        "2026-11-10T00:00:00Z",
        &[("slopvac-plugin.toml", manifest.as_bytes())],
    );
    (key, p)
}

/// The policy that pins `key` for `acme` on `registry`, from the fixture's trust store.
fn pinned(f: &Fixture, registry: &str, key: &signed_fixture::Key) -> KeyPolicy {
    common::pinned_in_store(
        &f.state(),
        &[(PinScope::new(registry, "acme"), key.public())],
    )
}

#[test]
fn update_names_the_extension_api_and_requires_changes_of_the_new_version() {
    let f = Fixture::new();
    let (key, p) = style_130();
    let server = style_registry(&p);
    f.write_lock(&[oci_entry(
        "style",
        "data",
        "1.2.0",
        &server.registry(),
        OTHER_HASH,
    )]);
    let policy = pinned(&f, &server.registry(), &key);

    let ran = f.run(&["update"], true, |s| {
        s.range("style", "^1.2").policy(policy).host_api(2)
    });

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(
        ran.out,
        "style: updated 1.2.0 to 1.3.0\n\
         plugin `style`: extension API 1 \u{2192} 2\n\
         plugin `style`: adds `b` to its requirements\n"
    );
}

/// `style` 1.3.0, signed by the primary key, whose manifest has one `[[requires]]` entry for
/// each id in `requires`.
fn style_130_requiring(requires: &[&str]) -> (signed_fixture::Key, signed_fixture::Published) {
    let key = signed_fixture::Key::primary();
    let mut manifest = common::plugin_manifest("style", "1.3.0", "data");
    for id in requires {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "writing to a `String` cannot fail"
        )]
        let _ = write!(
            manifest,
            "\n[[requires]]\nid = \"{id}\"\nversion = \"^1\"\n"
        );
    }
    let p = signed_fixture::publish(
        &key,
        "acme",
        "style",
        "1.3.0",
        "2026-11-10T00:00:00Z",
        &[("slopvac-plugin.toml", manifest.as_bytes())],
    );
    (key, p)
}

/// Update `style` from a 1.2.0 entry that requires `locked` to a 1.3.0 whose manifest requires
/// `requires`; returns the exit code, the output and the lock text after.
fn update_requires(locked: &[&str], requires: &[&str]) -> (u8, String, String) {
    let f = Fixture::new();
    let (key, p) = style_130_requiring(requires);
    let server = style_registry(&p);
    let ids: Vec<String> = locked.iter().map(|id| format!("\"{id}\"")).collect();
    let entry = oci_entry("style", "data", "1.2.0", &server.registry(), OTHER_HASH).replace(
        "slopvac_api = 1\n",
        &format!("slopvac_api = 1\nrequires = [{}]\n", ids.join(", ")),
    );
    f.write_lock(&[entry]);
    let policy = pinned(&f, &server.registry(), &key);

    let ran = f.run(&["update"], true, |s| {
        s.range("style", "^1.2").policy(policy)
    });

    let lock = fs::read_to_string(f.project().join(".slopvac/plugins.lock")).unwrap();
    (ran.result.unwrap(), ran.out, lock)
}

/// The update line for a change of `requires` names only the side that changed, each id in
/// backticks.
#[rstest::rstest]
#[case::added_one(&[], &["b"], "plugin `style`: adds `b` to its requirements")]
#[case::added_two(&[], &["b", "c"], "plugin `style`: adds `b`, `c` to its requirements")]
#[case::dropped_one(&["b"], &[], "plugin `style`: drops `b` from its requirements")]
#[case::dropped_two(&["b", "c"], &[], "plugin `style`: drops `b`, `c` from its requirements")]
#[case::changed_one(&["b"], &["c"], "plugin `style`: adds `c` to its requirements and drops `b`")]
#[case::changed_two(
    &["b", "c"],
    &["d", "e"],
    "plugin `style`: adds `d`, `e` to its requirements and drops `b`, `c`"
)]
fn update_names_the_requires_that_the_new_version_adds_or_drops(
    #[case] locked: &[&str],
    #[case] requires: &[&str],
    #[case] line: &str,
) {
    let (code, out, _) = update_requires(locked, requires);

    assert_eq!(code, 0, "{out}");
    assert_eq!(out, format!("style: updated 1.2.0 to 1.3.0\n{line}\n"));
}

#[test]
fn update_prints_no_requires_line_when_the_ids_stay_the_same() {
    let (code, out, _) = update_requires(&["b"], &["b"]);

    assert_eq!(code, 0, "{out}");
    assert_eq!(out, "style: updated 1.2.0 to 1.3.0\n");
}

#[test]
fn two_requirements_on_one_id_record_and_name_the_id_once() {
    let (code, out, lock) = update_requires(&[], &["b", "b"]);

    assert_eq!(code, 0, "{out}");
    assert_eq!(
        out,
        "style: updated 1.2.0 to 1.3.0\nplugin `style`: adds `b` to its requirements\n"
    );
    let lock = slopvac_plugins::lock::Lockfile::parse(&lock).unwrap();
    let entry = lock.get(&"style".parse().unwrap()).unwrap();
    assert_eq!(entry.requires, vec!["b".parse::<PluginId>().unwrap()]);
}

#[test]
fn outdated_leaves_the_plugin_store_unchanged() {
    let f = Fixture::new();
    let (key, p) = style_130();
    let server = style_registry(&p);
    f.write_lock(&[oci_entry(
        "style",
        "data",
        "1.2.0",
        &server.registry(),
        OTHER_HASH,
    )]);
    let policy = pinned(&f, &server.registry(), &key);
    assert!(!f.cache().exists());

    let ran = f.run(&["outdated"], true, |s| {
        s.range("style", "^1.2").policy(policy)
    });

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert!(ran.out.contains("1.3.0"), "{}", ran.out);
    assert!(!f.cache().exists(), "outdated wrote into the plugin store");
}

// ---- trust and untrust --------------------------------------------------------------

#[test]
fn trust_records_the_content_hash_and_says_trust_is_not_containment() {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    let ran = f.run(&["trust", "fake"], false, |s| {
        s.loader(TreeLoader::new(f.base.path(), "fake"))
    });
    assert_eq!(ran.result.unwrap(), 0);
    let records = TrustStore::open(f.state()).records().unwrap();
    assert_eq!(records.len(), 1);
    // The recorded hash covers the program, arguments and key as well as the tree, so it has no
    // independent value here. The record and the output must agree, and the record names the
    // plugin and the locked digest.
    assert_eq!(records[0].name, "fake");
    assert_eq!(records[0].manifest_digest.as_deref(), Some(OTHER_HASH));
    assert_eq!(
        ran.out,
        format!(
            "trusted `fake` with content hash {}\n\
             source: path plugins/fake; unsigned\n\
             Trust is not containment: a trusted plugin runs with your rights, and slopvac has no sandbox.\n",
            records[0].hash
        )
    );
}

/// The recorded hash covers the tree: one changed byte, with the program, arguments, key and
/// lock the same, records a different hash, and the output prints the new one.
#[test]
fn trust_of_a_tree_changed_by_one_byte_records_and_prints_a_different_hash() {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    let first = f.run(&["trust", "fake"], false, |s| {
        s.loader(TreeLoader::new(f.base.path(), "fake"))
    });
    assert_eq!(first.result.unwrap(), 0);
    let before = TrustStore::open(f.state()).records().unwrap();
    assert_eq!(before.len(), 1);
    let old = before[0].hash.clone();

    let loader = TreeLoader::new(f.base.path(), "fake");
    fs::write(loader.root.join("plugin.py"), "print('y')\n").unwrap();
    let second = f.run(&["trust", "fake"], false, |s| s.loader(loader));

    assert_eq!(second.result.unwrap(), 0);
    let records = TrustStore::open(f.state()).records().unwrap();
    let new = records
        .iter()
        .find(|r| r.name == "fake" && r.hash != old)
        .unwrap_or_else(|| panic!("no new hash recorded: {records:?}"));
    assert!(
        second
            .out
            .starts_with(&format!("trusted `fake` with content hash {}\n", new.hash)),
        "{}",
        second.out
    );
}

#[test]
fn trust_of_a_data_plugin_that_is_not_installed_exits_2_and_records_nothing() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    let err = f
        .run(&["trust", "style"], false, |s| {
            s.loader(TreeLoader::new(f.base.path(), "style"))
        })
        .result
        .unwrap_err();
    assert_eq!(err.code(), "plugins-trust-inputs-failed");
    assert_eq!(err.exit_code(), 2);
    assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 0);
}

#[test]
fn trust_refuses_a_plugin_that_the_revocation_list_names() {
    let f = Fixture::new();
    // An OCI entry with no signature: the revocation check must come before the signature
    // check, or `trust` would report `sync-unsigned`.
    f.write_lock(&[oci_entry("fake", "code", "1.0.0", "r.example", OTHER_HASH)]);
    f.revoke(&[OTHER_HASH]);
    let err = f
        .run(&["trust", "fake"], false, |s| {
            s.loader(TreeLoader::new(f.base.path(), "fake"))
        })
        .result
        .unwrap_err();
    assert_eq!(err.code(), "plugins-trust-revoked-plugin");
    assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 0);
}

/// The ACL on the trust key reaches the user as its fixed reason, under the key's own code.
#[cfg(target_os = "macos")]
#[test]
fn trust_refuses_a_key_with_an_acl_and_says_why() {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    let loader = || TreeLoader::new(f.base.path(), "fake");
    assert_eq!(
        f.run(&["trust", "fake"], false, |s| s.loader(loader()))
            .result
            .unwrap(),
        0
    );
    let key = f.state().join("trust.key");
    let added = slopvac_fs::fork_fence::status(
        std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone allow read"])
            .arg(&key),
    )
    .is_ok_and(|s| s.success());
    assert!(
        added
            || (std::env::var_os("CI").is_none()
                && std::env::var_os("SLOPVAC_REQUIRE_ACL").is_none()),
        "ACL support is required here"
    );
    if !added {
        return;
    }
    let err = f
        .run(&["trust", "fake"], false, |s| s.loader(loader()))
        .result
        .unwrap_err();
    assert_eq!(err.code(), "trust-key-unusable", "{err}");
    let shown = err.to_string();
    assert!(
        shown.contains("it has an access control list, or the list could not be read"),
        "{shown}"
    );
    assert!(!shown.contains(f.state().to_str().unwrap()), "{shown}");
}

#[test]
fn trust_of_a_plugin_that_is_not_locked_says_so() {
    let f = Fixture::new();
    let err = f.run(&["trust", "fake"], false, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "plugins-unknown-plugin");
}

#[test]
fn untrust_removes_the_trust_recorded_for_a_plugin() {
    let f = Fixture::new();
    let store = TrustStore::open(f.state());
    store.record(record("fake", HASH)).unwrap();
    store.record(record("other", OTHER_HASH)).unwrap();
    let ran = f.run(&["untrust", "fake"], false, |s| s);
    assert_eq!(ran.result.unwrap(), 0);
    assert_eq!(ran.out, "removed the trust recorded for `fake`\n");
    let left: Vec<String> = store
        .records()
        .unwrap()
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(left, ["other"]);
}

/// A trust record whose hash is not a content hash makes the store damaged. `untrust` names the
/// store as `<external>/trust.json` with a fixed reason. Neither its text nor any text in its
/// `source()` chain quotes the hash, which carries the marker `LEAKME`, or names the state
/// directory, and the file is kept as it is.
#[test]
fn untrust_of_a_record_whose_hash_is_not_a_content_hash_names_a_fixed_reason_only() {
    let f = Fixture::new();
    let store = TrustStore::open(f.state());
    store.record(record("fake", HASH)).unwrap();
    let file = f.state().join("trust.json");
    let text = fs::read_to_string(&file)
        .unwrap()
        .replace(HASH, "sha256:LEAKME");
    fs::write(&file, &text).unwrap();
    let err = f
        .run(&["untrust", "fake"], false, |s| s)
        .result
        .unwrap_err();
    assert_eq!((err.code(), err.exit_code()), ("plugins-store-failed", 2));
    assert_eq!(
        err.to_string(),
        "the trust store <external>/trust.json is damaged: a trust record holds a hash that is not a content hash"
    );
    let state = f.state().to_string_lossy().into_owned();
    let mut next: Option<&dyn std::error::Error> = Some(&err);
    while let Some(e) = next {
        let shown = e.to_string();
        assert!(
            !shown.contains("LEAKME") && !shown.contains(&state),
            "{shown}"
        );
        next = e.source();
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
}

#[test]
fn untrust_of_a_plugin_with_no_record_exits_2_with_its_code() {
    let f = Fixture::new();
    let err = f
        .run(&["untrust", "fake"], false, |s| s)
        .result
        .unwrap_err();
    assert_eq!(err.code(), "plugins-untrust-not-trusted");
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn untrust_of_a_data_plugin_removes_its_record() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    let store = TrustStore::open(f.state());
    store.record(record("style", HASH)).unwrap();
    let ran = f.run(&["untrust", "style"], false, |s| s);
    assert_eq!(ran.result.unwrap(), 0);
    assert_eq!(store.records().unwrap().len(), 0);
}

#[test]
fn a_corrupt_trust_store_is_reported_without_the_absolute_state_path() {
    let f = Fixture::new();
    fs::create_dir_all(f.state()).unwrap();
    fs::write(f.state().join("trust.json"), "not json").unwrap();
    let err = f
        .run(&["untrust", "fake"], false, |s| s)
        .result
        .unwrap_err();
    assert_eq!(err.code(), "plugins-store-failed");
    let shown = names_in_chain(&err);
    let base = f.base.path().to_string_lossy().into_owned();
    assert!(!shown.contains(&base), "absolute path leaked: {shown}");
    assert!(shown.contains("withheld"), "{shown}");
}

// ---- status: managed Python environments ----------------------------------------------

#[cfg(unix)]
mod python_env {
    use super::*;
    use crate::common::fake_uv::{Fake, fake_uv};

    const MANIFEST: &str = "schema_version = 3\nid = \"py\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"code\"\n\n[plugin]\ncommand = \"plugin.py\"\nruntime = \"python\"\npython = \"3.12\"\nnetwork = false\nhooks = []\nfeatures = { required = [], optional = [] }\n";
    const PYLOCK: &str = "lock-version = \"1.0\"\ncreated-by = \"test\"\n";

    /// A project with one in-place Python plugin `py`, a fake uv and an environment store.
    struct Project {
        f: Fixture,
        uv: PathBuf,
        envs: EnvStore,
    }

    fn project() -> Project {
        let f = Fixture::new();
        let dir = f.project().join("plugins/py");
        fs::create_dir_all(&dir).unwrap();
        for (name, text) in [
            ("slopvac-plugin.toml", MANIFEST),
            ("plugin.py", "print('plugin')\n"),
            ("pylock.toml", PYLOCK),
        ] {
            fs::write(dir.join(name), text).unwrap();
        }
        let digest = tree_hash_as(&dir, slopvac_plugins::extract::ExecSource::Modes).unwrap();
        f.write_lock(&[format!(
            "\n[[plugins]]\nid = \"py\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"plugins/py\"\ndigest = \"{digest}\"\n"
        )]);
        let uv = fake_uv(&f.base.path().join("uv-bin"), &Fake::real());
        let envs = EnvStore::open(f.base.path().join("envs"), f.project());
        Project { f, uv, envs }
    }

    impl Project {
        fn build(&self) -> PythonBuild<'_> {
            PythonBuild {
                envs: &self.envs,
                uv: Some(&self.uv),
                python_install_dir: Path::new("/nonexistent/uv-python"),
                manifests: &crate::common::FixtureManifests,
            }
        }

        fn status(&self) -> Ran {
            self.f.run(&["status"], false, |s| s.envs(&self.envs))
        }
    }

    /// Hands out the in-place plugin `py` as its files are on disk.
    struct PyLoader {
        root: PathBuf,
    }

    impl PyLoader {
        fn parts(&self) -> (VerifiedPlugin, PluginSpec) {
            let manifest = common::manifest_of(&self.root);
            let vp = VerifiedPlugin {
                exec: slopvac_plugins::extract::ExecSource::Listed,
                name: "py".into(),
                version: Some("1.0.0".into()),
                source: "test".into(),
                runtime: Ok(super::loaded_runtime(&manifest).unwrap()),
                manifest,
                root: self.root.clone(),
                tree: tree_hash_as(&self.root, slopvac_plugins::extract::ExecSource::Modes)
                    .unwrap(),
                manifest_digest: None,
                key_fingerprint: None,
                key_id: None,
                in_place: None,
            };
            let spec = PluginSpec {
                name: "py".into(),
                program: self.root.join("plugin.py"),
                args: vec![],
                cwd: self.root.clone(),
                declaration: common::decl(),
                path_env: std::env::temp_dir().to_string_lossy().into_owned(),
                env: vec![],
            };
            (vp, spec)
        }
    }

    impl PluginLoader for PyLoader {
        fn load(&self, _: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
            Ok(self.parts())
        }
    }

    #[test]
    fn trust_for_a_managed_python_plugin_is_accepted_by_the_production_spawn_gate() {
        let p = project();
        p.f.run(&["sync"], false, |s| s.python(p.build()))
            .result
            .unwrap();
        let loader = PyLoader {
            root: p.f.project().join("plugins/py"),
        };
        let ran = p.f.run(&["trust", "py"], false, |s| {
            s.envs(&p.envs).loader(PyLoader {
                root: loader.root.clone(),
            })
        });
        assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
        // The spawn gate the host uses, wired to the managed environment of the plugin.
        let (vp, spec) = loader.parts();
        let gate = TrustGate::new(TrustStore::open(p.f.state()), vec![], vec![vp])
            .with_run_dir(p.f.state().join("runs"))
            .with_python_plugins(&p.envs)
            .unwrap()
            .with_revocation_cache(p.f.revocations());
        let (program, args) = gate.python_launch("py").unwrap();
        let spec = PluginSpec {
            program,
            args,
            ..spec
        };
        gate.check(&spec).unwrap();
    }

    /// Hands out `py` with captured manifest bytes that are not a manifest, while the file on
    /// disk is a valid Python manifest.
    struct BadCapture {
        root: PathBuf,
    }

    impl PluginLoader for BadCapture {
        fn load(&self, _: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
            let (mut vp, spec) = PyLoader {
                root: self.root.clone(),
            }
            .parts();
            vp.manifest = b"runtime = [".to_vec();
            vp.runtime = Ok(super::loaded_runtime(&vp.manifest)?);
            Ok((vp, spec))
        }
    }

    #[test]
    fn trust_selects_the_runtime_from_the_manifest_the_loader_captured() {
        let p = project();
        p.f.run(&["sync"], false, |s| s.python(p.build()))
            .result
            .unwrap();
        let root = p.f.project().join("plugins/py");
        let err =
            p.f.run(&["trust", "py"], false, |s| {
                s.envs(&p.envs).loader(BadCapture { root })
            })
            .result
            .unwrap_err();
        assert_eq!(err.code(), "plugins-trust-inputs-failed");
        assert_eq!(err.exit_code(), 2);
        assert_eq!(TrustStore::open(p.f.state()).records().unwrap().len(), 0);
    }

    /// Hands out `py` whose loader found a request with no Python form, a pre-release suffix.
    struct PreReleaseRuntime {
        root: PathBuf,
    }

    impl PluginLoader for PreReleaseRuntime {
        fn load(&self, _: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
            let (mut vp, spec) = PyLoader {
                root: self.root.clone(),
            }
            .parts();
            vp.runtime = Err(slopvac_plugins::pyenv::RuntimeError::PreRelease);
            Ok((vp, spec))
        }
    }

    #[test]
    fn trust_refuses_a_plugin_whose_runtime_has_no_python_form() {
        let p = project();
        p.f.run(&["sync"], false, |s| s.python(p.build()))
            .result
            .unwrap();
        let root = p.f.project().join("plugins/py");
        let err =
            p.f.run(&["trust", "py"], false, |s| {
                s.envs(&p.envs).loader(PreReleaseRuntime { root })
            })
            .result
            .unwrap_err();
        assert_eq!(err.code(), "plugins-trust-inputs-failed");
        assert_eq!(err.exit_code(), 2);
        assert_eq!(TrustStore::open(p.f.state()).records().unwrap().len(), 0);
    }

    /// Rewrites `pyvenv.cfg` of the environment in `dir` with other bytes of the same length and
    /// the old modification time, so only the full check, which hashes content, sees it.
    fn change_content_keeping_size_and_time(dir: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let file = dir.join("pyvenv.cfg");
        let before = fs::metadata(&file).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&file, vec![b'#'; usize::try_from(before.len()).unwrap()]).unwrap();
        let open = fs::File::options().write(true).open(&file).unwrap();
        open.set_modified(before.modified().unwrap()).unwrap();
        drop(open);
        fs::set_permissions(&file, before.permissions()).unwrap();
    }

    #[test]
    fn trust_names_the_hash_mismatch_code_beside_the_withheld_sentence_for_a_changed_environment() {
        let p = project();
        p.f.run(&["sync"], false, |s| s.python(p.build()))
            .result
            .unwrap();
        let tree = tree_hash_as(
            &p.f.project().join("plugins/py"),
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        let env = p
            .envs
            .load(&tree, "3.12")
            .unwrap()
            .expect("sync built the environment");
        change_content_keeping_size_and_time(env.root());
        let root = p.f.project().join("plugins/py");
        let err =
            p.f.run(&["trust", "py"], false, |s| {
                s.envs(&p.envs).loader(PyLoader { root })
            })
            .result
            .unwrap_err();
        assert_eq!(err.code(), "plugin-hash-mismatch");
        assert_eq!(err.to_string(), format!("plugin-hash-mismatch: {WITHHELD}"));
        assert_eq!(TrustStore::open(p.f.state()).records().unwrap().len(), 0);
    }

    #[test]
    fn status_reports_a_built_environment_as_verified() {
        let p = project();
        p.f.run(&["sync"], false, |s| s.python(p.build()))
            .result
            .unwrap();
        let ran = p.status();
        assert_eq!(ran.result.unwrap(), 0);
        assert_eq!(
            ran.out,
            "py 1.0.0 (code): installed; trust state unknown: the plugin files are not loaded; \
             python environment verified\n"
        );
    }

    #[test]
    fn status_reports_an_environment_that_sync_never_built_as_missing_and_exits_2() {
        let p = project();
        let ran = p.status();
        assert_eq!(ran.result.unwrap(), 2);
        assert_eq!(
            ran.out,
            "py 1.0.0 (code): installed; trust state unknown: the plugin files are not loaded; \
             python environment missing; run `slopvac plugins sync`\n"
        );
    }
}
// ---- round 3: trust, revocation, codes, redaction, output -------------------------------

/// A loader that hands out a plugin with a program path that the spec must be refused for.
struct OutsideProgram {
    inner: TreeLoader,
    program: PathBuf,
}

impl PluginLoader for OutsideProgram {
    fn load(&self, locked: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        let (vp, mut spec) = self.inner.load(locked)?;
        spec.program.clone_from(&self.program);
        Ok((vp, spec))
    }
}

#[test]
fn trust_refuses_a_locked_digest_that_the_revocation_list_names_even_when_the_loader_has_none() {
    let f = Fixture::new();
    // The loader's plugin carries no manifest digest or key id, as a git source does, so the
    // list names the plugin only through the lock's digest.
    let mut loader = TreeLoader::new(f.base.path(), "fake");
    loader.manifest_digest = None;
    f.write_lock(
        &[code_path_entry("fake", "plugins/fake", OTHER_HASH).replace(
            "source = \"plugins/fake\"",
            &format!(
                "source = \"git+https://example.invalid/fake.git@{}\"",
                "a".repeat(40)
            ),
        )],
    );
    f.revoke(&[OTHER_HASH]);
    let err = f
        .run(&["trust", "fake"], false, |s| s.loader(loader))
        .result
        .unwrap_err();
    assert_eq!(err.code(), "plugins-trust-revoked-plugin");
    assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 0);
}

#[test]
fn an_unsigned_oci_entry_stops_sync_with_sync_unsigned() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    let err = f.run(&["sync"], false, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "sync-unsigned");
}

#[test]
fn a_revoked_digest_stops_sync_with_plugin_revoked() {
    let f = Fixture::new();
    // Only an OCI, archive or git digest is revocable; the list is checked before any fetch.
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    f.revoke(&[OTHER_HASH]);
    let err = f.run(&["sync"], true, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "plugin-revoked");
}

#[test]
fn an_offline_update_keeps_the_code_of_its_cause() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    let err = f.run(&["update"], false, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "offline-network-needed");
}

#[test]
fn a_damaged_revocation_cache_keeps_its_code_and_names_no_absolute_path() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    fs::write(f.revocations().cache_file(), "not a list").unwrap();
    let err = f.run(&["status"], false, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "revocation-cache-invalid");
    let shown = names_in_chain(&err);
    let base = f.base.path().to_string_lossy().into_owned();
    assert!(!shown.contains(&base), "absolute path leaked: {shown}");
}

#[test]
fn a_refused_program_path_shows_as_external_and_never_absolute() {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    let outside = f.base.path().join("elsewhere/prog");
    let loader = OutsideProgram {
        inner: TreeLoader::new(f.base.path(), "fake"),
        program: outside,
    };
    let err = f
        .run(&["trust", "fake"], false, |s| s.loader(loader))
        .result
        .unwrap_err();
    assert_eq!(err.code(), "plugin-usage");
    let shown = names_in_chain(&err);
    let base = f.base.path().to_string_lossy().into_owned();
    assert!(!shown.contains(&base), "absolute path leaked: {shown}");
    assert!(shown.contains("`<external>/prog` lies outside"), "{shown}");
}

#[test]
fn a_refused_program_shows_its_external_path_for_trust_and_status() {
    for command in ["trust", "status"] {
        let f = code_fixture();
        let loader = OutsideProgram {
            inner: TreeLoader::new(f.base.path(), "fake"),
            program: f.base.path().join("elsewhere/prog"),
        };
        let ran = f.run(&command_args(command), false, |s| s.loader(loader));
        let shown = if command == "trust" {
            let err = ran.result.as_ref().expect_err("trust refuses the program");
            assert_eq!(err.code(), "plugin-usage");
            names_in_chain(err)
        } else {
            // `status` reports the refusal in the plugin's line. The fixture installs no
            // plugin, so status exits 2 for the missing install, not with an error.
            assert_eq!(
                ran.result.as_ref().ok(),
                Some(&2),
                "status: {:?}",
                ran.result
            );
            ran.out.clone()
        };
        assert!(
            shown.contains("`<external>/prog` lies outside"),
            "{command}: {shown}"
        );
    }
}

/// A writer whose every write fails the way a closed pipe does.
struct ClosedPipe;

impl std::io::Write for ClosedPipe {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn an_output_failure_keeps_the_io_error_as_its_source() {
    let f = Fixture::new();
    let err = f
        .run_into(&["list"], false, |s| s, &mut ClosedPipe)
        .unwrap_err();
    assert_eq!(err.code(), "plugins-output-failed");
    let kind = err
        .source()
        .and_then(|e| e.downcast_ref::<std::io::Error>())
        .map(std::io::Error::kind);
    assert_eq!(kind, Some(std::io::ErrorKind::BrokenPipe));
}

#[test]
fn trust_without_a_loader_says_so_in_registered_text() {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    let err = f.run(&["trust", "fake"], false, |s| s).result.unwrap_err();
    assert_eq!(
        err.to_string(),
        "cannot load `fake` to record trust: the plugin files are not loaded"
    );
}

/// A lock entry for a code plugin in a project directory.
fn code_path_entry(id: &str, dir: &str, digest: &str) -> String {
    path_entry(id, "1.0.0", dir, digest).replace("kind = \"data\"", "kind = \"code\"")
}
// ---- round 4: catalog codes, redacted causes, trust notices ----------------------------

/// The code through the trait, as a generic caller and as a trait object see it.
fn trait_codes(err: &RunError) -> [&'static str; 3] {
    fn generic<C: slopvac_messages::Catalog>(c: &C) -> &'static str {
        c.code()
    }
    fn dynamic(c: &dyn slopvac_messages::Catalog) -> &'static str {
        c.code()
    }
    [
        slopvac_messages::Catalog::code(err),
        generic(err),
        dynamic(err),
    ]
}

#[test]
fn a_failed_sync_reports_the_code_of_its_cause_through_every_lookup() {
    let f = Fixture::new();
    // Only an OCI, archive or git digest is revocable; the list is checked before any fetch.
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    f.revoke(&[OTHER_HASH]);
    let err = f.run(&["sync"], true, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "plugin-revoked");
    assert_eq!(trait_codes(&err), ["plugin-revoked"; 3]);
}

#[test]
fn a_failed_update_reports_the_code_of_its_cause_through_every_lookup() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    let err = f.run(&["update"], false, |s| s).result.unwrap_err();
    assert_eq!(trait_codes(&err), ["offline-network-needed"; 3]);
}

#[test]
fn a_failed_revocation_read_reports_its_code_through_every_lookup() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    fs::write(f.revocations().cache_file(), "not a list").unwrap();
    let err = f.run(&["status"], false, |s| s).result.unwrap_err();
    assert_eq!(trait_codes(&err), ["revocation-cache-invalid"; 3]);
}

#[test]
fn an_online_sync_with_a_damaged_cache_and_floor_shows_the_recovery_and_no_path() {
    let f = Fixture::new();
    let digest = in_place_project(&f);
    f.write_lock(&[path_entry("style", "1.0.0", "plugins/style", &digest)]);
    f.list.serve(Some(Signed::by(
        &f.root,
        list_json("2026-11-10T00:00:00Z", "2026-12-10T00:00:00Z", &[], &[]),
    )));
    fs::write(f.revocations().cache_file(), "not a list").unwrap();
    fs::write(f.state().join("revocations.floor"), "{").unwrap();
    for command in ["sync", "update"] {
        let err = f.run(&[command], true, |s| s).result.unwrap_err();
        assert_eq!(err.code(), "revocation-cache-invalid", "{command}");
        let shown = names_in_chain(&err);
        assert!(shown.contains("revocation-cache-invalid"), "{shown}");
        assert!(shown.contains("remove both files"), "{command}: {shown}");
        let base = f.base.path().to_string_lossy().into_owned();
        assert!(!shown.contains(&base), "absolute path leaked: {shown}");
    }
}

#[test]
fn a_failed_sync_keeps_no_absolute_path_anywhere_in_its_source_chain() {
    let f = Fixture::new();
    let digest = in_place_project(&f);
    f.write_lock(&[path_entry("style", "1.0.0", "plugins/style", &digest)]);
    fs::write(f.revocations().cache_file(), "not a list").unwrap();
    let err = f.run(&["sync"], false, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "revocation-cache-invalid");
    let shown = names_in_chain(&err);
    let base = f.base.path().to_string_lossy().into_owned();
    assert!(!shown.contains(&base), "absolute path leaked: {shown}");
}

/// A loader whose failure text names a local path.
struct FailingLoader;

impl PluginLoader for FailingLoader {
    fn load(&self, _: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        Err("cannot read /home/someone/secret-dir/plugin.toml"
            .to_owned()
            .into())
    }
}

/// A loader whose tree loses search permission on its parent once it is loaded, so the trust
/// gate cannot resolve the tree's location.
#[cfg(unix)]
struct UnresolvableTreeLoader {
    inner: TreeLoader,
    parent: PathBuf,
}

#[cfg(unix)]
impl UnresolvableTreeLoader {
    fn new(base: &Path) -> Self {
        let parent = base.join("locked");
        Self {
            inner: TreeLoader::new(&parent, "fake"),
            parent,
        }
    }

    fn set_mode(&self, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&self.parent, fs::Permissions::from_mode(mode)).unwrap();
    }
}

#[cfg(unix)]
impl PluginLoader for &UnresolvableTreeLoader {
    fn load(&self, locked: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        self.set_mode(0o755);
        let loaded = self.inner.load(locked)?;
        self.set_mode(0o000);
        Ok(loaded)
    }
}

#[cfg(unix)]
#[test]
fn trust_reports_a_tree_without_a_location_as_a_trust_input_failure() {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    let loader = UnresolvableTreeLoader::new(f.base.path());
    let ran = f.run(&["trust", "fake"], false, |s| s.loader(&loader));
    let status = f.run(&["status"], false, |s| s.loader(&loader));
    // Root resolves a path below a mode 000 directory, so the test cannot trigger the refusal.
    let searchable = fs::canonicalize(&loader.inner.root).is_ok();
    loader.set_mode(0o755);
    if searchable {
        eprintln!(
            "skipped: this user resolves a path below a mode 000 directory (running as root)"
        );
        return;
    }
    let err = ran.result.unwrap_err();
    assert_eq!(err.code(), "plugins-trust-inputs-failed");
    let shown = format!("{}\n{err:?}", names_in_chain(&err));
    assert!(
        !shown.contains(&f.base.path().display().to_string()),
        "{shown}"
    );
    assert_eq!(
        err.to_string(),
        "resolving the plugin tree: permission denied"
    );
    assert_eq!(
        status.out,
        "fake 1.0.0 (code): not installed; run `slopvac plugins sync`; \
         trust state unknown: plugins-trust-inputs-failed: resolving the plugin tree: \
         permission denied\n"
    );
}

#[test]
fn loader_text_is_never_echoed_into_the_failure() {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    let err = f
        .run(&["trust", "fake"], false, |s| s.loader(FailingLoader))
        .result
        .unwrap_err();
    assert_eq!(err.code(), "plugins-trust-inputs-failed");
    let shown = names_in_chain(&err);
    assert!(!shown.contains("secret-dir"), "{shown}");
    assert!(!shown.contains("cannot read"), "{shown}");
    assert_eq!(
        err.to_string(),
        "cannot load `fake` to record trust: plugins-trust-inputs-failed: details are withheld because they can name paths outside the project"
    );
}
/// A loader whose refusal has a stable code.
struct UnreadableCacheLoader;

impl PluginLoader for UnreadableCacheLoader {
    fn load(&self, _: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        Err(LoadError::StoreUnreadable {
            id: "fake".parse().unwrap(),
        })
    }
}

/// A loader that refuses with a text that names an absolute path.
struct PathNamingLoader;

impl PluginLoader for PathNamingLoader {
    fn load(&self, _: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        Err("cannot read /home/someone/secret-dir/blob"
            .to_owned()
            .into())
    }
}

#[test]
fn trust_shows_no_absolute_path_from_a_loader_refusal_in_its_text_or_chain() {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    let err = f
        .run(&["trust", "fake"], false, |s| s.loader(PathNamingLoader))
        .result
        .unwrap_err();
    let shown = format!("{}\n{err:?}", names_in_chain(&err));
    assert!(!shown.contains("/home/someone"), "{shown}");
    assert!(!shown.contains("secret-dir"), "{shown}");
}

/// A loader that names another plugin than the one that was loaded.
struct OtherIdLoader;

impl PluginLoader for OtherIdLoader {
    fn load(&self, _: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        Err(LoadError::StoreUnreadable {
            id: "other".parse().unwrap(),
        })
    }
}

#[test]
fn trust_names_the_locked_plugin_and_never_the_id_a_loader_supplies() {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    let err = f
        .run(&["trust", "fake"], false, |s| s.loader(OtherIdLoader))
        .result
        .unwrap_err();
    let shown = format!("{}\n{err:?}", names_in_chain(&err));
    assert!(!shown.contains("other"), "{shown}");
    assert!(shown.contains("plugin `fake`"), "{shown}");
}

#[test]
fn a_loader_refusal_with_a_code_is_reported_under_that_code() {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    let err = f
        .run(&["trust", "fake"], false, |s| {
            s.loader(UnreadableCacheLoader)
        })
        .result
        .unwrap_err();
    assert_eq!(err.code(), "plugin-store-unreadable");
    assert!(
        err.to_string()
            .contains("cannot read the cached files of plugin `fake`"),
        "{err}"
    );
}

#[test]
fn status_names_the_code_beside_a_withheld_loader_failure() {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    let ran = f.run(&["status"], false, |s| s.loader(FailingLoader));
    assert!(
        ran.out.contains(
            "trust state unknown: plugins-part-trust-unknown: details are withheld because they can name paths outside the project"
        ),
        "{}",
        ran.out
    );
}

/// A loader whose signature check could not read the trust store's pins.
struct TrustStoreLoader;

impl PluginLoader for TrustStoreLoader {
    fn load(&self, _: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        Err(LoadError::trust_store(
            "plugin `fake` cannot be checked against the trust store, so nothing from it loads"
                .to_owned(),
        ))
    }
}

#[test]
fn status_stops_with_a_store_failure_when_the_load_cannot_read_the_trust_store() {
    let f = code_fixture();
    let err = f
        .run(&["status"], false, |s| s.loader(TrustStoreLoader))
        .result
        .unwrap_err();
    assert_eq!(err.code(), "plugins-store-failed");
    assert_eq!(err.exit_code(), 2);
    assert_eq!(
        err.to_string(),
        "plugin `fake` cannot be checked against the trust store, so nothing from it loads"
    );
}

const STORE_WITHHELD: &str =
    "plugins-store-failed: details are withheld because they can name paths outside the project";

#[test]
fn trust_names_the_hash_mismatch_code_beside_the_withheld_sentence_for_a_changed_tree() {
    let f = code_fixture();
    let loader = ChangesTreeAfterHashing(TreeLoader::new(f.base.path(), "fake"));
    let err = f
        .run(&["trust", "fake"], false, |s| s.loader(loader))
        .result
        .unwrap_err();
    assert_eq!(err.code(), "plugin-hash-mismatch");
    assert_eq!(err.to_string(), format!("plugin-hash-mismatch: {WITHHELD}"));
    assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 0);
}

#[test]
fn trust_names_the_code_beside_a_withheld_damaged_store() {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    fs::create_dir_all(f.state()).unwrap();
    fs::write(f.state().join("trust.json"), "not json").unwrap();
    let err = f
        .run(&["trust", "fake"], false, with_loader(&f))
        .result
        .unwrap_err();
    assert_eq!(err.code(), "plugins-store-failed");
    assert_eq!(err.to_string(), STORE_WITHHELD);
}

/// A store this build does not read, a version 1 store or a version 2 store with a pin that
/// names no registry host, is reported with the damaged-store text: the store's path under the
/// project root (here outside it) and a fixed reason, never the parser's text.
#[rstest::rstest]
#[case::version_1(
    r#"{"schema_version":1,"records":[],"pins":[]}"#,
    "the trust store <external>/trust.json is damaged: unsupported schema_version"
)]
#[case::pin_without_a_host(
    r#"{"schema_version":2,"records":[],"pins":[{"namespace":"acme","fingerprint":"LEAKME","key":"LEAKME","pinned_at":"2026-11-01T00:00:00Z"}]}"#,
    "the trust store <external>/trust.json is damaged: a key pin names no registry host"
)]
fn trust_reports_a_store_it_does_not_read_with_the_damaged_store_text(
    #[case] store: &str,
    #[case] text: &str,
) {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    fs::create_dir_all(f.state()).unwrap();
    fs::write(f.state().join("trust.json"), store).unwrap();
    let err = f
        .run(&["trust", "fake"], false, with_loader(&f))
        .result
        .unwrap_err();
    assert_eq!(err.code(), "plugins-store-failed");
    assert_eq!(err.to_string(), text);
    assert_eq!(
        fs::read_to_string(f.state().join("trust.json")).unwrap(),
        store
    );
}

#[test]
fn status_names_the_code_beside_a_withheld_damaged_store() {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    fs::create_dir_all(f.state()).unwrap();
    fs::write(f.state().join("trust.json"), "not json").unwrap();
    let ran = f.run(&["status"], false, with_loader(&f));
    assert!(
        ran.out
            .contains(&format!("trust state unknown: {STORE_WITHHELD}")),
        "{}",
        ran.out
    );
}

#[test]
fn trust_tells_a_missing_revocation_list_and_still_records_trust_offline() {
    let f = Fixture::uncached();
    f.write_lock(&[fake_code_entry()]);
    let ran = f.run(&["trust", "fake"], false, with_loader(&f));
    assert_eq!(ran.result.unwrap(), 0);
    assert!(
        ran.out.contains("notice[revocation-list-missing]:"),
        "{}",
        ran.out
    );
    assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 1);
}

#[test]
fn trust_tells_a_stale_revocation_list_and_still_records_trust() {
    let f = Fixture::uncached();
    f.list.serve(Some(Signed::by(
        &f.root,
        list_json("2026-11-01T00:00:00Z", "2026-11-10T00:00:00Z", &[], &[]),
    )));
    Revocations::new(
        f.state(),
        vec![f.root.public()],
        f.list.source(),
        "2026-11-05T00:00:00Z",
    )
    .unwrap()
    .refresh(&client())
    .unwrap();
    f.write_lock(&[fake_code_entry()]);
    let ran = f.run(&["trust", "fake"], false, with_loader(&f));
    assert_eq!(ran.result.unwrap(), 0);
    assert!(
        ran.out.contains("notice[revocation-list-stale]:"),
        "{}",
        ran.out
    );
}

#[test]
fn a_malformed_revocation_cache_shows_no_parser_text_in_the_chain() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("style", "data", "1.2.0", "r.example", OTHER_HASH)]);
    fs::write(
        f.revocations().cache_file(),
        r#"{"SENSITIVE_MARKER": 1, "schema_version": "SENSITIVE_MARKER"}"#,
    )
    .unwrap();
    let err = f.run(&["status"], false, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "revocation-cache-invalid");
    let shown = names_in_chain(&err);
    assert!(!shown.contains("SENSITIVE_MARKER"), "{shown}");
}

#[test]
fn a_malformed_trust_store_shows_no_parser_text_in_the_chain() {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    fs::create_dir_all(f.state()).unwrap();
    fs::write(
        f.state().join("trust.json"),
        r#"{"SENSITIVE_MARKER": 1, "version": "SENSITIVE_MARKER"}"#,
    )
    .unwrap();
    let err = f
        .run(&["untrust", "fake"], false, |s| s)
        .result
        .unwrap_err();
    let shown = names_in_chain(&err);
    assert!(!shown.contains("SENSITIVE_MARKER"), "{shown}");
}

// ---- round 4d: every withheld sentence shows the code of its failure ------------------------

const WITHHELD: &str = "details are withheld because they can name paths outside the project";

/// The manifest of a managed Python plugin.
const PY_MANIFEST: &str = "schema_version = 3\nid = \"fake\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"code\"\n\n[plugin]\ncommand = \"plugin.py\"\nruntime = \"python\"\npython = \"3.12\"\nnetwork = false\nhooks = []\nfeatures = { required = [], optional = [] }\n";

/// What the user sees of a run: the failure, or the report.
fn seen(ran: &Ran) -> String {
    match &ran.result {
        Ok(_) => ran.out.clone(),
        Err(e) => e.to_string(),
    }
}

fn code_fixture() -> Fixture {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    f
}

fn broken_python_manifest(f: &Fixture) {
    let loader = TreeLoader::new(f.base.path(), "fake");
    fs::write(loader.root.join("slopvac-plugin.toml"), "not = [toml").unwrap();
}

fn corrupt_store(f: &Fixture) {
    fs::create_dir_all(f.state()).unwrap();
    fs::write(f.state().join("trust.json"), "not json").unwrap();
}

/// The arguments of `command`: `trust` also names the plugin.
fn command_args(command: &str) -> Vec<&str> {
    if command == "trust" {
        vec![command, "fake"]
    } else {
        vec![command]
    }
}

fn run_with_missing_env(f: &Fixture, command: &str) -> String {
    let loader = TreeLoader::new(f.base.path(), "fake");
    fs::write(loader.root.join("slopvac-plugin.toml"), PY_MANIFEST).unwrap();
    let envs = EnvStore::open(f.base.path().join("envs"), f.project());
    seen(&f.run(&command_args(command), false, |s| {
        s.loader(loader).envs(&envs)
    }))
}

/// A loader whose tree changes after it hashed it, as a cached tree can between the load and
/// the check that `trust` runs before it records anything.
struct ChangesTreeAfterHashing(TreeLoader);

impl PluginLoader for ChangesTreeAfterHashing {
    fn load(&self, locked: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        let loaded = self.0.load(locked)?;
        fs::write(self.0.root.join("plugin.py"), "print('changed')\n").unwrap();
        Ok(loaded)
    }
}

fn run_with_changed_tree(f: &Fixture, command: &str) -> String {
    let loader = ChangesTreeAfterHashing(TreeLoader::new(f.base.path(), "fake"));
    seen(&f.run(&command_args(command), false, |s| s.loader(loader)))
}

/// A site that renders the withheld sentence: how to reach it through `run()`, and the code
/// that must stand beside the sentence.
struct Site {
    name: &'static str,
    code: &'static str,
    reach: fn() -> String,
}

fn python_and_loader_sites() -> Vec<Site> {
    vec![
        Site {
            name: "python manifest, trust",
            code: "plugins-trust-inputs-failed",
            reach: || {
                let f = code_fixture();
                broken_python_manifest(&f);
                seen(&f.run(&["trust", "fake"], false, with_loader(&f)))
            },
        },
        Site {
            name: "python manifest, status",
            code: "plugins-part-trust-unknown",
            reach: || {
                let f = code_fixture();
                broken_python_manifest(&f);
                seen(&f.run(&["status"], false, with_loader(&f)))
            },
        },
        Site {
            name: "python environment, trust",
            code: "plugins-trust-inputs-failed",
            reach: || run_with_missing_env(&code_fixture(), "trust"),
        },
        Site {
            name: "python environment, status",
            code: "plugins-part-trust-unknown",
            reach: || run_with_missing_env(&code_fixture(), "status"),
        },
        Site {
            name: "loader, status",
            code: "plugins-part-trust-unknown",
            reach: || seen(&code_fixture().run(&["status"], false, |s| s.loader(FailingLoader))),
        },
        Site {
            name: "loader, trust",
            code: "plugins-trust-inputs-failed",
            reach: || {
                seen(&code_fixture().run(&["trust", "fake"], false, |s| s.loader(FailingLoader)))
            },
        },
    ]
}

fn store_sites() -> Vec<Site> {
    vec![
        Site {
            name: "damaged store, status",
            code: "plugins-store-failed",
            reach: || {
                let f = code_fixture();
                corrupt_store(&f);
                seen(&f.run(&["status"], false, with_loader(&f)))
            },
        },
        Site {
            name: "damaged store, trust",
            code: "plugins-store-failed",
            reach: || {
                let f = code_fixture();
                corrupt_store(&f);
                seen(&f.run(&["trust", "fake"], false, with_loader(&f)))
            },
        },
        Site {
            name: "damaged store, untrust",
            code: "plugins-store-failed",
            reach: || {
                let f = code_fixture();
                corrupt_store(&f);
                seen(&f.run(&["untrust", "fake"], false, |s| s))
            },
        },
        Site {
            name: "changed tree, trust",
            code: "plugin-hash-mismatch",
            reach: || run_with_changed_tree(&code_fixture(), "trust"),
        },
    ]
}

fn library_sites() -> Vec<Site> {
    vec![
        Site {
            name: "revocation list unavailable, sync",
            code: "revocation-list-unavailable",
            reach: || {
                let f = Fixture::new();
                let digest = in_place_project(&f);
                f.write_lock(&[path_entry("style", "1.0.0", "plugins/style", &digest)]);
                f.list.serve(None);
                seen(&f.run(&["sync"], true, |s| s))
            },
        },
        Site {
            name: "sync source, sync",
            code: "sync-failed",
            reach: || {
                let f = Fixture::new();
                f.write_lock(&[path_entry("style", "1.0.0", "plugins/missing", OTHER_HASH)]);
                seen(&f.run(&["sync"], false, |s| s))
            },
        },
        Site {
            name: "update lock, update",
            code: "update-failed",
            reach: || {
                let f = Fixture::new();
                f.write_lock(&["not a lock".to_owned()]);
                seen(&f.run(&["update"], true, |s| s))
            },
        },
    ]
}

fn sites() -> Vec<Site> {
    [python_and_loader_sites(), store_sites(), library_sites()]
        .into_iter()
        .flatten()
        .collect()
}

#[test]
fn every_withheld_sentence_shows_the_code_of_its_failure() {
    for site in sites() {
        let shown = (site.reach)();
        let expected = format!("{}: {WITHHELD}", site.code);
        // The code must be the whole token: a longer code that ends in it does not count.
        let whole = shown.match_indices(&expected).any(|(at, _)| {
            !shown[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '-')
        });
        assert!(
            whole,
            "{}: expected `{expected}` as a whole code in `{shown}`",
            site.name
        );
    }
}

// ---- sync of a signed native archive -------------------------------------------------------

#[cfg(unix)]
mod native_archive {
    use std::collections::HashMap;
    use std::io::{Cursor, Write};
    use std::os::unix::fs::PermissionsExt;

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use slopvac_plugins::oci::{Descriptor, Digest, MEDIA_MANIFEST, Manifest};
    use slopvac_plugins::sign::{
        ANNOTATION_ID, ANNOTATION_VERSION, MEDIA_MINISIG, MEDIA_STATEMENT, PublicKey, Statement,
    };
    use slopvac_plugins::sync::MEDIA_PLUGIN_LAYER;

    use super::*;

    const FLOOR: &str = "2026-11-01T00:00:00Z";

    /// A signed `acme/style:1.0.0` artifact with one program in it, ready to serve.
    struct Artifact {
        manifest: Vec<u8>,
        digest: String,
        key_id: String,
        blobs: HashMap<String, Vec<u8>>,
        public: PublicKey,
    }

    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (name, data) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_entry_type(tar::EntryType::Regular);
            builder.append_data(&mut header, name, *data).unwrap();
        }
        let raw = builder.into_inner().unwrap();
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&raw).unwrap();
        gz.finish().unwrap()
    }

    fn artifact() -> Artifact {
        let manifest = crate::common::plugin_manifest("style", "1.0.0", "code");
        artifact_of(&[
            ("slopvac-plugin.toml", manifest.as_bytes()),
            ("plugin", b"#!/bin/sh\n"),
        ])
    }

    fn artifact_of(files: &[(&str, &[u8])]) -> Artifact {
        let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let public = PublicKey::from_base64(&pair.pk.to_base64()).unwrap();
        let layer = archive(files);
        let mut manifest = Manifest {
            schema_version: 2,
            media_type: Some(MEDIA_MANIFEST.into()),
            artifact_type: Some(crate::signed_fixture::CODE_TYPE.into()),
            config: Descriptor::for_bytes("application/vnd.oci.empty.v1+json", b"{}"),
            layers: vec![Descriptor::for_bytes(MEDIA_PLUGIN_LAYER, &layer)],
            subject: None,
            annotations: BTreeMap::from([
                (ANNOTATION_ID.to_owned(), "style".to_owned()),
                (ANNOTATION_VERSION.to_owned(), "1.0.0".to_owned()),
            ]),
        };
        let key_id = public.key_id();
        let statement =
            Statement::for_manifest("acme", "style", "1.0.0", &key_id, FLOOR, &manifest)
                .canonical_bytes();
        let minisig = minisign::sign(
            Some(&pair.pk),
            &pair.sk,
            Cursor::new(&statement),
            None,
            None,
        )
        .unwrap()
        .to_string();
        manifest
            .layers
            .push(Descriptor::for_bytes(MEDIA_STATEMENT, &statement));
        manifest
            .layers
            .push(Descriptor::for_bytes(MEDIA_MINISIG, minisig.as_bytes()));
        let body = serde_json::to_vec(&manifest).unwrap();
        let mut blobs = HashMap::new();
        blobs.insert(Digest::of(&layer).to_string(), layer);
        blobs.insert(Digest::of(&statement).to_string(), statement);
        blobs.insert(
            Digest::of(minisig.as_bytes()).to_string(),
            minisig.into_bytes(),
        );
        blobs.insert(Digest::of(b"{}").to_string(), b"{}".to_vec());
        Artifact {
            digest: Digest::of(&body).to_string(),
            manifest: body,
            key_id,
            blobs,
            public,
        }
    }

    fn serve(a: &Artifact) -> Server {
        Server::start(handler(a))
    }

    /// The registry of `a` as a handler, for a server with or without auth.
    fn handler(a: &Artifact) -> impl Fn(&oci_server::Request) -> Response + Send + Sync + 'static {
        let (manifest, digest, blobs) = (a.manifest.clone(), a.digest.clone(), a.blobs.clone());
        move |req| {
            let Some(rest) = req.path.strip_prefix("/v2/acme/style/") else {
                return Response::new(404);
            };
            if let Some(reference) = rest.strip_prefix("manifests/") {
                return if reference == "1.0.0" || reference == digest {
                    Response::new(200)
                        .header("Content-Type", MEDIA_MANIFEST)
                        .body(manifest.clone())
                } else {
                    Response::new(404)
                };
            }
            let blob = rest.rsplit('/').next().unwrap_or_default();
            blobs.get(blob).map_or_else(
                || Response::new(404),
                |b| Response::new(200).body(b.clone()),
            )
        }
    }

    /// The lock text for `artifact`, served by `server`, and the key policy that pins its key in
    /// the fixture's trust store.
    fn signed_style(f: &Fixture, a: &Artifact, server: &Server) -> (String, KeyPolicy) {
        let entry = format!(
            "\n[[plugins]]\nid = \"style\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"oci://{}/acme/style:1.0.0\"\ndigest = \"{}\"\n\n\
             [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{FLOOR}\"\n",
            server.registry(),
            a.digest,
            a.key_id
        );
        let policy = common::pinned_in_store(
            &f.state(),
            &[(PinScope::new(&server.registry(), "acme"), a.public.clone())],
        );
        (entry, policy)
    }

    /// A manifest over 1 MiB in the archive is refused while it is extracted. The command
    /// reports `sync-failed`, and no tree is installed.
    #[test]
    fn sync_of_an_archive_with_a_manifest_over_1_mib_exits_2_with_sync_failed() {
        let f = Fixture::new();
        let big = vec![b'#'; (1 << 20) + 1];
        let a = artifact_of(&[("slopvac-plugin.toml", &big), ("plugin", b"#!/bin/sh\n")]);
        let server = serve(&a);
        let (entry, policy) = signed_style(&f, &a, &server);
        f.write_lock(&[entry]);

        let err = f
            .run(&["sync"], true, |s| s.policy(policy))
            .result
            .unwrap_err();

        assert_eq!(err.code(), "sync-failed");
        let trees = f.cache().join("trees");
        // The staging directory stays, empty. No tree was published.
        let installed: Vec<_> =
            fs::read_dir(&trees).map_or_default(|d| d.map(|e| e.unwrap().file_name()).collect());
        assert!(
            installed.iter().all(|n| n.to_str() == Some(".staging")),
            "{installed:?}"
        );
        assert_eq!(
            fs::read_dir(trees.join(".staging")).map_or(0, Iterator::count),
            0
        );
    }

    /// A manifest that grows past 1 MiB after sync stops `plugins status`, which reports
    /// `sync-failed`.
    #[test]
    fn status_of_an_installed_tree_with_a_manifest_over_1_mib_exits_2_with_sync_failed() {
        let f = Fixture::new();
        let manifest = crate::common::plugin_manifest("style", "1.0.0", "code");
        let a = artifact_of(&[
            ("slopvac-plugin.toml", manifest.as_bytes()),
            ("plugin", b"#!/bin/sh\n"),
        ]);
        let server = serve(&a);
        let (entry, policy) = signed_style(&f, &a, &server);
        f.write_lock(&[entry]);
        let synced = f.run(&["sync"], true, |s| s.policy(policy.clone()));
        assert_eq!(synced.result.unwrap(), 0, "{}", synced.out);
        let tree = fs::read_dir(f.cache().join("trees"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.join("slopvac-plugin.toml").exists())
            .expect("an installed tree holds the manifest");
        let file = tree.join("slopvac-plugin.toml");
        fs::set_permissions(&tree, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&file, vec![b'#'; (1 << 20) + 1]).unwrap();

        let err = f
            .run(&["status"], false, |s| s.policy(policy))
            .result
            .unwrap_err();

        assert_eq!(err.code(), "sync-failed");
    }

    #[test]
    fn sync_installs_a_signed_native_archive_with_its_program_executable() {
        let f = Fixture::new();
        let a = artifact();
        let server = serve(&a);
        f.write_lock(&[format!(
            "\n[[plugins]]\nid = \"style\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"oci://{}/acme/style:1.0.0\"\ndigest = \"{}\"\n\n\
             [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{FLOOR}\"\n",
            server.registry(),
            a.digest,
            a.key_id
        )]);
        let policy = common::pinned_in_store(
            &f.state(),
            &[(PinScope::new(&server.registry(), "acme"), a.public.clone())],
        );
        // The archive's own manifest names `plugin` as its native command.
        let ran = f.run(&["sync"], true, |s| s.policy(policy));
        assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
        assert!(
            ran.out.starts_with("style 1.0.0: installed\n"),
            "{}",
            ran.out
        );
        let tree = fs::read_dir(f.cache().join("trees"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.join("plugin").exists())
            .expect("an installed tree holds the program");
        let mode = fs::metadata(tree.join("plugin"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111, "mode {mode:o}");
    }

    /// `plugins sync --format json` from a registry that serves the artifact without a login
    /// after the credential helper was refused: the document lists the install and holds one
    /// `credential-helper-anonymous` notice, and no notice line is printed (policies.md, 3.5).
    #[test]
    fn sync_json_with_a_refused_helper_holds_one_anonymous_notice() {
        let f = Fixture::new();
        let a = artifact();
        let server = Server::start(oci_server::with_auth("reg", None, handler(&a)));
        let (entry, policy) = signed_style(&f, &a, &server);
        f.write_lock(&[entry]);

        let ran = f.run_refused_json(&["sync"], |s| s.policy(policy));

        assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
        assert!(!ran.out.contains("notice["), "{}", ran.out);
        let doc = plugins_output::document(&ran.out);
        assert_eq!(doc["schema_version"], 3);
        assert_eq!(doc["command"], "sync");
        assert_eq!(
            doc["result"]["plugins"],
            serde_json::json!([{
                "id": "style",
                "version": "1.0.0",
                "change": "installed",
                "repaired": false
            }])
        );
        assert_eq!(
            plugins_output::notice_codes(&doc),
            ["credential-helper-anonymous"]
        );
        let notice = &doc["notices"][0];
        assert_eq!(notice["level"], "warning");
        let message = notice["message"].as_str().unwrap();
        assert!(message.contains(&server.registry()), "{message}");
        assert!(message.contains("docker-credential-x"), "{message}");
        assert!(message.contains("<external>/bin"), "{message}");
        assert!(doc.get("error").is_none(), "{}", ran.out);
    }

    /// A sync that fails after the registry served it anonymously still prints the document,
    /// with the error code and the notice, and the run keeps its exit 2.
    #[test]
    fn a_failing_sync_json_prints_the_error_and_the_anonymous_notice() {
        let f = Fixture::new();
        let big = vec![b'#'; (1 << 20) + 1];
        let a = artifact_of(&[("slopvac-plugin.toml", &big), ("plugin", b"#!/bin/sh\n")]);
        let server = Server::start(oci_server::with_auth("reg", None, handler(&a)));
        let (entry, policy) = signed_style(&f, &a, &server);
        f.write_lock(&[entry]);

        let ran = f.run_refused_json(&["sync"], |s| s.policy(policy));

        let err = ran.result.unwrap_err();
        assert_eq!((err.code(), err.exit_code()), ("sync-failed", 2));
        let doc = plugins_output::document(&ran.out);
        assert_eq!(doc["error"]["code"], "sync-failed");
        assert_eq!(doc["error"]["message"], err.to_string());
        assert!(doc.get("result").is_none(), "{}", ran.out);
        assert_eq!(
            plugins_output::notice_codes(&doc),
            ["credential-helper-anonymous"]
        );
    }
}

// ---- round 5: one lock snapshot, and where the trusted bytes came from ------------------

const NOT_BEFORE: &str = "2026-11-01T00:00:00Z";
const GIT_PIN: &str = "0123456789abcdef0123456789abcdef01234567";

/// The line of `plugins trust` output that says where the trusted bytes came from.
fn provenance_line(out: &str) -> &str {
    out.lines()
        .find(|l| l.starts_with("source: "))
        .unwrap_or_else(|| panic!("no provenance line in:\n{out}"))
}

/// A lock entry for the code plugin `fake` from the first-party namespace, signed by `p`.
fn signed_oci_entry(p: &signed_fixture::Published) -> String {
    format!(
        "\n[[plugins]]\nid = \"fake\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         source = \"oci://r.example/slopvac/fake:1.0.0\"\ndigest = \"{}\"\n\n\
         [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{NOT_BEFORE}\"\n",
        p.digest, p.key_id
    )
}

#[test]
fn trust_of_a_signed_oci_plugin_prints_its_source_kind_and_the_verified_key_id() {
    let f = Fixture::new();
    let key = signed_fixture::Key::primary();
    let p = signed_fixture::publish_as(
        signed_fixture::CODE_TYPE,
        &key,
        "slopvac",
        "fake",
        "1.0.0",
        NOT_BEFORE,
        &[("slopvac-plugin.toml", b"x")],
    );
    p.cache_into(&f.cache());
    f.write_lock(&[signed_oci_entry(&p)]);
    let policy = KeyPolicy {
        first_party: vec![key.public()],
        ..KeyPolicy::default()
    };
    let ran = f.run(&["trust", "fake"], false, |s| {
        s.loader(TreeLoader::new(f.base.path(), "fake"))
            .policy(policy)
    });
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    let line = provenance_line(&ran.out);
    assert!(line.starts_with("source: oci "), "{line}");
    assert!(
        line.ends_with(&format!("; signed by {}", p.key_id)),
        "{line}"
    );
}

#[rstest::rstest]
#[case::path("path", "plugins/fake".to_owned())]
#[case::git("git", format!("git+https://example.invalid/acme/fake.git@{GIT_PIN}"))]
fn trust_of_an_unsigned_path_or_git_plugin_succeeds_and_says_it_is_unsigned(
    #[case] kind: &str,
    #[case] source: String,
) {
    let f = Fixture::new();
    f.write_lock(&[code_path_entry("fake", &source, OTHER_HASH)]);
    let ran = f.run(&["trust", "fake"], false, with_loader(&f));
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    let line = provenance_line(&ran.out);
    assert!(line.starts_with(&format!("source: {kind} ")), "{line}");
    assert!(line.ends_with("; unsigned"), "{line}");
    assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 1);
}

/// The record is committed before the success output is written. A failed write exits 2 with
/// `plugins-output-failed` and the record stays (plugins.md, section 6, `plugins trust`).
#[test]
fn trust_whose_success_output_fails_exits_2_and_keeps_the_record() {
    let f = Fixture::new();
    f.write_lock(&[code_path_entry("fake", "plugins/fake", OTHER_HASH)]);
    let err = f
        .run_into(
            &["trust", "fake"],
            false,
            with_loader(&f),
            &mut FailingWriter,
        )
        .unwrap_err();
    assert_eq!(err.code(), "plugins-output-failed");
    assert_eq!(err.exit_code(), 2);
    assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 1);
}

/// With a missing revocation cache, `trust` writes a notice before it records. A failed write
/// exits 2 with `plugins-output-failed` and records nothing (plugins.md, section 6).
#[test]
fn trust_whose_notice_output_fails_exits_2_and_records_nothing() {
    let f = Fixture::uncached();
    f.write_lock(&[code_path_entry("fake", "plugins/fake", OTHER_HASH)]);
    let err = f
        .run_into(
            &["trust", "fake"],
            false,
            with_loader(&f),
            &mut FailingWriter,
        )
        .unwrap_err();
    assert_eq!(err.code(), "plugins-output-failed");
    assert_eq!(err.exit_code(), 2);
    assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 0);
}

#[test]
fn trust_of_an_unsigned_oci_entry_reports_sync_unsigned_and_records_nothing() {
    let f = Fixture::new();
    f.write_lock(&[oci_entry("fake", "code", "1.0.0", "r.example", OTHER_HASH)]);
    let ran = f.run(&["trust", "fake"], false, with_loader(&f));
    assert_eq!(ran.result.unwrap_err().code(), "sync-unsigned");
    assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 0);
}

/// A loader that records the entry it was given.
struct RecordingLoader {
    inner: TreeLoader,
    seen: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
}

impl PluginLoader for RecordingLoader {
    fn load(&self, locked: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        self.seen.borrow_mut().push(locked.digest.to_string());
        self.inner.load(locked)
    }
}

/// `trust` reads the lock once. After each read the lock file changes, so a second read, for
/// any reason and at any point before the load, would see another entry.
#[test]
fn trust_reads_the_lock_once_and_everything_uses_that_read() {
    let f = Fixture::new();
    f.write_lock(&[fake_code_entry()]);
    let reads = std::rc::Rc::new(std::cell::Cell::new(0_u32));
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let lock = f.project().join(".slopvac/plugins.lock");
    let swapped = code_path_entry(
        "fake",
        &format!("git+https://example.invalid/acme/fake.git@{GIT_PIN}"),
        HASH,
    );
    let loader = RecordingLoader {
        inner: TreeLoader::new(f.base.path(), "fake"),
        seen: std::rc::Rc::clone(&seen),
    };
    let counted = std::rc::Rc::clone(&reads);
    // The reader itself reports every read, so a read that does not go through `Runner` is
    // counted too.
    let _observing = slopvac_plugins::lock::observe_lock_reads(
        move || counted.set(counted.get() + 1),
        move || fs::write(&lock, format!("schema_version = 3\n{swapped}")).unwrap(),
    );
    let ran = f.run(&["trust", "fake"], false, |s| s.loader(loader));
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(reads.get(), 1, "the lock was read more than once");
    assert_eq!(*seen.borrow(), [OTHER_HASH]);
    assert!(
        provenance_line(&ran.out).starts_with("source: path plugins/fake;"),
        "{}",
        ran.out
    );
}

/// A read that is refused still counts: the observer sees every read as it starts.
#[test]
fn a_refused_lock_read_is_counted_as_a_read() {
    let f = Fixture::new();
    fs::create_dir_all(f.project().join(".slopvac/plugins.lock")).unwrap();
    let reads = std::rc::Rc::new(std::cell::Cell::new(0_u32));
    let counted = std::rc::Rc::clone(&reads);
    let _observing =
        slopvac_plugins::lock::observe_lock_reads(move || counted.set(counted.get() + 1), || {});

    let err = f
        .run(&["trust", "fake"], false, with_loader(&f))
        .result
        .unwrap_err();

    assert_eq!(err.code(), "plugins-lock-unreadable");
    assert_eq!(reads.get(), 1);
}

/// An existing lock that cannot be read is not an empty lock. A directory in its place cannot
/// be read for any user, so no mode bits are involved.
#[test]
fn trust_with_an_unreadable_lock_exits_2_with_its_code_and_records_nothing() {
    let f = Fixture::new();
    fs::create_dir_all(f.project().join(".slopvac/plugins.lock")).unwrap();
    let err = f
        .run(&["trust", "fake"], false, with_loader(&f))
        .result
        .unwrap_err();
    assert_eq!(err.code(), "plugins-lock-unreadable");
    assert_eq!(err.exit_code(), 2);
    assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 0);
}

#[test]
fn trust_with_an_invalid_lock_exits_2_with_its_code_and_records_nothing() {
    let f = Fixture::new();
    fs::write(
        f.project().join(".slopvac/plugins.lock"),
        "schema_version = [\n",
    )
    .unwrap();
    let err = f
        .run(&["trust", "fake"], false, with_loader(&f))
        .result
        .unwrap_err();
    assert_eq!(err.code(), "plugins-lock-invalid");
    assert_eq!(err.exit_code(), 2);
    assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 0);
}

/// A loader whose refusal is a manifest that differs from the lock entry.
struct MismatchLoader;

impl PluginLoader for MismatchLoader {
    fn load(&self, locked: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        Err(LoadError::ManifestMismatch {
            id: locked.id.clone(),
            field: "version",
        })
    }
}

/// A refusal of `plugins trust` that comes before it records.
#[derive(Debug, Clone, Copy)]
enum Refusal {
    NotLocked,
    Revoked,
    BelowFloor,
    Unsigned,
    SignatureNotAllowed,
    LoadFailed,
    StoreUnreadable,
    ManifestMismatch,
    DataNotInstalled,
    LockInvalid,
    RecordDamaged,
}

/// The lock, floors, revocations and records that make `plugins trust fake` meet `refusal`.
fn arrange(f: &Fixture, refusal: Refusal) {
    match refusal {
        // The lock holds `other` alone, from `trust_another`.
        Refusal::NotLocked => {}
        Refusal::Revoked => {
            f.write_lock(&[oci_entry("fake", "code", "1.0.0", "r.example", OTHER_HASH)]);
            f.revoke(&[OTHER_HASH]);
        }
        Refusal::BelowFloor => {
            provenance_floor::floor_for_signed_fake(f);
            f.write_lock(&[code_path_entry("fake", "plugins/fake", OTHER_HASH)]);
        }
        Refusal::Unsigned => {
            f.write_lock(&[oci_entry("fake", "code", "1.0.0", "r.example", OTHER_HASH)]);
        }
        Refusal::SignatureNotAllowed => {
            let p = signed_fixture::publish_as(
                signed_fixture::CODE_TYPE,
                &signed_fixture::Key::primary(),
                "slopvac",
                "fake",
                "1.0.0",
                NOT_BEFORE,
                &[("slopvac-plugin.toml", b"x")],
            );
            f.write_lock(&[signed_oci_entry(&p)]);
            // The cache holds the artifact; its key is not the key of the `slopvac` namespace.
            p.cache_into(&f.cache());
        }
        Refusal::DataNotInstalled => {
            f.write_lock(&[oci_entry("fake", "data", "1.0.0", "r.example", OTHER_HASH)]);
        }
        Refusal::LockInvalid => {
            let lock = f.project().join(".slopvac/plugins.lock");
            fs::write(lock, "schema_version = [\n").unwrap();
        }
        Refusal::RecordDamaged => {
            f.write_lock(&[fake_code_entry()]);
            fs::write(f.state().join("provenance.json"), b"{").unwrap();
        }
        Refusal::LoadFailed | Refusal::StoreUnreadable | Refusal::ManifestMismatch => {
            f.write_lock(&[fake_code_entry()]);
        }
    }
}

/// Record trust of another plugin, `other`, so the trust store holds a record and its key.
fn trust_another(f: &Fixture) {
    f.write_lock(&[code_path_entry("other", "plugins/other", OTHER_HASH)]);
    let loader = TreeLoader::new(f.base.path(), "other");
    let ran = f.run(&["trust", "other"], false, |s| s.loader(loader));
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
}

/// The files of the trust store under the state directory, by name.
fn trust_files(f: &Fixture) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut files = support::entries(&f.state());
    files.retain(|path, _| path.to_string_lossy().starts_with("trust"));
    files
}

/// When `plugins trust` exits 2 with a code, or with any other refusal that comes before it
/// records, it leaves the trust store as it was (plugins.md, section 6). The store already holds
/// a record of another plugin.
#[rstest::rstest]
#[case::not_locked(Refusal::NotLocked, "plugins-unknown-plugin")]
#[case::revoked(Refusal::Revoked, "plugins-trust-revoked-plugin")]
#[case::below_floor(Refusal::BelowFloor, "lock-provenance-downgrade")]
#[case::unsigned(Refusal::Unsigned, "sync-unsigned")]
#[case::signature_not_allowed(Refusal::SignatureNotAllowed, "signature-invalid")]
#[case::load_failed(Refusal::LoadFailed, "plugins-trust-inputs-failed")]
#[case::store_unreadable(Refusal::StoreUnreadable, "plugin-store-unreadable")]
#[case::manifest_mismatch(Refusal::ManifestMismatch, "plugin-manifest-mismatch")]
#[case::data_not_installed(Refusal::DataNotInstalled, "plugins-trust-inputs-failed")]
#[case::lock_invalid(Refusal::LockInvalid, "plugins-lock-invalid")]
#[case::record_damaged(Refusal::RecordDamaged, "plugins-store-failed")]
fn trust_refused_before_it_records_leaves_the_trust_store_as_it_was(
    #[case] refusal: Refusal,
    #[case] code: &str,
) {
    let f = Fixture::new();
    trust_another(&f);
    arrange(&f, refusal);
    let before = trust_files(&f);
    assert!(!before.is_empty(), "the store holds a record");

    let err = f
        .run(&["trust", "fake"], false, |s| match refusal {
            Refusal::LoadFailed => s.loader(FailingLoader),
            Refusal::StoreUnreadable => s.loader(UnreadableCacheLoader),
            Refusal::ManifestMismatch => s.loader(MismatchLoader),
            _ => s.loader(TreeLoader::new(f.base.path(), "fake")),
        })
        .result
        .unwrap_err();

    assert_eq!((err.code(), err.exit_code()), (code, 2), "{err}");
    assert_eq!(trust_files(&f), before);
}

/// A loader whose tree moves away once it is loaded, so the trust gate cannot resolve the tree's
/// location whatever the privileges of the user who runs the test.
struct MovedTreeLoader(TreeLoader);

impl PluginLoader for MovedTreeLoader {
    fn load(&self, locked: &LockedPlugin) -> Result<(VerifiedPlugin, PluginSpec), LoadError> {
        let loaded = self.0.load(locked)?;
        fs::rename(&self.0.root, self.0.root.with_extension("moved")).unwrap();
        Ok(loaded)
    }
}

/// A tree whose path stops resolving during `plugins trust` is refused as a trust input, and
/// the trust store, which holds a record of another plugin, stays as it was (threat-model.md,
/// TM-82).
#[test]
fn trust_that_cannot_resolve_the_tree_leaves_the_trust_store_as_it_was() {
    let f = Fixture::new();
    trust_another(&f);
    f.write_lock(&[fake_code_entry()]);
    let before = trust_files(&f);
    assert!(!before.is_empty(), "the store holds a record");

    let ran = f.run(&["trust", "fake"], false, |s| {
        s.loader(MovedTreeLoader(TreeLoader::new(f.base.path(), "fake")))
    });

    let err = ran.result.unwrap_err();
    assert_eq!(
        (err.code(), err.exit_code()),
        ("plugins-trust-inputs-failed", 2),
        "{err}"
    );
    assert_eq!(trust_files(&f), before);
}

// ---- conformance (policies.md section 4) ---------------------------------------------------

mod conformance {
    use std::collections::HashMap;

    use slopvac_plugins::oci::MEDIA_MANIFEST;

    use super::*;

    const FLOOR: &str = "2026-11-01T00:00:00Z";
    const LATER: &str = "2026-11-10T00:00:00Z";

    /// A registry that lists and serves `acme/style` at every release of `releases`.
    pub(super) fn style_registry(releases: &[(&str, &signed_fixture::Published)]) -> Server {
        let manifests: Vec<(String, String, Vec<u8>)> = releases
            .iter()
            .map(|(tag, p)| ((*tag).to_owned(), p.digest.clone(), p.manifest.clone()))
            .collect();
        let blobs: HashMap<String, Vec<u8>> =
            releases.iter().flat_map(|(_, p)| p.blobs.clone()).collect();
        Server::start(move |req| {
            let Some(rest) = req.path.strip_prefix("/v2/acme/style/") else {
                return Response::new(404);
            };
            if rest.starts_with("tags/list") {
                let tags: Vec<&str> = manifests.iter().map(|(t, _, _)| t.as_str()).collect();
                return Response::new(200).json(&serde_json::json!({ "tags": tags }));
            }
            if let Some(reference) = rest.strip_prefix("manifests/") {
                return manifests
                    .iter()
                    .find(|(t, d, _)| t == reference || d == reference)
                    .map_or_else(
                        || Response::new(404),
                        |(_, _, body)| {
                            Response::new(200)
                                .header("Content-Type", MEDIA_MANIFEST)
                                .body(body.clone())
                        },
                    );
            }
            let blob = rest.rsplit('/').next().unwrap_or_default();
            blobs.get(blob).map_or_else(
                || Response::new(404),
                |b| Response::new(200).body(b.clone()),
            )
        })
    }

    /// `plugins update` moves a locked code plugin to the newer release in its range, and records
    /// no trust for it.
    ///
    /// Conformance: N8
    #[test]
    fn update_moves_the_pin_and_records_no_trust() {
        let f = Fixture::new();
        let key = signed_fixture::Key::primary();
        let old = signed_fixture::publish_as(
            signed_fixture::CODE_TYPE,
            &key,
            "acme",
            "style",
            "1.0.0",
            FLOOR,
            &[
                ("plugin", b"#!/bin/sh\n"),
                (
                    "slopvac-plugin.toml",
                    common::plugin_manifest("style", "1.0.0", "code").as_bytes(),
                ),
            ],
        );
        let new = signed_fixture::publish_as(
            signed_fixture::CODE_TYPE,
            &key,
            "acme",
            "style",
            "1.1.0",
            LATER,
            &[
                ("plugin", b"#!/bin/sh\nexit 0\n"),
                (
                    "slopvac-plugin.toml",
                    common::plugin_manifest("style", "1.1.0", "code").as_bytes(),
                ),
            ],
        );
        let server = style_registry(&[("1.0.0", &old), ("1.1.0", &new)]);
        f.write_lock(&[format!(
            "\n[[plugins]]\nid = \"style\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"oci://{}/acme/style:1.0.0\"\ndigest = \"{}\"\n\n\
             [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{FLOOR}\"\n",
            server.registry(),
            old.digest,
            old.key_id
        )]);
        let policy = common::pinned_in_store(
            &f.state(),
            &[(PinScope::new(&server.registry(), "acme"), key.public())],
        );

        let ran = f.run(&["update"], true, |s| {
            s.range("style", "^1.0").policy(policy)
        });

        assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
        let lock = fs::read_to_string(f.project().join(".slopvac/plugins.lock")).unwrap();
        assert!(
            lock.contains("version = \"1.1.0\""),
            "the pin did not move:\n{lock}"
        );
        assert!(
            lock.contains(&new.digest),
            "the digest did not move:\n{lock}"
        );
        assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 0);
    }
}

// ---- The CLI prints the catalog text of each pin and rotate refusal ----

#[test]
fn pin_with_a_key_of_another_fingerprint_prints_both_fingerprints() {
    let f = Fixture::new();
    let key = f.key_file("old.pub", OLD_PUB);
    let named = "a".repeat(64);
    let err = f
        .run(&["pin", "acme", &named, "--key", &key], false, |s| s)
        .result
        .unwrap_err();
    assert_eq!(err.code(), "key-fingerprint-mismatch");
    assert_eq!(
        err.to_string(),
        format!(
            "the key has fingerprint {}, not the fingerprint {named} that the command names",
            pub_key(OLD_PUB).fingerprint()
        )
    );
}

#[test]
fn pin_with_a_missing_key_file_names_the_file_and_the_reason() {
    let f = Fixture::new();
    let missing = f.base.path().join("missing.pub");
    let err = f
        .run(
            &[
                "pin",
                "acme",
                &"a".repeat(64),
                "--key",
                missing.to_str().unwrap(),
            ],
            false,
            |s| s,
        )
        .result
        .unwrap_err();
    assert_eq!(err.code(), "key-invalid");
    assert_eq!(
        err.to_string(),
        "the key file <external>/missing.pub cannot be used: the file cannot be read"
    );
}

#[test]
fn rotate_without_a_revocation_list_prints_the_command_that_fetches_one() {
    let f = Fixture::uncached();
    let args = f.rotation();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let err = f.run(&words, false, |s| s).result.unwrap_err();
    assert_eq!(
        err.to_string(),
        "rotation refused: no revocation list has been fetched, so a revoked key cannot be ruled out; run `slopvac plugins sync` online"
    );
}

#[test]
fn rotate_with_a_signature_file_over_its_cap_names_the_file() {
    let f = Fixture::new();
    let args = f.rotation();
    fs::write(f.base.path().join("old.minisig"), vec![b'x'; 4097]).unwrap();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let err = f.run(&words, false, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "rotation-invalid");
    assert_eq!(
        err.to_string(),
        "rotation refused: <external>/old.minisig cannot be read or holds more than 4 KiB"
    );
}

/// A rotation file that is a FIFO is refused at once, with the regular-file text. The run
/// happens on its own thread, so a read that blocks fails the deadline instead of hanging.
#[test]
fn rotate_with_a_signature_file_that_is_a_fifo_is_refused_at_once() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let f = Fixture::new();
        let args = f.rotation();
        let sig = f.base.path().join("old.minisig");
        fs::remove_file(&sig).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(&sig)
            .status_fenced()
            .unwrap();
        assert!(made.success(), "mkfifo");
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        let err = f.run(&words, false, |s| s).result.unwrap_err();
        // The receiver is gone only when the deadline has already failed the test.
        let _ = tx.send((err.code(), err.to_string(), f.pinned()));
    });
    let (code, text, pinned) = rx
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("rotate finished within 20 s");
    assert_eq!(code, "rotation-invalid");
    assert_eq!(
        text,
        "rotation refused: <external>/old.minisig cannot be used: it is not a regular file; save it to a regular file and pass that path"
    );
    let old = pub_key(OLD_PUB).fingerprint();
    assert_eq!(pinned, [("ghcr.io".to_owned(), "acme".to_owned(), old)]);
}

/// A valid key file named through a link at the file itself is refused with the regular-file
/// text, and nothing is pinned: the confined read does not follow a leaf link.
#[test]
fn pin_refuses_a_valid_key_file_reached_through_a_leaf_link() {
    let f = Fixture::uncached();
    let target = f.key_file("acme.pub", OLD_PUB);
    let link = f.base.path().join("acme-link.pub");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let (fp, link) = (
        pub_key(OLD_PUB).fingerprint(),
        link.to_string_lossy().into_owned(),
    );
    let err = f
        .run(&["pin", "acme", &fp, "--key", &link], false, |s| s)
        .result
        .unwrap_err();
    assert_eq!((err.code(), err.exit_code()), ("key-invalid", 2));
    assert_eq!(
        err.to_string(),
        "the key file <external>/acme-link.pub cannot be used: it is not a regular file; save it to a regular file and pass that path"
    );
    assert_eq!(f.pinned(), Vec::<(String, String, String)>::new());
}

/// A valid rotation signature named through a link at the file itself is refused with the
/// regular-file text, and the pin is kept.
#[test]
fn rotate_refuses_a_valid_rotation_file_reached_through_a_leaf_link() {
    let f = Fixture::new();
    let mut args = f.rotation();
    let dir = f.base.path();
    let link = dir.join("old-link.minisig");
    std::os::unix::fs::symlink(dir.join("old.minisig"), &link).unwrap();
    let at = args.iter().position(|a| a == "--old-signature").unwrap() + 1;
    args[at] = link.to_string_lossy().into_owned();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let err = f.run(&words, false, |s| s).result.unwrap_err();
    assert_eq!((err.code(), err.exit_code()), ("rotation-invalid", 2));
    assert_eq!(
        err.to_string(),
        "rotation refused: <external>/old-link.minisig cannot be used: it is not a regular file; save it to a regular file and pass that path"
    );
    let old = pub_key(OLD_PUB).fingerprint();
    assert_eq!(f.pinned(), [("ghcr.io".to_owned(), "acme".to_owned(), old)]);
}

#[test]
fn rotate_whose_new_key_did_not_sign_says_the_signature_does_not_verify() {
    let f = Fixture::new();
    let args = f.rotation();
    fs::write(f.base.path().join("new.minisig"), ROTATION_OLD_SIG).unwrap();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let err = f.run(&words, false, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "rotation-invalid");
    assert_eq!(
        err.to_string(),
        "rotation refused: the signature does not verify"
    );
}

#[test]
fn pin_on_the_default_port_pins_the_host_without_it() {
    let f = Fixture::new();
    let key = f.key_file("old.pub", OLD_PUB);
    let fp = pub_key(OLD_PUB).fingerprint();
    let ran = f.run(
        &[
            "pin",
            "acme",
            &fp,
            "--key",
            &key,
            "--registry",
            "GHCR.io:443",
        ],
        false,
        |s| s,
    );
    assert_eq!(ran.result.unwrap(), 0);
    assert_eq!(
        ran.out,
        format!("pinned key {fp} for namespace `acme` on ghcr.io\n")
    );
    assert_eq!(f.pinned(), [("ghcr.io".to_owned(), "acme".to_owned(), fp)]);
}

/// A registry that serves the signed `acme/style` releases: the tag list, each manifest by tag
/// and by digest, and every blob.
fn signed_registry(releases: Vec<(&'static str, signed_fixture::Published)>) -> Server {
    Server::start(move |req| {
        let last = req.path.rsplit('/').next().unwrap_or_default();
        if req.path.starts_with("/v2/acme/style/tags/list") {
            let tags: Vec<&str> = releases.iter().map(|(t, _)| *t).collect();
            return Response::new(200).json(&serde_json::json!({ "tags": tags }));
        }
        if req.path.starts_with("/v2/acme/style/manifests/") {
            return releases
                .iter()
                .find(|(tag, p)| *tag == last || p.digest == last)
                .map_or_else(
                    || Response::new(404),
                    |(_, p)| {
                        Response::new(200)
                            .header("Content-Type", slopvac_plugins::oci::MEDIA_MANIFEST)
                            .body(p.manifest.clone())
                    },
                );
        }
        releases
            .iter()
            .find_map(|(_, p)| p.blobs.get(last))
            .map_or_else(
                || Response::new(404),
                |b| Response::new(200).body(b.clone()),
            )
    })
}

#[test]
fn a_key_pinned_with_pin_verifies_the_update_that_advances_the_lock() {
    let f = Fixture::new();
    let key = signed_fixture::Key::primary();
    let (m120, m130) = (
        common::plugin_manifest("style", "1.2.0", "data"),
        common::plugin_manifest("style", "1.3.0", "data"),
    );
    let plugin: &[u8] = b"id = \"style\"\n";
    let v120 = signed_fixture::publish(
        &key,
        "acme",
        "style",
        "1.2.0",
        NOT_BEFORE,
        &[
            ("pack.toml", plugin),
            ("slopvac-plugin.toml", m120.as_bytes()),
        ],
    );
    let v130 = signed_fixture::publish(
        &key,
        "acme",
        "style",
        "1.3.0",
        "2026-11-05T00:00:00Z",
        &[
            ("pack.toml", plugin),
            ("slopvac-plugin.toml", m130.as_bytes()),
        ],
    );
    let digest = v130.digest.clone();
    let entry = format!(
        "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.2.0\"\nslopvac_api = 1\n\
         source = \"oci://{{reg}}/acme/style:1.2.0\"\ndigest = \"{}\"\n\n\
         [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{NOT_BEFORE}\"\n",
        v120.digest, v120.key_id
    );
    let server = signed_registry(vec![("1.2.0", v120), ("1.3.0", v130)]);
    let reg = server.registry();
    f.write_lock(&[entry.replace("{reg}", &reg)]);
    let file = f.key_file(
        "acme.pub",
        &format!(
            "untrusted comment: test key\n{}\n",
            key.public().to_base64()
        ),
    );
    let fp = key.public().fingerprint();
    let pinned = f.run(
        &["pin", "acme", &fp, "--key", &file, "--registry", &reg],
        false,
        |s| s,
    );
    assert_eq!(pinned.result.unwrap(), 0, "{}", pinned.out);

    // The binary builds its key policy from the store's pins before any command runs.
    let policy = KeyPolicy {
        pinned: TrustStore::open(f.state()).pinned_map().unwrap(),
        ..KeyPolicy::default()
    };
    let ran = f.run(&["update"], true, |s| {
        s.range("style", "^1.2").policy(policy)
    });
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    let lock = slopvac_plugins::lock::read_project_lock(&f.project(), false).unwrap();
    let style = lock.get(&"style".parse().unwrap()).unwrap();
    assert_eq!(
        (style.version.to_string(), style.digest.to_string()),
        ("1.3.0".to_owned(), digest)
    );
    // The update verified the signature of the entry it wrote, so it set the id's floor.
    let floors = slopvac_plugins::provenance::ProvenanceStore::open(f.state())
        .floors()
        .unwrap();
    let floor: Vec<(&str, &str, &str)> = floors
        .iter()
        .map(|fl| (fl.id.as_str(), fl.registry.as_str(), fl.namespace.as_str()))
        .collect();
    assert_eq!(floor, [("style", reg.as_str(), "acme")]);
}

#[path = "command/provenance_floor.rs"]
mod provenance_floor;

#[path = "command/update_declaration.rs"]
mod update_declaration;

/// The published schema judges the `plugins-output` conformance corpus as its directories say.
#[test]
fn the_published_plugins_output_schema_judges_the_corpus() {
    let validator = plugins_output::validator();
    let corpus =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v3/conformance/plugins-output");
    let mut judged = 0;
    for (dir, want) in [("valid", true), ("invalid", false)] {
        for entry in fs::read_dir(corpus.join(dir)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let doc: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(validator.is_valid(&doc), want, "{}", path.display());
            judged += 1;
        }
    }
    assert!(judged >= 10, "only {judged} cases ran");
}

/// A command that reads an index with no usable cache directory is a setup failure, not a
/// trust store failure.
#[test]
fn a_search_without_an_index_cache_directory_reports_plugins_setup_failed() {
    let f = Fixture::new();
    let ran = f.run(&["search", "acme"], false, |s| {
        s.index_cache_unavailable("the cache directory is not set")
    });
    let err = ran.result.unwrap_err();
    assert_eq!(err.code(), "plugins-setup-failed");
    assert_eq!(err.exit_code(), 2);
    assert_ne!(
        RunError::setup_failed("x").code(),
        RunError::store_failed("x").code()
    );
}

/// Set in the child that [`status_and_list_hold_one_directory_handle_at_a_time`] starts.
#[cfg(target_os = "linux")]
const LOW_FILES_CHILD: &str = "SLOPVAC_TEST_LOW_FILES_CHILD";

/// `plugins status` and `plugins list` read a lock of more directory plugins than the process may
/// hold open descriptors: each entry's handle is closed before the next entry is read. The child
/// lowers its own descriptor limit to 32 above what it holds; this process keeps its own.
#[cfg(target_os = "linux")]
#[test]
fn status_and_list_hold_one_directory_handle_at_a_time() {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "command::low_files_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(LOW_FILES_CHILD, "1")
        .output_fenced()
        .unwrap();
    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{shown}");
    assert!(
        shown.contains("LOW_FILES_CHECKED"),
        "the child ran no check: {shown}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn low_files_child() {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    const PLUGINS: usize = 100;
    if std::env::var_os(LOW_FILES_CHILD).is_none() {
        return;
    }
    let f = Fixture::new();
    let mut entries = Vec::new();
    for n in 0..PLUGINS {
        let id = format!("p-{n:03}");
        let rel = format!("plugins/{id}");
        let dir = f.project().join(&rel);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("slopvac-plugin.toml"),
            common::plugin_manifest(&id, "1.0.0", "data"),
        )
        .unwrap();
        let stand_in = slopvac_plugins::lock::Digest::of_path_source(&rel);
        entries.push(path_entry(&id, "1.0.0", &rel, stand_in.as_str()));
    }
    f.write_lock(&entries);
    let held = fs::read_dir("/proc/self/fd").unwrap().count();
    let hard = getrlimit(Resource::Nofile).maximum;
    let low = u64::try_from(held + 32).unwrap();
    setrlimit(
        Resource::Nofile,
        Rlimit {
            current: Some(low),
            maximum: hard,
        },
    )
    .unwrap();

    let status = f.run(&["status"], false, |s| s);
    let list = f.run(&["list"], false, |s| s);

    assert_eq!(status.result.unwrap(), 0, "{}", status.out);
    assert_eq!(
        status
            .out
            .lines()
            .filter(|l| l.contains("(data): installed; "))
            .count(),
        PLUGINS,
        "{}",
        status.out
    );
    assert_eq!(list.result.unwrap(), 0, "{}", list.out);
    println!("LOW_FILES_CHECKED");
}
