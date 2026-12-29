//! `slopvac plugins build` through the installed binary: the layout and statement it writes,
//! that the same files always give the same bytes, and the codes of its refusals
//! (plugins.md, section 8).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use serde_json::Value;
#[cfg(unix)]
use slopvac_fs::fork_fence::FencedCommand as _;
use snapbox::cmd::{Command, cargo_bin};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::wheel_fixture;

const TO: &str = "oci://ghcr.io/acme/slopvac-acme";
const KEY_ID: &str = "0123456789abcdef";
/// 2023-11-14T22:13:20Z.
const EPOCH: &str = "1700000000";

/// A working directory and per-user directories that belong to one test.
struct Sandbox {
    dir: tempfile::TempDir,
}

/// What one run of the binary gave.
struct Ran {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Ran {
    fn code(self, want: i32) -> Self {
        assert_eq!(
            self.code,
            Some(want),
            "stdout:\n{}\nstderr:\n{}",
            self.out,
            self.err
        );
        self
    }

    fn stdout_has(self, needle: &str) -> Self {
        assert!(self.out.contains(needle), "{needle:?} not in\n{}", self.out);
        self
    }

    fn stderr_starts(self, prefix: &str) -> Self {
        assert!(
            self.err.starts_with(prefix),
            "{prefix:?} does not start\n{}",
            self.err
        );
        self
    }

    fn stderr_has(self, needle: &str) -> Self {
        assert!(self.err.contains(needle), "{needle:?} not in\n{}", self.err);
        self
    }
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("work")).unwrap();
        Self { dir }
    }

    fn work(&self) -> PathBuf {
        self.dir.path().join("work")
    }

    fn plugins(&self, epoch: Option<&str>, args: &[&str]) -> Ran {
        let home = self.dir.path().join("home");
        let mut cmd = Command::new(cargo_bin!("slopvac"))
            .current_dir(self.work())
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("NO_COLOR", "1")
            .timeout(Duration::from_secs(60));
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "SLOPVAC_TRUST",
            "CI",
            "SOURCE_DATE_EPOCH",
        ] {
            cmd = cmd.env_remove(var);
        }
        if let Some(epoch) = epoch {
            cmd = cmd.env("SOURCE_DATE_EPOCH", epoch);
        }
        let assert = cmd.arg("plugins").args(args).assert();
        let output = assert.get_output();
        Ran {
            code: output.status.code(),
            out: String::from_utf8_lossy(&output.stdout).into_owned(),
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    /// A plugin made by `plugins new` at `work/<name>`.
    fn new_plugin(&self, name: &str) -> PathBuf {
        self.plugins(None, &["new", name]).code(0);
        self.work().join(name)
    }

    fn build(&self, plugin: &str) -> Ran {
        self.plugins(
            Some(EPOCH),
            &["build", plugin, "--to", TO, "--key-id", KEY_ID],
        )
    }
}

/// Every file under `dir`, by relative path.
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path.strip_prefix(root).unwrap().to_string_lossy().into();
                out.insert(rel, fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

/// Replace `from` with `to` in the file at `path`, which must hold `from`.
fn edit(path: &Path, from: &str, to: &str) {
    let text = fs::read_to_string(path).unwrap();
    assert!(text.contains(from), "{from:?} not in\n{text}");
    fs::write(path, text.replacen(from, to, 1)).unwrap();
}

fn sha256(bytes: &[u8]) -> String {
    slopvac_plugins::oci::Digest::of(bytes).to_string()
}

fn blob(layout: &Path, digest: &str) -> Vec<u8> {
    let hex = digest.strip_prefix("sha256:").unwrap();
    fs::read(layout.join("blobs/sha256").join(hex)).unwrap()
}

/// The files of the pack layer that the build wrote into `plugin`, by path.
fn layer_files(plugin: &Path) -> BTreeMap<String, Vec<u8>> {
    let layout = plugin.join("target/plugin");
    let index = json(&layout.join("index.json"));
    let manifest: Value = serde_json::from_slice(&blob(
        &layout,
        index["manifests"][0]["digest"].as_str().unwrap(),
    ))
    .unwrap();
    let layer = blob(&layout, manifest["layers"][0]["digest"].as_str().unwrap());
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(layer.as_slice()));
    let mut seen = BTreeMap::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry.path().unwrap().to_string_lossy().into_owned();
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut entry, &mut bytes).unwrap();
        seen.insert(path, bytes);
    }
    seen
}

/// Make the plugin a code plugin whose `[plugin]` table holds `table`.
fn make_code(plugin: &Path, table: &str) {
    let manifest = plugin.join("slopvac-plugin.toml");
    edit(&manifest, "kind = \"data\"", "kind = \"code\"");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, format!("{text}\n[plugin]\nnetwork = false\nhooks = []\nfeatures = {{ required = [], optional = [] }}\n{table}")).unwrap();
}

#[test]
fn build_packs_a_command_at_the_plugin_root() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    make_code(&plugin, "command = \"run\"\n");
    fs::write(plugin.join("run"), "#!/bin/sh\n").unwrap();
    sandbox.build("acme").code(0);
    assert_eq!(
        layer_files(&plugin).get("run").map(Vec::as_slice),
        Some(&b"#!/bin/sh\n"[..])
    );
}

