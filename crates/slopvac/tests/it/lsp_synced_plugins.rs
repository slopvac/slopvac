//! `slopvac lsp` with the plugins the configs list: the language server loads the plugins of each
//! document's nearest config from the lock under that config's root and the plugin store, as
//! `slopvac lint` does, and loads them again when the config or the lock changes (config.md,
//! section 1.3.5).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use crate::signed_fixture;
use slopvac_fs::fork_fence::FencedCommand as _;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

use crate::support;
use support::archive::targz;
use support::lsp::Server;

/// A word no core rule matches, so a finding on it comes from the plugin.
const WORD: &str = "zorbleflux";
/// The document: [`WORD`] sits on line 3 (zero-based line 2), at columns 3 to 12.
const DOC: &str = "# Title\n\nA zorbleflux here.\n";
/// [`DOC`] with a sentence that a core rule, [`CORE_HIT`], reports under every config: a
/// document that was linted has that finding, whatever plugins its config lists.
const CORE_DOC: &str = "# Title\n\nA zorbleflux here.\n\nWe leverage a robust, seamless solution to delve into the data.\n";
const CORE_HIT: &str = "core:prose-inflation.slop-lexicon";
const WAIT: Duration = Duration::from_secs(30);
const CONFIG: &str =
    "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"dist/acme.tar.gz\"\n";
const SIGNED_NOT_BEFORE: &str = "2026-11-01T00:00:00Z";
const SIGNED_REGISTRY: &str = "registry.example";

/// A category file with one rule, `c.hit`, that matches [`WORD`].
fn category() -> String {
    format!(
        r#"{{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{{"id":"hit","name":"N","message":"Found {{match}}.","severity":"warning","match":{{"kind":"tokens","tokens":["{WORD}"]}},"citation":{{"source":"s"}}}}]}}"#
    )
}

/// A canonical project directory and per-user directories that belong to one test.
struct Sandbox {
    _dir: tempfile::TempDir,
    base: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        // The server resolves document paths through links, so the test names them the same way.
        let base = dir.path().canonicalize().unwrap();
        fs::create_dir_all(base.join("project/.slopvac")).unwrap();
        fs::create_dir_all(base.join("project/dist")).unwrap();
        Self { _dir: dir, base }
    }

    fn project(&self) -> PathBuf {
        self.base.join("project")
    }

    fn home(&self) -> PathBuf {
        self.base.join("home")
    }

    fn command(&self) -> Command {
        let home = self.home();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_slopvac"));
        cmd.current_dir(self.project())
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("NO_COLOR", "1")
            .env("HOME", &home);
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "SLOPVAC_CACHE_DIR",
            "SLOPVAC_TRUST",
            "SLOPVAC_RST_CONVERTER",
            "CI",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
        ] {
            cmd.env_remove(var);
        }
        cmd
    }

    /// Run the binary with `args` and expect success.
    fn ok(&self, args: &[&str]) {
        let out = self.command().args(args).output_fenced().unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn write(&self, rel: &str, text: &str) {
        fs::write(self.project().join(rel), text).unwrap();
    }

    /// The lock of data plugin `acme`, built from `dist/acme.tar.gz`.
    fn acme_lock(&self) -> String {
        let archive = fs::read(self.project().join("dist/acme.tar.gz")).unwrap();
        let digest = slopvac_plugins::oci::Digest::of(&archive);
        format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\n\
             version = \"1.0.0\"\nslopvac_api = 1\nsource = \"dist/acme.tar.gz\"\n\
             digest = \"{digest}\"\n"
        )
    }

    /// Put data plugin `acme`, whose rule `acme:c.hit` matches [`WORD`], in the project as
    /// `dist/acme.tar.gz`, list it in the config and the lock, sync it into the store, and write
    /// `doc.md`.
    fn install_acme(&self) {
        self.install_acme_with(
            "categories = [\"categories/c.json\"]",
            &[("categories/c.json", category())],
        );
    }

    /// As [`Sandbox::install_acme`], with `provides` as the manifest's `provides` table and
    /// `files` as the plugin's files.
    fn install_acme_with(&self, provides: &str, files: &[(&str, String)]) {
        let manifest = format!(
            "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             kind = \"data\"\n\n[provides]\n{provides}\n"
        );
        let mut all = vec![("slopvac-plugin.toml", manifest)];
        all.extend(files.iter().cloned());
        let archive = targz(&all);
        fs::write(self.project().join("dist/acme.tar.gz"), archive).unwrap();
        self.write("slopvac.toml", CONFIG);
        self.write(".slopvac/plugins.lock", &self.acme_lock());
        self.ok(&["--offline", "plugins", "sync"]);
        // A data plugin's content changes lint results, so the user trusts it, as for code.
        self.ok(&["--offline", "plugins", "trust", "acme"]);
        self.write("doc.md", DOC);
    }

    /// Put data plugin `acme`, whose rule `acme:c.hit` matches [`WORD`], and data plugin `beta`,
    /// which `acme` requires and whose terms file `terms/t.toml` holds `beta_terms`, in the
    /// project. Lock both, list only `acme` in the config, sync them, and write `doc.md`.
    fn install_acme_requiring_beta(&self, beta_terms: &[u8]) {
        let mut digests = Vec::new();
        for (id, provides, files) in [
            (
                "acme",
                "categories = [\"categories/c.json\"]\n\n[[requires]]\nid = \"beta\"\n\
                 version = \">=1\"",
                vec![("categories/c.json", category().into_bytes())],
            ),
            (
                "beta",
                "terms = [\"terms/t.toml\"]",
                vec![("terms/t.toml", beta_terms.to_vec())],
            ),
        ] {
            let manifest = format!(
                "schema_version = 3\nid = \"{id}\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
                 kind = \"data\"\n\n[provides]\n{provides}\n"
            );
            let mut all = vec![("slopvac-plugin.toml", manifest.into_bytes())];
            all.extend(files);
            let archive = targz(&all);
            fs::write(self.project().join(format!("dist/{id}.tar.gz")), &archive).unwrap();
            digests.push(slopvac_plugins::oci::Digest::of(&archive));
        }
        let lock = format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\n\
             version = \"1.0.0\"\nslopvac_api = 1\nsource = \"dist/acme.tar.gz\"\n\
             digest = \"{}\"\nrequires = [\"beta\"]\n\n[[plugins]]\nid = \"beta\"\n\
             kind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"dist/beta.tar.gz\"\ndigest = \"{}\"\n",
            digests[0], digests[1]
        );
        self.write("slopvac.toml", CONFIG);
        self.write(".slopvac/plugins.lock", &lock);
        self.ok(&["--offline", "plugins", "sync"]);
        self.ok(&["--offline", "plugins", "trust", "acme"]);
        self.ok(&["--offline", "plugins", "trust", "beta"]);
        self.write("doc.md", DOC);
    }

    /// `slopvac lint --format json doc.md`: every finding of the run.
    fn lint_findings(&self) -> Vec<Value> {
        let out = self
            .command()
            .args(["lint", "--format", "json", "doc.md"])
            .output_fenced()
            .unwrap();
        let report: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        report["documents"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|d| d["findings"].as_array().into_iter().flatten().cloned())
            .collect()
    }

    fn uri(&self, rel: &str) -> String {
        format!("file://{}", self.project().join(rel).display())
    }
}

/// A running `slopvac lsp` in the sandbox's project.
struct Session {
    server: Server,
}

