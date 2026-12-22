//! Every example plugin passes the pure-Python conformance suite, the referee that shares no
//! code with this crate (plugin-protocol.md section 12.2, P1 to P24).
//!
//! The test builds the examples with cargo and runs `python -m slopvac_plugin.conformance`
//! from `packages/slopvac-plugin/src` against each, with the example's declaration and inputs
//! from `tests/conformance/`. It reads the suite's JSON report. The suite needs Python 3.11 and
//! `jsonschema`: it uses a `python3` that has it, else `uv run --with jsonschema`. Outside CI a
//! machine with neither skips with a note; in CI that fails.
//!
//! The binary builds code in the run (`BUILD_TREE_TESTS` in `.github/workflows/test.yml`), and
//! a nextest setup script builds the pull-request case's example first (`.config/nextest.toml`).
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

#[cfg(test)]
mod referee {
    use super::*;

    /// The example plugins, one per hook kind.
    pub(super) const EXAMPLES: [&str; 8] = [
        "binary_extractor",
        "extractor",
        "fixer",
        "provider",
        "recipe",
        "reporter",
        "scorer",
        "tagger",
    ];

    /// The cargo profile this test binary was built with, from `target/<dir>/deps/<test>`,
    /// where `debug` is the `dev` profile.
    fn profile() -> String {
        let exe = std::env::current_exe().unwrap();
        let dir = exe.parent().unwrap().parent().unwrap().file_name().unwrap();
        match dir.to_str().unwrap() {
            "debug" => "dev".to_owned(),
            other => other.to_owned(),
        }
    }

    /// Build `examples` and return their executables by name. The harness does not build
    /// examples for a run that selects only this binary, so the test asks cargo, which builds
    /// nothing when they are fresh. A nextest setup script builds `binary_extractor` first in
    /// CI (`.config/nextest.toml`); cargo's lock on the build directory orders concurrent builds.
    pub(super) fn build(examples: &[&str]) -> BTreeMap<String, PathBuf> {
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

    /// The command prefix that runs a Python with `jsonschema`, or `None` when there is none.
    pub(super) fn python() -> Option<Vec<String>> {
        let has = |args: &[&str]| {
            Command::new(args[0])
                .args(&args[1..])
                .args(["-c", "import jsonschema"])
                .output()
                .is_ok_and(|o| o.status.success())
        };
        let uv = [
            "uv",
            "run",
            "-q",
            "--no-project",
            "--python",
            ">=3.11",
            "--with",
            "jsonschema>=4.18",
            "python",
        ];
        [vec!["python3"], uv.to_vec()]
            .into_iter()
            .find(|args| has(args))
            .map(|args| args.into_iter().map(str::to_owned).collect())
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
            "binary_extractor" => &["P7", "P16", "P17", "P18"],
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
/// binary cases P20 to P24; the other kinds run in `every_example_passes_the_referee`.
#[test]
fn the_binary_extractor_example_passes_the_referee() {
    let Some(python) = referee::python_or_skip() else {
        return;
    };
    let built = referee::build(&["binary_extractor"]);
    referee::check(&python, "binary_extractor", &built["binary_extractor"]);
}

#[test]
fn every_example_passes_the_referee() {
    let Some(python) = referee::python_or_skip() else {
        return;
    };
    for (name, exe) in referee::build(&referee::EXAMPLES) {
        referee::check(&python, &name, &exe);
    }
}