/// The SDK's fence-tagger example is what the guides tell an author to build, so a build of a
/// copy of it must succeed (bead slopvac-8l4.17.5: its command was `python`, a program that no
/// file of the plugin holds, so `validate` passed and `build` gave `plugin-input-missing`).
#[test]
fn build_packs_the_sdk_fence_tagger_example() {
    let sandbox = Sandbox::new();
    let example = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/slopvac-plugin/examples/fence-tagger");
    let plugin = sandbox.work().join("fence-tagger");
    fs::create_dir_all(&plugin).unwrap();
    for entry in fs::read_dir(&example).unwrap() {
        let entry = entry.unwrap();
        // A test run of the example can leave a `__pycache__` beside its files.
        if !entry.file_type().unwrap().is_file() {
            continue;
        }
        fs::copy(entry.path(), plugin.join(entry.file_name())).unwrap();
    }
    sandbox.plugins(None, &["validate", "fence-tagger"]).code(0);
    sandbox.build("fence-tagger").code(0);
    assert!(layer_files(&plugin).contains_key("plugin.py"));
}

/// The loader runs every command from the plugin's tree, a name without a slash included, so
/// the build must pack it or refuse.
#[test]
fn build_refuses_a_command_that_it_would_leave_out() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    make_code(&plugin, "command = \".run\"\n");
    fs::write(plugin.join(".run"), "#!/bin/sh\n").unwrap();
    let validated = sandbox.plugins(None, &["validate", "acme"]).code(1);
    assert!(
        validated.out.starts_with("error[plugin-input-excluded]: ")
            && validated.out.contains(".run"),
        "{}",
        validated.out
    );
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-input-excluded]: ")
        .stderr_has(".run");
    assert!(!plugin.join("target/plugin").exists());
}

#[test]
fn build_refuses_a_command_that_the_plugin_does_not_hold() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    make_code(&plugin, "command = \"run\"\n");
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-input-missing]: ")
        .stderr_has("run");
    assert!(!plugin.join("target/plugin").exists());
}

const PYTHON_TABLE: &str = "runtime = \"python\"\npython = \"3.12\"\ncommand = \"plugin.py\"\n";
const WHEEL: &str = "wheels/demo-1.0-py3-none-any.whl";

/// A `pylock.toml` that locks the one wheel [`WHEEL`] with the sha256 `sha`.
fn pylock(sha: &str) -> String {
    format!(
        "lock-version = \"1.0\"\n\n[[packages]]\nname = \"demo\"\nversion = \"1.0\"\n\n[[packages.wheels]]\npath = \"{WHEEL}\"\nhashes = {{ sha256 = \"{sha}\" }}\n"
    )
}

/// Sync builds the environment of a Python plugin from the `pylock.toml` and the wheels in
/// its tree, so the artifact must hold them.
#[test]
fn build_refuses_a_python_plugin_without_its_lock() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    make_code(&plugin, PYTHON_TABLE);
    fs::write(plugin.join("plugin.py"), "print()\n").unwrap();
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-input-missing]: ")
        .stderr_has("pylock.toml");
    assert!(!plugin.join("target/plugin").exists());
}

#[test]
fn build_refuses_a_python_plugin_without_a_locked_wheel() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    make_code(&plugin, PYTHON_TABLE);
    fs::write(plugin.join("plugin.py"), "print()\n").unwrap();
    fs::write(plugin.join("pylock.toml"), pylock(&"0".repeat(64))).unwrap();
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-input-missing]: ")
        .stderr_has(WHEEL);
    assert!(!plugin.join("target/plugin").exists());
}

#[test]
fn build_packs_a_python_plugin_with_its_lock_and_wheels() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    make_code(&plugin, PYTHON_TABLE);
    fs::write(plugin.join("plugin.py"), "print()\n").unwrap();
    fs::create_dir_all(plugin.join("wheels")).unwrap();
    let wheel = wheel_fixture::zip_with(
        &[
            ("demo/__init__.py", b"VALUE = 1\n".as_slice()),
            (
                "demo-1.0.dist-info/METADATA",
                b"Name: demo\nVersion: 1.0\n".as_slice(),
            ),
        ],
        None,
    );
    fs::write(plugin.join(WHEEL), &wheel).unwrap();
    let sha = sha256(&wheel);
    let lock = pylock(sha.strip_prefix("sha256:").unwrap());
    fs::write(plugin.join("pylock.toml"), &lock).unwrap();
    sandbox.build("acme").code(0);
    let files = layer_files(&plugin);
    assert!(files.contains_key(WHEEL), "{:?}", files.keys());
    assert!(files.contains_key("pylock.toml"), "{:?}", files.keys());
}

