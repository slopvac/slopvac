//! The `binary-extractor/extract` hook through the public host path (plugin-protocol.md
//! section 5.5): the request size checks of section 5.5.6 at a 64 KiB negotiated frame, the
//! reply bound, the hook timer, the four per-document error codes, invalid output, and the
//! locator vectors of `binary-locator-escape.json`.
//!
//! The fake plugin answers from the `x-binary` key of its overrides (see the fixture).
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
mod common;

use std::fs;
use std::io::{Cursor, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use common::*;
use rstest::rstest;
use serde_json::{Value, json};
use slopvac_engine::builtin_binary_extractor;
use slopvac_extract::{
    BinaryFormat, BudgetName, DeclineReason, Disposition, Extractor, Failure, Outcome, ReadOutcome,
    Reply, validate,
};
use slopvac_model::SegmentRange;
use slopvac_plugins::protocol::{FeatureSet, HookDecl};
use slopvac_plugins::{
    DrainHook, HookKind, HostConfig, InFlightBudget, Plugin, PluginDeclaration, PluginError,
    ReadHook, Timeouts,
};

/// A hook id of nine characters. With it and the document id `d1`, a request for a file of
/// 49026 bytes is exactly 65536 bytes: an envelope of 168 bytes and 65368 of base64.
const HOOK: &str = "office123";
/// One character longer, so the same file needs one byte more than the limit.
const LONG_HOOK: &str = "office1234";
/// The smallest `maxMessageBytes` the protocol allows.
const FLOOR: u64 = 65536;
/// The file that fills a request for [`HOOK`] at [`FLOOR`] exactly.
const FULL: usize = 49026;
/// The cause of a write that missed its deadline.
const WRITE_BLOCKED: &str = "the write to the plugin blocked";
/// A hook timer and a cancel grace far longer than [`NO_HANG`], so neither can end a call that
/// a test waits for: only the event under test can.
const LONG: Duration = Duration::from_secs(600);

const LOCATORS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../schemas/v3/conformance/plugin-protocol/binary-locator-escape.json"
);
const SCHEMAS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/v3");
const BASE: &str = "https://slopvac.github.io/slopvac/schemas/v3";

fn binary_hook(id: &str, formats: &[&str]) -> HookDecl {
    HookDecl {
        formats: formats.iter().map(|f| (*f).to_owned()).collect(),
        ..HookDecl::new("binary-extractor", id)
    }
}

fn declaration(hooks: Vec<HookDecl>, optional: &[&str]) -> PluginDeclaration {
    PluginDeclaration {
        network: false,
        hooks,
        features: FeatureSet {
            required: Vec::new(),
            optional: optional.iter().map(|f| (*f).to_owned()).collect(),
        },
    }
}

/// Initialize overrides that offer `hooks`, negotiate `max` and script the answer.
fn overrides(hooks: &[HookDecl], max: u64, script: &Value) -> Value {
    json!({
        "capabilities": {"hooks": hooks},
        "limits": {"maxMessageBytes": max},
        "x-binary": script,
    })
}

struct Run {
    plugin: Plugin,
    pidfile: PathBuf,
    _dir: ScratchDir,
}

impl Run {
    /// The `binary-extractor/extract` requests the plugin received.
    fn requests(&self) -> Vec<Value> {
        received(&self.pidfile)
            .into_iter()
            .filter(|m| m["method"] == "binary-extractor/extract")
            .collect()
    }
}

fn start_with(name: &str, mode: &str, decl: PluginDeclaration, o: &Value, cfg: &HostConfig) -> Run {
    let dir = scratch(name);
    let pidfile = dir.join("pid");
    let _ = fs::remove_file(log_path(&pidfile));
    let spec = spec_with(mode, o, Some(&pidfile), decl);
    let plugin = Plugin::start(&spec, cfg, &Allow).expect("plugin starts");
    Run {
        plugin,
        pidfile,
        _dir: dir,
    }
}

/// A plugin that offers [`HOOK`] for docx at the 16 MiB default and answers with `script`.
fn start_scripted(name: &str, script: &Value) -> Run {
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let o = overrides(&hooks, 1 << 20, script);
    start_with(name, "ok", declaration(hooks, &[]), &o, &cfg())
}

fn extract(run: &Run, bytes: &[u8]) -> Result<Reply, PluginError> {
    run.plugin
        .binary_extract(HOOK, BinaryFormat::Docx, bytes, Some("docs/a.docx"))
}

fn segment(locator: &str) -> Value {
    json!({"part": "word/document.xml", "locator": locator, "span": {"start": 0, "end": 4},
           "text": "Hello.", "context": "prose", "role": "body"})
}

fn extracted(locator: &str) -> Value {
    json!({"entry": {"outcome": "extracted", "segments": [segment(locator)]}})
}

/// TM-66: the full container arrives for a format the hook declared.
#[test]
fn a_file_reaches_the_plugin_as_base64_and_its_reply_is_validated() {
    let run = start_scripted("binary-base64", &json!({}));
    let bytes = b"\x00\x01PK\xff\xfe=\n";
    let reply = extract(&run, bytes).unwrap();
    let [request] = run.requests().try_into().unwrap();
    let params = &request["params"];
    assert_eq!(params["extractor"], HOOK);
    let document = &params["documents"][0];
    assert_eq!(document["bytes"], STANDARD.encode(bytes));
    assert_eq!(document["byte_length"], 8);
    assert_eq!(document["format"], "docx");
    assert_eq!(document["id"], "d1");
    assert!(
        document.get("path").is_none(),
        "document-path was not granted"
    );
    let Reply::Read(extraction) = &reply else {
        panic!("a read: {reply:?}");
    };
    assert_eq!(extraction.segments[0].text, "docx 8");
    let outcome = validate(8, reply, Extractor::Plugin).unwrap();
    assert_eq!(outcome.disposition("a.docx"), Disposition::Complete);
}

#[test]
fn the_raw_call_refuses_the_binary_hook_before_it_sends_a_frame() {
    let run = start_scripted("binary-raw-call", &json!({}));
    let params = json!({"extractor": HOOK, "documents": [
        {"id": "d1", "format": "docx", "byte_length": 2, "bytes": "UEs="}
    ]});
    let refused = run
        .plugin
        .call(HookKind::BinaryExtractor, HOOK, params)
        .unwrap_err();
    assert_eq!(refused.slopvac_code(), "plugin-usage");
    let text = refused.to_string();
    assert!(text.contains("binary_extract"), "{text}");
    assert!(run.requests().is_empty(), "no frame reached the plugin");
    // The plugin is still usable through the typed path.
    extract(&run, b"PK").unwrap();
    assert_eq!(run.requests().len(), 1);
}

#[test]
fn the_path_reaches_the_plugin_only_with_document_path() {
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let mut o = overrides(&hooks, 1 << 20, &json!({}));
    o["capabilities"]["features"] = json!({"optional": ["document-path"]});
    let decl = declaration(hooks, &["document-path"]);
    let run = start_with("binary-path", "ok", decl, &o, &cfg());
    extract(&run, b"PK").unwrap();
    let [request] = run.requests().try_into().unwrap();
    assert_eq!(request["params"]["documents"][0]["path"], "docs/a.docx");
}

