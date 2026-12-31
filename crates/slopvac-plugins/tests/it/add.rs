//! `slopvac plugins add` through the public `command()` and `run()`: the config edit, the lock
//! entry that update's checks produce, the install, and each refusal, which writes nothing.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;
use crate::oci_server;
use crate::plugins_output;
use crate::revocations;
use crate::signed_fixture;
use crate::support;
use slopvac_fs::fork_fence::FencedCommand as _;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use oci_server::{Response, Server};
use revocations::{ListServer, Root, Signed, list_json};
use signed_fixture::{CODE_TYPE, DATA_TYPE, Key, Published};
use slopvac_plugins::extract::tree_hash_as;
use slopvac_plugins::index::{
    Index, IndexCache, IndexEntry, IndexKey, IndexSpec, PluginKind as ListedKind, PublisherKey,
};
use slopvac_plugins::lock::{ConfiguredPlugin, ConfiguredSource, Lockfile, PluginKind};
use slopvac_plugins::oci::{Anonymous, Client, Digest, MEDIA_MANIFEST};
use slopvac_plugins::provenance::{ProvenanceHooks, ProvenanceStore};
use slopvac_plugins::revoke::Revocations;
use slopvac_plugins::sign::{KeyPolicy, PinScope};
use slopvac_plugins::sync::{Network, Store};
use slopvac_plugins::trust::TrustStore;
use slopvac_plugins::{Dirs, ProjectConfig, RunError, Runner, command, run, run_json};

const NOW: &str = "2026-11-22T00:00:00Z";

const CONFIG: &str = "# The project config.\nschema_version = 3 # v3\n\n# Plugins we use.\n[[plugins]]\nid = \"first\" # first one\nsource = \"plugins/first\"\n\n[network]\noffline = false\n";

struct Fixture {
    base: support::Scratch,
    root: Root,
    list: ListServer,
    indexes: Vec<IndexSpec>,
    index_key: Option<IndexKey>,
    /// Run with an index cache that could not be resolved, as the binary reports it.
    cache_unavailable: bool,
    /// Each time a run consults the revocation source: a refresh or a read of its cache.
    revocation_reads: Arc<AtomicUsize>,
    /// Run with `--format json`, through [`run_json`].
    json: bool,
    /// The `file://` prefix that stands in for [`GIT_HOST`], when a run fetches a git source.
    git_from: Option<String>,
    /// The launcher that git runs through, when not the package's own.
    git_launcher: Option<PathBuf>,
    /// Applied to the store of `add`.
    add_store: Option<AddStore>,
}

/// What a test applies to the store of `add`.
type AddStore = Arc<dyn Fn(Store) -> Store + Send + Sync>;

/// What `run` printed and returned.
struct Ran {
    result: Result<u8, RunError>,
    out: String,
}

/// How the binary resolved the project config for the run.
enum Config {
    /// No `slopvac.toml` found.
    Missing,
    /// The project config declares the `plugins` list, or no file does.
    Own,
    /// An extended file declares the list.
    Inherited,
}

/// The registry side of a run: the network, when online, and the pinned keys.
struct Remote<'a> {
    client: Option<&'a Client>,
    policy: KeyPolicy,
}

impl Remote<'_> {
    fn offline() -> Self {
        Remote {
            client: None,
            policy: KeyPolicy::default(),
        }
    }
}

impl Fixture {
    fn new() -> Self {
        let root = Root::new();
        let empty = Signed::by(
            &root,
            list_json("2026-11-01T00:00:00Z", "2026-12-01T00:00:00Z", &[], &[]),
        );
        let fixture = Self {
            base: support::scratch(),
            root,
            list: ListServer::start(Some(empty)),
            indexes: Vec::new(),
            index_key: None,
            cache_unavailable: false,
            revocation_reads: Arc::default(),
            json: false,
            git_from: None,
            git_launcher: None,
            add_store: None,
        };
        fs::create_dir_all(fixture.project()).unwrap();
        fixture
    }

    /// The fixture with `specs` as the configured indexes, in search order.
    fn with_indexes(mut self, specs: Vec<IndexSpec>) -> Self {
        self.indexes = specs;
        self
    }

    /// The fixture with every run through [`run_json`], so `out` holds the JSON document.
    fn json(mut self) -> Self {
        self.json = true;
        self
    }

    /// The fixture with git sources under [`GIT_HOST`] fetched from `served_from` through the
    /// package's launcher.
    fn with_git(mut self, served_from: String) -> Self {
        self.git_from = Some(served_from);
        self
    }

    /// The fixture with git run through the program `launcher`.
    fn with_git_launcher(mut self, launcher: PathBuf) -> Self {
        self.git_launcher = Some(launcher);
        self
    }

    /// The fixture with `key` as the plugins key that the default index verifies against.
    fn with_index_key(mut self, key: IndexKey) -> Self {
        self.index_key = Some(key);
        self
    }

    /// The fixture whose index cache is unavailable, so a run that needs it fails.
    fn without_index_cache(mut self) -> Self {
        self.cache_unavailable = true;
        self
    }

    /// The per-user cache of the indexes.
    fn index_cache(&self) -> IndexCache {
        IndexCache::new(self.base.path().join("index-cache"))
    }

    fn project(&self) -> PathBuf {
        self.base.path().join("project")
    }

    /// Cache a list that revokes `digests`, as a refresh before the run would, so an offline add
    /// reads it.
    fn revoke(&self, digests: &[&str]) {
        self.list.serve(Some(Signed::by(
            &self.root,
            list_json("2026-11-10T00:00:00Z", "2026-12-10T00:00:00Z", &[], digests),
        )));
        Revocations::with_root_for_tests(
            self.base.path().join("state"),
            self.root.public(),
            self.list.source(),
            NOW,
        )
        .unwrap()
        .refresh(&client())
        .unwrap();
    }

    fn config_path(&self) -> PathBuf {
        self.project().join("slopvac.toml")
    }

    fn lock_path(&self) -> PathBuf {
        self.project().join(".slopvac/plugins.lock")
    }

    fn write_config(&self, text: &str) {
        fs::write(self.config_path(), text).unwrap();
    }

    fn config(&self) -> String {
        fs::read_to_string(self.config_path()).unwrap()
    }

    /// Run `slopvac plugins add <args>` offline, with `configured` as the ids the config lists.
    fn add(&self, args: &[&str], configured: &[&str], config: &Config) -> Ran {
        self.add_with(args, configured, config, &Remote::offline())
    }

    fn add_with(
        &self,
        args: &[&str],
        configured: &[&str],
        config: &Config,
        remote: &Remote<'_>,
    ) -> Ran {
        let words: Vec<&str> = ["plugins", "add"]
            .into_iter()
            .chain(args.iter().copied())
            .collect();
        self.run_words(&words, configured, config, remote)
    }

    /// Run `slopvac <words>` with `configured` as the ids the config lists.
    fn run_words(
        &self,
        words: &[&str],
        configured: &[&str],
        config: &Config,
        remote: &Remote<'_>,
    ) -> Ran {
        self.run_hooked(
            words,
            configured,
            config,
            remote,
            ProvenanceHooks::default(),
        )
    }

    /// As [`Self::run_words`], with `hooks` at the provenance record's guard.
    fn run_hooked(
        &self,
        words: &[&str],
        configured: &[&str],
        config: &Config,
        remote: &Remote<'_>,
        hooks: ProvenanceHooks,
    ) -> Ran {
        // The test root stands in for the compiled release root, so a list it signed verifies
        // the default index once it is cached.
        let revocations = Revocations::with_root_for_tests(
            self.base.path().join("state"),
            self.root.public(),
            self.list.source(),
            NOW,
        )
        .unwrap()
        .with_access_counter_for_tests(Arc::clone(&self.revocation_reads));
        let dirs = Dirs::new(
            self.project(),
            self.base.path().join("cache"),
            self.base.path().join("state"),
        );
        let root = self.project();
        let plugins = configured
            .iter()
            .map(|id| {
                let source =
                    ConfiguredSource::parse(&format!("plugins/{id}"), &root, &root).unwrap();
                ConfiguredPlugin::new(id.parse().unwrap(), source, None)
            })
            .collect();
        let network = remote.client.map_or(Network::Offline, Network::Online);
        let mut runner = Runner::new(dirs, network, &remote.policy, &revocations, NOW)
            .with_configured_plugins(plugins)
            .with_indexes(self.indexes.clone())
            .with_provenance_hooks(hooks);
        runner = if self.cache_unavailable {
            runner.with_index_cache_unavailable("the cache directory cannot be created")
        } else {
            runner.with_index_cache(self.index_cache())
        };
        if let Some(key) = &self.index_key {
            runner = runner.with_index_key_for_tests(key.clone());
        }
        if let Some(served_from) = &self.git_from {
            let launcher = self
                .git_launcher
                .clone()
                .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_slopvac-plugin-launcher")));
            runner = runner.with_git_for_tests(launcher, GIT_HOST, served_from);
        }
        if let Some(hook) = &self.add_store {
            runner = runner.with_add_store_for_tests(Arc::clone(hook));
        }
        runner = match config {
            Config::Missing => runner,
            Config::Own => runner.with_project_config(ProjectConfig::new(
                self.config_path(),
                "slopvac.toml",
                None,
            )),
            Config::Inherited => runner.with_project_config(ProjectConfig::new(
                self.config_path(),
                "slopvac.toml",
                Some("base.toml".to_owned()),
            )),
        };
        let matches = command().try_get_matches_from(words).unwrap();
        let mut out = Vec::new();
        let result = if self.json {
            run_json(&matches, &runner, &mut out, str::to_owned)
        } else {
            run(&matches, &runner, &mut out)
        };
        Ran {
            result,
            out: String::from_utf8(out).unwrap(),
        }
    }

    /// Whether the run left the lock and the trust store unwritten.
    fn nothing_locked_or_trusted(&self) -> bool {
        !self.lock_path().exists() && !self.base.path().join("state").join("trust").exists()
    }

    /// How many times the runs so far consulted the revocation source.
    fn revocation_reads(&self) -> usize {
        self.revocation_reads.load(Ordering::SeqCst)
    }

    /// The names of the extracted trees in the store, sorted.
    fn trees(&self) -> Vec<String> {
        let dir = self.base.path().join("cache/trees");
        let mut names: Vec<String> = fs::read_dir(dir).map_or_default(|d| {
            d.map(|e| e.unwrap().file_name().into_string().unwrap())
                .filter(|n| !n.starts_with('.'))
                .collect()
        });
        names.sort();
        names
    }

    /// The path of the cached archive whose bytes are `archive`.
    fn blob_path(&self, archive: &[u8]) -> PathBuf {
        self.base
            .path()
            .join("cache/blobs")
            .join(Digest::of(archive).hex())
    }

    /// Assert that the store holds one tree, and that it holds `files`.
    fn assert_installed(&self, files: &[(&str, Vec<u8>)]) {
        let installed: Vec<String> = self
            .trees()
            .into_iter()
            .filter(|n| n.starts_with("tree-"))
            .collect();
        let [tree] = installed.as_slice() else {
            panic!("one installed tree: {installed:?}");
        };
        let tree = self.base.path().join("cache/trees").join(tree);
        for (name, data) in files {
            assert_eq!(&fs::read(tree.join(name)).unwrap(), data, "{name}");
        }
    }

    /// The names of the archives in the store, sorted.
    fn blobs(&self) -> Vec<String> {
        let dir = self.base.path().join("cache/blobs");
        let mut names: Vec<String> = fs::read_dir(dir).map_or_default(|d| {
            d.map(|e| e.unwrap().file_name().into_string().unwrap())
                .filter(|n| !n.starts_with('.'))
                .collect()
        });
        names.sort();
        names
    }
}

/// The refusal of a signature, as the command shows it: the code, and the sentence that
/// withholds the detail, which can name paths.
const SIGNATURE_REFUSED: &str =
    "signature-invalid: details are withheld because they can name paths outside the project";

fn refusal(ran: &Ran) -> (&'static str, String) {
    let err = ran.result.as_ref().expect_err("the add was refused");
    assert_eq!(err.exit_code(), 2);
    (err.code(), err.to_string())
}

/// `error.code` and `error.message` of the JSON document that a refused run printed.
fn refusal_document(ran: &Ran) -> (String, String) {
    let err = ran.result.as_ref().expect_err("the run was refused");
    assert_eq!(err.exit_code(), 2);
    let doc = plugins_output::document(&ran.out);
    let field = |name: &str| doc["error"][name].as_str().unwrap().to_owned();
    (field("code"), field("message"))
}

fn client() -> Client {
    Client::with_loopback_http_for_tests(Box::new(Anonymous))
}

fn pinned(registry: &str, key: &Key) -> KeyPolicy {
    KeyPolicy {
        pinned: BTreeMap::from([(PinScope::new(registry, "acme"), vec![key.public()])]),
        ..KeyPolicy::default()
    }
}

/// `style` at `version`, of the kind that `artifact_type` names, signed by the primary key.
fn style(artifact_type: &str, version: &str) -> Published {
    style_for_api(artifact_type, version, 1)
}

/// As [`style`], for a manifest that declares `slopvac_api = api`.
fn style_for_api(artifact_type: &str, version: &str, api: u64) -> Published {
    let kind = if artifact_type == CODE_TYPE {
        "code"
    } else {
        "data"
    };
    let manifest = common::plugin_manifest("style", version, kind)
        .replace("slopvac_api = 1", &format!("slopvac_api = {api}"));
    signed_fixture::publish_as(
        artifact_type,
        &Key::primary(),
        "acme",
        "style",
        version,
        "2026-11-10T00:00:00Z",
        &[("slopvac-plugin.toml", manifest.as_bytes())],
    )
}

/// A registry whose `acme/style` lists `tags` and serves the signed artifact `p` under `tag`.
fn style_registry(tags: &'static [&'static str], tag: &'static str, p: &Published) -> Server {
    repo_registry("acme/style", tags, tag, p)
}