impl Session {
    fn start(sandbox: &Sandbox) -> Self {
        Self::start_in(sandbox, &sandbox.project())
    }

    /// A running `slopvac lsp` whose working directory is `dir`.
    fn start_in(sandbox: &Sandbox, dir: &Path) -> Self {
        Self::start_with(sandbox, dir, &json!({}))
    }

    /// A running `slopvac lsp` whose working directory is `dir`, started by a client that
    /// advertises `capabilities`.
    fn start_with(sandbox: &Sandbox, dir: &Path, capabilities: &Value) -> Self {
        let mut cmd = sandbox.command();
        cmd.current_dir(dir).arg("lsp");
        Self {
            server: Server::spawn(cmd, capabilities, WAIT).unwrap(),
        }
    }

    /// A running `slopvac lsp` in the project, started by a client that can register file
    /// watchers, and the first registration it asks for, which the client has not answered.
    fn watching(sandbox: &Sandbox) -> (Self, Value) {
        Self::watching_by(sandbox.command())
    }

    /// As [`Session::watching`], with the server run by `cmd`, a command of the sandbox.
    fn watching_by(mut cmd: Command) -> (Self, Value) {
        cmd.arg("lsp");
        let capabilities =
            json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}});
        let session = Self {
            server: Server::spawn(cmd, &capabilities, WAIT).unwrap(),
        };
        let registration = session.wait_for(|m| m["method"] == "client/registerCapability");
        (session, registration)
    }

    fn notify(&mut self, method: &str, params: &Value) {
        self.server.notify(method, params).unwrap();
    }

    /// Answer the server's request `request`, as a client that took it.
    fn respond(&mut self, request: &Value) {
        self.server.respond(request).unwrap();
    }

    /// Every frame up to and including the next `publishDiagnostics` for `uri`.
    fn frames_until(&self, uri: &str) -> Vec<Value> {
        let seen = std::cell::RefCell::new(Vec::new());
        self.wait_for(|m| {
            seen.borrow_mut().push(m.clone());
            m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri
        });
        seen.into_inner()
    }

    /// The next frame that satisfies `pred`; earlier frames are dropped.
    fn wait_for(&self, pred: impl Fn(&Value) -> bool) -> Value {
        self.server.wait_for(pred).unwrap()
    }

    fn open(&mut self, uri: &str, text: &str) {
        self.notify(
            "textDocument/didOpen",
            &json!({"textDocument": {"uri": uri, "languageId": "markdown", "version": 1, "text": text}}),
        );
    }

    /// The diagnostics of the next `publishDiagnostics` for `uri`.
    fn diagnostics(&self, uri: &str) -> Vec<Value> {
        self.published_until(uri).pop().map_or_default(|(_, d)| d)
    }

    /// Every `publishDiagnostics` up to and including the next one for `uri`, as the URI and the
    /// diagnostics of each.
    fn published_until(&self, uri: &str) -> Vec<(String, Vec<Value>)> {
        let mut seen = Vec::new();
        loop {
            let frame = self.wait_for(|m| m["method"] == "textDocument/publishDiagnostics");
            let on = frame["params"]["uri"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let diagnostics = frame["params"]["diagnostics"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let done = on == uri;
            seen.push((on, diagnostics));
            if done {
                return seen;
            }
        }
    }

    fn finish(self) {
        self.server.finish().unwrap();
    }
}

fn codes(diagnostics: &[Value]) -> Vec<&str> {
    diagnostics
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect()
}

/// Whether the `client/registerCapability` request `request` asks to watch `path`.
fn watches(request: &Value, path: &str) -> bool {
    request["params"]["registrations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["registerOptions"]["watchers"].as_array())
        .flatten()
        .any(|w| w["globPattern"] == path)
}

/// The `publishDiagnostics` among `frames`, as the URI and the diagnostics of each.
fn publications(frames: &[Value]) -> Vec<(String, Vec<Value>)> {
    frames
        .iter()
        .filter(|m| m["method"] == "textDocument/publishDiagnostics")
        .map(|m| {
            (
                m["params"]["uri"].as_str().unwrap_or_default().to_owned(),
                m["params"]["diagnostics"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            )
        })
        .collect()
}

/// The requests among `frames` with `method`.
fn requests<'a>(frames: &'a [Value], method: &str) -> Vec<&'a Value> {
    frames.iter().filter(|m| m["method"] == method).collect()
}

/// The codes of each publication on `uri` among `published`, in order.
fn codes_on<'a>(published: &'a [(String, Vec<Value>)], uri: &str) -> Vec<Vec<&'a str>> {
    published
        .iter()
        .filter(|(on, _)| on == uri)
        .map(|(_, d)| codes(d))
        .collect()
}

/// A provenance floor that a verified sync of `acme` from a signed OCI source recorded for
/// the sandbox's project, which the path source of its lock is below.
fn acme_floor(sandbox: &Sandbox) -> String {
    json!({
        "schema_version": 1,
        "floors": [{
            "project": sandbox.project().display().to_string(),
            "id": "acme",
            "source_kind": "oci",
            "registry": "registry.example",
            "namespace": "acme",
            "key_id": "RWQ0000000000000",
        }],
    })
    .to_string()
}

/// Write `text` to `file` by a rename over it, as a tool that updates a record atomically does.
fn replace(file: &Path, text: &str) {
    let next = file.with_extension("next");
    fs::write(&next, text).unwrap();
    fs::rename(&next, file).unwrap();
}

/// Copy the tree `from` to `to`, which does not exist yet.
fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Assert that the requests among `frames` replace the registration `first` with ones that
/// watch `new` and not `old`: each new registration comes before the removal of the one it
/// replaces, and the first removal is that of `first`. A lint after the reload can add a file
/// to watch, so more than one replacement can come.
fn assert_replaced(frames: &[Value], first: &Value, new: &str, old: &str) {
    let changes: Vec<&Value> = frames
        .iter()
        .filter(|m| {
            m["method"] == "client/registerCapability"
                || m["method"] == "client/unregisterCapability"
        })
        .collect();
    assert!(!changes.is_empty(), "{frames:?}");
    let registered = requests(frames, "client/registerCapability");
    assert!(
        registered
            .iter()
            .all(|r| watches(r, new) && !watches(r, old)),
        "{registered:?}"
    );
    let watchers = |r: &Value| r["params"]["registrations"][0]["registerOptions"].clone();
    let mut held = first["params"]["registrations"][0]["id"].clone();
    let mut watched = watchers(first);
    for pair in changes.chunks(2) {
        let [register, unregister] = pair else {
            panic!("a registration without its removal: {changes:?}");
        };
        assert_eq!(
            register["method"], "client/registerCapability",
            "{changes:?}"
        );
        // Each replacement has an id of its own and watches another list of files.
        assert_ne!(
            register["params"]["registrations"][0]["id"], held,
            "{changes:?}"
        );
        assert_ne!(watchers(register), watched, "{changes:?}");
        watched = watchers(register);
        assert_eq!(
            unregister["params"],
            json!({"unregisterations": [{
                "id": held,
                "method": "workspace/didChangeWatchedFiles",
            }]}),
            "{changes:?}"
        );
        held = register["params"]["registrations"][0]["id"].clone();
    }
}

/// The URIs, in order, of the published diagnostics that carry `code`.
fn uris_with<'a>(published: &'a [(String, Vec<Value>)], code: &str) -> Vec<&'a str> {
    published
        .iter()
        .filter(|(_, d)| codes(d).contains(&code))
        .map(|(uri, _)| uri.as_str())
        .collect()
}