/// The raw frames the plugin read, header included, from its `.wire` capture.
fn frame_lengths(pidfile: &Path) -> Vec<usize> {
    let mut wire = pidfile.as_os_str().to_owned();
    wire.push(".wire");
    let raw = fs::read(PathBuf::from(wire)).unwrap();
    let text = String::from_utf8_lossy(&raw);
    text.match_indices("Content-Length: ")
        .map(|(at, tag)| {
            let digits: String = text[at + tag.len()..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse().unwrap()
        })
        .collect()
}

/// TM-75: a frame that fits is sent, and one byte more is `message-too-large` and unsent.
#[test]
fn a_request_that_fills_a_64_kib_frame_is_sent_and_one_byte_more_is_refused_unsent() {
    let hooks = vec![
        binary_hook(HOOK, &["docx"]),
        binary_hook(LONG_HOOK, &["docx"]),
    ];
    let o = overrides(&hooks, FLOOR, &json!({}));
    let run = start_with("binary-floor", "wire", declaration(hooks, &[]), &o, &cfg());
    assert_eq!(run.plugin.negotiated().max_message_bytes, 65536);
    let full = vec![7_u8; FULL];

    let at = run
        .plugin
        .binary_extract(HOOK, BinaryFormat::Docx, &full, None);
    let over_envelope = run
        .plugin
        .binary_extract(LONG_HOOK, BinaryFormat::Docx, &full, None);
    let over_payload =
        run.plugin
            .binary_extract(HOOK, BinaryFormat::Docx, &vec![7_u8; FULL + 1], None);

    let frames = frame_lengths(&run.pidfile);
    assert_eq!(
        frames.iter().filter(|&&n| n == 65536).count(),
        1,
        "{frames:?}"
    );
    assert!(frames.iter().all(|&n| n <= 65536), "{frames:?}");
    assert!(matches!(at, Ok(Reply::Read(_))), "{at:?}");
    assert_eq!(code(&over_envelope), "message-too-large");
    assert_eq!(code(&over_payload), "message-too-large");
    assert_eq!(run.requests().len(), 1, "a refused request is never sent");
}

/// TM-79: a reservation that the budget can never hold fails the document unsent.
#[test]
fn a_reservation_over_the_in_flight_budget_fails_the_document_unsent() {
    let max: u64 = 32 << 20;
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let o = overrides(&hooks, max, &json!({}));
    let config = HostConfig {
        max_message_bytes: 32 << 20,
        ..cfg()
    };
    let run = start_with(
        "binary-in-flight",
        "ok",
        declaration(hooks, &[]),
        &o,
        &config,
    );
    // binary-frames.json, reservation-over-the-in-flight-budget-is-rejected.
    let reply = extract(&run, &vec![0_u8; 18_874_368]).unwrap();
    let budget = Failure::Budget {
        budget: BudgetName::InFlight,
        limit: 67_108_864,
    };
    assert_eq!(reply, Reply::Failed(budget));
    assert_eq!(run.requests(), Vec::<Value>::new(), "nothing was sent");
}

/// TM-75: a request that cannot fit `maxMessageBytes` is refused before any reservation, so
/// the in-flight budget is never involved: nothing is held, nothing was ever held, and
/// nothing is sent.
#[test]
fn a_frame_that_cannot_fit_never_reaches_the_in_flight_budget() {
    let budget = Arc::new(InFlightBudget::new(16 << 20));
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let o = overrides(&hooks, FLOOR, &json!({}));
    let config = HostConfig {
        binary_budget: Arc::clone(&budget),
        ..cfg()
    };
    let run = start_with(
        "binary-too-large",
        "wire",
        declaration(hooks, &[]),
        &o,
        &config,
    );
    let reply = run
        .plugin
        .binary_extract(HOOK, BinaryFormat::Docx, &vec![7_u8; FULL + 1], None);
    assert_eq!(code(&reply), "message-too-large");
    assert_eq!(budget.peak(), 0, "no reservation was made");
    assert_eq!(budget.held(), 0);
    assert_eq!(run.requests(), Vec::<Value>::new(), "nothing was sent");
}

#[rstest]
#[case::at_the_limit(65536, true)]
#[case::one_byte_over(65537, false)]
fn a_reply_over_the_negotiated_limit_is_a_protocol_violation(
    #[case] size: u64,
    #[case] read: bool,
) {
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let o = overrides(&hooks, FLOOR, &json!({"reply_size": size}));
    let run = start_with(
        &format!("binary-reply-{size}"),
        "ok",
        declaration(hooks, &[]),
        &o,
        &cfg(),
    );
    let reply = extract(&run, b"PK");
    if read {
        assert!(matches!(reply, Ok(Reply::Read(_))), "{reply:?}");
    } else {
        assert_eq!(code(&reply), "plugin-protocol-violation");
    }
}

/// TM-74, the plugin half: a plugin that hangs in `binary-extractor/extract` is a
/// `plugin-timeout` at the hook timeout. The first-party half, the cooperative deadline
/// between parts, is tested in `crates/slopvac/tests/lint_binary_threats.rs`.
#[test]
fn a_plugin_that_does_not_answer_in_time_is_a_timeout() {
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let o = overrides(&hooks, 1 << 20, &json!({"hang": true}));
    let run = start_with("binary-hang", "ok", declaration(hooks, &[]), &o, &tight());
    let started = std::time::Instant::now();
    let reply = extract(&run, b"PK");
    assert_eq!(code(&reply), "plugin-timeout");
    assert!(started.elapsed() < NO_HANG);
}

/// Section 6.3: the hook timer governs the whole request, its write included, so an answer
/// that arrives before the request is written does not end the call. A plugin that answers
/// from the head of a request and then stops reading leaves the host's write blocked on a full
/// pipe. The reader's reply seam sees every reply, `initialize` included, so the test waits
/// for the binary request's own id there: the host has the answer while the call still waits
/// for the write. The test then kills the plugin, which ends the write, and the call ends with
/// the plugin's exit, not with the answer. The hook timer is far longer than any of this.
#[test]
fn an_answer_before_the_request_is_written_waits_for_the_write() {
    let budget = Arc::new(InFlightBudget::new(16 << 20));
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let script = json!({"early_reply": {"outcome": "empty"}});
    let o = overrides(&hooks, 4 << 20, &script);
    let (replied_tx, replied_rx) = mpsc::channel();
    let config = HostConfig {
        binary_budget: Arc::clone(&budget),
        reply_hook: Some(ReadHook::new(move |id| {
            let _ = replied_tx.send(id);
        })),
        timeouts: Timeouts {
            hook: LONG,
            cancel_grace: LONG,
            ..tight().timeouts
        },
        ..tight()
    };
    let decl = declaration(hooks, &[]);
    let run = Arc::new(start_with("binary-early", "ok", decl, &o, &config));
    // The reader thread delivers the initialize reply to the seam after `start_with` returns.
    let init = replied_rx
        .recv_timeout(NO_HANG)
        .expect("the initialize reply reached the seam");
    let at_start = vec![init];
    let (tx, rx) = mpsc::channel();
    let caller = Arc::clone(&run);
    thread::spawn(move || {
        // Far more than a pipe holds, so the write cannot finish while the plugin does not read.
        let reply = extract(&caller, &vec![7_u8; 2 << 20]);
        let _ = tx.send((reply, budget.held()));
    });
    let answered = replied_rx
        .recv_timeout(NO_HANG)
        .expect("the host received an answer during the call");
    // The plugin writes its process id and the request id before it answers.
    let file = fs::read_to_string(&run.pidfile).unwrap();
    let [pid, id] = file.lines().collect::<Vec<_>>().try_into().unwrap();
    let id: u64 = id.parse().unwrap();
    assert_eq!(answered, id, "the answer is the binary request's own");
    assert!(!at_start.contains(&id), "{at_start:?}");
    assert_eq!(
        rx.try_recv().err(),
        Some(mpsc::TryRecvError::Empty),
        "the answer does not end the call while the write is blocked"
    );
    end(&[pid.parse().unwrap()]);
    let (reply, held) = rx
        .recv_timeout(NO_HANG)
        .expect("the kill ends the write and the call");
    assert!(
        matches!(&reply, Err(PluginError::Exited { .. })),
        "{reply:?}"
    );
    assert_eq!(held, 0, "the reservation came back with the call");
    assert_eq!(
        run.plugin.failure(),
        reply.err(),
        "the connection is torn down"
    );
}

/// Section 6.3: a blocked write ends at the hook deadline with a kill. A plugin that stops
/// reading and never answers gets no cancel grace: a cancel frame would only queue behind the
/// blocked write. The call ends as a write timeout and the reservation comes back with it. The
/// cancel grace is far longer than the wait for the call, so a host that waits it out fails
/// the wait.
#[test]
fn a_write_still_blocked_at_the_deadline_kills_the_plugin_without_cancel_grace() {
    let budget = Arc::new(InFlightBudget::new(16 << 20));
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let o = overrides(&hooks, 4 << 20, &json!({"stall": true}));
    let config = HostConfig {
        binary_budget: Arc::clone(&budget),
        timeouts: Timeouts {
            cancel_grace: Duration::from_secs(600),
            ..tight().timeouts
        },
        ..tight()
    };
    let run = start_with("binary-stall", "ok", declaration(hooks, &[]), &o, &config);
    let (tx, rx) = mpsc::channel();
    let caller = thread::spawn(move || {
        // Far more than a pipe holds, so the write cannot finish while the plugin does not read.
        let reply = extract(&run, &vec![7_u8; 2 << 20]);
        let _ = tx.send((reply, budget.held(), run.plugin.failure()));
    });
    let (reply, held, failure) = rx
        .recv_timeout(NO_HANG)
        .expect("the call ends at the hook deadline, not after the cancel grace");
    // The thread owns the run and its scratch directory; wait for both to be dropped.
    caller.join().unwrap();
    assert!(
        matches!(&reply, Err(PluginError::Timeout { what, .. }) if what == WRITE_BLOCKED),
        "{reply:?}"
    );
    assert_eq!(held, 0, "the reservation came back with the call");
    assert_eq!(
        failure.map(|e| e.slopvac_code()),
        Some("plugin-timeout"),
        "the connection is torn down"
    );
}

/// [`an_answer_before_the_request_is_written_waits_for_the_write`] with the host's own hook
/// deadline: an answer that arrives while the write is blocked does not lift the deadline. The
/// host has queued the binary request's answer (the reply seam, by its id), and at the deadline
/// it kills the plugin as a write timeout; the reservation comes back with the call. The cancel
/// grace is far longer than the wait for the call, and the test never kills the plugin: it keeps
/// the plugin handle, so only the host's kill can end the child before the test looks.
#[test]
fn an_answer_before_a_blocked_write_does_not_lift_the_hook_deadline() {
    let budget = Arc::new(InFlightBudget::new(16 << 20));
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let script = json!({"early_reply": {"outcome": "empty"}});
    let o = overrides(&hooks, 4 << 20, &script);
    let (replied_tx, replied_rx) = crossbeam_channel::unbounded();
    let (in_time_tx, in_time_rx) = crossbeam_channel::unbounded();
    let config = HostConfig {
        binary_budget: Arc::clone(&budget),
        reply_hook: Some(ReadHook::new(move |id| {
            // The receiver lives to the end of the test; a later reply has nobody to tell.
            let _ = replied_tx.send(id);
        })),
        in_time_hook: Some(ReadHook::new(move |id| {
            let _ = in_time_tx.send(id);
        })),
        timeouts: Timeouts {
            // Headroom: the deadline runs from the call's start, and a slow runner can delay
            // the caller past a tight one before it classifies the early answer as in time.
            hook: Duration::from_secs(5),
            cancel_grace: LONG,
            ..tight().timeouts
        },
        ..tight()
    };
    let hook = config.timeouts.hook;
    let decl = declaration(hooks, &[]);
    let run = Arc::new(start_with("binary-early-deadline", "ok", decl, &o, &config));
    // The reader thread delivers the initialize reply to the seam after `start_with` returns.
    let init = replied_rx
        .recv_timeout(NO_HANG)
        .expect("the initialize reply came first");
    let (tx, rx) = crossbeam_channel::bounded(1);
    let caller = Arc::clone(&run);
    thread::spawn(move || {
        let started = Instant::now();
        let reply = extract(&caller, &vec![7_u8; 2 << 20]);
        let took = started.elapsed();
        // The test waits on `rx` far longer than the call can take; a send after a failed
        // wait has nobody to tell.
        let _ = tx.send((reply, took, budget.held(), caller.plugin.failure()));
    });
    let answered = replied_rx
        .recv_timeout(NO_HANG)
        .expect("the host queued an answer during the call");
    let file = fs::read_to_string(&run.pidfile).unwrap();
    let [pid, id] = file.lines().collect::<Vec<_>>().try_into().unwrap();
    let (pid, id): (i32, u64) = (pid.parse().unwrap(), id.parse().unwrap());
    assert_eq!(answered, id, "the binary request's own");
    assert_ne!(init, id, "the initialize reply came first");
    // The reader's seam shows only that it delivered the answer. The caller's seam shows that
    // the caller took it as in time, so the deadline below is the write's, not a missed reply's.
    let classified = in_time_rx
        .recv_timeout(NO_HANG)
        .expect("the caller classified the answer as in time");
    assert_eq!(classified, id, "the binary request's own");
    let (reply, took, held, failure) = rx.recv_timeout(NO_HANG).expect("the call ends, not hangs");
    assert!(
        matches!(&reply, Err(PluginError::Timeout { what, .. }) if what == WRITE_BLOCKED),
        "{reply:?}"
    );
    // The outcome is the proof: a host that let the early answer lift the deadline would wait
    // out the cancel grace (`LONG`) and never return the write timeout asserted above. Wall time
    // is not asserted tightly, since a busy runner can stretch it past any small bound. This
    // bound only catches a hang.
    assert!(took < hook * 10, "{took:?} for a {hook:?} deadline");
    // Load only stretches a call, so an early kill is what a lower bound can still catch.
    assert!(
        took >= hook,
        "{took:?}: killed before the {hook:?} deadline"
    );
    assert_eq!(held, 0, "the reservation came back with the call");
    assert_eq!(
        failure.map(|e| e.slopvac_code()),
        Some("plugin-timeout"),
        "the connection is torn down"
    );
    // The test still holds the plugin, so the drop guard has not run: the host's kill did this.
    assert!(wait_gone(&[pid]), "the deadline killed the plugin");
    drop(run);
}

/// [`a_write_still_blocked_at_the_deadline_kills_the_plugin_without_cancel_grace`] for an
/// explicit cancel: a write still blocked when `cancel_pending` wakes the call is killed at
/// once, with no cancel frame and no cancel grace. The plugin's line on standard error says it
/// read the head and stopped, so the request is registered and its write has started.
#[test]
fn a_cancel_while_the_write_is_blocked_kills_the_plugin_without_cancel_grace() {
    let budget = Arc::new(InFlightBudget::new(16 << 20));
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let o = overrides(&hooks, 4 << 20, &json!({"stall": true}));
    let (parked_tx, parked_rx) = mpsc::channel();
    let config = HostConfig {
        binary_budget: Arc::clone(&budget),
        stderr_read_hook: Some(ReadHook::new(move |_| {
            let _ = parked_tx.send(());
        })),
        timeouts: Timeouts {
            hook: LONG,
            cancel_grace: LONG,
            ..tight().timeouts
        },
        ..tight()
    };
    let decl = declaration(hooks, &[]);
    let run = Arc::new(start_with("binary-cancel-stall", "ok", decl, &o, &config));
    let (tx, rx) = mpsc::channel();
    let caller = Arc::clone(&run);
    thread::spawn(move || {
        let reply = extract(&caller, &vec![7_u8; 2 << 20]);
        let _ = tx.send((reply, budget.held()));
    });
    parked_rx
        .recv_timeout(NO_HANG)
        .expect("the plugin read the head and stopped reading");
    run.plugin.cancel_pending();
    let (reply, held) = rx
        .recv_timeout(NO_HANG)
        .expect("the cancel ends the call at once, not after the cancel grace");
    assert!(
        matches!(&reply, Err(PluginError::Timeout { what, .. }) if what == WRITE_BLOCKED),
        "{reply:?}"
    );
    assert_eq!(held, 0, "the reservation came back with the call");
    assert_eq!(
        run.plugin.failure().map(|e| e.slopvac_code()),
        Some("plugin-timeout"),
        "the connection is torn down"
    );
}

/// Wait until the writer has stamped a binary request's write. The call still holds its
/// receipt, so a reservation of zero means the writer finished the frame and gave it back.
fn wait_written(budget: &InFlightBudget) {
    let end = Instant::now() + NO_HANG;
    while budget.held() != 0 {
        assert!(Instant::now() < end, "the writer gave the reservation back");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Let a plugin scripted with x-binary `resume` go on: read the rest of its request, or answer.
fn resume(pid: i32) {
    let sent = Command::new("kill")
        .args(["-USR1", &pid.to_string()])
        .status()
        .unwrap();
    assert!(sent.success(), "SIGUSR1 reached the plugin");
}

/// The plugin's own pid, which the fixture writes at startup.
fn plugin_pid(pidfile: &Path) -> i32 {
    let mut file = pidfile.as_os_str().to_owned();
    file.push(".plugin");
    let [pid] = pids_n(Path::new(&file), 1).try_into().unwrap();
    pid
}

/// A seam that holds the thread that reaches it first once armed. The seam passes the request
/// id to `held` and waits until `release`, or until the test drops it.
struct Hold {
    armed: Arc<AtomicBool>,
    held: crossbeam_channel::Receiver<u64>,
    release: crossbeam_channel::Sender<()>,
}

impl Hold {
    fn new() -> (ReadHook, Self) {
        let (gate, hold) = Self::gate();
        (ReadHook::new(gate), hold)
    }

    /// [`Hold::new`] for a seam that passes no id: the hold reports 0.
    fn drain() -> (DrainHook, Self) {
        let (gate, hold) = Self::gate();
        (DrainHook::new(move || gate(0)), hold)
    }

    fn gate() -> (impl Fn(u64) + Send + Sync + 'static, Self) {
        let armed = Arc::new(AtomicBool::new(false));
        let (tell, held) = crossbeam_channel::unbounded();
        let (release, go) = crossbeam_channel::bounded::<()>(1);
        let flag = Arc::clone(&armed);
        let gate = move |id| {
            if flag.swap(false, Ordering::SeqCst) {
                let _ = tell.send(id);
                let _ = go.recv();
            }
        };
        (
            gate,
            Self {
                armed,
                held,
                release,
            },
        )
    }

    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    fn reached(&self) -> u64 {
        self.held
            .recv_timeout(NO_HANG)
            .expect("a thread reached the seam")
    }

    fn release(&self) {
        self.release.send(()).unwrap();
    }
}

/// How a cancel race ends.
#[derive(Debug, Clone, Copy)]
enum End {
    /// A write timeout: the host killed the plugin at once, with no cancel grace.
    Killed,
    /// A timeout for the passed deadline; the plugin keeps running.
    Late,
    /// Cancelled without a `$/cancelRequest`; the plugin keeps running.
    Discarded,
    /// Cancelled by the plugin's answer to the one `$/cancelRequest`; it keeps running.
    Graced,
    /// The one `$/cancelRequest` went out before the deadline and the plugin answered it
    /// after the deadline: a timeout for the passed deadline; the plugin keeps running.
    GracedLate,
    /// The plugin's answer stands; it keeps running.
    Answered,
}

/// A binary call on its own thread for the cancel races, with the seams that order its events:
/// the caller before it waits (`wait`) and once it took an answer as in time (`in_time`),
/// `cancel_pending` before it reaches the request (`cancel`), and each reply the reader
/// recorded (`replied`). The cancel grace is far longer than [`NO_HANG`], so a call that ends
/// in time did not wait it out, and the test keeps the plugin handle, so only the host's kill
/// ends the child.
struct Race {
    run: Arc<Run>,
    budget: Arc<InFlightBudget>,
    pid: i32,
    wait: Hold,
    in_time: Hold,
    cancel: Hold,
    replied: crossbeam_channel::Receiver<u64>,
    ended: mpsc::Receiver<(Result<Reply, PluginError>, u64)>,
}

/// More than a pipe holds: the write cannot finish while the plugin does not read.
const LARGE: usize = 2 << 20;

impl Race {
    /// Start a plugin in `mode` with x-binary `script` and the hook timer `hook`, and wait for
    /// the initialize reply, so a seam armed after this sees only the binary request.
    fn start(name: &str, mode: &str, script: &Value, hook: Duration) -> Self {
        let budget = Arc::new(InFlightBudget::new(16 << 20));
        let hooks = vec![binary_hook(HOOK, &["docx"])];
        let o = overrides(&hooks, 4 << 20, script);
        let (replied_tx, replied) = crossbeam_channel::unbounded();
        let ((wait_hook, wait), (in_time_hook, in_time)) = (Hold::new(), Hold::new());
        let (cancel_hook, cancel) = Hold::drain();
        let config = HostConfig {
            binary_budget: Arc::clone(&budget),
            reply_hook: Some(ReadHook::new(move |id| {
                let _ = replied_tx.send(id);
            })),
            wait_hook: Some(wait_hook),
            in_time_hook: Some(in_time_hook),
            cancel_hook: Some(cancel_hook),
            timeouts: Timeouts {
                hook,
                cancel_grace: LONG,
                ..tight().timeouts
            },
            ..tight()
        };
        let decl = declaration(hooks, &[]);
        let run = Arc::new(start_with(name, mode, decl, &o, &config));
        let pid = plugin_pid(&run.pidfile);
        let race = Self {
            run,
            budget,
            pid,
            wait,
            in_time,
            cancel,
            replied,
            ended: mpsc::channel().1,
        };
        race.reply();
        race
    }

    /// Extract a file of `bytes` on a new thread.
    fn call(mut self, bytes: usize) -> Self {
        let (tx, rx) = mpsc::channel();
        let caller = Arc::clone(&self.run);
        let held_by = Arc::clone(&self.budget);
        thread::spawn(move || {
            let reply = extract(&caller, &vec![7_u8; bytes]);
            let _ = tx.send((reply, held_by.held()));
        });
        self.ended = rx;
        self
    }

    /// The id of the next reply the reader recorded.
    fn reply(&self) -> u64 {
        self.replied
            .recv_timeout(NO_HANG)
            .expect("the reader recorded a reply")
    }

    /// The id the plugin read from the request head, once it wrote it. The pidfile exists from
    /// the start with the pid alone; the plugin rewrites it with the id after it reads the head,
    /// so the id line, not the file, is the event to wait for.
    fn parked_id(&self) -> u64 {
        let end = Instant::now() + NO_HANG;
        loop {
            let file = fs::read_to_string(&self.run.pidfile).unwrap_or_default();
            if let Some(id) = file.lines().nth(1).and_then(|l| l.parse().ok()) {
                return id;
            }
            assert!(
                Instant::now() < end,
                "the plugin never wrote the request id"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// The call ends as `end`, its reservation is back, and the plugin lives or is killed.
    fn ends(self, end: End) {
        let (reply, held) = self.ended.recv_timeout(NO_HANG).expect("the call ends");
        let what =
            |want: &str| matches!(&reply, Err(PluginError::Timeout { what, .. }) if what == want);
        let shape = match end {
            End::Killed => what(WRITE_BLOCKED),
            End::Late | End::GracedLate => what("`binary-extractor/extract` passed its deadline"),
            End::Discarded | End::Graced => matches!(&reply, Err(PluginError::Cancelled)),
            End::Answered => reply.is_ok(),
        };
        assert!(shape, "{end:?}: {reply:?}");
        assert_eq!(held, 0, "the reservation came back with the call");
        let cancels = received(&self.run.pidfile)
            .into_iter()
            .filter(|m| m["method"] == "$/cancelRequest")
            .count();
        let failure = self.run.plugin.failure().map(|e| e.slopvac_code());
        if let End::Killed = end {
            assert_eq!(
                failure,
                Some("plugin-timeout"),
                "the connection is torn down"
            );
            assert!(wait_gone(&[self.pid]), "the host killed the plugin");
        } else {
            assert_eq!(failure, None, "the plugin keeps running");
        }
        let graced = usize::from(matches!(end, End::Graced | End::GracedLate));
        assert_eq!(
            cancels, graced,
            "the `$/cancelRequest` frames the plugin read"
        );
    }
}

/// Row 1: the small write finished, the plugin answered after the hook timer, and the cancel
/// came last, all while the caller was held before its wait.
fn late_answer_then_cancel() -> (Race, End) {
    let hook = tight().timeouts.hook;
    let script = json!({"answer_after": hook.as_secs_f64()});
    let race = Race::start("race-late", "ok", &script, hook);
    race.wait.arm();
    let race = race.call(2);
    let id = race.wait.reached();
    wait_written(&race.budget);
    assert_eq!(race.reply(), id, "the late answer is recorded");
    race.run.plugin.cancel_pending();
    race.wait.release();
    (race, End::Late)
}

/// Row 2: an early answer in time, then the cancel while the caller waits for the blocked
/// write.
fn cancel_in_the_write_wait() -> (Race, End) {
    let script = json!({"early_reply": {"outcome": "empty"}});
    let race = Race::start("race-write-wait", "ok", &script, LONG);
    race.in_time.arm();
    let race = race.call(LARGE);
    assert_eq!(
        race.in_time.reached(),
        race.parked_id(),
        "the binary request's own"
    );
    race.in_time.release();
    race.run.plugin.cancel_pending();
    (race, End::Killed)
}

/// Row 2: an early answer in time, the cancel while the write blocks, then the write ends,
/// all before the caller looks again.
fn cancel_then_write_after_an_early_answer() -> (Race, End) {
    let script = json!({"early_reply": {"outcome": "empty"}, "resume": true});
    let race = Race::start("race-early-resume", "ok", &script, LONG);
    race.in_time.arm();
    let race = race.call(LARGE);
    assert_eq!(
        race.in_time.reached(),
        race.parked_id(),
        "the binary request's own"
    );
    race.run.plugin.cancel_pending();
    resume(race.pid);
    wait_written(&race.budget);
    race.in_time.release();
    (race, End::Killed)
}

/// Row 2 with no answer: the cancel while the write blocks, then the write ends, all while the
/// caller was held before its wait.
fn cancel_then_write_without_an_answer() -> (Race, End) {
    let script = json!({"stall": true, "resume": true});
    let race = Race::start("race-stall-resume", "ok", &script, LONG);
    race.wait.arm();
    let race = race.call(LARGE);
    assert_eq!(
        race.wait.reached(),
        race.parked_id(),
        "the binary request's own"
    );
    race.run.plugin.cancel_pending();
    resume(race.pid);
    wait_written(&race.budget);
    race.wait.release();
    (race, End::Killed)
}

/// Row 3: the small write finished, the cancel came, and only then did the plugin answer, in
/// time, all while the caller was held before its wait.
fn answer_after_the_cancel() -> (Race, End) {
    let race = Race::start("race-answer-after", "ok", &json!({"resume": true}), LONG);
    race.wait.arm();
    let race = race.call(2);
    let id = race.wait.reached();
    wait_written(&race.budget);
    race.run.plugin.cancel_pending();
    resume(race.pid);
    assert_eq!(race.reply(), id, "the answer after the cancel is recorded");
    race.wait.release();
    (race, End::Discarded)
}

/// Row 4: an early answer in time; the cancel starts while the write blocks but is held before
/// it reaches the request; the write ends; then the cancel reaches it and the caller looks.
fn cancel_held_past_the_answer_and_the_write() -> (Race, End) {
    let script = json!({"early_reply": {"outcome": "empty"}, "resume": true});
    let race = Race::start("race-cancel-held", "ok", &script, LONG);
    race.in_time.arm();
    race.cancel.arm();
    let race = race.call(LARGE);
    assert_eq!(
        race.in_time.reached(),
        race.parked_id(),
        "the binary request's own"
    );
    let canceller = Arc::clone(&race.run);
    let cancel = thread::spawn(move || canceller.plugin.cancel_pending());
    race.cancel.reached();
    resume(race.pid);
    wait_written(&race.budget);
    race.cancel.release();
    cancel.join().unwrap();
    race.in_time.release();
    (race, End::Answered)
}

/// Row 5: the small write finished and the plugin answers only its `$/cancelRequest`.
fn cancel_after_the_write() -> (Race, End) {
    let race = Race::start(
        "race-grace",
        "cancel-ok",
        &json!({"await_cancel": true}),
        LONG,
    );
    let race = race.call(2);
    wait_received(&race.run.pidfile, "binary-extractor/extract");
    wait_written(&race.budget);
    race.run.plugin.cancel_pending();
    (race, End::Graced)
}

/// Row 5, with the answer to the `$/cancelRequest` after the hook deadline: the cancel came
/// before the deadline, the caller was held past it before it decided, so it sends the cancel
/// then, and the plugin answers within the grace but after the deadline. The only clock is the
/// wait for the deadline to pass.
fn cancel_before_the_deadline_answered_after_it() -> (Race, End) {
    let hook = Duration::from_millis(300);
    let race = Race::start(
        "race-grace-late",
        "cancel-ok",
        &json!({"await_cancel": true}),
        hook,
    );
    race.wait.arm();
    let race = race.call(2);
    race.wait.reached();
    // The plugin has the request, which the host sends after it sets the deadline, so the
    // deadline is at most `hook` after now.
    wait_received(&race.run.pidfile, "binary-extractor/extract");
    let received = Instant::now();
    wait_written(&race.budget);
    race.run.plugin.cancel_pending();
    thread::sleep(
        (received + hook + Duration::from_millis(100)).saturating_duration_since(Instant::now()),
    );
    race.wait.release();
    (race, End::GracedLate)
}

/// The decision table of a binary call with `cancel_pending` (plugin-protocol.md sections 6.2
/// and 6.3), one race per row that a cancel changes. Each race uses the seams to record the
/// call's events in a set order before the caller decides, so the order, not a clock or a
/// thread's timing, picks the end. The hook timer is far longer than [`NO_HANG`] except in
/// row 1, whose answer comes after it.
#[rstest]
#[case::row1_a_late_answer_beside_a_cancel_is_a_timeout(late_answer_then_cancel)]
#[case::row2_a_cancel_in_the_write_wait_kills_at_once(cancel_in_the_write_wait)]
#[case::row2_a_cancel_before_the_write_ends_fails_an_early_answer(
    cancel_then_write_after_an_early_answer
)]
#[case::row2_a_cancel_before_the_write_ends_kills_without_an_answer(
    cancel_then_write_without_an_answer
)]
#[case::row3_an_answer_after_the_cancel_is_discarded(answer_after_the_cancel)]
#[case::row4_an_answer_and_write_before_the_cancel_stand(cancel_held_past_the_answer_and_the_write)]
#[case::row5_a_cancel_after_the_write_gets_the_cancel_grace(cancel_after_the_write)]
#[case::row5_an_answer_to_the_cancel_after_the_deadline_is_a_timeout(
    cancel_before_the_deadline_answered_after_it
)]
fn a_cancel_race_ends_by_the_order_the_call_recorded(#[case] race: fn() -> (Race, End)) {
    let (race, end) = race();
    race.ends(end);
}