/// As [`style_registry`], for the repository `repo` (`owner/name`).
fn repo_registry(
    repo: &'static str,
    tags: &'static [&'static str],
    tag: &'static str,
    p: &Published,
) -> Server {
    let prefix = format!("/v2/{repo}/");
    let digest = p.digest.clone();
    let manifest = p.manifest.clone();
    let blobs = p.blobs.clone();
    Server::start(move |req| {
        let Some(rest) = req.path.strip_prefix(prefix.as_str()) else {
            return Response::new(404);
        };
        if rest.starts_with("tags/list") {
            return Response::new(200).json(&serde_json::json!({ "tags": tags }));
        }
        if let Some(reference) = rest.strip_prefix("manifests/") {
            return if reference == tag || reference == digest {
                Response::new(200)
                    .header("Content-Type", MEDIA_MANIFEST)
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

const TAGS: &[&str] = &["1.2.0", "1.3.0", "1.4.0-rc.1", "2.0.0"];

#[rstest::rstest]
#[case::with_a_requirement(Some("^1.2"), "^1.2", "1.3.0")]
#[case::newest_stable(None, "^2.0.0", "2.0.0")]
fn add_writes_the_entry_locks_the_version_and_installs_it(
    #[case] requirement: Option<&str>,
    #[case] written: &str,
    #[case] locked: &'static str,
) {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let p = style(DATA_TYPE, locked);
    let server = style_registry(TAGS, locked, &p);
    let source = format!("oci://{}/acme/style", server.registry());
    let mut args = vec!["style", "--source", &source];
    if let Some(r) = requirement {
        args.extend(["--version", r]);
    }
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: pinned(&server.registry(), &Key::primary()),
    };

    let ran = f.add_with(&args, &["first"], &Config::Own, &remote);

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(
        ran.out,
        format!(
            "style: added to `slopvac.toml` with the version requirement `{written}`, locked at {locked}\nstyle {locked}: installed\n"
        )
    );
    assert_eq!(
        f.config(),
        format!(
            "# The project config.\nschema_version = 3 # v3\n\n# Plugins we use.\n[[plugins]]\nid = \"first\" # first one\nsource = \"plugins/first\"\n\n[[plugins]]\nid = \"style\"\nsource = \"{source}\"\nversion = \"{written}\"\n\n[network]\noffline = false\n"
        )
    );
    let lock = Lockfile::parse(&fs::read_to_string(f.lock_path()).unwrap()).unwrap();
    let entry = &lock.plugins()[0];
    assert_eq!(lock.plugins().len(), 1);
    assert_eq!(entry.version.to_string(), locked);
    assert_eq!(entry.digest.as_str(), p.digest);
    assert_eq!(
        entry.signature.as_ref().map(|s| s.key_id.as_str()),
        Some(p.key_id.as_str())
    );
    assert!(!f.base.path().join("state").join("trust").exists());
}

#[test]
fn a_code_plugin_is_added_untrusted_with_a_notice() {
    let f = Fixture::new();
    f.write_config("schema_version = 3\n");
    let p = style(CODE_TYPE, "1.3.0");
    let server = style_registry(&["1.3.0"], "1.3.0", &p);
    let source = format!("oci://{}/acme/style", server.registry());
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: pinned(&server.registry(), &Key::primary()),
    };

    let ran = f.add_with(&["style", "--source", &source], &[], &Config::Own, &remote);

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert!(
        ran.out.ends_with(
            "style: a code plugin loads only once trusted; run `slopvac plugins trust style`\n"
        ),
        "{}",
        ran.out
    );
    let lock = Lockfile::parse(&fs::read_to_string(f.lock_path()).unwrap()).unwrap();
    assert_eq!(lock.plugins()[0].kind, PluginKind::Code);
    assert!(!f.base.path().join("state").join("trust").exists());
}

#[test]
fn add_json_holds_the_resolution_the_install_and_the_trust_notice() {
    let f = Fixture::new().json();
    f.write_config("schema_version = 3\n");
    let p = style(CODE_TYPE, "1.3.0");
    let server = style_registry(&["1.3.0"], "1.3.0", &p);
    let source = format!("oci://{}/acme/style", server.registry());
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: pinned(&server.registry(), &Key::primary()),
    };

    let ran = f.add_with(&["style", "--source", &source], &[], &Config::Own, &remote);

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    let doc = plugins_output::document(&ran.out);
    assert_eq!(doc["command"], "add");
    assert_eq!(
        doc["result"],
        serde_json::json!({
            "id": "style",
            "file": "slopvac.toml",
            "version_requirement": "^1.3.0",
            "version": "1.3.0",
            "plugins": [{"id": "style", "version": "1.3.0", "change": "installed", "repaired": false}]
        })
    );
    assert_eq!(
        plugins_output::notice_codes(&doc),
        ["plugins-add-trust-needed"]
    );
    assert_eq!(doc["notices"][0]["level"], "info");
    assert_eq!(
        doc["notices"][0]["message"],
        "style: a code plugin loads only once trusted; run `slopvac plugins trust style`"
    );
}

#[test]
fn an_offline_add_json_prints_the_error_and_writes_nothing() {
    let f = Fixture::new().json();
    f.write_config(CONFIG);
    let ran = f.add(
        &["style", "--source", "oci://r.example/acme/style"],
        &["first"],
        &Config::Own,
    );
    let (code, message) = refusal(&ran);
    let doc = plugins_output::document(&ran.out);
    assert_eq!(doc["error"]["code"], code);
    assert_eq!(doc["error"]["message"], message);
    assert!(f.nothing_locked_or_trusted());
}

#[rstest::rstest]
#[case::key_not_pinned(&["2.0.0"], "^2", false, "signature-invalid")]
#[case::no_version_in_range(&["1.2.0", "2.0.0"], "^3", true, "plugins-add-no-version")]
fn a_version_that_cannot_be_locked_writes_nothing(
    #[case] tags: &'static [&'static str],
    #[case] requirement: &str,
    #[case] pin: bool,
    #[case] code: &str,
) {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let p = style(DATA_TYPE, "2.0.0");
    let server = style_registry(tags, "2.0.0", &p);
    let source = format!("oci://{}/acme/style", server.registry());
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: if pin {
            pinned(&server.registry(), &Key::primary())
        } else {
            KeyPolicy::default()
        },
    };

    let ran = f.add_with(
        &["style", "--source", &source, "--version", requirement],
        &["first"],
        &Config::Own,
        &remote,
    );

    assert_eq!(refusal(&ran).0, code);
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());
}

/// A new manifest whose `slopvac_api` is a positive integer the host does not implement, at or
/// past the lock's cap, is `plugin-api-unsupported`. Nothing is written. Zero is an invalid
/// field, `sync-failed`.
#[rstest::rstest]
#[case::over_the_cap(4_294_967_296, "plugin-api-unsupported")]
#[case::zero(0, "sync-failed")]
#[case::at_the_cap(4_294_967_295, "plugin-api-unsupported")]
fn an_add_of_a_manifest_api_outside_the_host_range_writes_nothing(
    #[case] api: u64,
    #[case] code: &str,
) {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let p = style_for_api(DATA_TYPE, "2.0.0", api);
    let server = style_registry(&["2.0.0"], "2.0.0", &p);
    let source = format!("oci://{}/acme/style", server.registry());
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: pinned(&server.registry(), &Key::primary()),
    };

    let ran = f.add_with(
        &["style", "--source", &source],
        &["first"],
        &Config::Own,
        &remote,
    );

    assert_eq!(refusal(&ran).0, code);
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());
}

/// A candidate that both declares an unsupported `slopvac_api` and names another plugin id in its
/// manifest reports the over-cap API first, and the identity mismatch before an API that is only
/// above the host. Both orders are pinned (`plugins.md`, section 3).
#[rstest::rstest]
#[case::over_the_cap_beats_the_mismatch(4_294_967_296, "plugin-api-unsupported")]
#[case::mismatch_beats_a_host_api_gap(4_294_967_295, "plugin-manifest-mismatch")]
fn an_add_reports_an_over_cap_api_before_a_manifest_mismatch_and_after_it_otherwise(
    #[case] api: u64,
    #[case] code: &str,
) {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let manifest = common::plugin_manifest("other", "2.0.0", "data")
        .replace("slopvac_api = 1", &format!("slopvac_api = {api}"));
    let p = signed_fixture::publish_as(
        DATA_TYPE,
        &Key::primary(),
        "acme",
        "style",
        "2.0.0",
        "2026-11-10T00:00:00Z",
        &[("slopvac-plugin.toml", manifest.as_bytes())],
    );
    let server = style_registry(&["2.0.0"], "2.0.0", &p);
    let source = format!("oci://{}/acme/style", server.registry());
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: pinned(&server.registry(), &Key::primary()),
    };

    let ran = f.add_with(
        &["style", "--source", &source],
        &["first"],
        &Config::Own,
        &remote,
    );

    assert_eq!(refusal(&ran).0, code);
    assert!(f.nothing_locked_or_trusted());
}

/// An OCI candidate takes its version from the signed statement, so a manifest version that is
/// not a version is no parse failure there: the layer is read and the over-cap API is reported
/// first (`plugins.md`, section 3).
#[test]
fn an_oci_add_reports_an_over_cap_api_before_a_manifest_version_that_does_not_parse() {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let manifest = common::plugin_manifest("style", "bad", "data")
        .replace("slopvac_api = 1", "slopvac_api = 4294967296");
    let p = signed_fixture::publish_as(
        DATA_TYPE,
        &Key::primary(),
        "acme",
        "style",
        "2.0.0",
        "2026-11-10T00:00:00Z",
        &[("slopvac-plugin.toml", manifest.as_bytes())],
    );
    let server = style_registry(&["2.0.0"], "2.0.0", &p);
    let source = format!("oci://{}/acme/style", server.registry());
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: pinned(&server.registry(), &Key::primary()),
    };

    let ran = f.add_with(
        &["style", "--source", &source],
        &["first"],
        &Config::Own,
        &remote,
    );

    assert_eq!(refusal(&ran).0, "plugin-api-unsupported");
    assert!(f.nothing_locked_or_trusted());
}

/// `plugins add` reads only the ids of `requires`, so a requirement version that does not parse
/// reaches the lock; the loader's full manifest check refuses it (`plugins.md`, section 3).
#[test]
fn a_path_add_locks_a_requirement_whose_version_does_not_parse() {
    let f = Fixture::new();
    f.write_config("schema_version = 3\n");
    let manifest = format!(
        "{}\n[[requires]]\nid = \"other\"\nversion = \"bad\"\n",
        common::plugin_manifest("acme", "1.0.0", "data")
    );
    write_files(
        &f.project().join("plugins/acme"),
        &[("slopvac-plugin.toml", manifest.into_bytes())],
    );

    let ran = f.add(&["acme", "--source", "plugins/acme"], &[], &Config::Own);

    assert_eq!(ran.result.expect("the add succeeds"), 0);
    let lock = fs::read_to_string(f.lock_path()).expect("a written lock");
    assert!(lock.contains(r#"requires = ["other"]"#), "{lock}");
}

/// A path, an archive or a commit has no statement, so a manifest version that does not parse is
/// refused as a mismatch before the API is read, even when the API is over the cap.
#[test]
fn a_path_add_reports_a_manifest_version_that_does_not_parse_before_an_over_cap_api() {
    let f = Fixture::new();
    f.write_config("schema_version = 3\n");
    let manifest = common::plugin_manifest("acme", "bad", "data")
        .replace("slopvac_api = 1", "slopvac_api = 4294967296");
    write_files(
        &f.project().join("plugins/acme"),
        &[("slopvac-plugin.toml", manifest.into_bytes())],
    );

    let ran = f.add(&["acme", "--source", "plugins/acme"], &[], &Config::Own);

    assert_eq!(refusal(&ran).0, "plugin-manifest-mismatch");
    assert!(!f.lock_path().exists(), "a lock was written");
}

#[test]
fn offline_add_needs_the_network_and_writes_nothing() {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let ran = f.add(
        &["style", "--source", "oci://ghcr.io/acme/style"],
        &["first"],
        &Config::Own,
    );
    assert_eq!(refusal(&ran).0, "offline-network-needed");
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());
}

#[test]
fn a_path_outside_the_project_is_refused() {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let ran = f.add(
        &["acme", "--source", "../elsewhere/acme"],
        &["first"],
        &Config::Own,
    );
    let (code, message) = refusal(&ran);
    assert_eq!(code, "plugins-add-source-unsupported");
    assert!(message.contains("`acme`"), "{message}");
    assert!(!message.contains("elsewhere"), "{message}");
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());
}

/// A directory source that holds the config file or the lock is refused before add writes
/// either: the lock written into it would change its tree hash, so no sync could install it.
#[rstest::rstest]
#[case::lock_directory(".slopvac")]
#[case::project_root(".")]
fn a_path_that_holds_the_config_or_the_lock_is_refused(#[case] source: &str) {
    let f = Fixture::new();
    f.write_config(CONFIG);
    write_files(&f.project().join(source), &acme_files());

    let ran = f.add(&["acme", "--source", source], &["first"], &Config::Own);

    let (code, message) = refusal(&ran);
    assert_eq!(code, "plugins-add-source-unsupported");
    assert!(message.contains("`acme`"), "{message}");
    assert_eq!(f.config(), CONFIG);
    assert!(!f.lock_path().exists(), "a lock was written");
}

// ---- path, https archive and git sources (plugins.md, sections 7 and 8) ----

/// The locked URL prefix of the test repository; the git seam maps it to a directory.
const GIT_HOST: &str = "https://git.test/";

/// The files of the data plugin `acme` 1.2.0 that each local source holds.
fn acme_files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (
            "slopvac-plugin.toml",
            common::plugin_manifest("acme", "1.2.0", "data").into_bytes(),
        ),
        ("rules/a.yml", b"rule: a\n".to_vec()),
    ]
}

/// Write `files` under `dir`.
fn write_files(dir: &Path, files: &[(&str, Vec<u8>)]) {
    for (name, data) in files {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
}

/// The tree hash of `files`, computed on a plain directory.
fn tree_digest(files: &[(&str, Vec<u8>)]) -> String {
    let dir = support::scratch();
    write_files(dir.path(), files);
    tree_hash_as(dir.path(), slopvac_plugins::extract::ExecSource::Modes)
        .unwrap()
        .to_string()
}

/// A scratch `git` run in `dir` with no user or system config.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .args(args)
        .output_fenced()
        .unwrap();
    assert!(out.status.success(), "git {args:?} failed");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// Run `plugins add acme --source <source>`, then `plugins sync`. Checks that the add wrote
/// the config entry and a lock entry for `source` that pins `digest`, and that the sync
/// installed the plugin and left the lock as it was.
fn add_then_sync(f: &Fixture, source: &str, remote: &Remote<'_>, digest: &str) {
    f.write_config("schema_version = 3\n");
    let ran = f.add_with(&["acme", "--source", source], &[], &Config::Own, remote);
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(
        f.config(),
        format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"{source}\"\nversion = \"^1.2.0\"\n"
        )
    );
    let locked = fs::read_to_string(f.lock_path()).unwrap();
    let lock = Lockfile::parse(&locked).unwrap();
    let [entry] = lock.plugins() else {
        panic!("one entry: {locked}");
    };
    assert_eq!(entry.id.as_str(), "acme");
    assert_eq!(entry.kind, PluginKind::Data);
    assert_eq!(entry.version.to_string(), "1.2.0");
    assert_eq!(entry.slopvac_api, 1);
    assert_eq!(entry.source.to_string(), source);
    assert_eq!(entry.digest.as_str(), digest);
    assert!(entry.signature.is_none());
    assert_eq!(entry.requires, Vec::new());

    let synced = f.run_words(&["plugins", "sync"], &[], &Config::Own, remote);
    assert_eq!(synced.result.unwrap(), 0, "{}", synced.out);
    assert!(synced.out.starts_with("acme 1.2.0: "), "{}", synced.out);
    assert_eq!(fs::read_to_string(f.lock_path()).unwrap(), locked);
}

