//! The Python SDK's example plugins pass the pure-Python conformance suite, the referee that
//! shares no code with the driver (plugin-protocol.md section 12.2, P1 to P24).
//!
//! Each test runs `python -m slopvac_plugin.conformance` against one example under
//! `packages/slopvac-plugin/examples`, with the plugin's manifest and inputs, and reads the
//! suite's JSON report. The example runs on the same interpreter, the repository's uv
//! environment, where the SDK is an editable install whose native module this crate builds.
//! In CI a nextest setup script builds that environment first (`.config/nextest.toml`), so the
//! test only uses `.venv`; outside CI the test asks `uv run`, which builds nothing when the
//! module is fresh. Outside CI a machine without uv skips with a note; in CI that fails.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

#[cfg(test)]
mod referee {
    use super::*;

    /// The repository environment's Python, or `None` when there is no uv outside CI.
    pub(super) fn python() -> Option<PathBuf> {
        let root = Path::new(ROOT);
        if std::env::var_os("CI").is_some() {
            let venv = root.join(".venv/bin/python");
            assert!(
                venv.is_file(),
                "the setup script built no environment at {}",
                venv.display()
            );
            return Some(venv);
        }
        let probe = "import sys, slopvac_plugin._core, jsonschema; print(sys.executable)";
        let found = Command::new("uv")
            .args(["run", "-q", "--locked", "--extra", "dev", "--all-packages"])
            .args(["python", "-c", probe])
            .current_dir(root)
            .output()
            .ok()
            .filter(|o| o.status.success());
        let Some(found) = found else {
            eprintln!("skipped: no uv environment with the SDK's native module");
            return None;
        };
        Some(PathBuf::from(
            String::from_utf8(found.stdout).unwrap().trim(),
        ))
    }

    /// Run the suite against the example in `examples/<example>` and return each case's
    /// status.
    pub(super) fn run(python: &Path, example: &str) -> BTreeMap<String, String> {
        let dir: PathBuf = Path::new(ROOT)
            .join("packages/slopvac-plugin/examples")
            .join(example);
        let out = Command::new(python)
            .args(["-m", "slopvac_plugin.conformance", "--format", "json"])
            .args(["--manifest", "slopvac-plugin.toml"])
            .args(["--inputs", "conformance-inputs.json"])
            .arg("--")
            .arg(python)
            .arg("plugin.py")
            .current_dir(&dir)
            .output()
            .unwrap();
        let report: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!(
                "{example}: no report ({e}): {}",
                String::from_utf8_lossy(&out.stderr)
            )
        });
        report["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["id"].as_str().unwrap().to_owned(),
                    r["status"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    /// Check every case of `example`: the ones that apply pass, and the cases in `skipped`
    /// skip because they do not apply to its hook kind.
    pub(super) fn check(example: &str, skipped: &[&str]) {
        let Some(python) = python() else {
            return;
        };
        let statuses = run(&python, example);
        let want: BTreeMap<String, String> = (1..=24)
            .map(|n| format!("P{n}"))
            .map(|id| {
                let status = if skipped.contains(&id.as_str()) {
                    "skip"
                } else {
                    "pass"
                };
                (id, status.to_owned())
            })
            .collect();
        assert_eq!(statuses, want, "{example}");
    }
}

/// The binary extractor: the lifecycle cases every kind shares, through the binding, and the
/// binary cases P20 to P24. Both cases take over 1 s and run nightly (`.config/nextest.toml`);
/// on pull requests the wheel smoke test of `wheels.yml` runs both examples under the referee.
#[test]
fn the_python_binary_extractor_example_passes_the_referee() {
    referee::check("binary-extractor", &["P16", "P17", "P18"]);
}

/// The tagger. The SDK's pytest suite runs it on pull requests too.
#[test]
fn the_python_fence_tagger_example_passes_the_referee() {
    referee::check(
        "fence-tagger",
        &["P16", "P17", "P18", "P20", "P21", "P22", "P23", "P24"],
    );
}