/// A plugin that closes its standard input and keeps its standard output open fails the
/// host's write. That ends the connection as the end of standard output does: the plugin is
/// killed and reaped, and the call ends with its exit at once, not at the hook deadline with a
/// closed connection and the plugin still running. A reaped plugin's exit has a status.
#[test]
fn a_plugin_that_closes_its_input_is_killed_and_the_call_ends_with_its_exit() {
    let budget = Arc::new(InFlightBudget::new(16 << 20));
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let o = overrides(&hooks, 4 << 20, &json!({"close_stdin": true}));
    let config = HostConfig {
        binary_budget: Arc::clone(&budget),
        timeouts: Timeouts {
            hook: LONG,
            cancel_grace: LONG,
            exit: Duration::from_secs(2),
            ..tight().timeouts
        },
        ..tight()
    };
    let decl = declaration(hooks, &[]);
    let run = start_with("binary-close-stdin", "ok", decl, &o, &config);
    let (tx, rx) = mpsc::channel();
    let caller = thread::spawn(move || {
        let reply = extract(&run, &vec![7_u8; 2 << 20]);
        let _ = tx.send((reply, budget.held(), run.plugin.failure()));
    });
    let (reply, held, failure) = rx
        .recv_timeout(NO_HANG)
        .expect("the failed write ends the call, not the hook timer");
    // The thread owns the run and its scratch directory; wait for both to be dropped.
    caller.join().unwrap();
    assert!(
        matches!(&reply, Err(PluginError::Exited { status, .. }) if status != "status unknown"),
        "the plugin was killed and reaped before the call ended: {reply:?}"
    );
    assert_eq!(held, 0, "the reservation came back with the call");
    assert_eq!(failure, reply.err(), "the connection latched that end");
}