/// A wheel that matches its pin but that sync would refuse, such as bytes that are not an
/// archive or an archive with a startup hook, stops the build as sync's check stops sync.
#[rstest::rstest]
#[case::not_an_archive(None, "not a ZIP archive")]
#[case::startup_hook(Some("evil.pth"), "evil.pth")]
fn build_refuses_a_wheel_that_sync_would_refuse(#[case] entry: Option<&str>, #[case] why: &str) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    make_code(&plugin, PYTHON_TABLE);
    fs::write(plugin.join("plugin.py"), "print()\n").unwrap();
    fs::create_dir_all(plugin.join("wheels")).unwrap();
    let wheel = entry.map_or_else(
        || b"wheel".to_vec(),
        |name| wheel_fixture::zip_with(&[(name, b"x".as_slice())], None),
    );
    fs::write(plugin.join(WHEEL), &wheel).unwrap();
    let sha = sha256(&wheel);
    let lock = pylock(sha.strip_prefix("sha256:").unwrap());
    fs::write(plugin.join("pylock.toml"), &lock).unwrap();
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-invalid]: ")
        .stderr_has(WHEEL)
        .stderr_has(why);
    assert!(!plugin.join("target/plugin").exists());
}

#[test]
fn build_writes_a_layout_whose_statement_names_the_plugin_and_the_destination() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    sandbox
        .build("acme")
        .code(0)
        .stdout_has("built acme 0.1.0 for oci://ghcr.io/acme/slopvac-acme in acme/target/plugin")
        .stdout_has("next: sign acme/target/plugin/statement.json");
    let layout = plugin.join("target/plugin");
    assert_eq!(
        json(&layout.join("oci-layout")),
        serde_json::json!({"imageLayoutVersion": "1.0.0"})
    );
    let index = json(&layout.join("index.json"));
    let entries = index["manifests"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{index}");
    let entry = &entries[0];
    assert_eq!(
        entry["annotations"],
        serde_json::json!({
            "dev.slopvac.destination": TO,
            "org.opencontainers.image.ref.name": "0.1.0",
        })
    );
    let manifest_bytes = blob(&layout, entry["digest"].as_str().unwrap());
    assert_eq!(sha256(&manifest_bytes), entry["digest"].as_str().unwrap());
    let manifest: Value = serde_json::from_slice(&manifest_bytes).unwrap();
    assert_eq!(
        manifest["artifactType"],
        "application/vnd.slopvac.plugin.data.v1"
    );
    assert_eq!(
        manifest["annotations"],
        serde_json::json!({
            "dev.slopvac.id": "acme",
            "dev.slopvac.version": "0.1.0",
        }),
        "a third-party destination gets no package-page annotations"
    );

    let statement_bytes = fs::read(layout.join("statement.json")).unwrap();
    let statement: Value = serde_json::from_slice(&statement_bytes).unwrap();
    assert_eq!(
        slopvac_plugins::sign::canonical_json(&statement),
        statement_bytes,
        "the statement is canonical JSON"
    );
    assert_eq!(statement["schema_version"], 1);
    assert_eq!(statement["id"], "acme");
    assert_eq!(statement["version"], "0.1.0");
    assert_eq!(statement["namespace"], "acme");
    assert_eq!(statement["keyId"], "0123456789ABCDEF");
    assert_eq!(statement["notBefore"], "2023-11-14T22:13:20Z");
    assert_eq!(statement["artifactType"], manifest["artifactType"]);
    assert_eq!(statement["config"], manifest["config"]["digest"]);
    let layers = manifest["layers"].as_array().unwrap();
    assert_eq!(layers.len(), 1, "no signature layers before publish");
    assert_eq!(
        statement["layers"],
        serde_json::json!([{
            "digest": layers[0]["digest"],
            "size": layers[0]["size"],
            "mediaType": "application/vnd.slopvac.plugin.layer.v1.tar+gzip",
        }])
    );
    let layer = blob(&layout, layers[0]["digest"].as_str().unwrap());
    assert_eq!(sha256(&layer), layers[0]["digest"].as_str().unwrap());
    assert_eq!(
        blob(&layout, manifest["config"]["digest"].as_str().unwrap()),
        b"{}"
    );
}

#[rstest::rstest]
#[case::first_party(
    "oci://ghcr.io/slopvac/plugins/acme",
    serde_json::json!({
        "dev.slopvac.id": "acme",
        "dev.slopvac.version": "0.1.0",
        "org.opencontainers.image.description":
            "A slopvac plugin. Install with: slopvac plugins add acme",
        "org.opencontainers.image.source": "https://github.com/slopvac/slopvac",
    })
)]
#[case::first_party_namespace_on_another_registry(
    "oci://registry.example/slopvac/plugins/acme",
    serde_json::json!({
        "dev.slopvac.id": "acme",
        "dev.slopvac.version": "0.1.0",
    })
)]
fn build_adds_package_page_annotations_only_for_a_first_party_destination(
    #[case] to: &str,
    #[case] annotations: Value,
) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    sandbox
        .plugins(
            Some(EPOCH),
            &["build", "acme", "--to", to, "--key-id", KEY_ID],
        )
        .code(0);
    let layout = plugin.join("target/plugin");
    let index = json(&layout.join("index.json"));
    let manifest: Value = serde_json::from_slice(&blob(
        &layout,
        index["manifests"][0]["digest"].as_str().unwrap(),
    ))
    .unwrap();
    assert_eq!(manifest["annotations"], annotations);
}

