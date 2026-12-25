//! Every example plugin passes the pure-Python conformance suite, the referee that shares no
//! code with this crate (plugin-protocol.md section 12.2, P1 to P24).
//!
//! Each test takes the built examples and runs `python -m slopvac_plugin.conformance`
//! from `packages/slopvac-plugin/src` against each, with the example's declaration and inputs
//! from `tests/conformance/`. It reads the suite's JSON report. The suite needs Python 3.11 and
//! `jsonschema`: it uses a `python3` that meets both, else the uv environment that `uv.lock`
//! pins for the SDK's `conformance` extra. Outside CI a machine with neither skips with a note;
//! in CI that fails.
//!
//! The binary builds code in the run (`BUILD_TREE_TESTS` in `.github/workflows/test.yml`): in
//! CI one nextest setup script per case builds its examples first (`.config/nextest.toml`), and
//! outside CI the test asks cargo.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

#[cfg(test)]
mod referee {
    use super::*;

    /// The example plugins of the other hook kinds, one per kind. The binary extractor has a
    /// case of its own, so the full matrix does not replay it.
    pub(super) const OTHER_EXAMPLES: [&str; 7] = [
        "extractor",
        "fixer",
        "provider",
        "recipe",
        "reporter",
        "scorer",
        "tagger",
    ];

    /// The profile directory this test binary was built in, `target/<dir>` or
    /// `target/<triple>/<dir>`, where the examples land. Cargo's older layout puts the binary
    /// in `<dir>/deps` and the newer one in `<dir>/build/<package>/<hash>/out`, so the test
    /// walks up from it to the target directory that holds `CARGO_TARGET_TMPDIR`.
    fn profile_dir() -> PathBuf {
        let target = Path::new(env!("CARGO_TARGET_TMPDIR")).parent().unwrap();
        let exe = std::env::current_exe().unwrap();
        let mut below = exe
            .ancestors()
            .take_while(|a| *a != target)
            .collect::<Vec<_>>();
        let top = below.pop().unwrap();
        let is_profile = |dir: &Path| dir.join("deps").is_dir() || dir.join("build").is_dir();
        if is_profile(top) {
            top.to_owned()
        } else {
            below.pop().unwrap().to_owned()
        }
    }

    /// The cargo profile of [`profile_dir`], where `debug` is the `dev` profile.
    fn profile() -> String {
        match profile_dir().file_name().unwrap().to_str().unwrap() {
            "debug" => "dev".to_owned(),
            other => other.to_owned(),
        }
    }

    /// The executables of `examples`, by name. In CI a nextest setup script builds them
    /// before the binary runs (`.config/nextest.toml`), so the test only finds them in its
    /// profile directory and fails when one is missing. Outside CI the harness builds
    /// no example for a run that selects only this binary, so the test asks cargo, which
    /// builds nothing when they are fresh.
    pub(super) fn examples(examples: &[&str]) -> BTreeMap<String, PathBuf> {
        if std::env::var_os("CI").is_none() {
            return build(examples);
        }
        let dir = profile_dir().join("examples");
        examples
            .iter()
            .map(|name| {
                let path = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
                assert!(
                    path.is_file(),
                    "the setup script built no {name} at {}",
                    path.display()
                );
                ((*name).to_owned(), path)
            })
            .collect()
    }

    /// Build `examples` with cargo and return their executables by name.
    fn build(examples: &[&str]) -> BTreeMap<String, PathBuf> {
        let mut cargo = Command::new(env!("CARGO"));
        cargo.args(["build", "-q", "--locked", "-p", "slopvac-plugin"]);
        for example in examples {
            cargo.args(["--example", example]);
        }
        let out = cargo
            .args(["--profile", &profile(), "--message-format=json"])
            .current_dir(ROOT)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut built = BTreeMap::new();
        for line in String::from_utf8(out.stdout).unwrap().lines() {
            let message: Value = serde_json::from_str(line).unwrap();
            if let Some(exe) = message["executable"].as_str() {
                let name = message["target"]["name"].as_str().unwrap();
                built.insert(name.to_owned(), PathBuf::from(exe));
            }
        }
        assert_eq!(built.len(), examples.len(), "{:?}", built.keys());
        built
    }

    /// The check a candidate Python must pass: the version and the imports of the referee's
    /// `Schemas` (`conformance/schemas.py`). `import jsonschema` alone is not enough: a system
    /// Python can carry a jsonschema older than 4.18, which has no `referencing`, and the
    /// suite then reports no result at all.
    const PROBE: &str = "import sys\n\
        assert sys.version_info >= (3, 11)\n\
        from jsonschema import Draft202012Validator, validators\n\
        from referencing import Registry, Resource";