/// The range of the first diagnostic with `code`.
fn range_of<'a>(diagnostics: &'a [Value], code: &str) -> Option<&'a Value> {
    diagnostics
        .iter()
        .find(|d| d["code"] == code)
        .map(|d| &d["range"])
}

/// The language server has no run root, so a plugin it loads receives the baseline alone
/// (config.md, section 1.3.5). The root config grants `TOKEN`, so `lint` launches the code
/// plugin with it, and the trust recorded for the baseline launch does not cover that launch.
/// The server takes the baseline launch, so the same trust loads the plugin's rule in it. The
/// server starts no plugin process.
#[cfg(unix)]
#[test]
fn heavy_the_language_server_loads_a_plugin_under_its_baseline_launch() {
    use std::os::unix::fs::PermissionsExt as _;

    let sandbox = Sandbox::new();
    let plugin = sandbox.project().join("plugins/acme");
    fs::create_dir_all(plugin.join("categories")).unwrap();
    fs::create_dir_all(plugin.join("bin")).unwrap();
    fs::write(
        plugin.join("slopvac-plugin.toml"),
        "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         kind = \"code\"\n[provides]\ncategories = [\"categories/c.json\"]\n[plugin]\n\
         command = \"bin/acme\"\nenv = [\"TOKEN\"]\nnetwork = false\nhooks = []\n\
         features = { required = [], optional = [] }\n",
    )
    .unwrap();
    fs::write(plugin.join("categories/c.json"), category()).unwrap();
    let command = plugin.join("bin/acme");
    fs::write(&command, "#!/bin/sh\ntouch \"$0.started\"\n").unwrap();
    fs::set_permissions(&command, fs::Permissions::from_mode(0o755)).unwrap();
    sandbox.write(
        ".slopvac/plugins.lock",
        "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"code\"\n\
         version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n",
    );
    let listed = "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n";
    // Trusted while the root config grants nothing, so the record covers the baseline launch.
    sandbox.write("slopvac.toml", listed);
    sandbox.ok(&["--offline", "plugins", "sync"]);
    sandbox.ok(&["--offline", "plugins", "trust", "acme"]);
    sandbox.write("slopvac.toml", &format!("{listed}env = [\"TOKEN\"]\n"));
    sandbox.write("doc.md", CORE_DOC);

    let lint = sandbox
        .command()
        .env("TOKEN", "synthetic-secret")
        .args(["--offline", "lint", "--format", "json", "doc.md"])
        .output_fenced()
        .unwrap();
    let stderr = String::from_utf8_lossy(&lint.stderr);
    assert_eq!(lint.status.code(), Some(2), "{stderr}");
    let report: Value = serde_json::from_slice(&lint.stdout).unwrap();
    let refused: Vec<_> = report["notices"]
        .as_array()
        .unwrap_or_else(|| panic!("no notices: {report}"))
        .iter()
        .map(|n| n["code"].clone())
        .collect();
    assert_eq!(refused, ["plugin-untrusted"], "{report}\n{stderr}");

    let mut server = sandbox.command();
    server.env("TOKEN", "synthetic-secret").arg("lsp");
    let mut session = Session {
        server: Server::spawn(server, &json!({}), WAIT).unwrap(),
    };
    let doc = sandbox.uri("doc.md");
    session.open(&doc, CORE_DOC);
    let shown = session.diagnostics(&doc);
    session.finish();

    let found = codes(&shown);
    assert!(found.contains(&CORE_HIT), "{found:?}");
    assert!(found.contains(&"acme:c.hit"), "{found:?}");
    assert!(!plugin.join("bin/acme.started").exists(), "the plugin ran");
}

/// The language server reports a synced plugin's rule under the id and at the place where
/// `slopvac lint` reports it.
#[test]
fn heavy_a_synced_plugin_rule_reaches_the_language_server_as_it_reaches_lint() {
    let sandbox = Sandbox::new();
    sandbox.install_acme();
    let lint = sandbox.lint_findings();
    let found = lint
        .iter()
        .find(|f| f["rule_id"] == "acme:c.hit")
        .unwrap_or_else(|| panic!("lint reports no acme:c.hit: {lint:?}"));
    assert_eq!(
        (
            &found["line"],
            &found["column"],
            &found["end_line"],
            &found["end_column"]
        ),
        (&json!(3), &json!(3), &json!(3), &json!(13)),
    );

    let mut session = Session::start(&sandbox);
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let shown = session.diagnostics(&doc);

    assert_eq!(
        range_of(&shown, "acme:c.hit"),
        Some(&json!({"start": {"line": 2, "character": 2}, "end": {"line": 2, "character": 12}})),
        "{shown:?}"
    );
    session.finish();
}

/// The language server applies the terms file of a listed plugin as `slopvac lint` does: the
/// plugin's term flags [`WORD`] at the same place.
#[test]
fn heavy_a_synced_plugin_term_reaches_the_language_server_as_it_reaches_lint() {
    let sandbox = Sandbox::new();
    sandbox.install_acme_with(
        "terms = [\"terms/t.toml\"]",
        &[(
            "terms/t.toml",
            "schema_version = 3\n\n[[terms]]\nterm = \"ZorbleFlux\"\n".to_owned(),
        )],
    );
    let lint = sandbox.lint_findings();
    assert!(
        lint.iter()
            .any(|f| f["rule_id"] == "core:terms.casing" && f["matched_text"] == WORD),
        "lint reports no casing finding on {WORD}: {lint:?}"
    );

    let mut session = Session::start(&sandbox);
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let shown = session.diagnostics(&doc);

    assert_eq!(
        range_of(&shown, "core:terms.casing"),
        Some(&json!({"start": {"line": 2, "character": 2}, "end": {"line": 2, "character": 12}})),
        "{shown:?}"
    );
    session.finish();
}

/// A terms file that is not UTF-8, in a plugin that the language server loads only because the
/// listed `acme` requires it, has no effect there either, as for `slopvac lint`: the server
/// starts, `acme`'s rule reports, and no term of that file applies.
#[test]
fn heavy_a_terms_file_that_is_not_utf_8_in_an_unlisted_dependency_leaves_the_language_server_running()
 {
    let sandbox = Sandbox::new();
    sandbox.install_acme_requiring_beta(
        b"schema_version = 3\n# \xff\xfe\n\n[[terms]]\nterm = \"ZorbleFlux\"\n",
    );
    let lint = sandbox.lint_findings();
    assert!(
        lint.iter().any(|f| f["rule_id"] == "acme:c.hit"),
        "lint reports no acme:c.hit: {lint:?}"
    );

    let mut session = Session::start(&sandbox);
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let shown = session.diagnostics(&doc);

    assert!(codes(&shown).contains(&"acme:c.hit"), "{shown:?}");
    assert!(!codes(&shown).contains(&"core:terms.casing"), "{shown:?}");
    session.finish();
}

/// A config saved with a synced plugin in its list loads the plugin, and its rule reports on the
/// open document.
#[test]
fn heavy_a_config_that_starts_listing_a_plugin_brings_its_rule_to_the_open_document() {
    let sandbox = Sandbox::new();
    sandbox.install_acme();
    sandbox.write("slopvac.toml", "schema_version = 3\n");
    let mut session = Session::start(&sandbox);
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let before = session.diagnostics(&doc);
    assert!(!codes(&before).contains(&"acme:c.hit"), "{before:?}");

    sandbox.write("slopvac.toml", CONFIG);
    session.notify(
        "textDocument/didSave",
        &json!({"textDocument": {"uri": sandbox.uri("slopvac.toml")}}),
    );
    let after = session.diagnostics(&doc);

    assert!(codes(&after).contains(&"acme:c.hit"), "{after:?}");
    session.finish();
}