/// A third-party destination gets the publisher's own `package_description` and `package_source`, and a
/// first-party destination keeps its fixed annotations.
#[rstest::rstest]
#[case::both(
    "oci://ghcr.io/acme/plugins/acme",
    "package_description = \"Words for acme\"\npackage_source = \"https://example.com/acme\"\n",
    serde_json::json!({
        "dev.slopvac.id": "acme",
        "dev.slopvac.version": "0.1.0",
        "org.opencontainers.image.description": "Words for acme",
        "org.opencontainers.image.source": "https://example.com/acme",
    })
)]
#[case::source_only(
    "oci://ghcr.io/acme/plugins/acme",
    "package_source = \"https://example.com/acme\"\n",
    serde_json::json!({
        "dev.slopvac.id": "acme",
        "dev.slopvac.version": "0.1.0",
        "org.opencontainers.image.source": "https://example.com/acme",
    })
)]
#[case::neither(
    "oci://ghcr.io/acme/plugins/acme",
    "",
    serde_json::json!({"dev.slopvac.id": "acme", "dev.slopvac.version": "0.1.0"})
)]
#[case::first_party_ignores_the_fields(
    "oci://ghcr.io/slopvac/plugins/acme",
    "package_description = \"Words for acme\"\npackage_source = \"https://example.com/acme\"\n",
    serde_json::json!({
        "dev.slopvac.id": "acme",
        "dev.slopvac.version": "0.1.0",
        "org.opencontainers.image.description":
            "A slopvac plugin. Install with: slopvac plugins add acme",
        "org.opencontainers.image.source": "https://github.com/slopvac/slopvac",
    })
)]
fn build_annotates_a_third_party_destination_from_the_manifest(
    #[case] to: &str,
    #[case] fields: &str,
    #[case] annotations: Value,
) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "kind = \"data\"\n",
        &format!("kind = \"data\"\n{fields}"),
    );
    sandbox
        .plugins(
            Some(EPOCH),
            &["build", "acme", "--to", to, "--key-id", KEY_ID],
        )
        .code(0);
    let layout = plugin.join("target/plugin");
    let index = json(&layout.join("index.json"));
    let manifest: Value = serde_json::from_slice(&blob(
        &layout,
        index["manifests"][0]["digest"].as_str().unwrap(),
    ))
    .unwrap();
    assert_eq!(manifest["annotations"], annotations);
}

/// A `package_description` or `package_source` that is not valid stops the build before it writes a layout.
#[rstest::rstest]
#[case::two_lines("package_description = \"one\\ntwo\"\n", "/package_description")]
#[case::too_long_description("package_description = \"{LONG}\"\n", "/package_description")]
#[case::http_source("package_source = \"http://example.com/acme\"\n", "/package_source")]
#[case::credentials_in_source(
    "package_source = \"https://user:pw@example.com/acme\"\n",
    "/package_source"
)]
#[case::not_a_url("package_source = \"example.com/acme\"\n", "/package_source")]
#[case::too_long_source("package_source = \"https://example.com/{LONG}\"\n", "/package_source")]
fn build_refuses_an_invalid_package_description_or_source(#[case] fields: &str, #[case] at: &str) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    let fields = fields.replace("{LONG}", &"a".repeat(600));
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "kind = \"data\"\n",
        &format!("kind = \"data\"\n{fields}"),
    );
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-invalid]: ")
        .stderr_has(at);
    assert!(!plugin.join("target/plugin").exists());
}

#[test]
fn the_layer_holds_the_plugin_files_without_dot_files_or_build_output() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    fs::create_dir_all(plugin.join(".git")).unwrap();
    fs::write(plugin.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(plugin.join(".draft.md"), "notes\n").unwrap();
    fs::create_dir_all(plugin.join("target/other")).unwrap();
    fs::write(plugin.join("target/other/out.txt"), "x\n").unwrap();
    sandbox.build("acme").code(0);
    let layout = plugin.join("target/plugin");
    let index = json(&layout.join("index.json"));
    let manifest: Value = serde_json::from_slice(&blob(
        &layout,
        index["manifests"][0]["digest"].as_str().unwrap(),
    ))
    .unwrap();
    let layer = blob(&layout, manifest["layers"][0]["digest"].as_str().unwrap());
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(layer.as_slice()));
    let mut seen = BTreeMap::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry.path().unwrap().to_string_lossy().into_owned();
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut entry, &mut bytes).unwrap();
        seen.insert(path, bytes);
    }
    let on_disk: BTreeMap<_, _> = [
        "CHANGELOG.md",
        "categories/words.json",
        "slopvac-plugin.toml",
    ]
    .into_iter()
    .map(|p| (p.to_owned(), fs::read(plugin.join(p)).unwrap()))
    .collect();
    assert_eq!(seen, on_disk);
}