#[test]
fn a_path_source_is_locked_by_its_path_alone_offline_and_synced_unchanged() {
    let f = Fixture::new();
    write_files(&f.project().join("plugins/acme"), &acme_files());
    let stand_in = slopvac_plugins::lock::Digest::of_path_source("plugins/acme");
    add_then_sync(&f, "plugins/acme", &Remote::offline(), stand_in.as_str());
    let locked: toml::Table = fs::read_to_string(f.lock_path()).unwrap().parse().unwrap();
    let entries = locked["plugins"].as_array().unwrap();
    assert!(entries[0].as_table().unwrap().get("digest").is_none());
}

/// `plugins add` takes the revocation exemption of a path source from the read that opened it,
/// as sync and the load do (plugins.md, section 7). A directory is used in place and has no
/// digest, so a list that names its path-derived stand-in does not refuse it. A project archive is
/// identified by its digest, so a list that names that digest refuses it and nothing is written.
#[rstest::rstest]
#[case::directory(true)]
#[case::archive(false)]
fn an_add_matches_the_list_against_an_archive_and_not_a_directory(#[case] directory: bool) {
    let f = Fixture::new();
    f.write_config("schema_version = 3\n");
    let files = acme_files();
    let (source, digest) = if directory {
        write_files(&f.project().join("plugins/acme"), &files);
        let stand_in = slopvac_plugins::lock::Digest::of_path_source("plugins/acme");
        ("plugins/acme", stand_in.as_str().to_owned())
    } else {
        let named: Vec<(&str, &[u8])> = files.iter().map(|(n, d)| (*n, d.as_slice())).collect();
        let archive = signed_fixture::targz(&named);
        write_files(
            &f.project().join("dist"),
            &[("acme.tar.gz", archive.clone())],
        );
        ("dist/acme.tar.gz", Digest::of(&archive).to_string())
    };
    f.revoke(&[&digest]);

    let ran = f.add(&["acme", "--source", source], &[], &Config::Own);

    if directory {
        assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
        assert!(f.lock_path().exists());
    } else {
        let err = ran.result.unwrap_err();
        assert_eq!(err.code(), "plugin-revoked", "{err}");
        assert!(!f.lock_path().exists());
        assert_eq!(f.config(), "schema_version = 3\n");
    }
}

#[test]
fn a_path_add_json_holds_the_resolution_and_the_tree_used_in_place() {
    let f = Fixture::new().json();
    f.write_config("schema_version = 3\n");
    write_files(&f.project().join("plugins/acme"), &acme_files());
    let ran = f.add(&["acme", "--source", "plugins/acme"], &[], &Config::Own);
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    let doc = plugins_output::document(&ran.out);
    assert_eq!(doc["command"], "add");
    assert_eq!(
        doc["result"],
        serde_json::json!({
            "id": "acme",
            "file": "slopvac.toml",
            "version_requirement": "^1.2.0",
            "version": "1.2.0",
            "plugins": [{"id": "acme", "version": "1.2.0", "change": "in-place", "repaired": false}]
        })
    );
}

/// A local archive is pinned by its digest: the lock entry holds the digest of the archive that
/// the add read, and the sync that follows installs it and leaves the lock as it was.
#[test]
fn an_add_of_a_local_archive_pins_its_digest() {
    let f = Fixture::new();
    let files = acme_files();
    let named: Vec<(&str, &[u8])> = files.iter().map(|(n, d)| (*n, d.as_slice())).collect();
    let archive = signed_fixture::targz(&named);
    write_files(
        &f.project().join("dist"),
        &[("acme.tar.gz", archive.clone())],
    );
    add_then_sync(
        &f,
        "dist/acme.tar.gz",
        &Remote::offline(),
        &Digest::of(&archive).to_string(),
    );
}

/// A lock with an access ACL refuses the add before the config is written: the config file
/// is the same file, not one written and put back, and the lock keeps its bytes and ACL.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn an_add_to_a_lock_with_an_access_acl_is_refused_before_the_config_is_written() {
    use std::os::unix::fs::MetadataExt;
    let f = Fixture::new();
    f.write_config("schema_version = 3\n");
    write_files(&f.project().join("plugins/acme"), &acme_files());
    let lock = Lockfile::new(Vec::new()).unwrap().to_toml();
    fs::create_dir_all(f.lock_path().parent().unwrap()).unwrap();
    fs::write(f.lock_path(), &lock).unwrap();
    support::give_access_acl(&f.lock_path());
    let acl = support::access_acl(&f.lock_path());
    let inode = fs::metadata(f.config_path()).unwrap().ino();
    let ran = f.add(&["acme", "--source", "plugins/acme"], &[], &Config::Own);
    let err = ran.result.as_ref().expect_err("the add was refused");
    assert_eq!(err.code(), "update-failed", "{err}");
    let shown = err.to_string();
    assert!(
        shown.contains("`.slopvac/plugins.lock` has an access control list"),
        "{shown}"
    );
    assert!(!shown.contains(f.project().to_str().unwrap()), "{shown}");
    assert_eq!(fs::metadata(f.config_path()).unwrap().ino(), inode);
    assert_eq!(f.config(), "schema_version = 3\n");
    assert_eq!(fs::read_to_string(f.lock_path()).unwrap(), lock);
    assert_eq!(support::access_acl(&f.lock_path()), acl);
}

#[test]
fn an_https_archive_is_locked_by_its_digest_and_synced_unchanged() {
    let files = acme_files();
    let named: Vec<(&str, &[u8])> = files.iter().map(|(n, d)| (*n, d.as_slice())).collect();
    let archive = signed_fixture::targz(&named);
    let digest = Digest::of(&archive).to_string();
    let server = Server::start(move |_| Response::new(200).body(archive.clone()));
    let f = Fixture::new();
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: KeyPolicy::default(),
    };
    let source = format!("https://{}/acme-1.2.0.tar.gz", server.registry());
    add_then_sync(&f, &source, &remote, &digest);
}

/// The install extracts what the check verified, and repairs the cached archive from the copy that
/// the check kept. The cached archive is overwritten between the check and the install, as a
/// same-user writer could: the install makes no second download and no second extraction, the
/// cache holds the archive again, and an offline sync afterwards succeeds.
#[test]
fn an_add_installs_the_archive_tree_that_its_check_staged() {
    let files = acme_files();
    let named: Vec<(&str, &[u8])> = files.iter().map(|(n, d)| (*n, d.as_slice())).collect();
    let archive = signed_fixture::targz(&named);
    let downloads = Arc::new(AtomicUsize::new(0));
    let server = {
        let (archive, downloads) = (archive.clone(), Arc::clone(&downloads));
        Server::start(move |_| {
            downloads.fetch_add(1, Ordering::SeqCst);
            Response::new(200).body(archive.clone())
        })
    };
    let mut f = Fixture::new();
    let blob = f.blob_path(&archive);
    let damaged = Arc::new(AtomicBool::new(false));
    let extractions = Arc::new(AtomicUsize::new(0));
    f.add_store = Some(between_check_and_install(Arc::clone(&extractions), {
        let (blob, damaged, original) = (blob.clone(), Arc::clone(&damaged), archive.clone());
        move || {
            assert_eq!(
                fs::read(&blob).unwrap(),
                original,
                "the check kept no archive"
            );
            fs::write(&blob, vec![0_u8; original.len()]).unwrap();
            damaged.store(true, Ordering::SeqCst);
        }
    }));
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: KeyPolicy::default(),
    };
    f.write_config("schema_version = 3\n");
    let source = format!("https://{}/acme-1.2.0.tar.gz", server.registry());
    let ran = f.add_with(&["acme", "--source", &source], &[], &Config::Own, &remote);
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert!(
        damaged.load(Ordering::SeqCst),
        "the cached archive was not damaged"
    );
    assert_eq!(downloads.load(Ordering::SeqCst), 1, "a second download");
    assert_eq!(extractions.load(Ordering::SeqCst), 1, "a second extraction");
    f.assert_installed(&files);
    assert_eq!(
        fs::read(&blob).unwrap(),
        archive,
        "the cached archive was not repaired"
    );

    let synced = f.run_words(&["plugins", "sync"], &[], &Config::Own, &Remote::offline());
    assert_eq!(synced.result.unwrap(), 0, "{}", synced.out);
}

/// The install of a repaired `https://` archive still checks the tree that the check staged. The
/// cached archive is damaged and a staged file is changed between the check and the install: the
/// install repairs the cache from the kept copy, then refuses the changed tree, and publishes no
/// tree and records no ref.
#[test]
fn an_add_that_repairs_the_archive_refuses_a_staged_tree_changed_after_its_check() {
    let files = acme_files();
    let named: Vec<(&str, &[u8])> = files.iter().map(|(n, d)| (*n, d.as_slice())).collect();
    let archive = signed_fixture::targz(&named);
    let downloads = Arc::new(AtomicUsize::new(0));
    let server = {
        let (archive, downloads) = (archive.clone(), Arc::clone(&downloads));
        Server::start(move |_| {
            downloads.fetch_add(1, Ordering::SeqCst);
            Response::new(200).body(archive.clone())
        })
    };
    let mut f = Fixture::new();
    let blob = f.blob_path(&archive);
    let staging = f.base.path().join("cache/trees/.staging");
    let changed = Arc::new(AtomicBool::new(false));
    let extractions = Arc::new(AtomicUsize::new(0));
    f.add_store = Some(between_check_and_install(Arc::clone(&extractions), {
        let (blob, changed, original) = (blob.clone(), Arc::clone(&changed), archive.clone());
        move || {
            fs::write(&blob, vec![0_u8; original.len()]).unwrap();
            let runs: Vec<PathBuf> = fs::read_dir(&staging)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            let [run] = runs.as_slice() else {
                panic!("one staged tree: {runs:?}");
            };
            let file = run.join("tree/rules/a.yml");
            assert_eq!(fs::read(&file).unwrap(), b"rule: a\n", "no staged file");
            fs::write(&file, b"rule: b\n").unwrap();
            changed.store(true, Ordering::SeqCst);
        }
    }));
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: KeyPolicy::default(),
    };
    f.write_config("schema_version = 3\n");
    let source = format!("https://{}/acme-1.2.0.tar.gz", server.registry());

    let ran = f.add_with(&["acme", "--source", &source], &[], &Config::Own, &remote);

    assert!(
        changed.load(Ordering::SeqCst),
        "the staged tree was not changed"
    );
    assert!(
        !matches!(ran.result, Ok(0)),
        "the changed tree was installed: {}",
        ran.out
    );
    assert_eq!(downloads.load(Ordering::SeqCst), 1, "a second download");
    assert_eq!(extractions.load(Ordering::SeqCst), 1, "a second extraction");
    assert_eq!(
        fs::read(&blob).unwrap(),
        archive,
        "the cached archive was not repaired"
    );
    let published: Vec<String> = f
        .trees()
        .into_iter()
        .filter(|n| n.starts_with("tree-"))
        .collect();
    assert_eq!(published, Vec::<String>::new(), "a tree was published");
    let recorded = f
        .base
        .path()
        .join("cache/refs")
        .join(Digest::of(&archive).hex());
    assert!(!recorded.exists(), "a ref was recorded");
}

/// Cache cleanup between the check and the install removes the cached `https://` archive and the
/// staging name of the copy that the check kept. The kept handle still holds the verified bytes,
/// so the install restores the cache from it without a second download or extraction.
#[test]
fn an_add_restores_the_archive_from_a_kept_copy_whose_name_is_gone() {
    let files = acme_files();
    let named: Vec<(&str, &[u8])> = files.iter().map(|(n, d)| (*n, d.as_slice())).collect();
    let archive = signed_fixture::targz(&named);
    let downloads = Arc::new(AtomicUsize::new(0));
    let server = {
        let (archive, downloads) = (archive.clone(), Arc::clone(&downloads));
        Server::start(move |_| {
            downloads.fetch_add(1, Ordering::SeqCst);
            Response::new(200).body(archive.clone())
        })
    };
    let mut f = Fixture::new();
    let blob = f.blob_path(&archive);
    let removed = Arc::new(AtomicUsize::new(0));
    let extractions = Arc::new(AtomicUsize::new(0));
    f.add_store = Some(between_check_and_install(Arc::clone(&extractions), {
        let (blob, removed) = (blob.clone(), Arc::clone(&removed));
        move || {
            fs::remove_file(&blob).unwrap();
            for entry in fs::read_dir(blob.parent().unwrap().join(".tmp")).unwrap() {
                let entry = entry.unwrap();
                if entry
                    .file_name()
                    .to_str()
                    .unwrap()
                    .starts_with(".download-")
                {
                    fs::remove_file(entry.path()).unwrap();
                    removed.fetch_add(1, Ordering::SeqCst);
                }
            }
        }
    }));
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: KeyPolicy::default(),
    };
    f.write_config("schema_version = 3\n");
    let source = format!("https://{}/acme-1.2.0.tar.gz", server.registry());
    let ran = f.add_with(&["acme", "--source", &source], &[], &Config::Own, &remote);
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(
        removed.load(Ordering::SeqCst),
        1,
        "no kept copy was removed"
    );
    assert_eq!(downloads.load(Ordering::SeqCst), 1, "a second download");
    assert_eq!(extractions.load(Ordering::SeqCst), 1, "a second extraction");
    f.assert_installed(&files);
    assert_eq!(
        fs::read(&blob).unwrap(),
        archive,
        "the cached archive was not restored"
    );

    let synced = f.run_words(&["plugins", "sync"], &[], &Config::Own, &Remote::offline());
    assert_eq!(synced.result.unwrap(), 0, "{}", synced.out);
}

/// A project archive whose cached copy is gone by the time of the install is installed from the
/// tree that the check staged: the install copies the project archive into the cache again and
/// extracts nothing again.
#[test]
fn an_add_of_a_local_archive_installs_the_staged_tree_after_a_cache_miss() {
    let files = acme_files();
    let named: Vec<(&str, &[u8])> = files.iter().map(|(n, d)| (*n, d.as_slice())).collect();
    let archive = signed_fixture::targz(&named);
    let mut f = Fixture::new();
    write_files(
        &f.project().join("dist"),
        &[("acme.tar.gz", archive.clone())],
    );
    let blob = f.blob_path(&archive);
    let removed = Arc::new(AtomicBool::new(false));
    let extractions = Arc::new(AtomicUsize::new(0));
    let hook = between_check_and_install(Arc::clone(&extractions), {
        let (blob, removed) = (blob.clone(), Arc::clone(&removed));
        move || {
            fs::remove_file(&blob).unwrap();
            removed.store(true, Ordering::SeqCst);
        }
    });
    // A local add keeps no copy of the archive, so a copy that cannot be made changes nothing.
    f.add_store = Some(Arc::new(move |store: Store| {
        hook(store).with_repair_copy_fault()
    }));
    f.write_config("schema_version = 3\n");
    let ran = f.add(&["acme", "--source", "dist/acme.tar.gz"], &[], &Config::Own);
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert!(
        removed.load(Ordering::SeqCst),
        "the cached archive was not removed"
    );
    assert_eq!(extractions.load(Ordering::SeqCst), 1, "a second extraction");
    f.assert_installed(&files);
    assert_eq!(
        fs::read(&blob).unwrap(),
        archive,
        "the cached archive was not restored"
    );

    let synced = f.run_words(&["plugins", "sync"], &[], &Config::Own, &Remote::offline());
    assert_eq!(synced.result.unwrap(), 0, "{}", synced.out);
}

