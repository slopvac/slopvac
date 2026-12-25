//! Every TypeScript example plugin passes the pure-Python conformance suite, the referee that
//! shares no code with the SDK (plugin-protocol.md section 12.2, P1 to P24).
//!
//! Each example in `packages/slopvac-plugin-ts/examples` is compiled with
//! `bun build --compile` into one executable that embeds the Bun runtime and this crate's
//! addon. The test runs `python -m slopvac_plugin.conformance` against each, with the
//! declaration and inputs of the Rust SDK example of the same name
//! (`crates/slopvac-plugin/tests/conformance/`), and expects the same statuses: each case
//! that applies to the hook kind passes, and the others skip.
//!
//! The nextest setup script `build-ts-examples` (`.config/nextest.toml`,
//! `scripts/ci/build-ts-examples.sh`) builds the addon and the executables once per run,
//! before the first test of this binary, and names their directory in `SLOPVAC_TS_EXAMPLES`.
//! The tests only read them, and never build. In CI a test fails when that variable or an
//! executable is missing, and it runs the referee only in the repository's locked uv
//! environment (`uv run --locked`), failing when that cannot import what the referee imports.
//! Outside CI it skips with a note when the setup script did not run (plain `cargo test`, or
//! no `bun`, `node` or `npm`), or when no Python imports the referee's dependencies.
//! The `ci` and `ci-pr` profiles leave this binary out, since their runners have no Bun; the
//! `ts-referee` profile runs it nightly and in the release gate
//! (`.github/workflows/ts-sdk-referee.yml`).
//!
//! One more test runs the compiled tagger fifty times to each ending, `shutdown` then `exit`
//! and `exit` alone, with its input held open so only `exit` can end it, and the referee's P11
//! and P13 fifty times, so an exit that is ignored, races the runtime's teardown, aborts or
//! loses the status fails it.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use slopvac_fs::fork_fence::FencedCommand as _;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

#[cfg(test)]
mod referee {
    use super::*;

    /// The examples other than the binary extractor, one per hook kind.
    pub(super) const OTHER_EXAMPLES: [&str; 7] = [
        "extractor",
        "fixer",
        "provider",
        "recipe",
        "reporter",
        "scorer",
        "tagger",
    ];

    fn in_ci() -> bool {
        std::env::var_os("CI").is_some()
    }

    /// The directory the setup script built the executables in, or `None` with a note when it
    /// did not run outside CI.
    fn examples_dir() -> Option<PathBuf> {
        let dir = std::env::var_os("SLOPVAC_TS_EXAMPLES").map(PathBuf::from);
        if dir.is_none() {
            assert!(
                !in_ci(),
                "CI must build the TypeScript examples: no SLOPVAC_TS_EXAMPLES, so the nextest \
                 setup script build-ts-examples did not run"
            );
            eprintln!(
                "skipped: the TypeScript examples are built by the nextest setup script \
                 build-ts-examples, which did not run or found no bun, node or npm"
            );
        }
        dir
    }

    /// The executables of `examples`, by name, or `None` with a note when they were not built
    /// outside CI.
    pub(super) fn examples(examples: &[&str]) -> Option<BTreeMap<String, PathBuf>> {
        let dir = examples_dir()?;
        Some(
            examples
                .iter()
                .map(|name| {
                    let path = dir.join(name);
                    assert!(
                        path.is_file(),
                        "scripts/ci/build-ts-examples.sh built no {name} at {}",
                        path.display()
                    );
                    ((*name).to_owned(), path)
                })
                .collect(),
        )
    }

    /// What the referee imports from its optional dependencies (`slopvac_plugin/conformance/
    /// schemas.py`). A Python counts only when it imports all of it: a `jsonschema` older than
    /// 4.18, as Ubuntu's `python3-jsonschema`, has no `referencing`.
    const PROBE: &str = "from jsonschema import Draft202012Validator, validators\n\
                         from referencing import Registry, Resource";

    /// The repository's locked uv environment (`uv.lock`), which installs
    /// `slopvac-plugin[conformance]`.
    fn locked() -> Vec<String> {
        ["uv", "run", "-q", "--locked", "--project", ROOT, "python"]
            .map(str::to_owned)
            .to_vec()
    }

    /// Whether `python` imports what the referee imports, with the error when it does not.
    fn probe(python: &[String]) -> Result<(), String> {
        let out = Command::new(&python[0])
            .args(&python[1..])
            .args(["-c", PROBE])
            .current_dir(ROOT)
            .output_fenced()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    /// The command prefix that runs the referee's Python, or `None` when there is none. CI uses
    /// only the locked environment and fails when it cannot import the referee's dependencies;
    /// outside CI the test also tries `python3` and a throwaway uv environment.
    pub(super) fn python() -> Option<Vec<String>> {
        if in_ci() {
            let python = locked();
            if let Err(e) = probe(&python) {
                panic!("CI must run the referee in the locked uv environment: {python:?}: {e}");
            }
            return Some(python);
        }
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
        ]
        .map(str::to_owned)
        .to_vec();
        let found = [locked(), vec!["python3".to_owned()], uv]
            .into_iter()
            .find(|args| probe(args).is_ok());
        if found.is_none() {
            eprintln!("skipped: no uv and no python3 with jsonschema 4.18 or later");
        }
        found
    }

    /// Run the suite against `example` and return each case's status, with whether the
    /// referee exited 0 (every applicable case passed).
    fn run(python: &[String], example: &str, exe: &Path) -> (bool, BTreeMap<String, String>) {
        run_only(python, example, exe, None)
    }