fn error_script(code: i64, name: &str, data: &Value) -> Value {
    let mut data = data.clone();
    data["slopvac_code"] = json!(name);
    json!({"entry": {"error": {"code": code, "message": "m", "data": data}}})
}

#[rstest]
#[case::declined(
    -32008,
    "binary-input-declined",
    json!({"reason": "unknown-format"}),
    Failure::Declined(DeclineReason::UnknownFormat)
)]
#[case::malformed(-32009, "extract-malformed", json!({}), Failure::Malformed)]
#[case::budget(
    -32010,
    "extract-budget",
    json!({"budget": "segments", "limit": 1_000_000}),
    Failure::Budget { budget: BudgetName::Segments, limit: 1_000_000 }
)]
#[case::encrypted(-32011, "binary-encrypted", json!({}), Failure::Encrypted)]
fn each_binary_error_code_fails_the_document_under_its_name(
    #[case] number: i64,
    #[case] name: &str,
    #[case] data: Value,
    #[case] failure: Failure,
) {
    let run = start_scripted(
        &format!("binary-code{number}"),
        &error_script(number, name, &data),
    );
    let reply = extract(&run, b"PK").unwrap();
    assert_eq!(reply, Reply::Failed(failure));
    let outcome = validate(2, reply, Extractor::Plugin).unwrap();
    let disposition = outcome.disposition("a.docx");
    assert!(
        matches!(disposition, Disposition::Incomplete(c) if c == name),
        "{disposition:?}"
    );
}