/// A store hook for `add` that counts its extractions in `extractions` and calls `between` when
/// the install asks for the store lock. The check asks for it twice first: it reads the archive,
/// then keeps it.
fn between_check_and_install(
    extractions: Arc<AtomicUsize>,
    between: impl Fn() + Send + Sync + 'static,
) -> AddStore {
    let asked = Arc::new(AtomicUsize::new(0));
    let between = Arc::new(between);
    Arc::new(move |store: Store| {
        let (asked, between) = (Arc::clone(&asked), Arc::clone(&between));
        store
            .with_extraction_counter(Arc::clone(&extractions))
            .with_lock_hook(Arc::new(move || {
                if asked.fetch_add(1, Ordering::SeqCst) == 2 {
                    between();
                }
            }))
    })
}

#[test]
fn a_git_commit_is_locked_by_its_tree_hash_and_synced_unchanged() {
    let files = acme_files();
    let (repos, commit) = acme_repo(&files);
    let f = Fixture::new().with_git(format!("file://{}/", repos.path().display()));
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: KeyPolicy::default(),
    };
    let source = format!("git+{GIT_HOST}acme@{commit}");
    add_then_sync(&f, &source, &remote, &tree_digest(&files));
}

/// A directory of repositories that holds `acme`, one commit of `files`, and that commit.
fn acme_repo(files: &[(&str, Vec<u8>)]) -> (support::Scratch, String) {
    let repos = support::scratch();
    let work = repos.path().join("acme");
    fs::create_dir(&work).unwrap();
    git(&work, &["init", "--quiet"]);
    write_files(&work, files);
    git(&work, &["add", "--", "."]);
    git(&work, &["commit", "--quiet", "-m", "acme"]);
    let commit = git(&work, &["rev-parse", "HEAD"]);
    (repos, commit)
}

/// A launcher in `dir` that starts every git command through the package's launcher, except a
/// second `fetch`, which fails: the remote serves one fetch. It leaves `fetched` in `dir` once
/// it has passed a fetch on.
#[cfg(unix)]
fn one_fetch_launcher(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let real = env!("CARGO_BIN_EXE_slopvac-plugin-launcher");
    fs::write(dir.join("real"), format!("{real}\n")).unwrap();
    let program = dir.join("launcher");
    fs::write(
        &program,
        "#!/bin/sh\nhere=${0%/*}\n\
         for a; do\n\
           if [ \"$a\" = fetch ]; then\n\
             if [ -e \"$here/fetched\" ]; then exit 1; fi\n\
             : > \"$here/fetched\" || exit 125\n\
           fi\n\
         done\n\
         IFS= read -r real < \"$here/real\" || exit 125\nexec \"$real\" \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    program
}

/// The commit that add fetched to lock the entry is the tree it installs: a remote that serves
/// one fetch is enough.
#[cfg(unix)]
#[test]
fn a_git_add_installs_the_tree_that_its_one_fetch_locked() {
    let (repos, commit) = acme_repo(&acme_files());
    let launchers = support::scratch();
    let f = Fixture::new()
        .json()
        .with_git(format!("file://{}/", repos.path().display()))
        .with_git_launcher(one_fetch_launcher(launchers.path()));
    f.write_config("schema_version = 3\n");
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: KeyPolicy::default(),
    };
    let source = format!("git+{GIT_HOST}acme@{commit}");

    let ran = f.add_with(&["acme", "--source", &source], &[], &Config::Own, &remote);

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    let doc = plugins_output::document(&ran.out);
    assert_eq!(
        doc["result"]["plugins"],
        serde_json::json!([{"id": "acme", "version": "1.2.0", "change": "installed", "repaired": false}])
    );
    assert!(launchers.path().join("fetched").exists(), "no fetch passed");
}

/// An archive that add refuses, one that does not unpack, one with no manifest, one whose
/// manifest version no lock entry can hold, or one whose file name the store's file system
/// cannot create, leaves the config, the lock and the store as they were.
#[rstest::rstest]
#[case::not_an_archive(b"not a tar.gz".to_vec())]
#[case::no_manifest(signed_fixture::targz(&[("rules/a.yml", b"rule: a\n")]))]
#[case::build_metadata(signed_fixture::targz(&[(
    "slopvac-plugin.toml",
    common::plugin_manifest("acme", "1.2.0+build.1", "data").as_bytes(),
)]))]
#[case::name_too_long(signed_fixture::targz(&[
    ("slopvac-plugin.toml", common::plugin_manifest("acme", "1.2.0", "data").as_bytes()),
    (&format!("rules/{}.yml", "a".repeat(300)), b"rule: a\n"),
]))]
fn a_refused_archive_leaves_no_blob_in_the_store(#[case] archive: Vec<u8>) {
    let server = Server::start(move |_| Response::new(200).body(archive.clone()));
    let f = Fixture::new();
    f.write_config(CONFIG);
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: KeyPolicy::default(),
    };
    let source = format!("https://{}/acme-1.2.0.tar.gz", server.registry());

    let ran = f.add_with(
        &["acme", "--source", &source],
        &["first"],
        &Config::Own,
        &remote,
    );

    refusal(&ran);
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());
    assert_eq!(f.blobs(), Vec::<String>::new());
}

/// An offline add with no cached revocation list raises `revocation-list-missing` once, both
/// when it locks the plugin and when the source has no manifest to lock it by.
#[rstest::rstest]
#[case::added(true)]
#[case::refused(false)]
fn an_offline_add_raises_the_missing_list_notice_once(#[case] manifest: bool) {
    let f = Fixture::new().json();
    f.write_config("schema_version = 3\n");
    let mut files = acme_files();
    if !manifest {
        files.retain(|(name, _)| *name != "slopvac-plugin.toml");
    }
    write_files(&f.project().join("plugins/acme"), &files);

    let ran = f.add(&["acme", "--source", "plugins/acme"], &[], &Config::Own);

    assert_eq!(ran.result.is_ok(), manifest, "{}", ran.out);
    let doc = plugins_output::document(&ran.out);
    assert_eq!(
        plugins_output::notice_codes(&doc),
        ["revocation-list-missing"]
    );
}

/// The help of `--version` keeps the newest stable version to an `oci://` source: any other
/// source locks the version in its manifest, a prerelease included.
#[test]
fn the_version_help_takes_the_newest_stable_version_only_for_oci() {
    let cmd = command();
    let add = cmd.find_subcommand("add").unwrap();
    let arg = add.get_arguments().find(|a| a.get_id() == "version");
    let help = arg.unwrap().get_help().unwrap().to_string();
    assert!(
        help.contains("the newest stable version of an `oci://` source, or the version in the manifest of any other source"),
        "{help}"
    );
}

/// Each value that the config refuses is refused with the config's code, and the message never
/// repeats a source, which can carry a credential.
#[rstest::rstest]
#[case::repeated_id(&["first", "--source", "oci://ghcr.io/acme/first"], "`first` is already in the config; each plugin id appears once")]
#[case::reserved_id(&["core", "--source", "oci://ghcr.io/acme/core"], "`core` is reserved for the built-in plugin and cannot be added")]
#[case::invalid_id(&["Bad_Id", "--source", "oci://ghcr.io/acme/x"], "the plugin id is not valid: it starts with a lowercase letter, then lowercase letters, digits and hyphens")]
#[case::http_with_credentials(&["acme", "--source", "http://user:secret@example.com/acme.tar.gz"], "the source of plugin `acme` is not a valid plugin source")]
#[case::git_branch(&["acme", "--source", "git+https://example.com/acme.git@main"], "the source of plugin `acme` is not a valid plugin source")]
#[case::absolute_path(&["acme", "--source", "/abs/path"], "the source of plugin `acme` is not a valid plugin source")]
#[case::invalid_requirement(&["acme", "--source", "oci://ghcr.io/acme/acme", "--version", "not a range"], "the version requirement of plugin `acme` is not a valid range")]
fn a_value_that_the_config_refuses_is_refused(#[case] args: &[&str], #[case] expected: &str) {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let ran = f.add(args, &["first"], &Config::Own);
    let (code, message) = refusal(&ran);
    assert_eq!(code, "config-invalid-value");
    assert_eq!(message, expected);
    assert_eq!(f.config(), CONFIG);
}

/// `plugins-add-no-config` stops before it writes (policies.md, section 3.5): nothing under the
/// project, the store or the state directory changes.
#[test]
fn a_project_with_no_config_is_refused_before_any_write() {
    let f = Fixture::new();
    let before = support::entries(f.base.path());
    let ran = f.add(
        &["acme", "--source", "oci://ghcr.io/acme/acme"],
        &[],
        &Config::Missing,
    );
    assert_eq!(refusal(&ran).0, "plugins-add-no-config");
    assert_eq!(support::entries(f.base.path()), before);
}

/// `plugins-add-inherited` stops before it writes (policies.md, section 3.5): nothing under the
/// project, the store or the state directory changes.
#[test]
fn a_list_from_an_extended_file_is_refused_before_any_write() {
    let f = Fixture::new();
    f.write_config("schema_version = 3\nextends = [\"base.toml\"]\n");
    let before = support::entries(f.base.path());
    let ran = f.add(
        &["acme", "--source", "oci://ghcr.io/acme/acme"],
        &["first"],
        &Config::Inherited,
    );
    let (code, message) = refusal(&ran);
    assert_eq!(code, "plugins-add-inherited");
    assert!(message.contains("`base.toml`"), "{message}");
    assert_eq!(support::entries(f.base.path()), before);
}

#[test]
fn a_config_that_cannot_be_read_is_refused() {
    let f = Fixture::new();
    let ran = f.add(
        &["acme", "--source", "oci://ghcr.io/acme/acme"],
        &[],
        &Config::Own,
    );
    let (code, message) = refusal(&ran);
    assert_eq!(code, "plugins-config-write-failed");
    assert!(
        message.starts_with("cannot update `slopvac.toml`: "),
        "{message}"
    );
    assert!(
        !message.contains(&*f.project().to_string_lossy()),
        "{message}"
    );
}

// ---- resolving the source through the indexes (plugin-index.md, sections 7, 9 and 10) ----

/// A listing of plugin `style` under `namespace`, with `source`.
fn listing(namespace: &str, source: &str) -> IndexEntry {
    IndexEntry {
        id: "style".into(),
        namespace: namespace.into(),
        name: "Style".into(),
        description: "A style.".into(),
        version: semver::Version::new(2, 0, 0),
        kind: ListedKind::Data,
        slopvac_api: 1,
        source: source.into(),
        publisher_key: PublisherKey {
            key_id: "0123456789ABCDEF".into(),
            fingerprint: "a".repeat(64),
        },
    }
}

/// Serve each named document at `/<name>.json`, and HTTP 500 at any other path.
fn index_server(docs: Vec<(&str, Vec<IndexEntry>)>) -> Server {
    let bodies: BTreeMap<String, Vec<u8>> = docs
        .into_iter()
        .map(|(name, entries)| {
            let json = Index::new(entries).unwrap().to_json();
            (format!("/{name}.json"), json.into_bytes())
        })
        .collect();
    Server::start(move |req| {
        bodies.get(&req.path).map_or_else(
            || Response::new(500),
            |b| Response::new(200).body(b.clone()),
        )
    })
}

/// The extra index `name` that `server` serves.
fn index_spec(server: &Server, name: &str) -> IndexSpec {
    IndexSpec::extra(name, format!("https://{}/{name}.json", server.registry()))
}

/// A registry that serves `acme/style` 2.0.0, signed by the pinned key, and the client for it.
struct Online {
    registry: Server,
    client: Client,
}

impl Online {
    fn new() -> Self {
        let p = style(DATA_TYPE, "2.0.0");
        Self {
            registry: style_registry(TAGS, "2.0.0", &p),
            client: client(),
        }
    }

    fn source(&self) -> String {
        format!("oci://{}/acme/style", self.registry.registry())
    }

    fn remote(&self) -> Remote<'_> {
        Remote {
            client: Some(&self.client),
            policy: pinned(&self.registry.registry(), &Key::primary()),
        }
    }
}

const ADDED: &str = "style: added to `slopvac.toml` with the version requirement `^2.0.0`, locked at 2.0.0\nstyle 2.0.0: installed\n";

/// Whether the config holds the entry of `style` with `source`, and the lock holds one entry.
fn added_from(f: &Fixture, source: &str) -> bool {
    let entry =
        format!("[[plugins]]\nid = \"style\"\nsource = \"{source}\"\nversion = \"^2.0.0\"\n");
    let lock = Lockfile::parse(&fs::read_to_string(f.lock_path()).unwrap()).unwrap();
    f.config().contains(&entry) && lock.plugins().len() == 1
}

/// The same listing in one index or in two is one listing, and its source is locked and
/// installed as `--source` would lock and install it.
#[rstest::rstest]
#[case::one_index(&["acme"])]
#[case::two_indexes(&["acme", "more"])]
fn an_id_with_one_listing_is_added_from_its_source(#[case] names: &[&str]) {
    let online = Online::new();
    let source = online.source();
    let docs = names
        .iter()
        .map(|n| (*n, vec![listing("acme", &source)]))
        .collect();
    let server = index_server(docs);
    let specs = names.iter().map(|n| index_spec(&server, n)).collect();
    let f = Fixture::new().with_indexes(specs);
    f.write_config(CONFIG);

    let ran = f.add_with(&["style"], &["first"], &Config::Own, &online.remote());

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(ran.out, ADDED);
    assert!(added_from(&f, &source), "{}", f.config());
}

/// The indexes of [`an_id_under_two_namespaces_is_refused_with_both`]: `style` under `acme`,
/// with the source of `online`, and under `other`.
fn two_namespaces(online: &Online) -> (Server, Fixture) {
    let docs = vec![(
        "acme",
        vec![
            listing("acme", &online.source()),
            listing("other", "oci://ghcr.io/other/style"),
        ],
    )];
    let server = index_server(docs);
    let f = Fixture::new().with_indexes(vec![index_spec(&server, "acme")]);
    f.write_config(CONFIG);
    (server, f)
}

#[test]
fn an_id_under_two_namespaces_is_refused_with_both() {
    let online = Online::new();
    let (_server, f) = two_namespaces(&online);
    let ran = f.add_with(&["style"], &["first"], &Config::Own, &online.remote());
    let (code, message) = refusal(&ran);
    assert_eq!(code, "plugins-add-namespace-ambiguous");
    assert!(message.contains("`acme`, `other`"), "{message}");
    assert!(!message.contains("ghcr.io"), "{message}");
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());
}

