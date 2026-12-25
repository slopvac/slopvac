//! The production host builds the `slopvac-plugin` core without its `driver` feature.
//!
//! The driver owns stdin and stdout and runs the hook trait API for plugin authors; the host
//! must never build it. A crate that turned the driver on anywhere in the host's dependency
//! graph, directly or by forwarding a feature, would unify it into the host's build. So this
//! reads the features Cargo resolves for the `slopvac` binary's normal and build graph, not the
//! manifests: an SDK elsewhere in the workspace may enable `driver` for its own build.

use slopvac_fs::fork_fence::FencedCommand as _;

const CORE: &str = "slopvac-plugin";

/// The features Cargo resolves for the core when it builds `package` for production.
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]
fn core_features(package: &str) -> Vec<String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let out = std::process::Command::new(cargo)
        .args([
            "tree",
            "--offline",
            "--package",
            package,
            "--edges",
            "normal,build,features",
            "--invert",
            CORE,
            "--depth",
            "0",
            "--prefix",
            "none",
            "--format",
            "{p}|{f}",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output_fenced()
        .expect("run cargo tree");
    assert!(
        out.status.success(),
        "cargo tree failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).expect("utf-8");
    let line = text
        .lines()
        .find(|l| l.starts_with(&format!("{CORE} ")))
        .unwrap_or_else(|| panic!("{package} builds no {CORE}: {text}"));
    let (_, features) = line.split_once('|').expect("{p}|{f}");
    features
        .split(',')
        .filter(|f| !f.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The host turns on `schema` only: it generates the protocol schema from the core's wire types.
#[test]
fn the_production_host_builds_the_core_without_the_driver() {
    assert_eq!(core_features("slopvac"), ["schema"]);
}

/// The check sees a resolved feature: built for itself, the core has its default driver.
#[test]
fn the_core_on_its_own_resolves_the_driver() {
    assert_eq!(core_features(CORE), ["default", "driver"]);
}