/// What a test writes into the per-user state directory while the server runs.
#[derive(Clone, Copy, Debug)]
enum StateChange {
    /// A cached revocation list that no root key signed, which fails closed as a list that
    /// revokes the plugin does. A list signed by the release root needs its secret key, which
    /// no test holds; `synced_signature` checks a signed revocation in the load itself.
    Revocations,
    /// A provenance floor that a verified sync of `acme` from a signed OCI source recorded,
    /// which the path source of the lock is below.
    Floor,
}

/// The revocation cache and the provenance floors are part of each plugin load, as the trust
/// record is: a change to one while the server runs, reported by the client, drops every
/// catalogue that loads a plugin, so the next lint refuses the plugin, with the refusal on the
/// config, and the open document reads as not linted, with no config saved.
#[rstest::rstest]
#[case::revocation_cache(StateChange::Revocations, "revocation-cache-invalid")]
#[case::provenance_floor(StateChange::Floor, "lock-provenance-downgrade")]
fn heavy_a_state_file_change_while_the_server_runs_refuses_the_plugin_on_the_next_lint(
    #[case] change: StateChange,
    #[case] code: &str,
) {
    let sandbox = Sandbox::new();
    sandbox.install_acme();
    let (mut session, registration) = Session::watching(&sandbox);
    let state = sandbox.home().join("state/slopvac");
    let (file, text) = match change {
        StateChange::Revocations => (
            state.join("revocations.json"),
            r#"{"schema_version":1,"fetched_at":"2026-11-10T00:00:00Z","statement":"{}","minisig":"x"}"#
                .to_owned(),
        ),
        StateChange::Floor => (state.join("provenance.json"), acme_floor(&sandbox)),
    };
    // The server asks to watch the file before it exists, so the client reports its creation.
    assert!(
        watches(&registration, &file.display().to_string()),
        "{registration}"
    );
    // The client takes the watch, so the lint trusts it to report each change.
    session.respond(&registration);
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let before = session.diagnostics(&doc);
    assert!(codes(&before).contains(&"acme:c.hit"), "{before:?}");

    fs::write(&file, text).unwrap();
    session.notify(
        "workspace/didChangeWatchedFiles",
        &json!({"changes": [{"uri": format!("file://{}", file.display()), "type": 1}]}),
    );
    // A document opened after the change is linted after the reload, so every publication
    // of the reload comes before its own.
    let second = sandbox.uri("second.md");
    session.open(&second, DOC);
    let published = session.published_until(&second);

    let on_doc: Vec<&Vec<Value>> = published
        .iter()
        .filter(|(uri, _)| *uri == doc)
        .map(|(_, d)| d)
        .collect();
    assert_eq!(
        on_doc.iter().map(|d| codes(d)).collect::<Vec<_>>(),
        [["lsp-lint-incomplete"]],
        "{published:?}"
    );
    assert_eq!(
        uris_with(&published, code),
        [sandbox.uri("slopvac.toml")],
        "{published:?}"
    );
    session.finish();
}

/// A config that lists a plugin the lock lacks leaves the open document unchecked. The server
/// asks a client that offers dynamic registration to watch the lock. Once the lock gains the
/// entry and the watch reports the lock change, the plugin loads and its rule reports.
#[test]
fn heavy_a_lock_change_loads_the_plugins_again() {
    let sandbox = Sandbox::new();
    sandbox.install_acme();
    let full = sandbox.acme_lock();
    sandbox.write(".slopvac/plugins.lock", "schema_version = 3\n");
    let mut session = Session::start_with(
        &sandbox,
        &sandbox.project(),
        &json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
    );
    let lock = sandbox.project().join(".slopvac/plugins.lock");
    let registration = session.wait_for(|m| m["method"] == "client/registerCapability");
    assert!(
        watches(&registration, &lock.display().to_string()),
        "{registration}"
    );
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let before = session.diagnostics(&doc);
    assert_eq!(codes(&before), ["lsp-lint-incomplete"], "{before:?}");

    sandbox.write(".slopvac/plugins.lock", &full);
    session.notify(
        "workspace/didChangeWatchedFiles",
        &json!({"changes": [{"uri": sandbox.uri(".slopvac/plugins.lock"), "type": 2}]}),
    );
    let after = session.diagnostics(&doc);

    assert!(codes(&after).contains(&"acme:c.hit"), "{after:?}");
    session.finish();
}

/// A nested config that extends the project config and keeps its `plugins` list loads them
/// through the project's lock, as `slopvac lint` does, so a change of that lock, and of no
/// other file, loads them again for the nested config's documents: with the lock emptied,
/// the document reads as not linted and the plugin's finding is gone. The server runs outside
/// the project and only the nested document is open, so no other catalogue reads that lock.
#[test]
fn heavy_a_change_of_the_inherited_lock_loads_the_plugins_of_a_nested_config_again() {
    let sandbox = Sandbox::new();
    sandbox.install_acme();
    fs::create_dir_all(sandbox.project().join("sub")).unwrap();
    sandbox.write(
        "sub/slopvac.toml",
        "schema_version = 3\nextends = [\"../slopvac.toml\"]\n",
    );
    let mut session = Session::start_in(&sandbox, &sandbox.base);
    let doc = sandbox.uri("sub/doc.md");
    session.open(&doc, DOC);
    let before = session.diagnostics(&doc);
    assert!(codes(&before).contains(&"acme:c.hit"), "{before:?}");

    sandbox.write(".slopvac/plugins.lock", "schema_version = 3\n");
    session.notify(
        "workspace/didChangeWatchedFiles",
        &json!({"changes": [{"uri": sandbox.uri(".slopvac/plugins.lock"), "type": 2}]}),
    );
    // A document opened after the change is linted after the reload, so every publication
    // of the reload comes before its own.
    let second = sandbox.uri("sub/second.md");
    session.open(&second, DOC);
    let published = session.published_until(&second);
    let on_doc: Vec<Vec<&str>> = published
        .iter()
        .filter(|(uri, _)| *uri == doc)
        .map(|(_, d)| codes(d))
        .collect();
    assert_eq!(on_doc, [["lsp-lint-incomplete"]], "{published:?}");
    session.finish();
}