    /// [`run`] for the cases `only` names, comma-separated, or every case for `None`.
    pub(super) fn run_only(
        python: &[String],
        example: &str,
        exe: &Path,
        only: Option<&str>,
    ) -> (bool, BTreeMap<String, String>) {
        let dir = Path::new(ROOT).join("crates/slopvac-plugin/tests/conformance");
        let out = Command::new(&python[0])
            .args(&python[1..])
            .args(["-m", "slopvac_plugin.conformance", "--format", "json"])
            .args(only.map(|cases| ["--only", cases]).into_iter().flatten())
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
        let statuses = report["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["id"].as_str().unwrap().to_owned(),
                    r["status"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        (out.status.success(), statuses)
    }

    /// The cases that skip for each example because they do not apply to its hook kind, as for
    /// the Rust SDK's examples.
    fn skipped(example: &str) -> &'static [&'static str] {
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
        let (passed, statuses) = run(python, example, exe);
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
        assert!(passed, "{example}: the referee exited non-zero");
    }
}

/// The binary extractor covers the lifecycle cases every kind shares and the binary cases
/// P20 to P24.
#[test]
fn the_typescript_binary_extractor_example_passes_the_referee() {
    let Some(python) = referee::python() else {
        return;
    };
    let Some(built) = referee::examples(&["binary_extractor"]) else {
        return;
    };
    referee::check(&python, "binary_extractor", &built["binary_extractor"]);
}

/// The examples of the other seven hook kinds.
#[test]
fn every_other_typescript_example_passes_the_referee() {
    let Some(python) = referee::python() else {
        return;
    };
    let Some(built) = referee::examples(&referee::OTHER_EXAMPLES) else {
        return;
    };
    for (name, exe) in built {
        referee::check(&python, &name, &exe);
    }
}

/// One `Content-Length` frame of the JSON-RPC message `message`.
#[cfg(test)]
fn frame(message: &Value) -> Vec<u8> {
    let body = message.to_string();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

/// How long one exchange waits for a reply or for the exit before it kills the plugin. The
/// host's own kill comes two seconds after `exit` (plugin-protocol.md, section 3).
#[cfg(test)]
const EXCHANGE_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Read one `Content-Length` frame from `out` and parse its body, or `None` at the end of the
/// output.
#[cfg(test)]
fn read_frame(out: &mut impl std::io::BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if out.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(n) = line.strip_prefix("Content-Length: ") {
            length = Some(n.parse::<usize>().ok()?);
        }
    }
    let mut body = vec![0; length?];
    out.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

/// Run one exchange with `exe` and return how it ended: `initialize` and `initialized`, then
/// `shutdown` when `shut_down`, then `exit`. Each reply is read and checked before the next
/// message, and standard input stays open until the plugin exits, so only `exit` can end it:
/// an end of input gives the same statuses and would hide a plugin that ignores `exit`. A step
/// that takes longer than [`EXCHANGE_LIMIT`] kills the plugin and fails.
#[cfg(test)]
fn exchange(exe: &Path, shut_down: bool) -> std::process::ExitStatus {
    use std::io::{BufReader, Write as _};
    use std::process::Stdio;
    use std::time::Instant;
    let mut child = Command::new(exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn_fenced()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let (frames, replies) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Some(frame) = read_frame(&mut output) {
            if frames.send(frame).is_err() {
                break;
            }
        }
    });
    let reply = |child: &mut std::process::Child| {
        replies.recv_timeout(EXCHANGE_LIMIT).unwrap_or_else(|e| {
            let _ = child.kill();
            panic!("no reply ({e}); the plugin was killed")
        })
    };
    let mut send = |message: Value| input.write_all(&frame(&message)).unwrap();
    send(serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": 2, "minProtocolVersion": 1,
            "hostInfo": {"name": "exit-loop", "version": "1"},
            "capabilities": {"hooks": ["tagger"], "features": []},
            "offline": true,
            "limits": {"maxMessageBytes": 16_777_216, "maxBatchDocuments": 64},
        },
    }));
    let initialized = reply(&mut child);
    assert_eq!(initialized["id"], 1, "{initialized}");
    assert_eq!(initialized["result"]["protocolVersion"], 1, "{initialized}");
    send(serde_json::json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
    if shut_down {
        send(serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "shutdown"}));
        assert_eq!(
            reply(&mut child),
            serde_json::json!({"jsonrpc": "2.0", "id": 2, "result": null})
        );
    }
    send(serde_json::json!({"jsonrpc": "2.0", "method": "exit"}));
    let end = Instant::now() + EXCHANGE_LIMIT;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the plugin ignored `exit` with its input open; it was killed");
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    drop(input);
    status
}

/// The compiled plugin ends the process with the driver's status, never aborts and never loses
/// it at exit (plugin-protocol.md, section 3, step 5). Fifty exchanges of each ending, with
/// input held open so only `exit` can end the plugin, and fifty runs of the referee's P11 and
/// P13 catch an exit that races the runtime's teardown.
#[test]
fn the_typescript_tagger_exits_with_the_protocol_status_on_every_run() {
    use std::os::unix::process::ExitStatusExt as _;
    let Some(python) = referee::python() else {
        return;
    };
    let Some(built) = referee::examples(&["tagger"]) else {
        return;
    };
    let exe = &built["tagger"];
    let mut wrong = Vec::new();
    for run in 0..50 {
        for (shut_down, want) in [(true, 0), (false, 1)] {
            let status = exchange(exe, shut_down);
            if status.code() != Some(want) {
                wrong.push((run, want, status.code(), status.signal()));
            }
        }
        let (passed, statuses) = referee::run_only(&python, "tagger", exe, Some("P11,P13"));
        if !passed {
            wrong.push((run, -1, None, None));
            eprintln!("run {run}: {statuses:?}");
        }
    }
    assert!(wrong.is_empty(), "(run, wanted, status, signal): {wrong:?}");
}