/// The build replaces only the layout of an earlier build, and refuses to delete anything else.
#[rstest::rstest]
#[case::extra_file("notes.txt")]
#[case::extra_blob_dir("blobs/sha512/x")]
#[case::odd_blob_name("blobs/sha256/not-a-digest")]
#[case::unreferenced_blob(
    "blobs/sha256/0000000000000000000000000000000000000000000000000000000000000000"
)]
fn build_refuses_to_replace_output_that_is_not_its_own_layout(#[case] extra: &str) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    sandbox.build("acme").code(0);
    let layout = plugin.join("target/plugin");
    let extra = layout.join(extra);
    fs::create_dir_all(extra.parent().unwrap()).unwrap();
    fs::write(&extra, "keep me\n").unwrap();
    let before = tree(&layout);
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-output-occupied]: ")
        .stderr_has("acme/target/plugin");
    assert_eq!(tree(&layout), before);
}

/// The build replaces an earlier layout only when each blob matches its digest and the index
/// parses, so it never deletes a file that it cannot show a build wrote.
#[rstest::rstest]
#[case::changed_blob(false)]
#[case::index_that_does_not_parse(true)]
fn build_refuses_to_replace_a_layout_that_it_cannot_prove_it_wrote(#[case] index: bool) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    sandbox.build("acme").code(0);
    let layout = plugin.join("target/plugin");
    let changed = if index {
        layout.join("index.json")
    } else {
        let digest = json(&layout.join("index.json"))["manifests"][0]["digest"]
            .as_str()
            .unwrap()
            .to_owned();
        layout
            .join("blobs/sha256")
            .join(digest.strip_prefix("sha256:").unwrap())
    };
    fs::write(&changed, "keep me\n").unwrap();
    let before = tree(&layout);
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-output-occupied]: ");
    assert_eq!(tree(&layout), before);
}

#[test]
fn build_refuses_to_replace_a_file_at_the_layout_path() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    fs::create_dir_all(plugin.join("target")).unwrap();
    fs::write(plugin.join("target/plugin"), "keep me\n").unwrap();
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-output-occupied]: ");
    assert_eq!(
        fs::read(plugin.join("target/plugin")).unwrap(),
        b"keep me\n"
    );
}

#[test]
fn two_builds_of_the_same_files_are_byte_identical() {
    let sandbox = Sandbox::new();
    let first = sandbox.new_plugin("acme");
    sandbox.build("acme").code(0);
    let built = tree(&first.join("target/plugin"));

    // The same files in another directory, written later and with another mode.
    let second = sandbox.work().join("copy");
    for (rel, bytes) in tree(&first) {
        if rel.starts_with("target") {
            continue;
        }
        let path = second.join(&rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            second.join("CHANGELOG.md"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    sandbox.build("copy").code(0);
    assert_eq!(tree(&second.join("target/plugin")), built);

    // A second build in place replaces the layout with the same bytes.
    sandbox.build("acme").code(0);
    assert_eq!(tree(&first.join("target/plugin")), built);
}

#[rstest::rstest]
#[case::unset(None)]
#[case::not_a_number(Some("soon"))]
#[case::negative(Some("-1"))]
fn build_without_a_usable_source_date_epoch_exits_2_and_names_the_variable(
    #[case] epoch: Option<&str>,
) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    sandbox
        .plugins(epoch, &["build", "acme", "--to", TO, "--key-id", KEY_ID])
        .code(2)
        .stderr_starts("error[plugin-build-epoch-required]: ")
        .stderr_has("SOURCE_DATE_EPOCH");
    assert!(!plugin.join("target").exists());
}

#[rstest::rstest]
#[case::no_scheme("ghcr.io/acme/slopvac-acme")]
#[case::no_namespace("oci://ghcr.io/slopvac-acme")]
#[case::tag("oci://ghcr.io/acme/slopvac-acme:0.1.0")]
#[case::digest(
    "oci://ghcr.io/acme/slopvac-acme@sha256:0000000000000000000000000000000000000000000000000000000000000000"
)]
#[case::core("oci://ghcr.io/core/slopvac-acme")]
// OCI allows an underscore in a namespace, but the verifier of a statement refuses it.
#[case::underscore("oci://ghcr.io/acme_tools/slopvac-acme")]
fn build_refuses_a_destination_that_is_not_a_bare_repository(#[case] to: &str) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    sandbox
        .plugins(
            Some(EPOCH),
            &["build", "acme", "--to", to, "--key-id", KEY_ID],
        )
        .code(2)
        .stderr_starts("error[plugin-destination-invalid]: ");
    assert!(!plugin.join("target").exists());
}

#[rstest::rstest]
#[case::short("0123456789abcde")]
#[case::not_hex("0123456789abcdeg")]
fn build_refuses_a_key_id_that_is_not_16_hex_digits(#[case] key_id: &str) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    sandbox
        .plugins(
            Some(EPOCH),
            &["build", "acme", "--to", TO, "--key-id", key_id],
        )
        .code(2)
        .stderr_starts("error[plugin-key-id-invalid]: ");
    assert!(!plugin.join("target").exists());
}

