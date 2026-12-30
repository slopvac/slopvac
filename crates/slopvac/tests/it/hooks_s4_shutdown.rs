//! The verdict of a `lint` run includes what the shutdown of its code plugins finds: the final
//! drain of each plugin's output is counted, and a cap that only that drain crosses makes the run
//! incomplete (threat model P3 and section 5.5).
//!
//! Each case starts plugin processes through the CLI and takes 1 s or more, because the cap under
//! test is crossed only by the final drain of a real shutdown, so they run nightly and in the
//! merge queue (`.config/nextest.toml`, profile `ci-pr`).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::hooks_s4;
use slopvac_fs::fork_fence::FencedCommand as _;

use hooks_s4::{FIRST_PERSON, INFLATION, MARKETING, Plugin, World, fixer_entry};

const IDS: [&str; 5] = ["p1", "p2", "p3", "p4", "p5"];

/// One rule for each plugin, each with a finding in [`DOC`], so every fixer is called.
const RULES: [&str; 5] = [
    MARKETING,
    FIRST_PERSON,
    INFLATION,
    "core:prose-inflation.business-jargon",
    "core:prose-inflation.intensifier",
];

const DOC: &str = "# T\n\nIt is effortless. We delve into it. We leverage synergy. Very unique.\n";

/// A world with the fixer plugins `ids`, the n-th routed the n-th of [`RULES`], trusted.
fn fixers(ids: &[&'static str]) -> World {
    let plugins: Vec<Plugin> = ids.iter().map(|id| Plugin::fixers(id, &["fix"])).collect();
    let config: String = ids
        .iter()
        .zip(RULES)
        .map(|(id, rule)| fixer_entry(&format!("{id}:fix"), &[rule]))
        .collect();
    let world = World::new(&plugins, &config);
    world.trust();
    world.write("a.md", DOC);
    world
}

/// Five plugins each answer their fixer within every cap, then send 801 unsolicited messages
/// at `shutdown`: 801 is within each plugin's cap of 1,000, and 4,005 in all crosses the run's
/// cap of 4,000 during the final drain only. The run is incomplete and exits 2.
#[test]
fn nightly_a_run_budget_crossed_only_by_the_final_drain_makes_the_run_incomplete() {
    let world = fixers(&IDS);
    for id in IDS {
        world.shutdown_noise(id, 801);
    }

    let run = world.fix("a.md", &[]);

    let spawns: Vec<usize> = IDS.iter().map(|id| world.spawns(id)).collect();
    assert_eq!(spawns, [1; 5], "each plugin started once");
    assert_eq!(run.code(), Some(2), "{}", run.stderr());
    assert_eq!(run.report()["summary"]["passed"], false);
    assert!(
        run.stderr().contains("plugin-protocol-violation"),
        "{}",
        run.stderr()
    );
}

/// The control: 800 messages each, 4,000 in all, stay within the run's cap. All five plugins
/// start and get their fixer request, so the drain reads all 4,000, and the run ends as a run
/// with quiet plugins does: its findings fail the gate with exit 1, and no error is printed.
#[test]
fn nightly_a_final_drain_within_the_run_budget_leaves_the_verdict_alone() {
    let world = fixers(&IDS);
    for id in IDS {
        world.shutdown_noise(id, 800);
    }

    let run = world.fix("a.md", &[]);

    let spawns: Vec<usize> = IDS.iter().map(|id| world.spawns(id)).collect();
    assert_eq!(
        spawns, [1; 5],
        "each plugin started once, so 4,000 messages were drained"
    );
    let fixed: Vec<usize> = IDS.iter().map(|id| world.fix_requests(id).len()).collect();
    assert_eq!(fixed, [1; 5], "each plugin got its fixer request");
    assert_eq!(run.code(), Some(1), "{}", run.stderr());
    assert_eq!(
        run.report()["summary"]["passed"],
        false,
        "the findings fail the gate"
    );
    let rules: Vec<String> = run.findings().into_iter().map(|(rule, _)| rule).collect();
    for rule in RULES {
        assert!(rules.iter().any(|r| r == rule), "{rule} missing: {rules:?}");
    }
    assert_eq!(run.stderr(), "", "no error line");
}

/// One plugin sends 1,001 unsolicited messages at `shutdown`, past its own cap of 1,000: the
/// violation that its final drain finds makes the run incomplete too.
#[test]
fn nightly_a_plugin_cap_crossed_by_the_final_drain_makes_the_run_incomplete() {
    let world = fixers(&["p1"]);
    world.shutdown_noise("p1", 1001);

    let run = world.fix("a.md", &[]);

    assert_eq!(run.code(), Some(2), "{}", run.stderr());
    assert_eq!(run.report()["summary"]["passed"], false);
    // The host's own reason, not taken from the plugin's output, is shown as is.
    assert!(
        run.stderr().contains("plugin-protocol-violation")
            && run.stderr().contains("more than 1000 unsolicited messages"),
        "{}",
        run.stderr()
    );
}

/// A text that stands for private document content in a key of the plugin's output.
const PRIVATE: &str = "PRIVATE-MARKER-7f3c";

/// The fixer answers its request, then sends a frame at `shutdown` whose body repeats a key
/// that holds [`PRIVATE`]. The final drain refuses it as a protocol violation, and the run is
/// incomplete, but the diagnostic names the violation without quoting the plugin's output.
#[test]
fn nightly_a_malformed_frame_read_by_the_final_drain_fails_the_run_without_quoting_it() {
    let world = fixers(&["p1"]);
    let body =
        format!(r#"{{"jsonrpc":"2.0","method":"noise","params":{{"{PRIVATE}":1,"{PRIVATE}":2}}}}"#);
    world.shutdown_raw("p1", &body);

    let run = world.fix("a.md", &[]);

    assert_eq!(world.fix_requests("p1").len(), 1, "the fixer was answered");
    assert_eq!(run.code(), Some(2), "{}", run.stderr());
    assert_eq!(run.report()["summary"]["passed"], false);
    assert!(
        run.stderr().contains("plugin-protocol-violation"),
        "{}",
        run.stderr()
    );
    assert!(!run.stderr().contains(PRIVATE), "{}", run.stderr());
    assert!(!run.stdout().contains(PRIVATE), "{}", run.stdout());
}

/// Holds the file descriptors that one client of the Unix socket `argv[1]` passes, until its
/// standard input closes. It prints `ready` once it listens.
const HOLDER: &str = r#"
import socket, sys
srv = socket.socket(socket.AF_UNIX)
srv.bind(sys.argv[1])
srv.listen(1)
print("ready", flush=True)
conn, _ = srv.accept()
_, fds, _, _ = socket.recv_fds(conn, 16, 2)
conn.send(b"k")
sys.stdin.read()
"#;

/// A process apart from the plugin's group that holds the pipes the plugin passes it.
struct Holder(std::process::Child);

impl Holder {
    fn listen(socket: &std::path::Path) -> Self {
        use std::io::BufRead as _;
        use std::process::{Command, Stdio};
        let mut child = Command::new(hooks_s4::python())
            .args(["-c", HOLDER])
            .arg(socket)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn_fenced()
            .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.as_mut().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line.trim(), "ready");
        Self(child)
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The plugin passes its output pipes at `shutdown` to a process outside its group, as a
/// helper it handed them to would hold them, so the host's final drain cannot read them to the
/// end: output past that point goes uncounted, and the run is incomplete.
#[cfg(unix)]
#[test]
fn nightly_output_that_the_final_drain_cannot_finish_counting_makes_the_run_incomplete() {
    let world = fixers(&["p1"]);
    let dir = tempfile::Builder::new()
        .prefix("svh")
        .tempdir_in("/tmp")
        .unwrap();
    let socket = dir.path().join("s");
    let _holder = Holder::listen(&socket);
    world.shutdown_hand_off("p1", &socket);

    let run = world.fix("a.md", &[]);

    assert_eq!(run.code(), Some(2), "{}", run.stderr());
    assert_eq!(run.report()["summary"]["passed"], false);
    assert!(
        run.stderr().contains("plugin-protocol-violation")
            && run.stderr().contains("not all of it was counted"),
        "{}",
        run.stderr()
    );
}

/// The plugins of every config of a run charge one output budget (config.md, section 1.3.5).
/// The root config and `c/` route the same five fixers, each config from its own copy; only the
/// first process of each plugin, the root's, sends `noise` messages at `shutdown`. The root's
/// plugins shut down before `c/` starts its own. Past the run's cap of 4,000, the breach makes
/// the run incomplete and starts no plugin of `c/`, whose file is reported with each fixer
/// failed; at the cap, `c/` starts and fixes its file.
#[rstest::rstest]
#[case::past_the_cap(801, 1, Some(2), &["c/a.md"; 5])]
#[case::at_the_cap(800, 2, Some(1), &[])]
fn nightly_one_output_budget_spans_the_plugins_of_every_config(
    #[case] noise: usize,
    #[case] starts: usize,
    #[case] code: Option<i32>,
    #[case] failed: &[&str],
) {
    let world = fixers(&IDS);
    world.nested("c");
    world.write("c/a.md", DOC);
    for id in IDS {
        world.shutdown_noise_once(id, noise);
    }

    let run = world.run(&["lint", "--fix", "--format", "json", "a.md", "c/a.md"]);

    let spawns: Vec<usize> = IDS.iter().map(|id| world.spawns(id)).collect();
    assert_eq!(spawns, [starts; 5], "{}", run.stderr());
    let fixed: Vec<usize> = IDS.iter().map(|id| world.fix_requests(id).len()).collect();
    assert_eq!(fixed, [starts; 5], "{}", run.stderr());
    assert_eq!(run.code(), code, "{}", run.stderr());
    assert_eq!(
        run.stderr().contains("plugin-protocol-violation"),
        starts == 1,
        "{}",
        run.stderr()
    );
    let paths: Vec<&str> = run.report()["documents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["path"].as_str())
        .collect();
    // Both documents reach the report; past the cap, each fixer of `c/` fails on its file.
    assert_eq!(paths, ["a.md", "c/a.md"], "{}", run.report());
    let violations: Vec<&str> = run.report()["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["code"] == "plugin-protocol-violation")
        .filter_map(|n| n["path"].as_str())
        .collect();
    assert_eq!(violations, failed, "{}", run.report());
}