#[rstest]
#[case::extracted_without_segments(json!({"entry": {"outcome": "extracted"}}))]
#[case::unknown_outcome(json!({"entry": {"outcome": "partial"}}))]
#[case::unknown_decline_reason(
    error_script(-32008, "binary-input-declined", &json!({"reason": "too-big"}))
)]
#[case::span_past_the_file(json!({"entry": {"outcome": "extracted", "segments": [
    {"part": "p", "locator": "l", "span": {"start": 0, "end": 3}, "text": "t",
     "context": "prose", "role": "body"}
]}}))]
#[case::unsupported_locator_null(with_unsupported(&json!({"part": "word/media/a.emf", "locator": null})))]
#[case::unsupported_media_type_null(
    with_unsupported(&json!({"part": "word/media/a.emf", "media_type": null}))
)]
#[case::unsupported_present_but_empty(json!({"entry": {"outcome": "extracted", "segments": [
    {"part": "p", "locator": "l", "span": {"start": 0, "end": 2}, "text": "t",
     "context": "prose", "role": "body"}
], "unsupported": []}}))]
fn a_malformed_outcome_is_invalid_plugin_output(#[case] script: Value) {
    // Each case gets its own scratch directory: cases that run at once must not share pidfiles.
    let mut hasher = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(&script.to_string(), &mut hasher);
    let name = format!(
        "binary-malformed-{:016x}",
        std::hash::Hasher::finish(&hasher)
    );
    let run = start_scripted(&name, &script);
    let reply = extract(&run, b"PK");
    assert_eq!(code(&reply), "plugin-output-invalid");
}