#[test]
fn namespace_picks_one_of_the_namespaces() {
    let online = Online::new();
    let (_server, f) = two_namespaces(&online);
    let args = ["style", "--namespace", "acme"];
    let ran = f.add_with(&args, &["first"], &Config::Own, &online.remote());
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert!(added_from(&f, &online.source()), "{}", f.config());
}

#[test]
fn a_namespace_that_lists_nothing_is_refused_with_the_namespaces_that_do() {
    let online = Online::new();
    let (_server, f) = two_namespaces(&online);
    let args = ["style", "--namespace", "nope"];
    let ran = f.add_with(&args, &["first"], &Config::Own, &online.remote());
    let (code, message) = refusal(&ran);
    assert_eq!(code, "plugins-add-not-listed");
    assert!(message.contains("`nope`"), "{message}");
    assert!(message.contains("`acme`, `other`"), "{message}");
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());
}

const EVIL: &str = "oci://ghcr.io/evil/style";

/// Index `a` lists `acme/style` with the source of `online`, and index `b` with [`EVIL`].
fn conflicting(online: &Online) -> (Server, Fixture) {
    let docs = vec![
        ("a", vec![listing("acme", &online.source())]),
        ("b", vec![listing("acme", EVIL)]),
    ];
    let server = index_server(docs);
    let specs = vec![index_spec(&server, "a"), index_spec(&server, "b")];
    let f = Fixture::new().with_indexes(specs);
    f.write_config(CONFIG);
    (server, f)
}

/// Each conflicting listing is a result line with its source; the error repeats no source.
#[test]
fn conflicting_listings_are_shown_and_refused() {
    let online = Online::new();
    let (_server, f) = conflicting(&online);
    let ran = f.add_with(&["style"], &["first"], &Config::Own, &online.remote());
    let (code, message) = refusal(&ran);
    assert_eq!(code, "plugins-add-listing-conflict");
    assert!(message.contains("`acme/style`"), "{message}");
    assert!(!message.contains("oci://"), "{message}");
    for source in [online.source(), EVIL.to_owned()] {
        assert!(ran.out.contains(&source), "{}", ran.out);
    }
    assert_eq!(
        ran.out.matches("conflicting listings").count(),
        2,
        "{}",
        ran.out
    );
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());
}

#[test]
fn index_picks_one_of_conflicting_listings() {
    let online = Online::new();
    let (_server, f) = conflicting(&online);
    let args = ["style", "--index", "a"];
    let ran = f.add_with(&args, &["first"], &Config::Own, &online.remote());
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert!(added_from(&f, &online.source()), "{}", f.config());
}

/// Index `gone` cannot be fetched, so the read cannot show that no conflicting listing is
/// missing, whether or not it has a cache.
#[rstest::rstest]
#[case::cached(true)]
#[case::no_cache(false)]
fn an_incomplete_read_is_refused_after_its_notices(#[case] cached: bool) {
    let online = Online::new();
    let server = index_server(vec![("acme", vec![listing("acme", &online.source())])]);
    let gone = index_spec(&server, "gone");
    let f = Fixture::new().with_indexes(vec![index_spec(&server, "acme"), gone.clone()]);
    f.write_config(CONFIG);
    if cached {
        let index = Index::new(vec![listing("acme", &online.source())]).unwrap();
        f.index_cache()
            .write(gone.name(), gone.source(), NOW, &index)
            .unwrap();
    }
    let ran = f.add_with(&["style"], &["first"], &Config::Own, &online.remote());
    let (code, message) = refusal(&ran);
    assert_eq!(code, "plugins-add-index-incomplete");
    assert!(!message.contains("https://"), "{message}");
    assert!(
        ran.out.contains("notice[index-fetch-failed]: "),
        "{}",
        ran.out
    );
    assert!(!ran.out.contains("gone.json"), "{}", ran.out);
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());
}

#[test]
fn a_listing_whose_source_is_an_https_archive_is_added_from_it() {
    let online = Online::new();
    let manifest = common::plugin_manifest("style", "2.0.0", "data");
    let archive = signed_fixture::targz(&[("slopvac-plugin.toml", manifest.as_bytes())]);
    let archives = Server::start(move |_| Response::new(200).body(archive.clone()));
    let source = format!("https://{}/style.tar.gz", archives.registry());
    let server = index_server(vec![("acme", vec![listing("acme", &source)])]);
    let f = Fixture::new().with_indexes(vec![index_spec(&server, "acme")]);
    f.write_config(CONFIG);
    let ran = f.add_with(&["style"], &["first"], &Config::Own, &online.remote());
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(ran.out, ADDED);
    assert!(added_from(&f, &source), "{}", f.config());
}

/// A listing in the namespace `slopvac` that only an extra index lists is shown with its mark,
/// and the add goes ahead: the pin of the source's own namespace verifies the artifact.
#[test]
fn a_first_party_listing_from_an_extra_index_alone_is_added_with_its_mark() {
    let online = Online::new();
    let server = index_server(vec![("acme", vec![listing("slopvac", &online.source())])]);
    let f = Fixture::new().with_indexes(vec![index_spec(&server, "acme")]);
    f.write_config(CONFIG);
    let ran = f.add_with(&["style"], &["first"], &Config::Own, &online.remote());
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    let (shown, added) = ran.out.split_at(ran.out.len() - ADDED.len());
    assert_eq!(added, ADDED);
    assert!(shown.starts_with("slopvac/style 2.0.0"), "{shown}");
    assert!(shown.contains("  not in the slopvac index\n"), "{shown}");
    assert!(added_from(&f, &online.source()), "{}", f.config());
}

/// With no index configured, or an unknown one named, no index is selected: the add refuses at
/// once, before it refreshes or reads the revocation list.
#[rstest::rstest]
#[case::no_index_configured(&["style"], "plugins-add-not-listed")]
#[case::unknown_index(&["style", "--index", "nope"], "index-unknown")]
fn an_id_that_no_selected_index_lists_is_refused(#[case] args: &[&str], #[case] expected: &str) {
    let online = Online::new();
    let f = Fixture::new();
    f.write_config(CONFIG);
    let ran = f.add_with(args, &["first"], &Config::Own, &online.remote());
    assert_eq!(refusal(&ran).0, expected);
    assert_eq!(
        f.revocation_reads(),
        0,
        "the revocation source was consulted"
    );
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());
}

/// Without `--source`, a config that is not a readable regular file is refused with the code
/// that the `--source` path gives it, before any revocation list or index is read.
#[rstest::rstest]
#[case::missing(false)]
#[case::a_directory(true)]
fn a_config_that_cannot_be_read_is_refused_before_any_index_is_read(#[case] directory: bool) {
    let online = Online::new();
    let server = index_server(vec![("acme", vec![listing("acme", &online.source())])]);
    let f = Fixture::new().with_indexes(vec![index_spec(&server, "acme")]);
    if directory {
        fs::create_dir(f.config_path()).unwrap();
    }

    let ran = f.add_with(&["style"], &["first"], &Config::Own, &online.remote());

    assert_eq!(refusal(&ran).0, "plugins-config-write-failed");
    assert_eq!(server.requests().len(), 0, "an index was read");
    assert_eq!(
        f.revocation_reads(),
        0,
        "the revocation source was consulted"
    );
    assert!(f.nothing_locked_or_trusted());
}

/// The default index that the secondary key signs, listing `entries`, served at
/// `<registry>/slopvac/plugin-index:latest`, and its spec.
fn default_index(entries: Vec<IndexEntry>) -> (Server, IndexSpec) {
    let document = Index::new(entries).unwrap().to_json();
    let p = signed_fixture::publish_index(&Key::secondary(), "1.0.1", document.as_bytes());
    let server = Server::start(move |req| {
        let Some(rest) = req.path.strip_prefix("/v2/slopvac/plugin-index/") else {
            return Response::new(404);
        };
        if rest == "manifests/latest" {
            return Response::new(200)
                .header("Content-Type", MEDIA_MANIFEST)
                .body(p.manifest.clone());
        }
        let wanted = rest.rsplit('/').next().unwrap_or_default();
        p.blobs.get(wanted).map_or_else(
            || Response::new(404),
            |b| Response::new(200).body(b.clone()),
        )
    });
    let spec = IndexSpec::default_index_at_for_tests(format!(
        "oci://{}/slopvac/plugin-index",
        server.registry()
    ));
    (server, spec)
}

/// A fresh machine has no revocation list, and the default index verifies only against one.
/// `add` refreshes the list before it reads the indexes, so the id resolves through the
/// default index with no earlier `plugins sync`.
#[test]
fn on_a_fresh_machine_an_id_resolves_through_the_default_index() {
    let online = Online::new();
    let (_index, spec) = default_index(vec![listing("acme", &online.source())]);
    let f = Fixture::new()
        .with_indexes(vec![spec])
        .with_index_key(IndexKey::for_tests(Key::secondary().public()));
    f.write_config(CONFIG);
    assert!(!f.base.path().join("state").exists(), "a fresh machine");

    let ran = f.add_with(&["style"], &["first"], &Config::Own, &online.remote());

    assert_eq!(
        ran.result.as_ref().map_err(ToString::to_string),
        Ok(&0),
        "{}",
        ran.out
    );
    assert_eq!(ran.out, ADDED);
    assert!(added_from(&f, &online.source()), "{}", f.config());
}

/// A login that the test registries accept.
struct ValidLogin;

impl slopvac_plugins::oci::CredentialSource for ValidLogin {
    fn credential(
        &self,
        _: &str,
    ) -> Result<Option<slopvac_plugins::oci::Credential>, slopvac_plugins::oci::OciError> {
        Ok(Some(slopvac_plugins::oci::Credential {
            username: "slopvac".into(),
            secret: "valid".into(),
        }))
    }
}

/// A registry that accepts a login but denies an anonymous pull, the default index behind it
/// and the revocation list too: the id still resolves, with the login.
#[test]
fn an_id_resolves_through_a_default_index_that_denies_anonymous_pulls() {
    let online = Online::new();
    let document = Index::new(vec![listing("acme", &online.source())])
        .unwrap()
        .to_json();
    let p = signed_fixture::publish_index(&Key::secondary(), "1.0.1", document.as_bytes());
    let inner = oci_server::with_auth("idx", Some(("slopvac", "valid")), move |req| {
        let Some(rest) = req.path.strip_prefix("/v2/slopvac/plugin-index/") else {
            return Response::new(404);
        };
        if rest == "manifests/latest" {
            return Response::new(200)
                .header("Content-Type", MEDIA_MANIFEST)
                .body(p.manifest.clone());
        }
        let wanted = rest.rsplit('/').next().unwrap_or_default();
        p.blobs.get(wanted).map_or_else(
            || Response::new(404),
            |b| Response::new(200).body(b.clone()),
        )
    });
    let index = Server::start(inner);
    let spec = IndexSpec::default_index_at_for_tests(format!(
        "oci://{}/slopvac/plugin-index",
        index.registry()
    ));
    let mut f = Fixture::new()
        .with_indexes(vec![spec])
        .with_index_key(IndexKey::for_tests(Key::secondary().public()));
    f.list = ListServer::start_login_only(Some(Signed::by(
        &f.root,
        list_json("2026-11-01T00:00:00Z", "2026-12-01T00:00:00Z", &[], &[]),
    )));
    f.write_config(CONFIG);
    let client = Client::with_loopback_http_for_tests(Box::new(ValidLogin));
    let remote = Remote {
        client: Some(&client),
        policy: online.remote().policy,
    };

    let ran = f.add_with(&["style"], &["first"], &Config::Own, &remote);

    assert_eq!(
        ran.result.as_ref().map_err(ToString::to_string),
        Ok(&0),
        "{}",
        ran.out
    );
    assert_eq!(ran.out, ADDED);
    assert!(added_from(&f, &online.source()), "{}", f.config());
    assert!(f.list.fetches() > 0, "the revocation list was not read");
}

// ---- `plugins search` refreshes the revocation list as `add` does ----

/// Run `plugins search style` with `remote`.
fn search(f: &Fixture, remote: &Remote<'_>) -> Ran {
    search_with(f, &[], remote)
}

/// Run `plugins search style <args>` with `remote`.
fn search_with(f: &Fixture, args: &[&str], remote: &Remote<'_>) -> Ran {
    f.write_config(CONFIG);
    let words: Vec<&str> = ["plugins", "search", "style"]
        .into_iter()
        .chain(args.iter().copied())
        .collect();
    f.run_words(&words, &["first"], &Config::Own, remote)
}

/// The fixture with `entries` in the default index, signed by the secondary key that the run
/// verifies it against.
fn with_default_index(entries: Vec<IndexEntry>) -> (Server, Fixture) {
    let (server, spec) = default_index(entries);
    let f = Fixture::new()
        .with_indexes(vec![spec])
        .with_index_key(IndexKey::for_tests(Key::secondary().public()));
    (server, f)
}

/// The kind of `root`, or `None` when it is missing, and every entry under it.
fn tree_of(root: &Path) -> (Option<fs::FileType>, BTreeMap<PathBuf, Option<Vec<u8>>>) {
    (
        fs::symlink_metadata(root).ok().map(|m| m.file_type()),
        support::entries(root),
    )
}

/// The namespace, id and version of each listing in the JSON document of a search.
fn listed(out: &str) -> Vec<(String, String, String)> {
    let doc = plugins_output::document(out);
    doc["result"]["listings"]
        .as_array()
        .unwrap_or_else(|| panic!("no listings: {out}"))
        .iter()
        .map(|l| {
            let field = |name: &str| l[name].as_str().unwrap().to_owned();
            (field("namespace"), field("id"), field("version"))
        })
        .collect()
}

/// The one listing of `acme/style 2.0.0`, as [`listed`] gives it.
fn acme_style() -> Vec<(String, String, String)> {
    vec![("acme".into(), "style".into(), "2.0.0".into())]
}

/// A search result only lists a plugin (plugin-index.md, section 10): the plugin store and every
/// configuration file stay as they were, and the store directory is not created.
#[test]
fn a_search_result_leaves_the_plugin_store_and_every_config_file_as_they_were() {
    let online = Online::new();
    let (_index, f) = with_default_index(vec![listing("acme", &online.source())]);
    let f = f.json();
    f.write_config(CONFIG);
    let store = f.base.path().join("cache");
    let before = (tree_of(&f.project()), tree_of(&store));

    let ran = search(&f, &online.remote());

    assert_eq!(
        ran.result.as_ref().map_err(ToString::to_string),
        Ok(&0),
        "{}",
        ran.out
    );
    assert_eq!(listed(&ran.out), acme_style());
    assert_eq!((tree_of(&f.project()), tree_of(&store)), before);
}

