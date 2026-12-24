//! Plugins started from independently defaulted configs draw on one in-flight budget for binary
//! requests (plugin-protocol.md section 5.5.6, step 2: one budget of 64 MiB for the host).
//!
//! The test reads the process-wide budget, so it lives alone in this test binary: no other
//! test of the process holds bytes in it.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

#[expect(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "shared test support: a panic is a failed test"
)]
use crate::common;

use std::sync::{Arc, Barrier};
use std::thread;

use common::*;
use serde_json::json;
use slopvac_extract::{BinaryFormat, MAX_IN_FLIGHT_BYTES, Reply};
use slopvac_plugins::protocol::{FeatureSet, HookDecl};
use slopvac_plugins::{DrainHook, HostConfig, InFlightBudget, Plugin, PluginDeclaration};

const HOOK: &str = "office123";
/// A file of this many bytes for [`HOOK`] reserves [`RESERVED`] bytes: the raw bytes, 40000
/// of base64 and a request of 40168.
const FILE: usize = 30_000;
const RESERVED: u64 = 110_168;

fn start(name: &str, cfg: &HostConfig) -> (ScratchDir, Plugin) {
    let hook = HookDecl {
        formats: vec!["docx".to_owned()],
        ..HookDecl::new("binary-extractor", HOOK)
    };
    let o = json!({
        "capabilities": {"hooks": [&hook]},
        "limits": {"maxMessageBytes": 1 << 20},
        "x-binary": {},
    });
    let decl = PluginDeclaration {
        network: false,
        hooks: vec![hook],
        features: FeatureSet::default(),
    };
    let dir = scratch(name);
    let pidfile = dir.join("pid");
    let spec = spec_with("ok", &o, Some(&pidfile), decl);
    let plugin = Plugin::start(&spec, cfg, &Allow).expect("plugin starts");
    (dir, plugin)
}

/// TM-79: plugins started from separate configs draw on one host budget.
#[test]
fn plugins_from_independently_defaulted_configs_share_the_host_budget() {
    let host = InFlightBudget::host();
    assert_eq!(host.capacity(), MAX_IN_FLIGHT_BYTES);
    assert_eq!(host.held(), 0);
    // Each request stops while it holds its reservation, until the test has read the budget.
    let both = Arc::new(Barrier::new(3));
    let pause = |both: &Arc<Barrier>| {
        let both = Arc::clone(both);
        DrainHook::new(move || {
            both.wait();
            both.wait();
        })
    };
    // Two configs, each built from its own `HostConfig::default()`: nothing is shared by hand.
    let a_cfg = HostConfig {
        binary_reserved_hook: Some(pause(&both)),
        ..cfg()
    };
    let b_cfg = HostConfig {
        binary_reserved_hook: Some(pause(&both)),
        ..cfg()
    };
    let (_dir_a, a) = start("binary-host-budget-a", &a_cfg);
    let (_dir_b, b) = start("binary-host-budget-b", &b_cfg);
    let file = vec![7_u8; FILE];

    let (ra, rb, held) = thread::scope(|s| {
        let ra = s.spawn(|| a.binary_extract(HOOK, BinaryFormat::Docx, &file, None));
        let rb = s.spawn(|| b.binary_extract(HOOK, BinaryFormat::Docx, &file, None));
        both.wait();
        let held = InFlightBudget::host().held();
        both.wait();
        (ra.join().unwrap(), rb.join().unwrap(), held)
    });

    assert_eq!(
        held,
        2 * RESERVED,
        "both plugins hold their bytes in the one host budget"
    );
    assert!(matches!(ra, Ok(Reply::Read(_))), "{ra:?}");
    assert!(matches!(rb, Ok(Reply::Read(_))), "{rb:?}");
    assert_eq!(InFlightBudget::host().held(), 0, "both came back");
    assert_eq!(InFlightBudget::host().waited(), 0, "64 MiB holds both");
}