/// Pin `key` for namespace `acme` on [`SIGNED_REGISTRY`] through the binary.
fn pin(sandbox: &Sandbox, key: &signed_fixture::Key) {
    let file = sandbox.base.join("acme.pub");
    fs::write(
        &file,
        format!(
            "untrusted comment: test key\n{}\n",
            key.public().to_base64()
        ),
    )
    .unwrap();
    let out = sandbox
        .command()
        .args(["--offline", "plugins", "pin", "acme"])
        .arg(key.public().fingerprint())
        .arg("--key")
        .arg(&file)
        .args(["--registry", SIGNED_REGISTRY])
        .output_fenced()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Take every pin out of the sandbox's trust store, as a user who edits the store does.
fn remove_pins(sandbox: &Sandbox) {
    let file = sandbox.home().join("state/slopvac/trust.json");
    let mut store: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert!(
        store["pins"].as_array().is_some_and(|p| !p.is_empty()),
        "the store holds the pin: {store}"
    );
    store["pins"] = Value::Array(Vec::new());
    fs::write(&file, serde_json::to_vec(&store).unwrap()).unwrap();
}

/// A data plugin synced under a pinned key does not load in the language server once the user
/// removes the pin: the config shows `signature-invalid` and the document reads as not linted.
#[test]
fn the_language_server_refuses_an_entry_whose_signing_key_is_no_longer_pinned() {
    let sandbox = Sandbox::new();
    install_rulepack(&sandbox);
    remove_pins(&sandbox);

    let mut session = Session::start(&sandbox);
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let published = session.published_until(&doc);
    let (_, on_doc) = published.last().unwrap();
    assert_eq!(codes(on_doc), ["lsp-lint-incomplete"], "{published:?}");
    let config = sandbox.uri("slopvac.toml");
    let on_config: Vec<&str> = published
        .iter()
        .filter(|(uri, _)| *uri == config)
        .flat_map(|(_, d)| codes(d))
        .collect();

    assert_eq!(on_config, ["signature-invalid"], "{published:?}");
    session.finish();
}

/// A data plugin that loads under a pinned key stops loading once the user removes the pin
/// while the server runs: after the next reload the config shows `signature-invalid` and the
/// document reads as not linted.
#[test]
fn heavy_removing_the_pin_while_the_server_runs_refuses_the_entry_on_the_next_reload() {
    let sandbox = Sandbox::new();
    install_rulepack(&sandbox);
    let mut session = Session::start(&sandbox);
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let before = session.diagnostics(&doc);
    assert!(codes(&before).contains(&"rulepack:c.hit"), "{before:?}");

    remove_pins(&sandbox);
    session.notify(
        "textDocument/didSave",
        &json!({"textDocument": {"uri": sandbox.uri("slopvac.toml")}}),
    );
    let published = session.published_until(&doc);

    let (_, on_doc) = published.last().unwrap();
    assert_eq!(codes(on_doc), ["lsp-lint-incomplete"], "{published:?}");
    assert_eq!(
        uris_with(&published, "signature-invalid"),
        [sandbox.uri("slopvac.toml")],
        "{published:?}"
    );
    session.finish();
}

/// With the per-user state directory behind a link, a change that the client reports under the
/// real path of the trust record reloads too: removing the pin refuses the entry, and the
/// open document reads as not linted, with no config saved.
#[test]
fn heavy_a_trust_record_change_under_its_real_path_reloads() {
    let sandbox = Sandbox::new();
    let real = sandbox.base.join("real-state");
    fs::create_dir_all(&real).unwrap();
    fs::create_dir_all(sandbox.home()).unwrap();
    std::os::unix::fs::symlink(&real, sandbox.home().join("state")).unwrap();
    install_rulepack(&sandbox);
    let mut session = Session::start(&sandbox);
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let before = session.diagnostics(&doc);
    assert!(codes(&before).contains(&"rulepack:c.hit"), "{before:?}");

    remove_pins(&sandbox);
    let trust = real.join("slopvac/trust.json");
    assert!(trust.is_file(), "the record is under the real path");
    session.notify(
        "workspace/didChangeWatchedFiles",
        &json!({"changes": [{"uri": format!("file://{}", trust.display()), "type": 2}]}),
    );
    // A document opened after the change is linted after the reload, so every publication
    // of the reload comes before its own.
    let second = sandbox.uri("second.md");
    session.open(&second, DOC);
    let published = session.published_until(&second);

    let on_doc: Vec<&Vec<Value>> = published
        .iter()
        .filter(|(uri, _)| *uri == doc)
        .map(|(_, d)| d)
        .collect();
    assert_eq!(
        on_doc.iter().map(|d| codes(d)).collect::<Vec<_>>(),
        [["lsp-lint-incomplete"]],
        "{published:?}"
    );
    assert_eq!(
        uris_with(&published, "signature-invalid"),
        [sandbox.uri("slopvac.toml")],
        "{published:?}"
    );
    session.finish();
}

/// With the trust record itself a relative link out of a linked state directory, deleting the
/// file it points to, reported under its real path, reloads: the server watched that name, and
/// the open document reads as not linted, with no config saved. The link points from the
/// directory it is in on disk, so `..` leaves the real state directory, not the link. A link
/// inside the target is followed before the `..` after it, as the kernel resolves it.
#[rstest::rstest]
#[case::parent_link("../pins.json", None, "real/pins.json")]
#[case::link_in_target("dirlink/../pins.json", Some("elsewhere/sub"), "elsewhere/pins.json")]
fn nightly_a_deleted_target_of_a_linked_trust_record_reloads(
    #[case] link: &str,
    #[case] dirlink: Option<&str>,
    #[case] target: &str,
) {
    let sandbox = Sandbox::new();
    install_rulepack(&sandbox);
    let state = sandbox.home().join("state/slopvac");
    let real = sandbox.base.join("real/slopvac");
    fs::create_dir_all(real.parent().unwrap()).unwrap();
    fs::rename(&state, &real).unwrap();
    std::os::unix::fs::symlink(&real, &state).unwrap();
    if let Some(dirlink) = dirlink {
        fs::create_dir_all(sandbox.base.join(dirlink)).unwrap();
        std::os::unix::fs::symlink(sandbox.base.join(dirlink), real.join("dirlink")).unwrap();
    }
    let target = sandbox.base.join(target);
    fs::rename(real.join("trust.json"), &target).unwrap();
    std::os::unix::fs::symlink(link, real.join("trust.json")).unwrap();
    assert!(state.join("trust.json").is_file(), "the link resolves");
    let mut session = Session::start(&sandbox);
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let before = session.diagnostics(&doc);
    assert!(codes(&before).contains(&"rulepack:c.hit"), "{before:?}");

    let saved = fs::read(&target).unwrap();
    fs::remove_file(&target).unwrap();
    session.notify(
        "workspace/didChangeWatchedFiles",
        &json!({"changes": [{"uri": format!("file://{}", target.display()), "type": 3}]}),
    );
    // A document opened after the change is linted after the reload, so every publication
    // of the reload comes before its own.
    let second = sandbox.uri("second.md");
    session.open(&second, DOC);
    let published = session.published_until(&second);

    let on_doc: Vec<&Vec<Value>> = published
        .iter()
        .filter(|(uri, _)| *uri == doc)
        .map(|(_, d)| d)
        .collect();
    assert_eq!(
        on_doc.iter().map(|d| codes(d)).collect::<Vec<_>>(),
        [["lsp-lint-incomplete"]],
        "{published:?}"
    );

    // Restoring the file, reported by its creation alone, reloads too: the server still
    // watches the name the link points to while the link dangles.
    fs::write(&target, saved).unwrap();
    session.notify(
        "workspace/didChangeWatchedFiles",
        &json!({"changes": [{"uri": format!("file://{}", target.display()), "type": 1}]}),
    );
    let third = sandbox.uri("third.md");
    session.open(&third, DOC);
    let published = session.published_until(&third);
    let last = published
        .iter()
        .rev()
        .find(|(uri, _)| *uri == doc)
        .map(|(_, d)| d);
    assert!(
        last.is_some_and(|d| codes(d).contains(&"rulepack:c.hit")),
        "{published:?}"
    );
    session.finish();
}

/// With the trust record a relative link through a link in its own directory
/// (`trust.json -> dirlink/../pins.json`), the server asks to watch the inner link and the
/// file it leads to. Pointing that inner link at another directory changes the record, and a
/// change the client reports under the inner link reloads: the record that `dirlink` leads to
/// now holds no pin, so the open document reads as not linted, and the new registration
/// watches the file the record now names in place of the old one.
#[test]
fn retargeting_a_link_that_the_trust_link_goes_through_reloads() {
    let sandbox = Sandbox::new();
    install_rulepack(&sandbox);
    let state = sandbox.home().join("state/slopvac");
    fs::create_dir_all(sandbox.base.join("elsewhere/sub")).unwrap();
    fs::create_dir_all(sandbox.base.join("other/sub")).unwrap();
    let dirlink = state.join("dirlink");
    std::os::unix::fs::symlink(sandbox.base.join("elsewhere/sub"), &dirlink).unwrap();
    fs::rename(
        state.join("trust.json"),
        sandbox.base.join("elsewhere/pins.json"),
    )
    .unwrap();
    std::os::unix::fs::symlink("dirlink/../pins.json", state.join("trust.json")).unwrap();
    assert!(state.join("trust.json").is_file(), "the link resolves");
    let old = sandbox
        .base
        .join("elsewhere/pins.json")
        .display()
        .to_string();
    let new = sandbox.base.join("other/pins.json").display().to_string();
    let (mut session, registration) = Session::watching(&sandbox);
    assert!(
        watches(&registration, &dirlink.display().to_string()),
        "{registration}"
    );
    assert!(watches(&registration, &old), "{registration}");
    assert!(!watches(&registration, &new), "{registration}");
    // The client takes the watch, so the lint trusts it to report each change.
    session.respond(&registration);
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let before = session.diagnostics(&doc);
    assert!(codes(&before).contains(&"rulepack:c.hit"), "{before:?}");

    // `other` holds no `pins.json`, so the record is gone once `dirlink` leads there.
    fs::remove_file(&dirlink).unwrap();
    std::os::unix::fs::symlink(sandbox.base.join("other/sub"), &dirlink).unwrap();
    session.notify(
        "workspace/didChangeWatchedFiles",
        &json!({"changes": [{"uri": format!("file://{}", dirlink.display()), "type": 2}]}),
    );
    // A document opened after the change is linted after the reload, so every publication
    // and request of the reload comes before its own.
    let second = sandbox.uri("second.md");
    session.open(&second, DOC);
    let frames = session.frames_until(&second);
    let published = publications(&frames);

    assert_eq!(
        codes_on(&published, &doc),
        [["lsp-lint-incomplete"]],
        "{published:?}"
    );
    assert_replaced(&frames, &registration, &new, &old);
    session.finish();
}

/// With the per-user state directory itself a link and the records under it plain files, the
/// server asks to watch that link. Pointing it, by one rename, at a state directory whose
/// provenance floor refuses the plugin, and reporting only the change of the link, reloads:
/// the open document reads as not linted, the refusal shows on the config, and the new
/// registration watches the records of the new directory in place of the old ones.
///
/// PR-justified: about 1.3 s (a data plugin is synced and trusted through the CLI before the
/// server starts). Only the built server shows that the registration a real client receives
/// names the state-directory link, and a PR that changes the watch list must catch a stale
/// plugin decision before merge.
#[test]
fn retargeting_a_linked_state_directory_reloads_under_the_new_records() {
    let sandbox = Sandbox::new();
    sandbox.install_acme();
    let state = sandbox.home().join("state/slopvac");
    let one = sandbox.base.join("state-one");
    let two = sandbox.base.join("state-two");
    fs::rename(&state, &one).unwrap();
    copy_tree(&one, &two);
    fs::write(two.join("provenance.json"), acme_floor(&sandbox)).unwrap();
    std::os::unix::fs::symlink(&one, &state).unwrap();
    let old = one.join("provenance.json").display().to_string();
    let new = two.join("provenance.json").display().to_string();
    let (mut session, registration) = Session::watching(&sandbox);
    assert!(
        watches(&registration, &state.display().to_string()),
        "{registration}"
    );
    assert!(watches(&registration, &old), "{registration}");
    // The client takes the watch, so the lint trusts it to report each change.
    session.respond(&registration);
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let before = session.diagnostics(&doc);
    assert!(codes(&before).contains(&"acme:c.hit"), "{before:?}");

    let next = sandbox.home().join("state/slopvac.next");
    std::os::unix::fs::symlink(&two, &next).unwrap();
    fs::rename(&next, &state).unwrap();
    session.notify(
        "workspace/didChangeWatchedFiles",
        &json!({"changes": [{"uri": format!("file://{}", state.display()), "type": 2}]}),
    );
    let second = sandbox.uri("second.md");
    session.open(&second, DOC);
    let frames = session.frames_until(&second);
    let published = publications(&frames);

    assert_eq!(
        codes_on(&published, &doc),
        [["lsp-lint-incomplete"]],
        "{published:?}"
    );
    assert_eq!(
        uris_with(&published, "lock-provenance-downgrade"),
        [sandbox.uri("slopvac.toml")],
        "{published:?}"
    );
    assert_replaced(&frames, &registration, &new, &old);
    session.finish();
}

/// With `XDG_STATE_HOME` an absolute path through a link and `..` (`statelink/../state`), the
/// plugin load reads the records where the kernel resolves that path: beside the target of the
/// link, not beside the link. The server watches them there, so a provenance floor recorded
/// in that directory, reported under its physical path alone, refuses the plugin on the next
/// lint, with the refusal on the config.
///
/// PR-justified: about 1.3 s (a data plugin is synced and trusted through the CLI before the
/// server starts). Only the built server reads `XDG_STATE_HOME` as the plugin load does, so
/// only it shows that the watch and the read resolve the link and `..` alike; a PR that changes
/// either must catch an unwatched record before merge.
#[test]
fn a_state_home_through_a_link_and_dot_dot_watches_the_records_the_load_reads() {
    let sandbox = Sandbox::new();
    sandbox.install_acme();
    let elsewhere = sandbox.base.join("elsewhere");
    fs::create_dir_all(elsewhere.join("deep")).unwrap();
    fs::rename(sandbox.home().join("state"), elsewhere.join("state")).unwrap();
    std::os::unix::fs::symlink(elsewhere.join("deep"), sandbox.home().join("statelink")).unwrap();
    let floor = elsewhere.join("state/slopvac/provenance.json");
    let mut cmd = sandbox.command();
    cmd.env("XDG_STATE_HOME", sandbox.home().join("statelink/../state"));
    let (mut session, registration) = Session::watching_by(cmd);
    assert!(
        watches(&registration, &floor.display().to_string()),
        "{registration}"
    );
    // The client takes the watch, so the lint trusts it to report each change.
    session.respond(&registration);
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let before = session.diagnostics(&doc);
    assert!(codes(&before).contains(&"acme:c.hit"), "{before:?}");

    fs::write(&floor, acme_floor(&sandbox)).unwrap();
    session.notify(
        "workspace/didChangeWatchedFiles",
        &json!({"changes": [{"uri": format!("file://{}", floor.display()), "type": 1}]}),
    );
    let second = sandbox.uri("second.md");
    session.open(&second, DOC);
    let published = session.published_until(&second);

    assert_eq!(
        codes_on(&published, &doc),
        [["lsp-lint-incomplete"]],
        "{published:?}"
    );
    assert_eq!(
        uris_with(&published, "lock-provenance-downgrade"),
        [sandbox.uri("slopvac.toml")],
        "{published:?}"
    );
    session.finish();
}

/// A registration covers a change only once the client took it. A provenance floor recorded
/// after startup loaded the plugin, and before the client answered the registration, sends no
/// event. Until the answer, a lint checks what the cached catalogue read against the disk, so
/// the first lint, before the answer, refuses the plugin. The answer makes the server check
/// the files it watches, and a lint after it refuses the plugin too.
///
/// PR-justified: about 1.4 s (a data plugin is synced and trusted through the CLI before the
/// server starts). The refusal before the client's answer is a trust boundary of the server
/// over the real protocol, and a PR that changes watch coverage must catch a plugin that loads
/// against a newer floor before merge.
#[test]
fn a_floor_recorded_before_the_client_takes_the_watch_refuses_the_plugin_on_the_first_lint() {
    let sandbox = Sandbox::new();
    sandbox.install_acme();
    let (mut session, registration) = Session::watching(&sandbox);
    let floor = sandbox.home().join("state/slopvac/provenance.json");
    assert!(
        watches(&registration, &floor.display().to_string()),
        "{registration}"
    );
    replace(&floor, &acme_floor(&sandbox));
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let published = session.published_until(&doc);
    assert_eq!(
        codes_on(&published, &doc),
        [["lsp-lint-incomplete"]],
        "{published:?}"
    );
    // The worker shows the refusal on the config after the batch of that lint, so the
    // publications are collected up to a document it lints in a later batch.
    let marker = sandbox.uri("marker.md");
    session.open(&marker, DOC);
    let published = session.published_until(&marker);
    assert_eq!(
        uris_with(&published, "lock-provenance-downgrade"),
        [sandbox.uri("slopvac.toml")],
        "{published:?}"
    );

    session.respond(&registration);
    let second = sandbox.uri("second.md");
    session.open(&second, DOC);
    let published = session.published_until(&second);
    assert_eq!(
        codes_on(&published, &second),
        [["lsp-lint-incomplete"]],
        "{published:?}"
    );
    session.finish();
}

/// A replacement registration covers nothing until the client acknowledges it, and the one it
/// replaces covers nothing once the server asks to remove it: the client may drop the old
/// watch before it takes the new one. A floor recorded in that gap sends no event, so the
/// next lint checks the cached catalogue against the disk and refuses the plugin.
///
/// PR-justified: about 1.5 s (a data plugin is synced and trusted through the CLI before the
/// server starts). Only the real protocol orders the replacement, the removal and the client's
/// answers as a client sends them, and a PR that changes watch coverage must catch a plugin
/// that loads in that gap before merge.
#[test]
fn a_floor_recorded_while_a_replacement_watch_is_pending_refuses_the_plugin() {
    let sandbox = Sandbox::new();
    sandbox.install_acme();
    fs::create_dir_all(sandbox.project().join("sub")).unwrap();
    sandbox.write("sub/slopvac.toml", "schema_version = 3\n");
    let (mut session, registration) = Session::watching(&sandbox);
    let floor = sandbox.home().join("state/slopvac/provenance.json");
    assert!(
        watches(&registration, &floor.display().to_string()),
        "{registration}"
    );
    session.respond(&registration);
    // The nested config joins the watch list, so the server replaces the registration.
    let nested = sandbox.uri("sub/doc.md");
    session.open(&nested, DOC);
    let replacement = session.wait_for(|m| m["method"] == "client/registerCapability");
    let removal = session.wait_for(|m| m["method"] == "client/unregisterCapability");
    assert_eq!(
        removal["params"]["unregisterations"][0]["id"],
        registration["params"]["registrations"][0]["id"],
        "{removal}"
    );
    // The client removes the old watch first and holds the replacement.
    session.respond(&removal);
    replace(&floor, &acme_floor(&sandbox));
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let published = session.published_until(&doc);
    assert_eq!(
        codes_on(&published, &doc),
        [["lsp-lint-incomplete"]],
        "{published:?}"
    );
    session.respond(&replacement);
    session.finish();
}

/// A refused plugin load that shows on the config clears once the catalogue of that config
/// loads again, also when no event reported the repair: the lint that rebuilds the catalogue
/// clears the diagnostic on the config, as a reload would (config.md, section 2.2).
///
/// PR-justified: about 1.5 s (a data plugin is synced and trusted through the CLI before the
/// server starts). Only the built server publishes the clear on the config to the client, and
/// a PR that changes the failure queue must catch a refusal that outlives its repair before
/// merge.
#[test]
fn a_refusal_repaired_with_no_event_clears_on_the_config_at_the_next_lint() {
    let sandbox = Sandbox::new();
    sandbox.install_acme();
    let floor = sandbox.home().join("state/slopvac/provenance.json");
    let recorded = fs::read_to_string(&floor).ok();
    let mut session = Session::start(&sandbox);
    replace(&floor, &acme_floor(&sandbox));
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let published = session.published_until(&doc);
    assert_eq!(
        codes_on(&published, &doc),
        [["lsp-lint-incomplete"]],
        "{published:?}"
    );
    let config = sandbox.uri("slopvac.toml");
    let marker = sandbox.uri("marker.md");
    session.open(&marker, DOC);
    let published = session.published_until(&marker);
    assert_eq!(
        uris_with(&published, "lock-provenance-downgrade"),
        [config.as_str()],
        "{published:?}"
    );

    match recorded {
        Some(text) => replace(&floor, &text),
        None => fs::remove_file(&floor).unwrap(),
    }
    let second = sandbox.uri("second.md");
    session.open(&second, DOC);
    let published = session.published_until(&second);
    assert_eq!(
        codes_on(&published, &second),
        [["acme:c.hit"]],
        "{published:?}"
    );
    // The clear on the config follows the batch of that lint.
    let barrier = sandbox.uri("barrier.md");
    session.open(&barrier, DOC);
    let published = session.published_until(&barrier);
    assert_eq!(
        codes_on(&published, &config),
        [Vec::<&str>::new()],
        "{published:?}"
    );
    session.finish();
}

/// Publish data plugin `rulepack`, signed with the primary key for namespace `acme`, into the
/// sandbox's store, pin that key, sync, list the plugin in the config and write `doc.md`. Its
/// rule `rulepack:c.hit` matches [`WORD`].
fn install_rulepack(sandbox: &Sandbox) {
    let key = signed_fixture::Key::primary();
    let manifest = "schema_version = 3\nid = \"rulepack\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
        kind = \"data\"\n\n[provides]\ncategories = [\"categories/c.json\"]\n";
    let category = category();
    let published = signed_fixture::publish(
        &key,
        "acme",
        "rulepack",
        "1.0.0",
        SIGNED_NOT_BEFORE,
        &[
            ("slopvac-plugin.toml", manifest.as_bytes()),
            ("categories/c.json", category.as_bytes()),
        ],
    );
    published.cache_into(&sandbox.home().join("data/slopvac"));
    sandbox.write(
        ".slopvac/plugins.lock",
        &format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"rulepack\"\nkind = \"data\"\n\
             version = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"oci://{SIGNED_REGISTRY}/acme/rulepack:1.0.0\"\ndigest = \"{}\"\n\n\
             [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{SIGNED_NOT_BEFORE}\"\n",
            published.digest, published.key_id
        ),
    );
    pin(sandbox, &key);
    sandbox.ok(&["--offline", "plugins", "sync"]);
    sandbox.ok(&["--offline", "plugins", "trust", "rulepack"]);
    sandbox.write(
        "slopvac.toml",
        &format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"rulepack\"\n\
             source = \"oci://{SIGNED_REGISTRY}/acme/rulepack:1.0.0\"\n"
        ),
    );
    sandbox.write("doc.md", DOC);
}

