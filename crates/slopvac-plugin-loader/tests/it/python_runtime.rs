//! The managed Python runtime that a manifest selects, read through the full manifest reader.
//!
//! Two paths take the runtime: the trust gate reads it from the verified plugin that
//! `load_code_plugin` builds, and sync and status read it through [`ManifestRuntimes`]. Both must
//! select the same runtime for the same bytes. The expected values come from the contract
//! (plugins.md section 2, threat-model.md section 6.6) and from the fixtures of the plugin host
//! tests, not from the reader.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use rstest::rstest;
use slopvac_plugin_loader::{
    CodePluginContext, CodePluginError, ManifestRuntimes, load_code_plugin,
};
use slopvac_plugins::extract::tree_hash_as;
use slopvac_plugins::lock::{LockedPlugin, Lockfile, PluginId};
use slopvac_plugins::pyenv::{ManifestReader, PythonRuntime, RuntimeError, RuntimeResult};

const DIGEST: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A code plugin `acme` 1.0.0 whose `[plugin]` table holds `plugin`.
fn manifest(plugin: &str) -> String {
    format!(
        "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"code\"\n\n\
         [plugin]\nnetwork = false\nhooks = []\nfeatures = {{ required = [], optional = [] }}\n{plugin}"
    )
}

fn locked() -> LockedPlugin {
    let text = format!(
        "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"code\"\nversion = \"1.0.0\"\n\
         slopvac_api = 1\nsource = \"plugins/acme\"\ndigest = \"{DIGEST}\"\n"
    );
    let lock = Lockfile::parse(&text).unwrap();
    lock.get(&"acme".parse::<PluginId>().unwrap())
        .unwrap()
        .clone()
}

/// The runtime the trust gate takes: the one on the verified plugin the loader builds.
fn gate_runtime(text: &str) -> Result<RuntimeResult<Option<PythonRuntime>>, CodePluginError> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac-plugin.toml"), text).unwrap();
    let context = CodePluginContext::new(
        tree_hash_as(dir.path(), slopvac_plugins::extract::ExecSource::Modes).unwrap(),
        "/usr/bin:/bin",
    );
    load_code_plugin(&locked(), dir.path(), Some(text.as_bytes()), &context)
        .map(|(plugin, _)| plugin.runtime)
}

fn runtime(python: &str, command: &str, args: &[&str]) -> PythonRuntime {
    PythonRuntime {
        python: python.to_owned(),
        command: command.to_owned(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
    }
}

#[rstest]
#[case::python_with_args(
    "runtime = \"python\"\npython = \"3.12\"\ncommand = \"bin/tagger.py\"\nargs = [\"--stdio\"]\n",
    Some(runtime("3.12", "bin/tagger.py", &["--stdio"]))
)]
#[case::caret_request_is_translated(
    "runtime = \"python\"\npython = \"^3.12\"\ncommand = \"a.py\"\n",
    Some(runtime(">=3.12,<4", "a.py", &[]))
)]
#[case::host_test_fixture(
    "command = \"plugin.py\"\nargs = [\"ok\", \"{}\"]\nruntime = \"python\"\npython = \"3.12\"\n",
    Some(runtime("3.12", "plugin.py", &["ok", "{}"]))
)]
#[case::default_runtime("command = \"bin/x\"\n", None)]
#[case::native_runtime("command = \"bin/x\"\nruntime = \"native\"\n", None)]
fn sync_and_the_gate_select_the_same_runtime(
    #[case] plugin: &str,
    #[case] expected: Option<PythonRuntime>,
) {
    let text = manifest(plugin);
    assert_eq!(gate_runtime(&text).unwrap().unwrap(), expected, "gate");
    assert_eq!(
        ManifestRuntimes.python_runtime(text.as_bytes()).unwrap(),
        expected,
        "sync"
    );
}

#[test]
fn a_data_plugin_selects_no_runtime() {
    let data =
        "schema_version = 3\nid = \"d\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n";
    assert_eq!(
        ManifestRuntimes.python_runtime(data.as_bytes()).unwrap(),
        None
    );
}

/// Every rendering of an error: `Display` and `Debug` of it and of each error in its source chain.
fn renderings(err: &dyn std::error::Error) -> String {
    let mut out = String::new();
    let mut cur: Option<&dyn std::error::Error> = Some(err);
    while let Some(e) = cur {
        write!(out, "{e}|{e:?}|").unwrap();
        cur = e.source();
    }
    out
}

