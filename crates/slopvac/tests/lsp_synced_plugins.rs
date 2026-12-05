//! `slopvac lsp` with the plugins the project config lists: the language server loads them from
//! the lock and the plugin store as `slopvac lint` does, and loads them again when the config or
//! the lock changes (config.md, section 1.3.1).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

#[path = "../../slopvac-plugins/tests/signed_fixture/mod.rs"]
mod signed_fixture;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use serde_json::{Value, json};

/// A word no core rule matches, so a finding on it comes from the plugin.
const WORD: &str = "zorbleflux";
/// The document: [`WORD`] sits on line 3 (zero-based line 2), at columns 3 to 12.
const DOC: &str = "# Title\n\nA zorbleflux here.\n";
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

/// A `.tar.gz` of `files`.
fn targz<T: AsRef<[u8]>>(files: &[(&str, T)]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for (name, data) in files {
        let data = data.as_ref();
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, name, data).unwrap();
    }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&tar.into_inner().unwrap()).unwrap();
    gz.finish().unwrap()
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
        let out = self.command().args(args).output().unwrap();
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
        self.write("doc.md", DOC);
    }

    /// `slopvac lint --format json doc.md`: every finding of the run.
    fn lint_findings(&self) -> Vec<Value> {
        let out = self
            .command()
            .args(["lint", "--format", "json", "doc.md"])
            .output()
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
    child: Child,
    stdin: ChildStdin,
    frames: Receiver<Value>,
    next_id: u64,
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
        let mut child = sandbox
            .command()
            .current_dir(dir)
            .arg("lsp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, frames) = channel();
        // A frame that cannot be read ends the thread, which closes the channel, and the
        // waiting test then fails with "the server closed its output".
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut length = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let line = line.trim_end();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(n) = line.strip_prefix("Content-Length: ") {
                        length = n.parse::<usize>().ok();
                    }
                }
                let Some(length) = length else { return };
                let mut body = vec![0; length];
                if reader.read_exact(&mut body).is_err() {
                    return;
                }
                let Ok(value) = serde_json::from_slice(&body) else {
                    return;
                };
                if tx.send(value).is_err() {
                    return;
                }
            }
        });
        let mut session = Self {
            child,
            stdin,
            frames,
            next_id: 0,
        };
        session.request(
            "initialize",
            &json!({"processId": null, "rootUri": null, "capabilities": capabilities}),
        );
        session.notify("initialized", &json!({}));
        session
    }

    fn send(&mut self, body: &Value) {
        let text = body.to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{text}", text.len()).unwrap();
        self.stdin.flush().unwrap();
    }

    fn notify(&mut self, method: &str, params: &Value) {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn request(&mut self, method: &str, params: &Value) {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        self.wait_for(|m| m["id"] == id);
    }

    /// The next frame that satisfies `pred`; earlier frames are dropped.
    fn wait_for(&self, pred: impl Fn(&Value) -> bool) -> Value {
        loop {
            match self.frames.recv_timeout(WAIT) {
                Ok(frame) if pred(&frame) => return frame,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => panic!("no matching message in {WAIT:?}"),
                Err(RecvTimeoutError::Disconnected) => panic!("the server closed its output"),
            }
        }
    }

    fn open(&mut self, uri: &str, text: &str) {
        self.notify(
            "textDocument/didOpen",
            &json!({"textDocument": {"uri": uri, "languageId": "markdown", "version": 1, "text": text}}),
        );
    }

    /// The diagnostics of the next `publishDiagnostics` for `uri`.
    fn diagnostics(&self, uri: &str) -> Vec<Value> {
        self.published_until(uri)
            .pop()
            .map(|(_, d)| d)
            .unwrap_or_default()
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

    fn finish(mut self) {
        self.request("shutdown", &Value::Null);
        self.notify("exit", &Value::Null);
        assert!(self.child.wait().unwrap().success());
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

/// The language server reports a synced plugin's rule under the id and at the place where
/// `slopvac lint` reports it.
#[test]
fn a_synced_plugin_rule_reaches_the_language_server_as_it_reaches_lint() {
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
fn a_synced_plugin_term_reaches_the_language_server_as_it_reaches_lint() {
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
fn a_terms_file_that_is_not_utf_8_in_an_unlisted_dependency_leaves_the_language_server_running() {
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
fn a_config_that_starts_listing_a_plugin_brings_its_rule_to_the_open_document() {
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

/// A config that lists a plugin the lock lacks leaves the open document unchecked. The server
/// asks a client that offers dynamic registration to watch the lock. Once the lock gains the
/// entry and the watch reports the lock change, the plugin loads and its rule reports.
#[test]
fn a_lock_change_loads_the_plugins_again() {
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
        .output()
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
fn removing_the_pin_while_the_server_runs_refuses_the_entry_on_the_next_reload() {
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
    sandbox.write(
        "slopvac.toml",
        &format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"rulepack\"\n\
             source = \"oci://{SIGNED_REGISTRY}/acme/rulepack:1.0.0\"\n"
        ),
    );
    sandbox.write("doc.md", DOC);
}

/// A server started in a subdirectory of the project shows a refused plugin load on the root
/// config, the config that lists the plugin, and not on a `slopvac.toml` in the directory it
/// started in, which does not exist (config.md, section 2.2).
#[test]
fn a_refused_load_shows_on_the_root_config_when_the_server_starts_in_a_subdirectory() {
    let sandbox = Sandbox::new();
    sandbox.write("slopvac.toml", CONFIG);
    sandbox.write(
        ".slopvac/plugins.lock",
        "schema_version = 3\nplugins = []\n",
    );
    fs::create_dir_all(sandbox.project().join("sub")).unwrap();
    sandbox.write("sub/doc.md", DOC);

    let mut session = Session::start_in(&sandbox, &sandbox.project().join("sub"));
    let doc = sandbox.uri("sub/doc.md");
    session.open(&doc, DOC);
    let published = session.published_until(&doc);

    assert_eq!(
        uris_with(&published, "plugin-not-locked"),
        [sandbox.uri("slopvac.toml")],
        "{published:?}"
    );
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