/// Section 5.5.4: `extract-unsupported` is a host notice, never a per-document error. An error
/// labeled with it is invalid output under every number, before the number is mapped.
#[rstest]
#[case::declined_number(-32008, json!({"reason": "unknown-format"}))]
#[case::malformed_number(-32009, json!({}))]
#[case::budget_number(-32010, json!({"budget": "segments", "limit": 1_000_000}))]
#[case::encrypted_number(-32011, json!({}))]
#[case::internal_number(-32603, json!({}))]
fn an_error_labeled_extract_unsupported_is_invalid_plugin_output(
    #[case] number: i64,
    #[case] data: Value,
) {
    let script = error_script(number, "extract-unsupported", &data);
    let run = start_scripted(&format!("binary-notice{number}"), &script);
    let reply = extract(&run, b"PK");
    assert_eq!(code(&reply), "plugin-output-invalid", "{reply:?}");
}

/// A read of the two-byte file `PK` with one segment and the skipped content `unsupported`.
fn with_unsupported(unsupported: &Value) -> Value {
    json!({"entry": {"outcome": "extracted", "segments": [
        {"part": "word/document.xml", "locator": "p1", "span": {"start": 0, "end": 2},
         "text": "Hello.", "context": "prose", "role": "body"}
    ], "unsupported": [unsupported]}})
}

#[test]
fn skipped_content_may_leave_out_its_locator_and_media_type() {
    let run = start_scripted(
        "binary-unsupported",
        &with_unsupported(&json!({"part": "word/media/a.emf"})),
    );
    let reply = extract(&run, b"PK").unwrap();
    let Reply::Read(extraction) = reply else {
        panic!("a read: {reply:?}");
    };
    assert_eq!(extraction.unsupported[0].locator, None);
    assert_eq!(extraction.unsupported[0].media_type, None);
}

#[test]
fn a_locator_over_the_sent_limit_fails_the_document_with_extract_budget() {
    let run = start_scripted("binary-locator-cap", &extracted(&"a".repeat(1025)));
    let reply = extract(&run, b"PK\x03\x04").unwrap();
    let locator = Failure::Budget {
        budget: BudgetName::Locator,
        limit: 1024,
    };
    assert_eq!(reply, Reply::Failed(locator));
}

/// The validator of `#/$defs/<def>` in the published `lint-report.schema.json`.
fn report_def(def: &str) -> jsonschema::Validator {
    let mut registry = jsonschema::Registry::new();
    for entry in fs::read_dir(SCHEMAS).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "json") {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let schema: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            registry = registry.add(format!("{BASE}/{name}"), schema).unwrap();
        }
    }
    let registry = registry.prepare().unwrap();
    let reference = format!("{BASE}/lint-report.schema.json#/$defs/{def}");
    jsonschema::options()
        .with_registry(&registry)
        .build(&json!({"$ref": reference}))
        .unwrap()
}

/// The sent locator of a vector: its `parts`, each a character and a count.
fn locator_of(case: &Value) -> String {
    case["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            p[0].as_str()
                .unwrap()
                .repeat(usize::try_from(p[1].as_u64().unwrap()).unwrap())
        })
        .collect()
}

#[test]
fn the_locator_escape_vectors_replay_through_the_host() {
    let file: Value = serde_json::from_str(&fs::read_to_string(LOCATORS).unwrap()).unwrap();
    let origin_schema = report_def("Origin");
    for case in file["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let run = start_scripted(
            &format!("binary-escape-{id}"),
            &extracted(&locator_of(case)),
        );
        let reply = extract(&run, b"PK\x03\x04").unwrap();
        let expected = &case["expected"];
        let outcome = validate(4, reply.clone(), Extractor::Plugin).unwrap();
        if expected == "accepted" {
            let Outcome::Read(validated) = &outcome else {
                panic!("{id}: accepted, got {reply:?}");
            };
            let segment = &validated.segments()[0];
            let escaped = segment.origin_locator().as_str().chars().count();
            let want = usize::try_from(case["escaped_chars"].as_u64().unwrap()).unwrap();
            assert_eq!(escaped, want, "{id}");
            let origin = segment.origin(SegmentRange::new(0, 5).unwrap()).unwrap();
            let origin = serde_json::to_value(origin).unwrap();
            assert!(origin_schema.is_valid(&origin), "{id}: {origin}");
            assert_eq!(outcome.disposition("a.docx"), Disposition::Complete, "{id}");
            continue;
        }
        let failure = Failure::Budget {
            budget: BudgetName::parse(expected["budget"].as_str().unwrap()),
            limit: expected["limit"].as_u64().unwrap(),
        };
        assert_eq!(reply, Reply::Failed(failure.clone()), "{id}");
        assert_eq!(failure.code(), expected["code"].as_str().unwrap(), "{id}");
        assert_eq!(
            failure.rpc_code(),
            expected["error"].as_i64().unwrap(),
            "{id}"
        );
        // exit 2: the document is unchecked, never complete.
        assert_eq!(expected["exit"], 2, "{id}");
        let disposition = outcome.disposition("a.docx");
        assert!(
            matches!(disposition, Disposition::Incomplete(c) if c == expected["code"]),
            "{id}: {disposition:?}"
        );
    }
}

/// TM-66: a container of a format the hook did not declare is never sent.
#[test]
fn a_format_the_hook_does_not_read_is_not_sent() {
    let run = start_scripted("binary-format", &json!({}));
    let reply = run
        .plugin
        .binary_extract(HOOK, BinaryFormat::Pptx, b"PK", None);
    assert_eq!(code(&reply), "plugin-usage");
    assert_eq!(run.requests(), Vec::<Value>::new(), "nothing was sent");
}

#[rstest]
#[case::fewer_formats(&["docx", "pptx"], &["docx"], None)]
#[case::same_formats(&["docx"], &["docx"], None)]
#[case::an_undeclared_format(&["docx"], &["docx", "pptx"], Some("plugin-declaration-mismatch"))]
#[case::a_format_the_protocol_does_not_list(&["docx"], &["docx", "pages"], Some("plugin-declaration-mismatch"))]
fn a_reply_may_list_fewer_formats_than_the_manifest_but_no_other(
    #[case] declared: &[&str],
    #[case] offered: &[&str],
    #[case] refused: Option<&str>,
) {
    let o = overrides(&[binary_hook(HOOK, offered)], 1 << 20, &json!({}));
    let decl = declaration(vec![binary_hook(HOOK, declared)], &[]);
    let started = Plugin::start(&spec_with("ok", &o, None, decl), &cfg(), &Allow);
    if let Some(expected) = refused {
        assert_eq!(code(&started), expected);
    } else {
        let plugin = started.unwrap();
        let formats = &plugin.negotiated().hooks[0].formats;
        assert_eq!(
            formats,
            &offered.iter().map(|f| (*f).to_owned()).collect::<Vec<_>>()
        );
    }
}

#[rstest]
#[case::number(json!(7))]
#[case::string(json!("x"))]
fn an_existing_hook_with_a_formats_field_of_another_shape_initializes(#[case] formats: Value) {
    let hook = json!({"kind": "tagger", "id": "main", "formats": formats});
    let o = json!({"capabilities": {"hooks": [hook]}});
    let decl = declaration(vec![HookDecl::new("tagger", "main")], &[]);
    let started = Plugin::start(&spec_with("ok", &o, None, decl), &cfg(), &Allow);
    let plugin = started.unwrap();
    assert!(plugin.offers(HookKind::Tagger, "main"));
    assert_eq!(
        plugin.negotiated().hooks,
        vec![HookDecl::new("tagger", "main")]
    );
}

#[rstest]
#[case::without_formats(None)]
#[case::empty(Some(json!([])))]
#[case::duplicate(Some(json!(["docx", "docx"])))]
fn a_binary_extractor_reply_without_a_nonempty_list_of_distinct_formats_is_refused(
    #[case] formats: Option<Value>,
) {
    let mut hook = json!({"kind": "binary-extractor", "id": HOOK});
    if let Some(formats) = formats {
        hook["formats"] = formats;
    }
    let o = json!({"capabilities": {"hooks": [hook]}});
    let decl = declaration(vec![binary_hook(HOOK, &["docx"])], &[]);
    let started = Plugin::start(&spec_with("ok", &o, None, decl), &cfg(), &Allow);
    assert_eq!(code(&started), "plugin-output-invalid");
}