/// A refused plugin load shows on the config of the open document, the config that lists the
/// plugin, wherever the server runs: here in a folder outside the project that has no config.
/// The document reads as not linted.
#[test]
fn a_refused_load_shows_on_the_config_of_the_open_document_wherever_the_server_runs() {
    let sandbox = Sandbox::new();
    sandbox.write("slopvac.toml", CONFIG);
    sandbox.write(
        ".slopvac/plugins.lock",
        "schema_version = 3\nplugins = []\n",
    );
    sandbox.write("doc.md", DOC);
    let elsewhere = sandbox.base.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();

    let mut session = Session::start_in(&sandbox, &elsewhere);
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let on_doc = session.diagnostics(&doc);
    // The failure of a config that linting found follows the document's diagnostics.
    let on_config = session.diagnostics(&sandbox.uri("slopvac.toml"));

    assert_eq!(codes(&on_doc), ["lsp-lint-incomplete"], "{on_doc:?}");
    assert_eq!(codes(&on_config), ["plugin-not-locked"], "{on_config:?}");
    session.finish();
}

/// Two open documents under two configs each get the rules of their own config, whatever the
/// folder the server runs in: the document under the config that lists `acme` gets its rule,
/// and the one under a config that lists no plugin does not. An edit that takes `acme` out of
/// its config's list takes the rule away on the next diagnostics, with no restart, and leaves
/// the other document as it was.
#[test]
fn heavy_two_documents_under_two_configs_get_the_rules_of_each_config() {
    let sandbox = Sandbox::new();
    sandbox.install_acme();
    let other = sandbox.base.join("other");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("slopvac.toml"), "schema_version = 3\n").unwrap();
    fs::write(other.join("doc.md"), CORE_DOC).unwrap();

    let mut session = Session::start_in(&sandbox, &sandbox.base);
    let doc = sandbox.uri("doc.md");
    let other_doc = format!("file://{}", other.join("doc.md").display());
    session.open(&doc, CORE_DOC);
    let listed = session.diagnostics(&doc);
    session.open(&other_doc, CORE_DOC);
    let unlisted = session.diagnostics(&other_doc);
    assert!(codes(&listed).contains(&"acme:c.hit"), "{listed:?}");
    assert!(!codes(&unlisted).contains(&"acme:c.hit"), "{unlisted:?}");
    assert!(codes(&unlisted).contains(&CORE_HIT), "{unlisted:?}");

    sandbox.write("slopvac.toml", "schema_version = 3\n");
    session.notify(
        "textDocument/didSave",
        &json!({"textDocument": {"uri": sandbox.uri("slopvac.toml")}}),
    );
    let published = session.published_until(&doc);
    let (_, after) = published.last().unwrap();
    assert!(!codes(after).contains(&"acme:c.hit"), "{published:?}");
    assert!(codes(after).contains(&CORE_HIT), "{published:?}");
    // A save of the other config's sibling leaves the other document as it was: a reload
    // lints it again, with the findings it had.
    let sibling = published
        .iter()
        .find(|(uri, _)| *uri == other_doc)
        .map_or_else(|| session.diagnostics(&other_doc), |(_, d)| d.clone());
    assert_eq!(codes(&sibling), codes(&unlisted), "{sibling:?}");
    session.finish();
}