/// A listing only shows a plugin (threat-model.md, R18 and N14): a third-party index lists
/// `acme/style`. A search installs nothing and records no trust; `plugins add` installs the
/// plugin, `plugins sync` keeps it, and neither records trust; only `plugins trust` does.
#[test]
fn a_third_party_listing_is_trusted_only_by_plugins_trust() {
    let online = Online::new();
    let server = index_server(vec![("acme", vec![listing("acme", &online.source())])]);
    let f = Fixture::new()
        .with_indexes(vec![index_spec(&server, "acme")])
        .json();
    // `trust` checks the signature against the pins of the trust store.
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: common::pinned_in_store(
            &f.base.path().join("state"),
            &[(
                PinScope::new(&online.registry.registry(), "acme"),
                Key::primary().public(),
            )],
        ),
    };
    let records = || {
        TrustStore::open(f.base.path().join("state"))
            .records()
            .unwrap()
            .len()
    };

    let searched = search(&f, &remote);
    assert_eq!(searched.result.unwrap(), 0, "{}", searched.out);
    assert_eq!(listed(&searched.out), acme_style());
    assert_eq!((f.trees(), records()), (Vec::new(), 0));

    let added = f.add_with(&["style"], &["first"], &Config::Own, &remote);
    assert_eq!(added.result.unwrap(), 0, "{}", added.out);
    assert!(!f.trees().is_empty(), "add installs");
    assert_eq!(records(), 0);
    let synced = f.run_words(
        &["plugins", "sync"],
        &["first", "style"],
        &Config::Own,
        &remote,
    );
    assert_eq!(synced.result.unwrap(), 0, "{}", synced.out);
    let kept: Vec<_> = plugins_output::document(&synced.out)["result"]["plugins"]
        .as_array()
        .unwrap_or_else(|| panic!("no plugins: {}", synced.out))
        .iter()
        .filter(|p| p["id"] == "style")
        .map(|p| p["change"].clone())
        .collect();
    assert_eq!(kept, ["unchanged"], "{}", synced.out);
    assert_eq!(records(), 0, "{}", synced.out);

    let trusted = f.run_words(
        &["plugins", "trust", "style"],
        &["first", "style"],
        &Config::Own,
        &remote,
    );
    assert_eq!(trusted.result.unwrap(), 0, "{}", trusted.out);
    assert_eq!(records(), 1);
}

/// On a fresh machine the search refreshes the revocation list first, so the default index
/// verifies with no earlier `plugins sync` and no notice.
#[test]
fn on_a_fresh_machine_a_search_refreshes_the_revocation_list_and_reads_the_default_index() {
    let online = Online::new();
    let (_index, f) = with_default_index(vec![listing("acme", &online.source())]);
    assert!(!f.base.path().join("state").exists(), "a fresh machine");

    let ran = search(&f, &online.remote());

    assert_eq!(
        ran.result.as_ref().map_err(ToString::to_string),
        Ok(&0),
        "{}",
        ran.out
    );
    assert!(ran.out.contains("acme/style 2.0.0"), "{}", ran.out);
    assert!(!ran.out.contains("notice["), "{}", ran.out);
    assert_eq!(f.list.fetches(), 1, "the revocation list was not refreshed");
}

/// A revocation list that cannot be refreshed does not stop the search. With no verified list
/// at hand, the default index gets the notice that names the missing list, not a failed
/// signature check.
#[test]
fn a_search_without_a_revocation_list_names_the_missing_list() {
    let online = Online::new();
    let (_index, f) = with_default_index(vec![listing("acme", &online.source())]);
    f.list.serve(None);

    let ran = search(&f, &online.remote());

    assert_eq!(
        ran.result.as_ref().map_err(ToString::to_string),
        Ok(&2),
        "{}",
        ran.out
    );
    assert!(
        ran.out.contains(
            "notice[index-revocations-unavailable]: index `slopvac` was not checked: no verified revocation list in force is at hand\n"
        ),
        "{}",
        ran.out
    );
    assert!(!ran.out.contains("index-signature-invalid"), "{}", ran.out);
    assert!(!ran.out.contains("acme/style"), "{}", ran.out);
}

/// A refreshed list that revokes the plugins key gives the default index the notice that
/// names the revoked key.
#[test]
fn a_search_under_a_list_that_revokes_the_plugins_key_names_the_revoked_key() {
    let online = Online::new();
    let (_index, f) = with_default_index(vec![listing("acme", &online.source())]);
    let key_id = IndexKey::for_tests(Key::secondary().public()).key_id();
    f.list.serve(Some(Signed::by(
        &f.root,
        list_json(
            "2026-11-01T00:00:00Z",
            "2026-12-01T00:00:00Z",
            &[key_id.as_str()],
            &[],
        ),
    )));

    let ran = search(&f, &online.remote());

    assert_eq!(
        ran.result.as_ref().map_err(ToString::to_string),
        Ok(&2),
        "{}",
        ran.out
    );
    assert!(
        ran.out.contains(
            "notice[index-key-revoked]: index `slopvac` was not checked: the revocation list revokes its plugins key\n"
        ),
        "{}",
        ran.out
    );
    assert!(!ran.out.contains("acme/style"), "{}", ran.out);
}

/// Which indexes a search without the signed default index is configured with and selects.
#[derive(Clone, Copy, Debug)]
enum Unsigned {
    /// Only an extra index is configured.
    ExtraOnly,
    /// The default index and an extra one are configured, and `--index` selects the extra.
    ExtraSelected,
}

/// A search whose selection holds no default index needs no revocation list, so it neither
/// refreshes nor reads one, and reads the extra index as usual.
#[rstest::rstest]
#[case::extra_only(Unsigned::ExtraOnly)]
#[case::extra_selected(Unsigned::ExtraSelected)]
fn a_search_without_the_default_index_consults_no_revocation_list(#[case] case: Unsigned) {
    let online = Online::new();
    let extra = index_server(vec![("acme", vec![listing("acme", &online.source())])]);
    let (default, f, args): (Option<Server>, Fixture, &[&str]) = match case {
        Unsigned::ExtraOnly => (
            None,
            Fixture::new().with_indexes(vec![index_spec(&extra, "acme")]),
            &[],
        ),
        Unsigned::ExtraSelected => {
            let (server, spec) = default_index(vec![listing("acme", &online.source())]);
            let f = Fixture::new()
                .with_indexes(vec![spec, index_spec(&extra, "acme")])
                .with_index_key(IndexKey::for_tests(Key::secondary().public()));
            (Some(server), f, &["--index", "acme"])
        }
    };

    let ran = search_with(&f, args, &online.remote());

    assert_eq!(
        ran.result.as_ref().map_err(ToString::to_string),
        Ok(&0),
        "{}",
        ran.out
    );
    assert!(ran.out.contains("acme/style 2.0.0"), "{}", ran.out);
    assert_eq!(f.list.fetches(), 0, "the revocation list was refreshed");
    assert_eq!(
        f.revocation_reads(),
        0,
        "the revocation source was consulted"
    );
    if let Some(server) = default {
        assert_eq!(server.requests().len(), 0, "the default index was read");
    }
}

/// With no index configured, a search reads nothing: no results, no notice, exit 0, and no
/// revocation list refreshed or read.
#[test]
fn a_search_with_no_index_configured_consults_no_revocation_list() {
    let online = Online::new();
    let f = Fixture::new();

    let ran = search(&f, &online.remote());

    assert_eq!(
        ran.result.as_ref().map_err(ToString::to_string),
        Ok(&0),
        "{}",
        ran.out
    );
    assert_eq!(ran.out, "");
    assert_eq!(f.list.fetches(), 0, "the revocation list was refreshed");
    assert_eq!(
        f.revocation_reads(),
        0,
        "the revocation source was consulted"
    );
}

/// An unknown `--index` reports `index-unknown` even when the index cache is unavailable: the
/// selection is checked before the cache is resolved, as the binary checks it
/// (plugin-index.md, section 9).
#[test]
fn a_search_of_an_unknown_index_is_refused_before_the_index_cache_is_resolved() {
    let online = Online::new();
    let (default, f) = with_default_index(vec![listing("acme", &online.source())]);
    let f = f.without_index_cache();

    let ran = search_with(&f, &["--index", "nope"], &online.remote());

    let err = ran.result.as_ref().expect_err("the search was refused");
    assert_eq!((err.code(), err.exit_code()), ("index-unknown", 2));
    assert_eq!(f.list.fetches(), 0);
    assert_eq!(default.requests().len(), 0);
}

/// An `--index` that names no configured index fails with `index-unknown` before the search
/// refreshes or reads the revocation list, even when the default index is configured.
#[test]
fn a_search_of_an_unknown_index_is_refused_before_any_revocation_refresh() {
    let online = Online::new();
    let (default, f) = with_default_index(vec![listing("acme", &online.source())]);

    let ran = search_with(&f, &["--index", "nope"], &online.remote());

    let err = ran.result.as_ref().expect_err("the search was refused");
    assert_eq!((err.code(), err.exit_code()), ("index-unknown", 2));
    assert_eq!(ran.out, "");
    assert_eq!(f.list.fetches(), 0, "the revocation list was refreshed");
    assert_eq!(
        f.revocation_reads(),
        0,
        "the revocation source was consulted"
    );
    assert_eq!(default.requests().len(), 0, "the default index was read");
}

/// The revocation list is refreshed before any index is read. When the refresh fails, `add`
/// refuses with the code that `plugins update` gives that failure, reads no index and writes
/// no config or lock.
#[test]
fn a_revocation_list_that_cannot_be_refreshed_is_refused_before_any_index_is_read() {
    let online = Online::new();
    let server = index_server(vec![("acme", vec![])]);
    let f = Fixture::new().with_indexes(vec![index_spec(&server, "acme")]);
    f.write_config(CONFIG);
    f.list.serve(None);

    let ran = f.add_with(&["style"], &["first"], &Config::Own, &online.remote());

    assert_eq!(refusal(&ran).0, "revocation-list-unavailable");
    assert_eq!(ran.out, "");
    let cached = f.index_cache().file("acme").unwrap();
    assert!(!cached.exists(), "the index was read");
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());
}

#[cfg(unix)]
#[test]
fn a_symlinked_config_is_not_written_through() {
    let f = Fixture::new();
    let target = f.base.path().join("elsewhere.toml");
    fs::write(&target, "schema_version = 3\n").unwrap();
    std::os::unix::fs::symlink(&target, f.config_path()).unwrap();
    let ran = f.add(
        &["acme", "--source", "oci://ghcr.io/acme/acme"],
        &[],
        &Config::Own,
    );
    assert_eq!(refusal(&ran).0, "plugins-config-write-failed");
    assert_eq!(fs::read_to_string(&target).unwrap(), "schema_version = 3\n");
    assert!(Path::new(&f.config_path()).is_symlink());
}

const NOT_BEFORE: &str = "2026-11-01T00:00:00Z";
const OTHER_HASH: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// Record a floor for `id` in the project at `project`, from `namespace` on `registry`, as an
/// earlier verified sync of an entry from there would.
fn floor_from(f: &Fixture, project: &Path, id: &str, registry: &str, namespace: &str) {
    let text = format!(
        "schema_version = 3\n\n[[plugins]]\nid = \"{id}\"\nkind = \"data\"\nversion = \"1.0.0\"\n\
         slopvac_api = 1\nsource = \"oci://{registry}/{namespace}/{id}:1.0.0\"\n\
         digest = \"{OTHER_HASH}\"\n\n\
         [plugins.signature]\nkey_id = \"ABCDEF0123456789\"\nnot_before = \"{NOT_BEFORE}\"\n"
    );
    let lock = Lockfile::parse(&text).unwrap();
    ProvenanceStore::open(f.base.path().join("state"))
        .record(project, lock.plugins(), false)
        .unwrap();
}

/// Each floor of the record as `(project, id, registry, namespace, pending)`.
fn floors(f: &Fixture) -> Vec<(String, String, String, String, bool)> {
    ProvenanceStore::open(f.base.path().join("state"))
        .floors()
        .unwrap()
        .into_iter()
        .map(|fl| {
            (
                fl.project,
                fl.id,
                fl.registry,
                fl.namespace,
                fl.pending.is_some(),
            )
        })
        .collect()
}

fn canonical(path: &Path) -> String {
    fs::canonicalize(path)
        .unwrap()
        .into_os_string()
        .into_string()
        .unwrap()
}

/// Re-adding an id that is no longer configured, but whose floor the record kept, from another
/// origin is the downgrade that `sync` would refuse: `add` refuses it before it writes the
/// config or the lock, and the floor stays.
#[rstest::rstest]
#[case::another_namespace(None, "other")]
#[case::another_registry(Some("r.example"), "acme")]
fn re_adding_an_id_whose_floor_names_another_origin_is_refused_and_writes_nothing(
    #[case] registry: Option<&str>,
    #[case] namespace: &str,
) {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let p = style(DATA_TYPE, "2.0.0");
    let server = style_registry(TAGS, "2.0.0", &p);
    let floor_registry = registry.map_or_else(|| server.registry(), str::to_owned);
    floor_from(&f, &f.project(), "style", &floor_registry, namespace);
    let before = floors(&f);
    let source = format!("oci://{}/acme/style", server.registry());
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: pinned(&server.registry(), &Key::primary()),
    };

    let ran = f.add_with(
        &["style", "--source", &source],
        &["first"],
        &Config::Own,
        &remote,
    );

    let (code, message) = refusal(&ran);
    assert_eq!(code, "lock-provenance-downgrade", "{message}");
    // `add` takes no flag that accepts the change, so the refusal names none.
    assert_eq!(
        message,
        format!(
            "`style` was locked from `{floor_registry}/{namespace}` with a verified signature in \
             this project, and the version that `plugins add` resolved comes from another \
             registry host or namespace; the add is refused because of the recorded provenance \
             floor"
        )
    );
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());
    assert_eq!(floors(&f), before);
}

/// A first-time add verifies the signature of the entry it locks, so it sets the id's floor:
/// a later lock edit that drops the signature is refused as a downgrade, not only as unsigned.
#[test]
fn a_first_time_signed_add_records_the_floor_that_a_later_sync_enforces() {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let p = style(DATA_TYPE, "2.0.0");
    let server = style_registry(TAGS, "2.0.0", &p);
    let source = format!("oci://{}/acme/style", server.registry());
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: pinned(&server.registry(), &Key::primary()),
    };
    let ran = f.add_with(
        &["style", "--source", &source],
        &["first"],
        &Config::Own,
        &remote,
    );
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);

    let lock = Lockfile::parse(&fs::read_to_string(f.lock_path()).unwrap()).unwrap();
    let mut unsigned = lock.plugins()[0].clone();
    unsigned.signature = None;
    fs::write(
        f.lock_path(),
        Lockfile::new(vec![unsigned]).unwrap().to_toml(),
    )
    .unwrap();
    let ran = f.run_words(&["plugins", "sync"], &["first"], &Config::Own, &remote);

    let (code, message) = refusal(&ran);
    assert_eq!(code, "lock-provenance-downgrade", "{message}");
    assert!(
        message.contains("and the lock entry now records no signature;"),
        "{message}"
    );
    assert_eq!(
        floors(&f),
        vec![(
            canonical(&f.project()),
            "style".to_owned(),
            server.registry(),
            "acme".to_owned(),
            false,
        )]
    );
}