#[test]
fn the_preflight_counts_the_digits_of_the_id_the_request_is_sent_with() {
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let o = overrides(&hooks, FLOOR, &json!({}));
    let run = start_with(
        "binary-id-width",
        "wire",
        declaration(hooks, &[]),
        &o,
        &cfg(),
    );
    // `initialize` took id 1, so these take ids 2 to 8.
    for _ in 2..=8 {
        extract(&run, b"PK").unwrap();
    }
    let full = vec![7_u8; FULL];
    // Id 9 has one digit, as the envelope of `FULL` counts: the frame is exactly the limit.
    let at_nine = extract(&run, &full);
    assert!(matches!(at_nine, Ok(Reply::Read(_))), "{at_nine:?}");
    // Id 10 has two, so the same file needs one byte more, and the preflight refuses it
    // before anything is encoded: the error is the preflight's, not the final gate's.
    let at_ten = extract(&run, &full).unwrap_err();
    assert_eq!(at_ten.slopvac_code(), "message-too-large");
    let text = at_ten.to_string();
    assert!(
        text.contains("a binary document of 49026 bytes needs 65537 bytes"),
        "{text}"
    );
    let ids: Vec<_> = run.requests().iter().map(|r| r["id"].clone()).collect();
    assert_eq!(ids, (2..=9).map(|n| json!(n)).collect::<Vec<_>>());
    let frames = frame_lengths(&run.pidfile);
    assert_eq!(
        frames.iter().filter(|&&n| n == 65536).count(),
        1,
        "{frames:?}"
    );
}

/// A file of this many bytes for [`HOOK`] reserves [`RESERVED`] bytes: the raw bytes, 40000
/// of base64 and a request of 40168 (section 5.5.6, step 2).
const SHARED_FILE: usize = 30_000;
const RESERVED: u64 = 110_168;

/// TM-79: a later request waits until the reservation of an earlier one is released.
#[test]
fn two_plugins_share_one_in_flight_budget_and_the_later_request_waits() {
    // Room for one reservation, not for two.
    let budget = Arc::new(InFlightBudget::new(RESERVED + RESERVED / 2));
    let (held_tx, held_rx) = mpsc::channel();
    let saw_waiter = Arc::new(AtomicBool::new(false));
    let hook = {
        let budget = Arc::clone(&budget);
        let saw_waiter = Arc::clone(&saw_waiter);
        DrainHook::new(move || {
            held_tx.send(()).unwrap();
            let waited = budget.wait_for_waiters(1, NO_HANG);
            saw_waiter.store(waited, Ordering::SeqCst);
        })
    };
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let o = overrides(&hooks, 1 << 20, &json!({}));
    let holding = HostConfig {
        binary_budget: Arc::clone(&budget),
        binary_reserved_hook: Some(hook),
        ..cfg()
    };
    let waiting = HostConfig {
        binary_budget: Arc::clone(&budget),
        ..cfg()
    };
    let first = start_with(
        "binary-share-a",
        "ok",
        declaration(hooks.clone(), &[]),
        &o,
        &holding,
    );
    let second = start_with(
        "binary-share-b",
        "ok",
        declaration(hooks, &[]),
        &o,
        &waiting,
    );
    let file = vec![7_u8; SHARED_FILE];

    let (a, b) = thread::scope(|s| {
        let a = s.spawn(|| extract(&first, &file));
        held_rx
            .recv_timeout(NO_HANG)
            .expect("the first request holds its reservation");
        let b = s.spawn(|| extract(&second, &file));
        (a.join().unwrap(), b.join().unwrap())
    });

    assert!(matches!(a, Ok(Reply::Read(_))), "{a:?}");
    assert!(matches!(b, Ok(Reply::Read(_))), "{b:?}");
    assert!(
        saw_waiter.load(Ordering::SeqCst),
        "the second request waited while the first held its bytes"
    );
    assert_eq!(budget.waited(), 1);
    assert_eq!(
        budget.peak(),
        RESERVED,
        "the two never held their bytes at once"
    );
    assert_eq!(budget.held(), 0, "both reservations came back");
    assert_eq!(first.requests().len(), 1);
    assert_eq!(second.requests().len(), 1);
}

/// The hook timer of the waiting request in
/// [`a_request_behind_a_full_budget_waits_past_its_hook_timer_until_room_comes_back`].
const SHORT_HOOK: Duration = Duration::from_secs(1);

