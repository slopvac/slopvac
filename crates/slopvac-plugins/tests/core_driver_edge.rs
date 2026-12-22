//! The host takes the `slopvac-plugin` core without its `driver` feature.
//!
//! The driver owns stdin and stdout and runs the hook trait API for plugin authors; the host
//! must never build it. Every workspace edge to the core keeps `default-features = false` and
//! names no `driver`, and the core still has the gate, on by default for the SDKs. A crate that
//! turned the driver on would unify the feature into the host's build, so this reads every
//! normal and build edge in the workspace from `cargo metadata`, not only the host's.

use serde_json::Value;

const CORE: &str = "slopvac-plugin";
const DRIVER: &str = "driver";

#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn metadata() -> Value {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let out = std::process::Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("run cargo metadata");
    assert!(out.status.success(), "cargo metadata failed");
    serde_json::from_slice(&out.stdout).expect("cargo metadata JSON")
}

#[test]
fn no_workspace_edge_turns_on_the_core_driver() {
    let meta = metadata();
    let packages = meta["packages"].as_array().cloned().unwrap_or_default();
    let mut edges = Vec::new();
    let mut offenders = Vec::new();
    for pkg in &packages {
        for dep in pkg["dependencies"].as_array().into_iter().flatten() {
            let normal = dep["kind"].is_null() || dep["kind"] == "build";
            if dep["name"] != CORE || !normal {
                continue;
            }
            edges.push(pkg["name"].clone());
            let features = dep["features"].as_array().cloned().unwrap_or_default();
            if dep["uses_default_features"] != false || features.contains(&Value::from(DRIVER)) {
                offenders.push(pkg["name"].clone());
            }
        }
    }

    assert!(
        edges.contains(&Value::from("slopvac-plugins")),
        "the host depends on the core: {edges:?}"
    );
    assert_eq!(offenders, Vec::<Value>::new());
    let core = packages
        .iter()
        .find(|p| p["name"] == CORE)
        .map(|p| &p["features"]);
    assert_eq!(
        core.map(|f| (&f["default"], &f[DRIVER])),
        Some((
            &Value::from(vec![DRIVER]),
            &Value::from(Vec::<String>::new())
        ))
    );
}
