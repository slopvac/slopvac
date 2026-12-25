//! The stub generator stays out of the SDK's default build.
//!
//! `pyo3-introspection` is an optional dependency of this crate, enabled only by the `stub-gen`
//! feature that `scripts/generated.py` (entry `py-sdk-stub`) turns on. The wheel is built by
//! maturin without features, so the normal dependency graph must not reach the generator.
//! `packages/slopvac-plugin/tests/test_wheel_build.py` checks that the maturin settings ask for
//! no feature. `cargo tree` reads the lock file and the cached registry index only
//! (`--offline`), so the test is fast and builds nothing.
//!
//! The positive side, that `--features stub-gen` brings the generator in, has no test here:
//! the `py-sdk-stub` regeneration gate compiles it. `src/bin/stub_gen.rs` needs
//! `pyo3-introspection`, and `src/lib.rs` needs `pyo3::inspect`, which exists only with
//! `experimental-inspect`, so dropping either from the feature breaks that build.

use slopvac_fs::fork_fence::FencedCommand as _;
use std::error::Error;
use std::path::Path;
use std::process::Command;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");
const GENERATOR: &str = "pyo3-introspection";
/// The pyo3 feature that embeds the module's description in the cdylib.
const INSPECT: &str = "experimental-inspect";

/// Each package of a dependency graph, by name, with its enabled features.
type Graph = Vec<(String, Vec<String>)>;

/// This crate's normal dependency graph.
fn normal_graph(features: &[&str]) -> Result<Graph, Box<dyn Error>> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command
        .args(["tree", "--locked", "--offline", "-p", "slopvac-plugin-py"])
        .args(["-e", "normal", "--prefix", "none", "--format", "{p}|{f}"])
        .arg("--manifest-path")
        .arg(Path::new(CRATE).join("Cargo.toml"));
    for feature in features {
        command.args(["--features", feature]);
    }
    let output = command.output_fenced()?;
    assert!(
        output.status.success(),
        "cargo tree failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut graph = Vec::new();
    for line in String::from_utf8(output.stdout)?.lines() {
        let (package, enabled) = line
            .split_once('|')
            .ok_or_else(|| format!("unexpected cargo tree line: {line}"))?;
        let name = package.split_whitespace().next().unwrap_or_default();
        let enabled = enabled
            .trim_end_matches(" (*)")
            .split(',')
            .filter(|f| !f.is_empty())
            .map(str::to_owned)
            .collect();
        graph.push((name.to_owned(), enabled));
    }
    Ok(graph)
}

fn has_package(graph: &Graph, name: &str) -> bool {
    graph.iter().any(|(package, _)| package == name)
}

fn pyo3_inspects(graph: &Graph) -> bool {
    graph
        .iter()
        .any(|(package, enabled)| package == "pyo3" && enabled.iter().any(|f| f == INSPECT))
}

#[test]
fn default_graph_excludes_the_stub_generator() -> Result<(), Box<dyn Error>> {
    let graph = normal_graph(&[])?;
    assert!(
        has_package(&graph, "pyo3"),
        "the graph should hold pyo3: {graph:?}"
    );
    assert!(
        !has_package(&graph, GENERATOR),
        "{GENERATOR} is in the default build of slopvac-plugin-py"
    );
    assert!(
        !pyo3_inspects(&graph),
        "the default build of slopvac-plugin-py turns on pyo3/{INSPECT}"
    );
    Ok(())
}