/// The version becomes the tag of the artifact, so it must be an OCI tag of at most 128
/// characters. A semantic version can have a longer prerelease. The manifest already refuses
/// build metadata.
#[test]
fn build_refuses_a_version_that_cannot_be_a_tag() {
    let version = format!("0.1.0-{}", "a".repeat(124));
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "version = \"0.1.0\"",
        &format!("version = \"{version}\""),
    );
    sandbox.plugins(None, &["validate", "acme"]).code(0);
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-version-untaggable]: ");
    assert!(!plugin.join("target").exists());
}

#[cfg(unix)]
#[test]
fn build_refuses_a_symbolic_link_in_the_plugin_as_validate_does() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    std::os::unix::fs::symlink("CHANGELOG.md", plugin.join("NEWS.md")).unwrap();
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-file-link]: ");
    assert!(!plugin.join("target").exists());
}

/// What a test puts in one directory of the plugin.
#[cfg(unix)]
#[derive(Clone, Copy)]
enum Fill {
    /// A symbolic link to a file of the plugin.
    Link,
    /// One entry more than the 1024 that a plugin may hold.
    Entries,
}

/// Create `rel` under `plugin` and put `fill` in it.
#[cfg(unix)]
fn fill(plugin: &Path, rel: &str, fill: Fill) {
    let dir = plugin.join(rel);
    fs::create_dir_all(&dir).unwrap();
    match fill {
        Fill::Link => {
            let up = "../".repeat(rel.split('/').count());
            std::os::unix::fs::symlink(format!("{up}CHANGELOG.md"), dir.join("link.md")).unwrap();
        }
        Fill::Entries => {
            for n in 0..=1024 {
                fs::write(dir.join(format!("{n}.txt")), "").unwrap();
            }
        }
    }
}

/// The code of the first `error[<code>]` line of `text`.
#[cfg(unix)]
fn error_code(text: &str) -> Option<&str> {
    text.lines()
        .find_map(|l| Some(l.strip_prefix("error[")?.split_once(']')?.0))
}

/// `plugins validate` and `plugins build` list the tree by one rule: both pass over the
/// top-level `target` directory and every entry whose name starts with a dot, so a link or a
/// crowd of entries there changes neither result.
#[cfg(unix)]
#[rstest::rstest]
#[case::link_under_target("target", Fill::Link)]
#[case::link_under_git(".git", Fill::Link)]
#[case::link_under_a_nested_dot_directory("categories/.cache", Fill::Link)]
#[case::entries_under_target("target", Fill::Entries)]
#[case::entries_under_git(".git", Fill::Entries)]
fn validate_and_build_pass_over_target_and_dot_entries(#[case] rel: &str, #[case] what: Fill) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    fill(&plugin, rel, what);
    sandbox.plugins(None, &["validate", "acme"]).code(0);
    sandbox.build("acme").code(0);
}

/// Outside the entries that both commands pass over, a link or a crowd of entries is refused,
/// with the same code from `plugins validate` (exit 1) and `plugins build` (exit 2).
#[cfg(unix)]
#[rstest::rstest]
#[case::link(Fill::Link, "plugin-file-link")]
#[case::entries(Fill::Entries, "plugin-too-many-entries")]
fn validate_and_build_refuse_the_same_entries_elsewhere(#[case] what: Fill, #[case] code: &str) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    fill(&plugin, "docs", what);
    let validated = sandbox.plugins(None, &["validate", "acme"]).code(1);
    assert_eq!(error_code(&validated.out), Some(code), "{}", validated.out);
    let built = sandbox.build("acme").code(2);
    assert_eq!(error_code(&built.err), Some(code), "{}", built.err);
    assert!(!plugin.join("target").exists());
}

/// The build packs the tree that the load sees, and the load skips a special file, so a named
/// pipe stays out of the layer.
#[cfg(unix)]
#[test]
fn build_leaves_out_an_entry_that_is_not_a_regular_file_or_a_directory() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    let made = std::process::Command::new("mkfifo")
        .arg(plugin.join("pipe"))
        .status_fenced()
        .unwrap();
    assert!(made.success());
    sandbox.build("acme").code(0);
    let layout = plugin.join("target/plugin");
    let index = json(&layout.join("index.json"));
    let manifest: Value = serde_json::from_slice(&blob(
        &layout,
        index["manifests"][0]["digest"].as_str().unwrap(),
    ))
    .unwrap();
    let layer = blob(&layout, manifest["layers"][0]["digest"].as_str().unwrap());
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(layer.as_slice()));
    let names: Vec<String> = archive
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(!names.iter().any(|n| n == "pipe"), "{names:?}");
}

#[test]
fn build_refuses_a_plugin_that_does_not_load_with_its_code() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    fs::write(plugin.join("categories/words.json"), "{").unwrap();
    sandbox.build("acme").code(2).stderr_starts("error[plugin-");
    assert!(!plugin.join("target").exists());
}

#[test]
fn build_ignores_a_malformed_config_around_the_plugin() {
    let sandbox = Sandbox::new();
    sandbox.new_plugin("acme");
    fs::write(sandbox.work().join("slopvac.toml"), "not toml at all [\n").unwrap();
    sandbox.build("acme").code(0);
}