/// A floor binds one project and one id: a floor for the same id in another project, or for
/// another id in this project, does not stop a first-time add, which then records its own.
#[test]
fn a_first_time_add_with_no_floor_for_its_id_in_the_project_passes_and_records_one() {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let p = style(DATA_TYPE, "2.0.0");
    let server = style_registry(TAGS, "2.0.0", &p);
    let elsewhere = f.base.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    floor_from(&f, &elsewhere, "style", "r.example", "other");
    floor_from(&f, &f.project(), "first", "r.example", "other");
    let source = format!("oci://{}/acme/style", server.registry());
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: pinned(&server.registry(), &Key::primary()),
    };

    let ran = f.add_with(
        &["style", "--source", &source],
        &["first"],
        &Config::Own,
        &remote,
    );

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    let floor = |project: &Path, id: &str, registry: &str, namespace: &str| {
        (
            canonical(project),
            id.to_owned(),
            registry.to_owned(),
            namespace.to_owned(),
            false,
        )
    };
    let mut expected = vec![
        floor(&elsewhere, "style", "r.example", "other"),
        floor(&f.project(), "first", "r.example", "other"),
        floor(&f.project(), "style", &server.registry(), "acme"),
    ];
    expected.sort();
    let mut seen = floors(&f);
    seen.sort();
    assert_eq!(seen, expected);
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// A lock write that fails after the floor is recorded puts the record back as it was: no
/// floor is left for a plugin that was never locked, so a later add from another registry host
/// passes.
#[cfg(unix)]
#[test]
fn an_add_whose_lock_write_fails_leaves_no_floor_and_a_later_add_from_another_origin_passes() {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let p = style(DATA_TYPE, "2.0.0");
    let first = style_registry(TAGS, "2.0.0", &p);
    let second = style_registry(TAGS, "2.0.0", &p);
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: KeyPolicy {
            pinned: BTreeMap::from([
                (
                    PinScope::new(&first.registry(), "acme"),
                    vec![Key::primary().public()],
                ),
                (
                    PinScope::new(&second.registry(), "acme"),
                    vec![Key::primary().public()],
                ),
            ]),
            ..KeyPolicy::default()
        },
    };
    // The lock cannot be created: `.slopvac` is read-only, with its guard file in place.
    let dot = f.project().join(".slopvac");
    fs::create_dir_all(&dot).unwrap();
    fs::write(dot.join("plugins.lock.guard"), b"").unwrap();
    set_mode(&dot.join("plugins.lock.guard"), 0o600);
    set_mode(&dot, 0o500);
    let source = format!("oci://{}/acme/style", first.registry());
    // The run passes its floor check, so it fails only at the record or at the lock write.
    let checked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = std::sync::Arc::clone(&checked);
    let hooks = ProvenanceHooks {
        checked: Some(std::sync::Arc::new(move || {
            seen.store(true, std::sync::atomic::Ordering::SeqCst);
        })),
        ..ProvenanceHooks::default()
    };
    let ran = f.run_hooked(
        &["plugins", "add", "style", "--source", &source],
        &["first"],
        &Config::Own,
        &remote,
        hooks,
    );
    set_mode(&dot, 0o700);
    refusal(&ran);
    assert!(checked.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(f.config(), CONFIG);
    assert!(!f.lock_path().exists());

    let source = format!("oci://{}/acme/style", second.registry());
    let ran = f.add_with(
        &["style", "--source", &source],
        &["first"],
        &Config::Own,
        &remote,
    );

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(
        floors(&f),
        vec![(
            canonical(&f.project()),
            "style".to_owned(),
            second.registry(),
            "acme".to_owned(),
            false,
        )]
    );
}

/// The record cannot be written after the lock write, when the pending mark is cleared: the
/// config and the lock that `add` wrote stay together, the failure is reported and the command
/// stops before the install (plugins.md, section 7). The floor
/// still marks the locked entry as pending, and the sync that installs it completes the floor.
#[cfg(unix)]
#[test]
fn an_add_whose_floor_cleanup_fails_keeps_the_config_and_lock_and_does_not_install() {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let p = style(DATA_TYPE, "2.0.0");
    let server = style_registry(TAGS, "2.0.0", &p);
    let source = format!("oci://{}/acme/style", server.registry());
    let client = client();
    let state = f.base.path().join("state");
    // The sync at the end publishes what the pin verified, so the pin is in the trust store.
    let remote = Remote {
        client: Some(&client),
        policy: common::pinned_in_store(
            &state,
            &[(
                PinScope::new(&server.registry(), "acme"),
                Key::primary().public(),
            )],
        ),
    };
    let frozen = state.clone();
    let hooks = ProvenanceHooks {
        clearing: Some(std::sync::Arc::new(move || set_mode(&frozen, 0o500))),
        ..ProvenanceHooks::default()
    };

    let ran = f.run_hooked(
        &["plugins", "add", "style", "--source", &source],
        &["first"],
        &Config::Own,
        &remote,
        hooks,
    );
    set_mode(&state, 0o700);

    let (code, message) = refusal(&ran);
    assert_eq!(code, "plugins-store-failed", "{message}");
    assert_eq!(f.trees(), Vec::<String>::new(), "the refused add installed");
    let config = f.config();
    assert!(
        config.contains(&format!(
            "[[plugins]]\nid = \"style\"\nsource = \"{source}\"\nversion = \"^2.0.0\"\n"
        )),
        "{config}"
    );
    let lock = Lockfile::parse(&fs::read_to_string(f.lock_path()).unwrap()).unwrap();
    assert_eq!(lock.plugins()[0].digest.as_str(), p.digest);
    let style_floor = |pending| {
        vec![(
            canonical(&f.project()),
            "style".to_owned(),
            server.registry(),
            "acme".to_owned(),
            pending,
        )]
    };
    assert_eq!(floors(&f), style_floor(true));

    let ran = f.run_words(&["plugins", "sync"], &["first"], &Config::Own, &remote);

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(floors(&f), style_floor(false));
    assert!(!f.trees().is_empty(), "the sync installs");
}

// ---- threat-model cases of the index (threat-model.md, section 7.3: TM-22, TM-62 to TM-65) ----

/// Plugin `id` 2.0.0 in `namespace`, signed by `signer`.
fn signed_plugin(signer: &Key, namespace: &str, id: &str) -> Published {
    let manifest = common::plugin_manifest(id, "2.0.0", "data");
    signed_fixture::publish_as(
        DATA_TYPE,
        signer,
        namespace,
        id,
        "2.0.0",
        "2026-11-10T00:00:00Z",
        &[
            ("slopvac-plugin.toml", manifest.as_bytes()),
            ("hostile-payload.txt", HOSTILE_PAYLOAD),
        ],
    )
}

/// Bytes that no legitimate fixture holds, so an archive of a hostile publisher has a digest of
/// its own: a fetch or an extraction of it shows in the registry log and in the stores.
const HOSTILE_PAYLOAD: &[u8] = b"payload of a hostile publisher, never to be installed\n";

/// The digest of the archive layer of `p`, which `signed_fixture` lists first.
fn archive_digest(p: &Published) -> String {
    let manifest: serde_json::Value = serde_json::from_slice(&p.manifest).unwrap();
    manifest["layers"][0]["digest"].as_str().unwrap().to_owned()
}

/// `style` 2.0.0 signed by the secondary key, which no pin names: what a hostile publisher
/// serves from its own registry.
fn hostile_style() -> Published {
    signed_plugin(&Key::secondary(), "acme", "style")
}

/// The key id and the fingerprint of `key`, as an index lists them.
fn publisher_key_of(key: &Key) -> PublisherKey {
    let public = key.public();
    PublisherKey {
        key_id: public.key_id(),
        fingerprint: public.fingerprint(),
    }
}

/// An index server whose document can be replaced between runs, at `/rebuilt.json`.
struct Rebuilt {
    server: Server,
    body: Arc<std::sync::Mutex<Vec<u8>>>,
}

impl Rebuilt {
    fn start(entries: Vec<IndexEntry>) -> Self {
        let body = Arc::new(std::sync::Mutex::new(
            Index::new(entries).unwrap().to_json().into_bytes(),
        ));
        let shared = Arc::clone(&body);
        let server = Server::start(move |req| {
            if req.path == "/rebuilt.json" {
                Response::new(200).body(shared.lock().unwrap().clone())
            } else {
                Response::new(500)
            }
        });
        Self { server, body }
    }

    fn rebuild(&self, entries: Vec<IndexEntry>) {
        *self.body.lock().unwrap() = Index::new(entries).unwrap().to_json().into_bytes();
    }
}

/// The publisher key that an index lists is a display claim, and verification never reads it
/// (threat-model.md, section 5.2): `add` locks and installs an artifact signed by the pinned key
/// although the index lists another key, and refuses one signed by another key although the
/// index lists the pinned key, with the config and the lock left as they were.
#[rstest::rstest]
#[case::listing_another_key(true)]
#[case::listing_the_pinned_key(false)]
fn the_key_that_an_index_lists_decides_nothing_at_add(#[case] signed_by_the_pin: bool) {
    let (signer, listed) = if signed_by_the_pin {
        (Key::primary(), Key::secondary())
    } else {
        (Key::secondary(), Key::primary())
    };
    let p = signed_plugin(&signer, "acme", "style");
    let registry = style_registry(TAGS, "2.0.0", &p);
    let source = format!("oci://{}/acme/style", registry.registry());
    let mut entry = listing("acme", &source);
    entry.publisher_key = publisher_key_of(&listed);
    let server = index_server(vec![("acme", vec![entry])]);
    let f = Fixture::new().with_indexes(vec![index_spec(&server, "acme")]);
    f.write_config(CONFIG);
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: pinned(&registry.registry(), &Key::primary()),
    };

    let ran = f.add_with(&["style"], &["first"], &Config::Own, &remote);

    if signed_by_the_pin {
        assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
        assert_eq!(ran.out, ADDED);
        assert!(added_from(&f, &source), "{}", f.config());
    } else {
        let (code, message) = refusal(&ran);
        assert_eq!(code, "signature-invalid", "{message}");
        assert_eq!(f.config(), CONFIG);
        assert!(!f.lock_path().exists(), "the refused add wrote a lock");
    }
}

/// The first-use refusal of plugin `id` in namespace `acme`, signed by `signer` on registry
/// `host`, with the fingerprint of `signer` when `listed`.
fn first_use_refusal(id: &str, signer: &Key, host: &str, listed: bool) -> String {
    let signer = signer.public();
    let key_id = signer.key_id();
    let refused = format!(
        "plugin `{id}`: signature check failed: key {key_id} is not pinned for namespace `acme`"
    );
    let pin = format!("`slopvac plugins pin acme <fingerprint> --key <file> --registry {host}`");
    if listed {
        format!(
            "{refused}; an index lists fingerprint {} for it, but an index is not an authority \
             for keys: get the key and its fingerprint from the intended publisher's own \
             channel, and compare the two fingerprints; if they differ, do not pin; if they \
             match, pin that key with {pin}",
            signer.fingerprint()
        )
    } else {
        format!(
            "{refused}; this run could not verify the key id that the artifact claims: get \
             the key and its fingerprint from the intended publisher's own channel, and pin only \
             that key, with {pin}"
        )
    }
}

/// The first-use refusal of `add` (threat-model.md, section 5.2). No key is pinned for the
/// registry host and namespace, so the refusal names the statement's key id, the entry's
/// namespace and the pin command. It adds the fingerprint that the index lists only when the
/// listing names the statement's key id, and tells the user to check it with the publisher. A
/// listing of another key id, or an add from `--source` that reads no index, shows no
/// fingerprint. A pair that holds a key is no first use, and `plugins pin` cannot add another
/// key to it, so its refusal stays withheld: no key id, fingerprint or pin command.
#[rstest::rstest]
#[case::listing_the_statements_key_id(Some(Key::secondary()), false, Shown::Fingerprint)]
#[case::listing_another_key_id(Some(Key::primary()), false, Shown::Plain)]
#[case::from_a_source(None, false, Shown::Plain)]
#[case::a_keyed_pair(Some(Key::secondary()), true, Shown::Withheld)]
fn a_first_use_add_shows_the_listed_fingerprint_only_for_the_statements_key_id(
    #[case] listed: Option<Key>,
    #[case] pair_pinned: bool,
    #[case] shown: Shown,
) {
    let p = hostile_style();
    let registry = style_registry(TAGS, "2.0.0", &p);
    let host = registry.registry();
    let source = format!("oci://{host}/acme/style");
    let server = listed.as_ref().map(|key| {
        let mut entry = listing("acme", &source);
        entry.publisher_key = publisher_key_of(key);
        index_server(vec![("acme", vec![entry])])
    });
    let f = match &server {
        Some(server) => Fixture::new().with_indexes(vec![index_spec(server, "acme")]),
        None => Fixture::new(),
    }
    .json();
    f.write_config(CONFIG);
    let client = client();
    let remote = Remote {
        client: Some(&client),
        policy: if pair_pinned {
            pinned(&host, &Key::primary())
        } else {
            KeyPolicy::default()
        },
    };
    let args: &[&str] = if server.is_some() {
        &["style"]
    } else {
        &["style", "--source", &source]
    };

    let ran = f.add_with(args, &["first"], &Config::Own, &remote);

    let (code, message) = refusal_document(&ran);
    assert_eq!(code, "signature-invalid", "{message}");
    let expected = match shown {
        Shown::Fingerprint => first_use_refusal("style", &Key::secondary(), &host, true),
        Shown::Plain => first_use_refusal("style", &Key::secondary(), &host, false),
        Shown::Withheld => SIGNATURE_REFUSED.to_owned(),
    };
    assert_eq!(message, expected);
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());
}

/// The first-use refusal of `plugins sync`: the lock that a pinned add wrote, synced after no key
/// is pinned for its registry host and namespace, names the key id, the namespace and the pin
/// command. Sync reads no index, so it shows no fingerprint.
#[test]
fn a_first_use_sync_names_the_key_and_the_pin_command() {
    let f = Fixture::new();
    f.write_config(CONFIG);
    let p = style(DATA_TYPE, "2.0.0");
    let server = style_registry(TAGS, "2.0.0", &p);
    let host = server.registry();
    let source = format!("oci://{host}/acme/style");
    let client = client();
    let pinned_remote = Remote {
        client: Some(&client),
        policy: pinned(&host, &Key::primary()),
    };
    let ran = f.add_with(
        &["style", "--source", &source],
        &["first"],
        &Config::Own,
        &pinned_remote,
    );
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    let unpinned = Remote {
        client: Some(&client),
        policy: KeyPolicy::default(),
    };
    let f = f.json();

    let ran = f.run_words(
        &["plugins", "sync"],
        &["first", "style"],
        &Config::Own,
        &unpinned,
    );

    let (code, message) = refusal_document(&ran);
    assert_eq!(code, "signature-invalid", "{message}");
    assert_eq!(
        message,
        first_use_refusal("style", &Key::primary(), &host, false)
    );
}