/// A nested config that does not extend the project config loads its own plugin set, as
/// `slopvac lint` does for its files: the project config's `acme` reaches the document under
/// the project config and not the one under the nested config, which lists no plugin.
#[test]
fn heavy_a_nested_config_takes_its_own_plugin_set_not_the_project_config_one() {
    let sandbox = Sandbox::new();
    sandbox.install_acme();
    fs::create_dir_all(sandbox.project().join("sub")).unwrap();
    sandbox.write("sub/slopvac.toml", "schema_version = 3\n");
    sandbox.write("sub/doc.md", CORE_DOC);
    let out = sandbox
        .command()
        .args(["lint", "--format", "json", "sub/doc.md"])
        .output_fenced()
        .unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let lint_rules: Vec<&str> = report["documents"][0]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["rule_id"].as_str())
        .collect();
    assert!(!lint_rules.contains(&"acme:c.hit"), "{report}");
    assert!(lint_rules.contains(&CORE_HIT), "{report}");

    let mut session = Session::start(&sandbox);
    let top = sandbox.uri("doc.md");
    let nested = sandbox.uri("sub/doc.md");
    session.open(&top, DOC);
    let on_top = session.diagnostics(&top);
    session.open(&nested, CORE_DOC);
    let on_nested = session.diagnostics(&nested);

    assert!(codes(&on_top).contains(&"acme:c.hit"), "{on_top:?}");
    assert!(!codes(&on_nested).contains(&"acme:c.hit"), "{on_nested:?}");
    assert!(codes(&on_nested).contains(&CORE_HIT), "{on_nested:?}");
    session.finish();
}