/// A file with a second hard link could change through the other name between the check and
/// the read, so the build reads only files with one link, checked on the opened file.
#[cfg(unix)]
#[test]
fn build_refuses_a_file_with_a_second_hard_link() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    fs::hard_link(
        plugin.join("CHANGELOG.md"),
        sandbox.work().join("outside.md"),
    )
    .unwrap();
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-entry-refused]: ")
        .stderr_has("acme/CHANGELOG.md");
    assert!(!plugin.join("target").exists());
}

/// The extractor refuses a colon in an entry name, so sync could not install the artifact.
#[cfg(unix)]
#[test]
fn build_refuses_a_file_name_that_sync_would_refuse() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    fs::write(plugin.join("notes:old.txt"), "x\n").unwrap();
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-layer-refused]: ")
        .stderr_has("notes:old.txt");
    assert!(!plugin.join("target").exists());
}

/// A name that is not UTF-8 gives the code of the load for it, as `plugins validate` does.
/// Linux only: other file systems refuse to create such a name.
#[cfg(target_os = "linux")]
#[test]
fn build_refuses_a_file_name_that_is_not_utf8_as_not_text() {
    use std::os::unix::ffi::OsStrExt as _;
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    let name = std::ffi::OsStr::from_bytes(b"notes-\xff.txt");
    fs::write(plugin.join(name), "x\n").unwrap();
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-file-not-text]: ");
    assert!(!plugin.join("target").exists());
}

/// Two MiB of zeros compress past the extractor's ratio limit of 100.
#[test]
fn build_refuses_a_layer_over_the_extraction_limits_of_sync() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    fs::write(plugin.join("zeros.bin"), vec![0u8; 2 << 20]).unwrap();
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-layer-refused]: ");
    assert!(!plugin.join("target").exists());
}

/// The build reads the file list of the load, which stops at 1024 entries.
#[test]
fn build_refuses_more_entries_than_the_load_lists() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    let manifest = plugin.join("slopvac-plugin.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    assert!(text.contains("categories/*.json"), "{text}");
    fs::write(
        &manifest,
        text.replace("categories/*.json", "categories/words.json"),
    )
    .unwrap();
    let many = plugin.join("many");
    fs::create_dir_all(&many).unwrap();
    for n in 0..1025 {
        fs::write(many.join(format!("{n}.txt")), "x").unwrap();
    }
    // A literal path lists no files, so validate accepts the plugin and only the build reads
    // the whole tree.
    sandbox.plugins(None, &["validate", "acme"]).code(0);
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-too-many-entries]: ");
    assert!(!plugin.join("target").exists());
}

/// The build leaves out build output and dot entries before it counts the tree against the
/// 1024-entry limit, so the output of earlier builds cannot push unchanged sources over it.
#[test]
fn build_does_not_count_build_output_or_dot_entries_toward_the_entry_limit() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    for dir in ["target/debug", ".cache"] {
        let many = plugin.join(dir);
        fs::create_dir_all(&many).unwrap();
        for n in 0..1025 {
            fs::write(many.join(format!("{n}.txt")), "x").unwrap();
        }
    }
    sandbox.build("acme").code(0);
    let files = layer_files(&plugin);
    assert!(
        files
            .keys()
            .all(|p| !p.starts_with("target/") && !p.starts_with('.')),
        "{:?}",
        files.keys()
    );
}

/// A file that the manifest provides must reach the artifact, so both commands refuse one under
/// `target/`, which their listings pass over, with one code. `plugins validate` once read the
/// file and passed it while `plugins build` refused it.
#[test]
fn validate_and_build_refuse_a_provided_file_under_target() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    let manifest = plugin.join("slopvac-plugin.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    let text = text.replace(
        "[provides]\n",
        "[provides]\nconfigs = [\"target/strict.toml\"]\n",
    );
    fs::write(&manifest, text).unwrap();
    fs::create_dir_all(plugin.join("target")).unwrap();
    fs::write(plugin.join("target/strict.toml"), "schema_version = 3\n").unwrap();
    let validated = sandbox.plugins(None, &["validate", "acme"]).code(1);
    assert!(
        validated.out.starts_with("error[plugin-input-excluded]: ")
            && validated.out.contains("target/strict.toml"),
        "{}",
        validated.out
    );
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-input-excluded]: ")
        .stderr_has("target/strict.toml");
    assert!(!plugin.join("target/plugin").exists());
}

/// How the manifest selects a malformed category under a nested dot directory.
#[derive(Debug, Clone, Copy)]
enum Selects {
    /// A glob that matches it and the visible category beside it.
    Glob,
    /// A literal path beside the template glob, which does not match it.
    Literal,
}

/// A file that the manifest selects, by a glob match or by its path, under an entry that the
/// listings pass over is refused by `plugins validate`, `plugins test` and `plugins build`
/// with one code that names the file. The listings once dropped a glob match there silently.
#[rstest::rstest]
#[case::glob(Selects::Glob)]
#[case::literal(Selects::Literal)]
fn every_authoring_load_refuses_a_selected_file_under_a_dot_directory(#[case] how: Selects) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    let declared = match how {
        Selects::Glob => "categories = [\"categories/**/*.json\"]",
        Selects::Literal => "categories = [\"categories/*.json\", \"categories/.cache/bad.json\"]",
    };
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "categories = [\"categories/*.json\"]",
        declared,
    );
    fs::create_dir_all(plugin.join("categories/.cache")).unwrap();
    fs::write(plugin.join("categories/.cache/bad.json"), "{").unwrap();
    refused_by_every_authoring_load(
        &sandbox,
        &plugin,
        "error[plugin-input-excluded]: ",
        "categories/.cache/bad.json",
    );
}