// A request that the manifest contract takes but that has no Python form still loads the plugin,
// so trust and its rules need no Python. The runtime on the verified plugin keeps the typed
// refusal for the launch of a managed environment, sync refuses the same way, and neither
// error repeats the request.
#[test]
fn a_request_with_no_python_form_loads_and_keeps_its_refusal_for_the_launch() {
    let text =
        manifest("runtime = \"python\"\npython = \"3.12.0-SENTINEL.1\"\ncommand = \"a.py\"\n");

    let gate = gate_runtime(&text).unwrap().unwrap_err();
    assert!(matches!(gate, RuntimeError::PreRelease), "{gate:?}");
    let shown = renderings(&gate);
    assert!(shown.contains("pre-release"), "{shown}");
    assert!(!shown.contains("SENTINEL"), "{shown}");

    let sync = ManifestRuntimes
        .python_runtime(text.as_bytes())
        .unwrap_err();
    assert!(matches!(sync, RuntimeError::PreRelease), "{sync:?}");
    assert!(!renderings(&sync).contains("SENTINEL"));
}

// A script path that is not inside the plugin, and a request with whitespace, keep their own
// reasons on the sync path, the codes `plugins-pyenv-command-not-a-script` and
// `plugins-pyenv-python-not-a-request`, and the error repeats none of the value.
#[rstest]
#[case::outside_script(
    "runtime = \"python\"\npython = \"3.12\"\ncommand = \"../SENTINEL/run.py\"\n",
    RuntimeError::NotAScript
)]
#[case::dash_script(
    "runtime = \"python\"\npython = \"3.12\"\ncommand = \"-SENTINEL.py\"\n",
    RuntimeError::NotAScript
)]
#[case::request_with_whitespace(
    "runtime = \"python\"\npython = \">=3.12, SENTINEL\"\ncommand = \"a.py\"\n",
    RuntimeError::NotARequest
)]
fn an_unsafe_script_or_a_request_with_whitespace_keeps_its_reason(
    #[case] plugin: &str,
    #[case] expected: RuntimeError,
) {
    let err = ManifestRuntimes
        .python_runtime(manifest(plugin).as_bytes())
        .unwrap_err();
    assert_eq!(err, expected);
    assert!(!renderings(&err).contains("SENTINEL"));
}

// Bytes that break the manifest contract select nothing, and the error carries none of them.
#[rstest]
#[case::not_toml("[plugin SENTINEL\u{1b}[31m\n".to_owned())]
#[case::no_request(manifest("runtime = \"python\"\ncommand = \"a.py\"\n"))]
#[case::unknown_runtime(manifest("runtime = \"SENTINEL\"\ncommand = \"a.py\"\n"))]
#[case::request_on_native(manifest("python = \"3.12\"\ncommand = \"SENTINEL\"\n"))]
fn a_manifest_that_breaks_the_contract_selects_nothing(#[case] text: String) {
    let err = ManifestRuntimes
        .python_runtime(text.as_bytes())
        .unwrap_err();
    assert!(matches!(err, RuntimeError::Invalid), "{err:?}");
    let shown = renderings(&err);
    assert!(
        !shown.contains("SENTINEL") && !shown.contains('\u{1b}'),
        "{shown}"
    );
}

/// The shared plugin-manifest conformance cases, the ones the schema test also reads.
fn manifest_cases(dir: &str) -> Vec<(String, String)> {
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v3/conformance/plugin-manifest");
    let mut out: Vec<_> = fs::read_dir(root.join(dir))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.extension().is_some_and(|e| e == "toml") && p.file_name().unwrap() != "cases.toml"
        })
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read_to_string(&p).unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

#[test]
fn every_valid_manifest_case_selects_a_runtime_and_every_python_case_selects_python() {
    let valid = manifest_cases("valid");
    assert!(valid.iter().any(|(n, _)| n == "plugin-python-caret.toml"));
    for (name, text) in valid {
        let selected = ManifestRuntimes.python_runtime(text.as_bytes());
        let wants_python = text.contains("runtime = \"python\"");
        match selected {
            Ok(Some(_)) if wants_python => {}
            Ok(None) if !wants_python => {}
            other => panic!("{name}: {other:?}"),
        }
    }
}

#[test]
fn every_invalid_runtime_case_selects_nothing() {
    let cases: Vec<_> = manifest_cases("invalid")
        .into_iter()
        .filter(|(n, _)| n.starts_with("plugin-python-") || n.starts_with("plugin-runtime-"))
        .collect();
    assert!(cases.len() >= 5, "{} cases", cases.len());
    for (name, text) in cases {
        let selected = ManifestRuntimes.python_runtime(text.as_bytes());
        assert!(selected.is_err(), "{name}: {selected:?}");
    }
}