    /// The command prefix that runs a Python the suite can use, or `None` when there is none.
    pub(super) fn python() -> Option<Vec<String>> {
        let has = |args: &[&str]| {
            Command::new(args[0])
                .args(&args[1..])
                .args(["-c", PROBE])
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if has(&["python3"]) {
            return Some(vec!["python3".to_owned()]);
        }
        let env = locked_env("conformance-env")?;
        let python = env.join("bin/python");
        has(&[python.to_str()?]).then(|| vec![python.to_string_lossy().into_owned()])
    }

    /// The uv environment that `uv.lock` pins for the SDK's `conformance` extra
    /// (`packages/slopvac-plugin/pyproject.toml`), in `name` under `CARGO_TARGET_TMPDIR`, or
    /// `None` when uv is missing or fails. `uv sync --locked` resolves nothing: it installs the
    /// locked versions and checks their hashes, so a warm uv cache needs no network. The
    /// environment is its own, so the sync never touches the repository's `.venv`.
    fn locked_env(name: &str) -> Option<PathBuf> {
        let env = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let synced = Command::new("uv")
            .args(["sync", "-q", "--locked", "--package", "slopvac-plugin"])
            .args(["--extra", "conformance", "--no-install-workspace"])
            .env("UV_PROJECT_ENVIRONMENT", &env)
            .current_dir(ROOT)
            .status()
            .is_ok_and(|s| s.success());
        synced.then_some(env)
    }

    /// Run the suite against `example` and return each case's status.
    pub(super) fn run(python: &[String], example: &str, exe: &Path) -> BTreeMap<String, String> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance");
        let out = Command::new(&python[0])
            .args(&python[1..])
            .args(["-m", "slopvac_plugin.conformance", "--format", "json"])
            .arg("--manifest")
            .arg(dir.join(format!("{example}.declaration.json")))
            .arg("--inputs")
            .arg(dir.join(format!("{example}.inputs.json")))
            .arg("--")
            .arg(exe)
            .env(
                "PYTHONPATH",
                Path::new(ROOT).join("packages/slopvac-plugin/src"),
            )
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

    /// The cases that skip for each example because they do not apply to its hook kind.
    pub(super) fn skipped(example: &str) -> &'static [&'static str] {
        match example {
            "tagger" | "extractor" | "scorer" => {
                &["P16", "P17", "P18", "P20", "P21", "P22", "P23", "P24"]
            }
            "fixer" => &["P16", "P17", "P20", "P21", "P22", "P23", "P24"],
            "reporter" => &["P7", "P16", "P17", "P18", "P20", "P21", "P22", "P23", "P24"],
            "provider" => &["P7", "P8", "P17", "P18", "P20", "P21", "P22", "P23", "P24"],
            "recipe" => &["P7", "P16", "P18", "P20", "P21", "P22", "P23", "P24"],
            "binary_extractor" => &["P16", "P17", "P18"],
            other => panic!("no expected statuses for the example {other}"),
        }
    }

    /// Check every case of `example`: the ones that apply pass, and the others skip.
    pub(super) fn check(python: &[String], example: &str, exe: &Path) {
        let statuses = run(python, example, exe);
        let want: BTreeMap<String, String> = (1..=24)
            .map(|n| format!("P{n}"))
            .map(|id| {
                let status = if skipped(example).contains(&id.as_str()) {
                    "skip"
                } else {
                    "pass"
                };
                (id, status.to_owned())
            })
            .collect();
        assert_eq!(statuses, want, "{example}");
    }

    /// The Python to run the suite with, or `None` with a note when there is none locally.
    pub(super) fn python_or_skip() -> Option<Vec<String>> {
        let found = python();
        if found.is_none() {
            assert!(
                std::env::var_os("CI").is_none(),
                "CI must run the conformance suite: no Python with jsonschema"
            );
            eprintln!("skipped: no python3 with jsonschema and no uv");
        }
        found
    }
}

/// One example on pull requests. It covers the lifecycle cases that every kind shares and the
/// binary cases P20 to P24; the other kinds run in `every_other_example_passes_the_referee`.
#[test]
fn the_binary_extractor_example_passes_the_referee() {
    let Some(python) = referee::python_or_skip() else {
        return;
    };
    let built = referee::examples(&["binary_extractor"]);
    referee::check(&python, "binary_extractor", &built["binary_extractor"]);
}

/// The other examples, nightly (`.config/nextest.toml`).
#[test]
fn every_other_example_passes_the_referee() {
    let Some(python) = referee::python_or_skip() else {
        return;
    };
    for (name, exe) in referee::examples(&referee::OTHER_EXAMPLES) {
        referee::check(&python, &name, &exe);
    }
}