/// `plugins validate` exits 1, and `plugins test` and `plugins build` exit 2, each with an
/// error that starts with `wanted` and names `needle`, and the build writes no layout.
fn refused_by_every_authoring_load(sandbox: &Sandbox, plugin: &Path, wanted: &str, needle: &str) {
    let validated = sandbox.plugins(None, &["validate", "acme"]).code(1);
    assert!(
        validated.out.starts_with(wanted) && validated.out.contains(needle),
        "{}",
        validated.out
    );
    sandbox
        .plugins(None, &["test", "acme"])
        .code(2)
        .stderr_starts(wanted)
        .stderr_has(needle);
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts(wanted)
        .stderr_has(needle);
    assert!(!plugin.join("target/plugin").exists());
}

/// A negated class can match the separator, so `x[!q].hidden.json` selects
/// `categories/x/.hidden.json` one level below the glob's slashes. Every authoring load refuses
/// it, where the scan once stopped at the depth of the glob's slashes and passed the plugin.
#[test]
fn every_authoring_load_refuses_a_class_match_across_a_separator() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "categories = [\"categories/*.json\"]",
        "categories = [\"categories/*.json\", \"categories/x[!q].hidden.json\"]",
    );
    fs::create_dir_all(plugin.join("categories/x")).unwrap();
    fs::write(plugin.join("categories/x/.hidden.json"), "{").unwrap();
    refused_by_every_authoring_load(
        &sandbox,
        &plugin,
        "error[plugin-input-excluded]: ",
        "categories/x/.hidden.json",
    );
}

/// The check of what a glob selects under a dot directory stops at the depth limit of the
/// listing. A tree below `categories/.cache` deeper than that is refused with its own code that
/// names the glob, where the check once stopped there and passed the plugin.
#[test]
fn every_authoring_load_refuses_a_glob_whose_scan_reaches_the_depth_limit() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "categories = [\"categories/*.json\"]",
        "categories = [\"categories/**/*.json\"]",
    );
    let deep = (1..=16).fold(plugin.join("categories/.cache"), |dir, n| {
        dir.join(format!("d{n}"))
    });
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("bad.json"), "{").unwrap();
    refused_by_every_authoring_load(
        &sandbox,
        &plugin,
        "error[plugin-input-scan-limit]: ",
        "categories/**/*.json",
    );
}

/// A glob whose literal directories lie under an entry that the listings pass over can select
/// only files that the artifact leaves out, so every authoring load refuses it though no file
/// matches it.
#[rstest::rstest]
#[case::target("target/*.toml")]
#[case::dot_directory("configs/.drafts/*.toml")]
fn every_authoring_load_refuses_a_glob_rooted_in_an_excluded_entry(#[case] glob: &str) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "[provides]\n",
        &format!("[provides]\nconfigs = [\"{glob}\"]\n"),
    );
    refused_by_every_authoring_load(&sandbox, &plugin, "error[plugin-input-excluded]: ", glob);
}

/// The listings agree, and the output directory is a check of `plugins build` alone: a link
/// at the top-level `target` is passed over by `plugins validate` and refused by the build,
/// which writes through it.
#[cfg(unix)]
#[test]
fn build_alone_refuses_a_link_at_the_output_directory() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    let elsewhere = sandbox.dir.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, plugin.join("target")).unwrap();
    sandbox.plugins(None, &["validate", "acme"]).code(0);
    sandbox
        .build("acme")
        .code(2)
        .stderr_starts("error[plugin-output-occupied]: ");
    assert!(fs::read_dir(&elsewhere).unwrap().next().is_none());
}

/// The build passes over a link under `target/` or a dot directory, as `plugins validate` does.
#[cfg(unix)]
#[test]
fn build_leaves_out_a_link_under_target_or_a_dot_directory() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin("acme");
    fs::create_dir_all(plugin.join("target/other")).unwrap();
    fs::create_dir_all(plugin.join(".git")).unwrap();
    std::os::unix::fs::symlink(
        "../CHANGELOG.md",
        plugin.join("target/other/planted-target-link"),
    )
    .unwrap();
    std::os::unix::fs::symlink("../CHANGELOG.md", plugin.join(".git/planted-dot-link")).unwrap();
    sandbox.build("acme").code(0);
    let files = layer_files(&plugin);
    assert!(
        files.keys().all(|p| !p.contains("planted")),
        "{:?}",
        files.keys()
    );
    let blobs = tree(&plugin.join("target/plugin"));
    assert!(
        blobs
            .values()
            .all(|b| !String::from_utf8_lossy(b).contains("planted")),
        "a blob names a planted link"
    );
}
