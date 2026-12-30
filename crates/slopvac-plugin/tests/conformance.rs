//! Every example plugin passes the pure-Python conformance suite, the referee that shares no
//! code with this crate (plugin-protocol.md section 12.2, P1 to P24).
//!
//! Each test takes the built examples and runs `python -m slopvac_plugin.conformance`
//! from `packages/slopvac-plugin/src` against each, with the example's declaration and inputs
//! from `tests/conformance/`. It reads the suite's JSON report. The suite runs on the uv
//! environment that `uv.lock` pins for the SDK's `conformance` extra, which meets its Python and
//! `jsonschema` requirements; without uv the test fails.
//!
//! The binary builds code in the run (`BUILD_TREE_TESTS` in `.github/workflows/test.yml`): in
//! CI one nextest setup script per case builds its examples first (`.config/nextest.toml`), and
//! outside CI the test asks cargo.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use slopvac_fs::fork_fence::FencedCommand as _;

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
            .output_fenced()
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

    /// The interpreter of the uv environment that `uv.lock` pins for the SDK's `conformance`
    /// extra (`packages/slopvac-plugin/pyproject.toml`), so it meets the SDK's `requires-python`
    /// and the extra's `jsonschema` floor. The test tries no system `python3`: an import probe
    /// proves neither, since jsonschema 4.10.3 with `referencing` installed beside it imports
    /// and then fails at `registry=`, and an `assert` on the version vanishes under
    /// `PYTHONOPTIMIZE`. `env` is the environment's directory, below a test's [`Scratch`], and
    /// `path` the `PATH` that finds uv and that uv runs with. `uv sync --locked` resolves
    /// nothing: it installs the locked versions and checks their hashes, so a warm uv cache
    /// needs no network, and it never touches the repository's `.venv`. Without uv the test
    /// fails, outside CI too, so it never passes without running the suite.
    pub(super) fn python(env: &Path, path: &OsStr) -> PathBuf {
        let out = Command::new("uv")
            .args(["sync", "-q", "--locked", "--package", "slopvac-plugin"])
            .args(["--extra", "conformance", "--no-install-workspace"])
            .env("UV_PROJECT_ENVIRONMENT", env)
            .env("PATH", path)
            .current_dir(ROOT)
            .output_fenced()
            .unwrap_or_else(|e| {
                panic!("the conformance suite runs on a uv environment and uv did not start: {e}")
            });
        assert!(
            out.status.success(),
            "uv sync of the conformance environment failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        env.join("bin/python")
    }

    /// A directory of one test's own, named after `name`, the process and a number free under
    /// the temp directory, and removed when the guard drops, after a panic too. Each run of a
    /// test, concurrent ones too, gets its own uv environments, so no run removes or
    /// reuses another's files (`docs/testing-rust.md`, "Temporary directories"). The crate has
    /// no `tempfile`, so this is its guard.
    pub(super) struct Scratch(PathBuf);

    impl Scratch {
        pub(super) fn new(name: &str) -> Self {
            let pid = std::process::id();
            for n in 0.. {
                let dir =
                    std::env::temp_dir().join(format!("slopvac-conformance-{name}-{pid}-{n}"));
                match fs::create_dir(&dir) {
                    Ok(()) => return Self(dir),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => panic!("{}: {e}", dir.display()),
                }
            }
            unreachable!("no free scratch directory")
        }

        pub(super) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The test process's `PATH`.
    pub(super) fn path() -> OsString {
        std::env::var_os("PATH").unwrap_or_default()
    }

    /// Run the suite against `example` and return each case's status.
    pub(super) fn run(python: &Path, example: &str, exe: &Path) -> BTreeMap<String, String> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance");
        let out = Command::new(python)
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
            .output_fenced()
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
    pub(super) fn check(python: &Path, example: &str, exe: &Path) {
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
}

/// One example on pull requests. It covers the lifecycle cases that every kind shares and the
/// binary cases P20 to P24; the other kinds run in `nightly_every_other_example_passes_the_referee`.
#[test]
fn the_binary_extractor_example_passes_the_referee() {
    let scratch = referee::Scratch::new("binary");
    let python = referee::python(&scratch.path().join("env"), &referee::path());
    let built = referee::examples(&["binary_extractor"]);
    referee::check(&python, "binary_extractor", &built["binary_extractor"]);
}

/// The other examples, nightly (`.config/nextest.toml`).
#[test]
fn nightly_every_other_example_passes_the_referee() {
    let scratch = referee::Scratch::new("other");
    let python = referee::python(&scratch.path().join("env"), &referee::path());
    for (name, exe) in referee::examples(&referee::OTHER_EXAMPLES) {
        referee::check(&python, &name, &exe);
    }
}
