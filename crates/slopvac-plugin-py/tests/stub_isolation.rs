//! The stub generator stays out of the SDK's default build.
//!
//! `pyo3-stub-gen` is an optional dependency of this crate, enabled only by the `stub-gen`
//! feature that `scripts/generated.py` (entry `py-sdk-stub`) turns on. The wheel is built by
//! maturin without features, so the normal dependency graph must not reach the generator, and
//! the maturin settings must not ask for any feature. `cargo tree` reads the lock file and the
//! cached registry index only (`--offline`), so the test is fast and builds nothing.

use std::error::Error;
use std::path::Path;
use std::process::Command;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");
const GENERATOR: &str = "pyo3-stub-gen";

/// The names of the packages in this crate's normal dependency graph.
fn normal_graph(features: &[&str]) -> Result<Vec<String>, Box<dyn Error>> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command
        .args(["tree", "--locked", "--offline", "-p", "slopvac-plugin-py"])
        .args(["-e", "normal", "--prefix", "none", "--manifest-path"])
        .arg(Path::new(CRATE).join("Cargo.toml"));
    for feature in features {
        command.args(["--features", feature]);
    }
    let output = command.output()?;
    assert!(
        output.status.success(),
        "cargo tree failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect())
}

#[test]
fn default_graph_excludes_the_stub_generator() -> Result<(), Box<dyn Error>> {
    let graph = normal_graph(&[])?;
    assert!(
        graph.iter().any(|name| name == "pyo3"),
        "the graph should hold pyo3: {graph:?}"
    );
    assert!(
        !graph.iter().any(|name| name == GENERATOR),
        "{GENERATOR} is in the default build of slopvac-plugin-py"
    );
    Ok(())
}

#[test]
fn stub_gen_feature_adds_the_stub_generator() -> Result<(), Box<dyn Error>> {
    let graph = normal_graph(&["stub-gen"])?;
    assert!(
        graph.iter().any(|name| name == GENERATOR),
        "--features stub-gen should bring in {GENERATOR}"
    );
    Ok(())
}

#[test]
fn the_wheel_build_enables_no_feature() -> Result<(), Box<dyn Error>> {
    let pyproject = std::fs::read_to_string(
        Path::new(CRATE).join("../../packages/slopvac-plugin/pyproject.toml"),
    )?;
    for key in ["features", "all-features", "stub-gen"] {
        assert!(
            !pyproject.contains(key),
            "pyproject.toml names `{key}`, which would build the stub generator into the wheel"
        );
    }
    Ok(())
}