/// TM-79: a request behind a full budget waits, and its hook timer starts after admission.
#[test]
fn a_request_behind_a_full_budget_waits_past_its_hook_timer_until_room_comes_back() {
    // Room for one reservation, not for two (section 5.5.6, step 2: a request waits until its
    // reservation fits). The hook timer of section 6.3 starts once the request is admitted.
    let budget = Arc::new(InFlightBudget::new(RESERVED + RESERVED / 2));
    let (held_tx, held_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Mutex::new(release_rx);
    let hook = DrainHook::new(move || {
        held_tx.send(()).unwrap();
        let release = release_rx.lock().unwrap().recv_timeout(NO_HANG);
        release.expect("the test releases the first request");
    });
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let o = overrides(&hooks, 1 << 20, &json!({}));
    let holding = HostConfig {
        binary_budget: Arc::clone(&budget),
        binary_reserved_hook: Some(hook),
        ..cfg()
    };
    let base = cfg();
    let waiting = HostConfig {
        binary_budget: Arc::clone(&budget),
        timeouts: Timeouts {
            hook: SHORT_HOOK,
            ..base.timeouts
        },
        ..base
    };
    let first = start_with(
        "binary-admit-a",
        "ok",
        declaration(hooks.clone(), &[]),
        &o,
        &holding,
    );
    let second = start_with(
        "binary-admit-b",
        "ok",
        declaration(hooks, &[]),
        &o,
        &waiting,
    );
    let file = vec![7_u8; SHARED_FILE];

    let (a, b) = thread::scope(|s| {
        let a = s.spawn(|| extract(&first, &file));
        held_rx
            .recv_timeout(NO_HANG)
            .expect("the first request holds its reservation");
        let b = s.spawn(|| extract(&second, &file));
        assert!(
            budget.wait_for_waiters(1, NO_HANG),
            "the second request waits for room"
        );
        // The only wall-clock step: the hold outlasts the waiting request's hook timer, so a
        // timer that counted the wait would have fired by now. No event marks a timer that
        // does not run, so the test waits out twice its length.
        thread::sleep(2 * SHORT_HOOK);
        let still_waits = budget.wait_for_waiters(1, Duration::ZERO);
        let unsent = second.requests().is_empty();
        release_tx.send(()).unwrap();
        assert!(
            still_waits,
            "the second request still waits past its hook timer"
        );
        assert!(unsent, "nothing is sent before admission");
        (a.join().unwrap(), b.join().unwrap())
    });

    assert!(matches!(a, Ok(Reply::Read(_))), "{a:?}");
    assert!(matches!(b, Ok(Reply::Read(_))), "{b:?}");
    assert_eq!(budget.waited(), 1);
    assert_eq!(budget.held(), 0, "both reservations came back");
    assert_eq!(second.requests().len(), 1);
}

// The first-party extractors through the wire adapter. Each case builds a small real document,
// runs the built-in extractor on it in this process, sends that native reply over the wire as
// the scripted plugin's answer, and compares what the host decodes with the native reply.

/// One draw.io PNG, one Excalidraw PNG and one `PlantUML` PNG of the diagrams crate.
const DRAWIO_PNG: &[u8] =
    include_bytes!("../../slopvac-diagrams/tests/fixtures/png/synthetic.drawio.png");
const EXCALIDRAW_PNG: &[u8] =
    include_bytes!("../../slopvac-diagrams/tests/fixtures/png/excalidraw-smiley_embedded_v2.png");
const PLANTUML_PNG: &[u8] =
    include_bytes!("../../slopvac-diagrams/tests/fixtures/png/plantuml-1.2026.10-itxt-hello.png");

const OPC_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const ODF_NS: &str = concat!(
    r#" xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0""#,
    r#" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0""#,
    r#" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0""#,
    r#" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0""#,
);

/// A ZIP package of stored entries.
fn package(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut writer = zip::write::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, data) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(data.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// An Office Open XML package whose main part `main` holds `xml`, with the content type of
/// `format`. A presentation and a workbook also get the one slide or sheet they relate to.
fn ooxml(format: BinaryFormat, main: &str, xml: &str) -> Vec<u8> {
    let types = format!(
        "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Override PartName=\"/{main}\" ContentType=\"{}\"/><Override PartName=\"/ppt/slides/slide1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slide+xml\"/><Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/></Types>",
        format.main_content_type().unwrap()
    );
    let root = format!(
        "<Relationships xmlns=\"{OPC_NS}\"><Relationship Id=\"rId1\" Type=\"{REL}/officeDocument\" Target=\"{main}\"/></Relationships>"
    );
    let mut entries = vec![
        ("[Content_Types].xml", types),
        ("_rels/.rels", root),
        (main, xml.to_owned()),
    ];
    let related = |id: &str, kind: &str, target: &str| {
        format!(
            "<Relationships xmlns=\"{OPC_NS}\"><Relationship Id=\"{id}\" Type=\"{REL}/{kind}\" Target=\"{target}\"/></Relationships>"
        )
    };
    match main {
        "ppt/presentation.xml" => {
            entries.push((
                "ppt/_rels/presentation.xml.rels",
                related("s1", "slide", "slides/slide1.xml"),
            ));
            entries.push(("ppt/slides/slide1.xml", SLIDE.to_owned()));
        }
        "xl/workbook.xml" => {
            entries.push((
                "xl/_rels/workbook.xml.rels",
                related("s1", "worksheet", "worksheets/sheet1.xml"),
            ));
            entries.push(("xl/worksheets/sheet1.xml", SHEET.to_owned()));
        }
        _ => {}
    }
    let entries: Vec<(&str, &str)> = entries.iter().map(|(n, d)| (*n, d.as_str())).collect();
    package(&entries)
}

const SLIDE: &str = r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/><p:sp><p:nvSpPr><p:cNvPr id="5" name="S"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:p><a:r><a:t>Text.</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#;
const SHEET: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Text.</t></is></c></row></sheetData></worksheet>"#;

/// An `OpenDocument` package of `format` with `body` in its `content.xml`.
fn odf(format: BinaryFormat, kind: &str, body: &str) -> Vec<u8> {
    let mimetype = format!(
        "application/vnd.oasis.opendocument.{}",
        match format {
            BinaryFormat::Odt => "text",
            BinaryFormat::Odp => "presentation",
            _ => "spreadsheet",
        }
    );
    let content = format!(
        "<office:document-content{ODF_NS} office:version=\"1.3\"><office:body><office:{kind}>{body}</office:{kind}></office:body></office:document-content>"
    );
    let manifest = format!(
        "<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.3\"><manifest:file-entry manifest:full-path=\"/\" manifest:media-type=\"{mimetype}\"/><manifest:file-entry manifest:full-path=\"content.xml\" manifest:media-type=\"text/xml\"/></manifest:manifest>"
    );
    package(&[
        ("mimetype", &mimetype),
        ("META-INF/manifest.xml", &manifest),
        ("content.xml", &content),
    ])
}

/// A small real document of `format` that holds the text `Text.`.
fn document(format: BinaryFormat) -> Vec<u8> {
    use BinaryFormat::*;
    let paragraph = "<w:p><w:r><w:t>Text.</w:t></w:r></w:p>";
    match format {
        Docx | Docm | Dotx | Dotm => ooxml(
            format,
            "word/document.xml",
            &format!(
                "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{paragraph}</w:body></w:document>"
            ),
        ),
        Pptx | Pptm | Ppsx | Ppsm | Potx | Potm => ooxml(
            format,
            "ppt/presentation.xml",
            "<p:presentation xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><p:sldIdLst><p:sldId id=\"256\" r:id=\"s1\"/></p:sldIdLst></p:presentation>",
        ),
        Xlsx | Xlsm | Xltx | Xltm => ooxml(
            format,
            "xl/workbook.xml",
            "<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets><sheet name=\"Sheet1\" sheetId=\"1\" r:id=\"s1\"/></sheets></workbook>",
        ),
        Odt => odf(format, "text", "<text:p>Text.</text:p>"),
        Odp => odf(
            format,
            "presentation",
            "<draw:page><draw:frame><draw:text-box><text:p>Text.</text:p></draw:text-box></draw:frame></draw:page>",
        ),
        Ods => odf(
            format,
            "spreadsheet",
            "<table:table table:name=\"Sheet\"><table:table-row><table:table-cell office:value-type=\"string\"><text:p>Text.</text:p></table:table-cell></table:table-row></table:table>",
        ),
        DrawioPng => DRAWIO_PNG.to_vec(),
        ExcalidrawPng => EXCALIDRAW_PNG.to_vec(),
        PlantumlPng => PLANTUML_PNG.to_vec(),
        other => panic!("no first-party extractor reads {other:?}"),
    }
}

/// The native reply as the `binary-extractor/extract` result entry of plugin-protocol.md
/// section 5.5, without its `document` key.
fn wire_entry(reply: &Reply) -> Value {
    match reply {
        Reply::Read(extraction) => {
            let mut entry = json!({
                "outcome": extraction.outcome.as_str(),
                "segments": extraction.segments.iter().map(|s| {
                    let mut segment = json!({
                        "part": s.part, "locator": s.locator,
                        "span": {"start": s.span.start(), "end": s.span.end()},
                        "text": s.text, "context": s.context, "role": s.role,
                    });
                    if let Some(kind) = &s.kind {
                        segment["kind"] = json!(kind);
                    }
                    segment
                }).collect::<Vec<_>>(),
            });
            if !extraction.unsupported.is_empty() {
                entry["unsupported"] = extraction
                    .unsupported
                    .iter()
                    .map(|u| {
                        let mut item = json!({"part": u.part});
                        if let Some(locator) = &u.locator {
                            item["locator"] = json!(locator);
                        }
                        if let Some(media_type) = &u.media_type {
                            item["media_type"] = json!(media_type);
                        }
                        item
                    })
                    .collect();
            }
            entry
        }
        Reply::Failed(failure) => {
            let mut data = json!({"slopvac_code": failure.code()});
            match failure {
                Failure::Declined(reason) => data["reason"] = json!(reason.as_str()),
                Failure::Budget { budget, limit } => {
                    data["budget"] = json!(budget.as_str());
                    data["limit"] = json!(limit);
                }
                _ => {}
            }
            json!({"error": {"code": failure.rpc_code(), "message": failure.code(), "data": data}})
        }
        other => panic!("a reply this test cannot send: {other:?}"),
    }
}

/// Run the built-in extractor on `bytes`, send its reply over the wire from the scripted
/// plugin, and return both replies with the request the plugin received.
fn through_the_wire(scratch: &str, format: BinaryFormat, bytes: &[u8]) -> (Reply, Reply, Value) {
    let native = builtin_binary_extractor(format)
        .expect("a built-in extractor reads the format")
        .extract(format, bytes);
    let hooks = vec![binary_hook(HOOK, &[format.as_str()])];
    let script = json!({"entry": wire_entry(&native)});
    let o = overrides(&hooks, 1 << 20, &script);
    let run = start_with(
        &format!("{scratch}-{}", format.as_str()),
        "ok",
        declaration(hooks, &[]),
        &o,
        &cfg(),
    );
    let decoded = run
        .plugin
        .binary_extract(HOOK, format, bytes, Some("docs/a"))
        .unwrap();
    let [request] = run.requests().try_into().unwrap();
    (native, decoded, request)
}

#[rstest]
fn a_first_party_reply_survives_the_wire_adapter(
    #[values(
        BinaryFormat::Docx,
        BinaryFormat::Docm,
        BinaryFormat::Dotx,
        BinaryFormat::Dotm,
        BinaryFormat::Pptx,
        BinaryFormat::Pptm,
        BinaryFormat::Ppsx,
        BinaryFormat::Ppsm,
        BinaryFormat::Potx,
        BinaryFormat::Potm,
        BinaryFormat::Xlsx,
        BinaryFormat::Xlsm,
        BinaryFormat::Xltx,
        BinaryFormat::Xltm,
        BinaryFormat::Odt,
        BinaryFormat::Odp,
        BinaryFormat::Ods,
        BinaryFormat::DrawioPng,
        BinaryFormat::ExcalidrawPng,
        BinaryFormat::PlantumlPng
    )]
    format: BinaryFormat,
) {
    let bytes = document(format);
    let (native, decoded, request) = through_the_wire("wire-read", format, &bytes);
    let Reply::Read(extraction) = &native else {
        panic!("{format:?}: the native extractor read the document: {native:?}");
    };
    assert_eq!(extraction.outcome, ReadOutcome::Extracted, "{format:?}");
    assert!(!extraction.segments.is_empty(), "{format:?}: some prose");
    assert_eq!(decoded, native, "{format:?}");
    let document = &request["params"]["documents"][0];
    assert_eq!(document["format"], format.as_str());
    assert_eq!(document["bytes"], STANDARD.encode(&bytes));
    assert_eq!(document["byte_length"], bytes.len());
    let size = bytes.len() as u64;
    assert_eq!(
        validate(size, decoded, Extractor::Plugin).unwrap(),
        validate(size, native, Extractor::Plugin).unwrap(),
        "{format:?}"
    );
}

#[rstest]
#[case::office(BinaryFormat::Docx, b"PK\x03\x04 not a package".to_vec())]
#[case::diagram(BinaryFormat::DrawioPng, b"\x89PNG\r\n\x1a\nnot a chunk".to_vec())]
fn a_first_party_failure_survives_the_wire_adapter(
    #[case] format: BinaryFormat,
    #[case] bytes: Vec<u8>,
) {
    let (native, decoded, request) = through_the_wire("wire-fail", format, &bytes);
    assert!(
        matches!(native, Reply::Failed(_)),
        "{format:?}: the native extractor failed the document: {native:?}"
    );
    assert_eq!(decoded, native, "{format:?}");
    assert_eq!(
        request["params"]["documents"][0]["bytes"],
        STANDARD.encode(&bytes)
    );
}