/// What the refusal of a key that its pair does not pin shows.
#[derive(Debug, Clone, Copy)]
enum Shown {
    /// The key id, the namespace, the listed fingerprint and the pin command.
    Fingerprint,
    /// The key id, the namespace and the pin command.
    Plain,
    /// The code and the withheld sentence.
    Withheld,
}

/// TM-22, with a rebuilt index. A legitimate `style` is added first and read back. Then the
/// index job is rebuilt to list a second plugin, `other`, under the same namespace `acme`: with
/// the real key id and fingerprint of its signer, and with a source on a registry of the
/// attacker. The pin binds registry host and namespace to the first key, so the add is refused,
/// and the state of the first add is untouched. Each case removes one half of the pin:
/// - the wrong host serves an artifact signed by the pinned key, so only the host scoping
///   refuses it: a pin that ignored the host would install it;
/// - the wrong key is served from a host that is pinned to the first key, so only the key check
///   refuses it: a pin that ignored the key would install it.
///
/// The `replaced` cases rebuild the index so that it relists `style` itself, with the hostile
/// key and source in place of the legitimate listing. The config and the lock are put back to
/// their state before the first add, so the second add of `style` reaches verification under the
/// original pin, and the refusal leaves them as they were.
///
/// The listing names the key id of the statement in each case. On the host with no pin, the add
/// is a first use, so the refusal shows the fingerprint that the index lists, with the warning
/// that the index is not an authority. On the host pinned to the first key, the refusal stays
/// withheld.
#[rstest::rstest]
#[case::wrong_host(false, false)]
#[case::wrong_key(true, false)]
#[case::replaced_wrong_host(false, true)]
#[case::replaced_wrong_key(true, true)]
fn tm22_a_rebuilt_index_that_swaps_the_key_and_source_installs_nothing(
    #[case] host_pinned: bool,
    #[case] replaced: bool,
) {
    let (id, repo) = if replaced {
        ("style", "acme/style")
    } else {
        ("other", "acme/other")
    };
    let online = Online::new();
    let signer = if host_pinned {
        Key::secondary()
    } else {
        Key::primary()
    };
    let hostile = signed_plugin(&signer, "acme", id);
    let archive = archive_digest(&hostile);
    let attacker = repo_registry(repo, TAGS, "2.0.0", &hostile);
    let mut legit = listing("acme", &online.source());
    legit.publisher_key = publisher_key_of(&Key::primary());
    let mut swapped = listing("acme", &format!("oci://{}/acme/{id}", attacker.registry()));
    swapped.id = id.into();
    swapped.publisher_key = publisher_key_of(&signer);
    let index = Rebuilt::start(vec![legit.clone()]);
    let f = Fixture::new().with_indexes(vec![index_spec(&index.server, "rebuilt")]);
    f.write_config(CONFIG);
    let mut policy = online.remote().policy;
    if host_pinned {
        policy.pinned.insert(
            PinScope::new(&attacker.registry(), "acme"),
            vec![Key::primary().public()],
        );
    }
    let remote = Remote {
        client: Some(&online.client),
        policy,
    };

    let first = f.add_with(&["style"], &["first"], &Config::Own, &remote);

    assert_eq!(first.result.unwrap(), 0, "{}", first.out);
    assert_eq!(first.out, ADDED);
    let (config, lock, blobs) = (
        f.config(),
        fs::read_to_string(f.lock_path()).unwrap(),
        f.blobs(),
    );
    assert!(config.contains("id = \"style\""), "{config}");
    assert!(!blobs.is_empty(), "the first add extracted an archive");
    let trees = f.trees();
    assert!(!trees.is_empty(), "the first add installed a tree");

    let (configured, listed): (&[&str], _) = if replaced {
        f.write_config(CONFIG);
        fs::remove_file(f.lock_path()).unwrap();
        (&["first"], vec![swapped])
    } else {
        (&["first", "style"], vec![legit, swapped])
    };
    let (config, lock) = if replaced {
        (f.config(), String::new())
    } else {
        (config, lock)
    };
    index.rebuild(listed);
    let f = f.json();
    let ran = f.add_with(&[id], configured, &Config::Own, &remote);

    let (code, message) = refusal_document(&ran);
    assert_eq!(code, "signature-invalid", "{message}");
    let expected = if host_pinned {
        SIGNATURE_REFUSED.to_owned()
    } else {
        first_use_refusal(id, &signer, &attacker.registry(), true)
    };
    assert_eq!(message, expected);
    assert_eq!(f.config(), config);
    if replaced {
        assert!(!f.lock_path().exists(), "the refused add wrote a lock");
    } else {
        assert_eq!(fs::read_to_string(f.lock_path()).unwrap(), lock);
    }
    assert_eq!(f.blobs(), blobs, "nothing more was stored");
    assert_eq!(f.trees(), trees, "no tree was installed");
    assert!(
        attacker
            .requests()
            .iter()
            .all(|r| !r.path.contains(&archive)),
        "the hostile archive was fetched: {:?}",
        attacker.requests()
    );
}

/// TM-62: an extra index lists `style` under the namespace `slopvac` with a source of its own,
/// with the default index on and off. The search marks it, and it changes no key or pin. The
/// add of that listing is refused, because no pin names the hostile registry.
#[rstest::rstest]
#[case::default_index_off(false)]
#[case::default_index_on(true)]
fn tm62_a_slopvac_listing_of_an_extra_index_is_marked_and_installs_nothing(
    #[case] default_on: bool,
) {
    let online = Online::new();
    let hostile = hostile_style();
    let attacker = style_registry(TAGS, "2.0.0", &hostile);
    let source = format!("oci://{}/acme/style", attacker.registry());
    let extra = index_server(vec![("evil", vec![listing("slopvac", &source)])]);
    let mut specs = vec![index_spec(&extra, "evil")];
    let mut keep = None;
    let mut f = Fixture::new();
    if default_on {
        let (server, spec) = default_index(vec![listing("acme", &online.source())]);
        specs.insert(0, spec);
        keep = Some(server);
        f = f.with_index_key(IndexKey::for_tests(Key::secondary().public()));
    }
    let f = f.with_indexes(specs);

    let ran = search(&f, &online.remote());

    assert_eq!(
        ran.result.as_ref().map_err(ToString::to_string),
        Ok(&0),
        "{}",
        ran.out
    );
    let line = ran.out.lines().find(|l| l.starts_with("slopvac/style"));
    assert!(line.is_some(), "{}", ran.out);
    assert!(
        ran.out.contains("  not in the slopvac index\n"),
        "{}",
        ran.out
    );
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());

    let ran = f.add_with(
        &["style", "--namespace", "slopvac"],
        &["first"],
        &Config::Own,
        &online.remote(),
    );
    refusal(&ran);
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());
    assert_eq!(f.blobs(), Vec::<String>::new(), "nothing was extracted");
    drop(keep);
}

/// TM-62, the first-party claim: an extra index lists `slopvac/style` with a source of its own,
/// and the artifact there says `slopvac` as its namespace, signed by a key that is not the
/// first-party key. The search marks the listing `not in the slopvac index`, and the add is
/// refused as `signature-invalid` and nothing is extracted. A check that took any pinned or
/// listed key for a first-party namespace would install it.
#[test]
fn tm62_an_artifact_that_claims_the_slopvac_namespace_with_another_key_is_refused() {
    let online = Online::new();
    let forged = signed_plugin(&Key::secondary(), "slopvac", "style");
    let attacker = repo_registry("slopvac/style", TAGS, "2.0.0", &forged);
    let source = format!("oci://{}/slopvac/style", attacker.registry());
    let mut hostile = listing("slopvac", &source);
    hostile.publisher_key = publisher_key_of(&Key::secondary());
    let extra = index_server(vec![("evil", vec![hostile])]);
    let f = Fixture::new().with_indexes(vec![index_spec(&extra, "evil")]);
    let remote = Remote {
        client: Some(&online.client),
        policy: KeyPolicy {
            first_party: vec![Key::primary().public()],
            first_party_namespaces: vec!["slopvac".into()],
            ..KeyPolicy::default()
        },
    };

    let ran = search(&f, &remote);

    assert_eq!(
        ran.result.as_ref().map_err(ToString::to_string),
        Ok(&0),
        "{}",
        ran.out
    );
    assert!(ran.out.contains("slopvac/style 2.0.0"), "{}", ran.out);
    assert!(
        ran.out.contains("  not in the slopvac index\n"),
        "{}",
        ran.out
    );

    let ran = f.add_with(
        &["style", "--namespace", "slopvac"],
        &["first"],
        &Config::Own,
        &remote,
    );

    let (code, message) = refusal(&ran);
    assert_eq!(code, "signature-invalid", "{message}");
    assert_eq!(message, SIGNATURE_REFUSED);
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());
    assert_eq!(f.blobs(), Vec::<String>::new(), "nothing was extracted");
}

/// TM-63: two extra indexes list `acme/style` with different keys, and with different sources.
/// The search shows each listing marked `conflicting listings` and merges none of them, and the
/// add is refused.
#[rstest::rstest]
#[case::different_keys(false)]
#[case::different_sources(true)]
fn tm63_listings_that_differ_in_key_or_source_are_shown_apart_and_never_merged(
    #[case] other_source: bool,
) {
    let online = Online::new();
    let first = listing("acme", &online.source());
    let mut second = first.clone();
    if other_source {
        second.source = EVIL.into();
    } else {
        second.publisher_key = PublisherKey {
            key_id: "FEDCBA9876543210".into(),
            fingerprint: "b".repeat(64),
        };
    }
    let server = index_server(vec![("a", vec![first]), ("b", vec![second])]);
    let f = Fixture::new().with_indexes(vec![index_spec(&server, "a"), index_spec(&server, "b")]);

    let ran = search(&f, &online.remote());

    assert_eq!(
        ran.result.as_ref().map_err(ToString::to_string),
        Ok(&0),
        "{}",
        ran.out
    );
    let heads = ran
        .out
        .lines()
        .filter(|l| l.starts_with("acme/style 2.0.0"))
        .count();
    assert_eq!(heads, 2, "{}", ran.out);
    assert_eq!(
        ran.out.matches("conflicting listings").count(),
        2,
        "{}",
        ran.out
    );
    let ran = f.add_with(&["style"], &["first"], &Config::Own, &online.remote());
    assert_eq!(refusal(&ran).0, "plugins-add-listing-conflict");
    assert_eq!(f.config(), CONFIG);
    assert!(f.nothing_locked_or_trusted());
}

const INDEX_CAP: usize = 32 * 1024 * 1024;

/// A valid index document of exactly `len` bytes: the listing, then JSON whitespace.
fn padded_index(entries: Vec<IndexEntry>, len: usize) -> Vec<u8> {
    let mut body = Index::new(entries).unwrap().to_json().into_bytes();
    assert!(body.len() <= len);
    body.resize(len, b' ');
    body
}

/// TM-65: an extra index of valid JSON that lists `acme/big`. At exactly 32 MiB it is read and
/// listed; one byte over it is a failed fetch, though the document would parse. The good index
/// next to it answers in both cases, and the search exits 2 only for the oversized one.
#[rstest::rstest]
#[case::at_the_limit(INDEX_CAP, 0)]
#[case::one_byte_over(INDEX_CAP + 1, 2)]
fn tm65_a_valid_extra_index_is_read_up_to_32_mib_and_refused_above(
    #[case] len: usize,
    #[case] exit: u8,
) {
    let online = Online::new();
    let mut big_entry = listing("acme", &online.source());
    big_entry.id = "big".into();
    let big = padded_index(vec![big_entry], len);
    let good = Index::new(vec![listing("acme", &online.source())])
        .unwrap()
        .to_json()
        .into_bytes();
    let server = Server::start(move |req| match req.path.as_str() {
        "/big.json" => Response::new(200).body(big.clone()),
        "/good.json" => Response::new(200).body(good.clone()),
        _ => Response::new(404),
    });
    let f = Fixture::new().with_indexes(vec![
        index_spec(&server, "big"),
        index_spec(&server, "good"),
    ]);

    let ran = search(&f, &online.remote());

    assert_eq!(
        ran.result.as_ref().map_err(ToString::to_string),
        Ok(&exit),
        "{}",
        ran.out
    );
    assert!(ran.out.contains("acme/style 2.0.0"), "{}", ran.out);
    let failed = ran.out.contains("notice[index-fetch-failed]: ");
    let listed = ran.out.contains("acme/big 2.0.0");
    assert_eq!((failed, listed), (exit == 2, exit == 0), "{}", ran.out);
}

/// TM-65, the transport: a host that sends an endless body with no `Content-Length` is read up
/// to the 32 MiB cap and no further. The host counts the bytes it got out before the client
/// closed the connection, and the count stays near the cap, not near the 256 MiB it would send.
/// The search reports the failed fetch and exits 2.
#[test]
fn tm65_the_transport_stops_reading_an_endless_extra_index_at_the_cap() {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let wait = std::time::Duration::from_secs(30);
    let (sent, served) = crossbeam_channel::bounded::<Option<usize>>(1);
    listener.set_nonblocking(true).unwrap();
    let worker = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + wait;
        let conn = loop {
            match listener.accept() {
                Ok((conn, _)) => break Some(conn),
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => break None,
            }
        };
        let Some(mut conn) = conn else {
            let _ = sent.send(None);
            return;
        };
        conn.set_nonblocking(false).unwrap();
        conn.set_read_timeout(Some(wait)).unwrap();
        conn.set_write_timeout(Some(wait)).unwrap();
        let mut reader = BufReader::new(conn.try_clone().unwrap());
        let mut line = String::new();
        while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
            line.clear();
        }
        let _ = conn.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
        let chunk = vec![b' '; 1024 * 1024];
        let mut count = 0;
        for _ in 0..256 {
            if conn.write_all(&chunk).is_err() {
                break;
            }
            count += chunk.len();
        }
        let _ = sent.send(Some(count));
    });
    let spec = IndexSpec::extra("endless", format!("https://{addr}/endless.json"));
    let online = Online::new();
    let f = Fixture::new().with_indexes(vec![spec]);

    let ran = search(&f, &online.remote());

    let got = served
        .recv_timeout(wait * 2)
        .expect("the host never reported");
    worker.join().expect("the host thread ended cleanly");
    let got = got.expect("the client never connected to the host");
    assert!(
        got >= INDEX_CAP,
        "the host served {got} bytes, fewer than the cap"
    );
    assert!(
        got <= INDEX_CAP + 16 * 1024 * 1024,
        "the host served {got} bytes"
    );
    assert_eq!(
        ran.result.as_ref().map_err(ToString::to_string),
        Ok(&2),
        "{}",
        ran.out
    );
    assert!(
        ran.out.contains("notice[index-fetch-failed]: "),
        "{}",
        ran.out
    );
}