/// A refused plugin load shows on the file that sets `plugins`, also when the project config
/// takes the list from a file it extends, inside the project or outside it.
#[rstest::rstest]
#[case::inside_the_project("config/base.toml", "project/config/base.toml")]
#[case::outside_the_project("../shared/base.toml", "shared/base.toml")]
fn a_refused_load_shows_on_the_extended_file_that_lists_the_plugin(
    #[case] base: &str,
    #[case] shown: &str,
) {
    let sandbox = Sandbox::new();
    let file = sandbox.project().join(base);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, CONFIG).unwrap();
    sandbox.write(
        "slopvac.toml",
        &format!("schema_version = 3\nextends = [\"{base}\"]\n"),
    );
    sandbox.write(
        ".slopvac/plugins.lock",
        "schema_version = 3\nplugins = []\n",
    );
    sandbox.write("doc.md", DOC);

    let mut session = Session::start(&sandbox);
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let published = session.published_until(&doc);

    assert_eq!(
        uris_with(&published, "plugin-not-locked"),
        [format!("file://{}", sandbox.base.join(shown).display())],
        "{published:?}"
    );
    session.finish();
}

/// When the project config replaces the `plugins` list of a file it extends, a refused load
/// shows on the project config, whose list wins, and not on the extended file.
#[test]
fn a_refused_load_shows_on_the_file_whose_plugins_list_replaces_the_extended_one() {
    let sandbox = Sandbox::new();
    fs::create_dir_all(sandbox.project().join("config")).unwrap();
    sandbox.write(
        "config/base.toml",
        "schema_version = 3\n\n[[plugins]]\nid = \"other\"\nsource = \"dist/other.tar.gz\"\n",
    );
    sandbox.write(
        "slopvac.toml",
        "schema_version = 3\nextends = [\"config/base.toml\"]\n\n[[plugins]]\nid = \"acme\"\n\
         source = \"dist/acme.tar.gz\"\n",
    );
    sandbox.write(
        ".slopvac/plugins.lock",
        "schema_version = 3\nplugins = []\n",
    );
    sandbox.write("doc.md", DOC);

    let mut session = Session::start(&sandbox);
    let doc = sandbox.uri("doc.md");
    session.open(&doc, DOC);
    let published = session.published_until(&doc);

    assert_eq!(
        uris_with(&published, "plugin-not-locked"),
        [sandbox.uri("slopvac.toml")],
        "{published:?}"
    );
    session.finish();
}
