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
use slopvac_extract::{
    BinaryFormat, BudgetName, DeclineReason, Disposition, Extractor, Failure, Outcome, Reply,
    validate,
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
    Run { plugin, pidfile }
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
    thread::spawn(move || {
        // Far more than a pipe holds, so the write cannot finish while the plugin does not read.
        let reply = extract(&run, &vec![7_u8; 2 << 20]);
        let _ = tx.send((reply, budget.held(), run.plugin.failure()));
    });
    let (reply, held, failure) = rx
        .recv_timeout(NO_HANG)
        .expect("the call ends at the hook deadline, not after the cancel grace");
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

/// [`a_cancel_while_the_write_is_blocked_kills_the_plugin_without_cancel_grace`] after an early
/// answer: the plugin answers from the head of the request and stops reading, and the caller
/// has taken the answer as in time (its seam, by the request's id) and waits for the write.
/// The request stays registered until that wait ends, so `cancel_pending` still reaches it:
/// the write is still blocked, so the host kills the plugin at once, with no cancel grace, and
/// the reservation comes back with the call. The hook timer and the cancel grace are far
/// longer than the wait for the call, and the test keeps the plugin handle, so only the
/// host's kill can end the child.
#[test]
fn a_cancel_after_an_early_answer_while_the_write_is_blocked_kills_the_plugin_at_once() {
    let budget = Arc::new(InFlightBudget::new(16 << 20));
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let script = json!({"early_reply": {"outcome": "empty"}});
    let o = overrides(&hooks, 4 << 20, &script);
    let (in_time_tx, in_time_rx) = mpsc::channel();
    let config = HostConfig {
        binary_budget: Arc::clone(&budget),
        in_time_hook: Some(ReadHook::new(move |id| {
            let _ = in_time_tx.send(id);
        })),
        timeouts: Timeouts {
            hook: LONG,
            cancel_grace: LONG,
            ..tight().timeouts
        },
        ..tight()
    };
    let decl = declaration(hooks, &[]);
    let run = Arc::new(start_with("binary-early-cancel", "ok", decl, &o, &config));
    let (tx, rx) = mpsc::channel();
    let caller = Arc::clone(&run);
    thread::spawn(move || {
        // Far more than a pipe holds, so the write cannot finish while the plugin does not read.
        let reply = extract(&caller, &vec![7_u8; 2 << 20]);
        let _ = tx.send((reply, budget.held(), caller.plugin.failure()));
    });
    let classified = in_time_rx
        .recv_timeout(NO_HANG)
        .expect("the caller took the early answer as in time");
    let file = fs::read_to_string(&run.pidfile).unwrap();
    let [pid, id] = file.lines().collect::<Vec<_>>().try_into().unwrap();
    let (pid, id): (i32, u64) = (pid.parse().unwrap(), id.parse().unwrap());
    assert_eq!(classified, id, "the binary request's own");
    run.plugin.cancel_pending();
    let (reply, held, failure) = rx
        .recv_timeout(NO_HANG)
        .expect("the cancel ends the call at once, not at the hook deadline");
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
    // The test still holds the plugin, so the drop guard has not run: the host's kill did this.
    assert!(wait_gone(&[pid]), "the cancel killed the plugin");
    drop(run);
}

/// The cancel grace for a binary request whose write the host finished in time: the plugin
/// read the whole request and answers only its `$/cancelRequest`. The reservation goes back
/// once the writer has stamped the write, so the test waits for that before it cancels. The
/// host then sends the cancel and takes the plugin's answer within the grace: the call ends as
/// cancelled and the plugin keeps running. The hook timer and the grace are far longer than the
/// wait for the call, so only the answer to the cancel can end it.
#[test]
fn a_cancel_after_the_write_finished_in_time_waits_out_the_cancel_grace_for_an_answer() {
    let budget = Arc::new(InFlightBudget::new(16 << 20));
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let o = overrides(&hooks, 1 << 20, &json!({"await_cancel": true}));
    let config = HostConfig {
        binary_budget: Arc::clone(&budget),
        timeouts: Timeouts {
            hook: LONG,
            cancel_grace: LONG,
            ..tight().timeouts
        },
        ..tight()
    };
    let decl = declaration(hooks, &[]);
    let run = Arc::new(start_with(
        "binary-cancel-grace",
        "cancel-ok",
        decl,
        &o,
        &config,
    ));
    let (tx, rx) = mpsc::channel();
    let caller = Arc::clone(&run);
    let held_by = Arc::clone(&budget);
    thread::spawn(move || {
        let reply = extract(&caller, b"PK");
        let _ = tx.send((reply, held_by.held()));
    });
    wait_received(&run.pidfile, "binary-extractor/extract");
    wait_written(&budget);
    run.plugin.cancel_pending();
    let (reply, held) = rx
        .recv_timeout(NO_HANG)
        .expect("the answer to the cancel ends the call");
    assert!(matches!(&reply, Err(PluginError::Cancelled)), "{reply:?}");
    assert_eq!(held, 0, "the reservation came back with the call");
    assert_eq!(run.plugin.failure(), None, "the plugin keeps running");
    let [request] = run.requests().try_into().unwrap();
    let cancels: Vec<Value> = received(&run.pidfile)
        .into_iter()
        .filter(|m| m["method"] == "$/cancelRequest")
        .collect();
    assert_eq!(cancels.len(), 1, "{cancels:?}");
    assert_eq!(cancels[0]["params"]["id"], request["id"]);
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

/// Let a plugin scripted with x-binary `resume` read the rest of its request.
fn resume(pid: i32) {
    let sent = Command::new("kill")
        .args(["-USR1", &pid.to_string()])
        .status()
        .unwrap();
    assert!(sent.success(), "SIGUSR1 reached the plugin");
}

/// A seam that holds the thread that reaches it first once armed. The seam passes the request
/// id to `held` and waits until `release`, or until the test drops it.
struct Hold {
    armed: Arc<AtomicBool>,
    held: crossbeam_channel::Receiver<u64>,
    release: crossbeam_channel::Sender<()>,
}

impl Hold {
    fn new(armed: bool) -> (ReadHook, Self) {
        let (gate, hold) = Self::gate(armed);
        (ReadHook::new(gate), hold)
    }

    /// [`Hold::new`] for a seam that passes no id: the hold reports 0.
    fn drain(armed: bool) -> (DrainHook, Self) {
        let (gate, hold) = Self::gate(armed);
        (DrainHook::new(move || gate(0)), hold)
    }

    fn gate(armed: bool) -> (impl Fn(u64) + Send + Sync + 'static, Self) {
        let armed = Arc::new(AtomicBool::new(armed));
        let (held_tx, held) = crossbeam_channel::unbounded();
        let (release, release_rx) = crossbeam_channel::bounded::<()>(1);
        let flag = Arc::clone(&armed);
        let gate = move |id| {
            if flag.swap(false, Ordering::SeqCst) {
                let _ = held_tx.send(id);
                let _ = release_rx.recv();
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

/// Section 6.2: an answer after the hook deadline is a timeout, even when a cancel is queued
/// beside it. The write of a small request finishes in time, and the plugin answers only after
/// the hook timer. The caller's wait seam holds it until the writer has stamped the write, the
/// late answer is queued (the reply seam, by id) and `cancel_pending` has reached the request,
/// which stays registered for its write wait. The caller then finds the answer, the cancel and
/// the deadline ready at once. Whichever it takes, the answer's stamp decides: the call ends as
/// a timeout for the passed deadline, not as cancelled, and the plugin keeps running.
#[test]
fn a_late_answer_queued_beside_a_cancel_ends_the_call_as_a_timeout() {
    let budget = Arc::new(InFlightBudget::new(16 << 20));
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let hook = tight().timeouts.hook;
    // The plugin reads the request after the host has set the deadline, so this is late.
    let script = json!({"answer_after": hook.as_secs_f64()});
    let o = overrides(&hooks, 1 << 20, &script);
    let (replied_tx, replied_rx) = crossbeam_channel::unbounded();
    let (wait_hook, seam) = Hold::new(false);
    let config = HostConfig {
        binary_budget: Arc::clone(&budget),
        reply_hook: Some(ReadHook::new(move |id| {
            let _ = replied_tx.send(id);
        })),
        wait_hook: Some(wait_hook),
        timeouts: Timeouts {
            cancel_grace: LONG,
            ..tight().timeouts
        },
        ..tight()
    };
    let decl = declaration(hooks, &[]);
    let run = Arc::new(start_with("binary-late-cancel", "ok", decl, &o, &config));
    replied_rx
        .recv_timeout(NO_HANG)
        .expect("the initialize reply reached the seam");
    seam.arm();
    let (tx, rx) = mpsc::channel();
    let caller = Arc::clone(&run);
    let held_by = Arc::clone(&budget);
    thread::spawn(move || {
        let reply = extract(&caller, b"PK");
        let _ = tx.send((reply, held_by.held(), caller.plugin.failure()));
    });
    let id = seam.reached();
    wait_written(&budget);
    let answered = replied_rx
        .recv_timeout(NO_HANG)
        .expect("the late answer is queued");
    assert_eq!(answered, id, "the binary request's own");
    run.plugin.cancel_pending();
    seam.release();
    let (reply, held, failure) = rx.recv_timeout(NO_HANG).expect("the call ends, not hangs");
    let passed = "`binary-extractor/extract` passed its deadline";
    assert!(
        matches!(&reply, Err(PluginError::Timeout { what, .. }) if what == passed),
        "{reply:?}"
    );
    assert_eq!(held, 0, "the reservation came back with the call");
    assert_eq!(failure, None, "a late answer leaves the plugin running");
}

/// [`a_cancel_after_an_early_answer_while_the_write_is_blocked_kills_the_plugin_at_once`] when
/// the write finishes before the caller looks. The caller's in-time seam holds it after it
/// took the early answer. `cancel_pending` runs while the write is still blocked. The plugin
/// then reads the rest of the request (SIGUSR1), and the writer stamps the write. The caller
/// then finds the write's stamp and the cancel ready at once. The cancel came first, so the
/// write was unfinished at the cancel: the host kills the plugin with no cancel grace, and the
/// call ends as a write timeout. The hook timer and the grace are far longer than the wait.
#[test]
fn a_cancel_before_the_write_ends_fails_an_early_answer_when_the_write_ends_first() {
    let budget = Arc::new(InFlightBudget::new(16 << 20));
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let script = json!({"early_reply": {"outcome": "empty"}, "resume": true});
    let o = overrides(&hooks, 4 << 20, &script);
    let (in_time_hook, seam) = Hold::new(true);
    let config = HostConfig {
        binary_budget: Arc::clone(&budget),
        in_time_hook: Some(in_time_hook),
        timeouts: Timeouts {
            hook: LONG,
            cancel_grace: LONG,
            ..tight().timeouts
        },
        ..tight()
    };
    let decl = declaration(hooks, &[]);
    let run = Arc::new(start_with("binary-early-resume", "ok", decl, &o, &config));
    let (tx, rx) = mpsc::channel();
    let caller = Arc::clone(&run);
    let held_by = Arc::clone(&budget);
    thread::spawn(move || {
        let reply = extract(&caller, &vec![7_u8; 2 << 20]);
        let _ = tx.send((reply, held_by.held(), caller.plugin.failure()));
    });
    let classified = seam.reached();
    let file = fs::read_to_string(&run.pidfile).unwrap();
    let [pid, id] = file.lines().collect::<Vec<_>>().try_into().unwrap();
    let (pid, id): (i32, u64) = (pid.parse().unwrap(), id.parse().unwrap());
    assert_eq!(classified, id, "the binary request's own");
    run.plugin.cancel_pending();
    resume(pid);
    wait_written(&budget);
    seam.release();
    let (reply, held, failure) = rx
        .recv_timeout(NO_HANG)
        .expect("the cancel ends the call at once, not at the hook deadline");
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
    // The test still holds the plugin, so the drop guard has not run: the host's kill did this.
    assert!(wait_gone(&[pid]), "the cancel killed the plugin");
    drop(run);
}

/// [`a_cancel_while_the_write_is_blocked_kills_the_plugin_without_cancel_grace`] when the write
/// finishes before the caller looks. The caller's wait seam holds it before it waits for the
/// reply. `cancel_pending` runs while the write is still blocked. The plugin then reads the
/// rest of the request (SIGUSR1), and the writer stamps the write. The caller then finds the
/// cancel and the write's stamp at once. The cancel came first, so the host kills the plugin
/// with no cancel grace, and the call ends as a write timeout. The hook timer and the grace are
/// far longer than the wait, so a host that waits out the grace fails the wait.
#[test]
fn a_cancel_before_the_write_ends_kills_the_plugin_when_the_write_ends_first() {
    let budget = Arc::new(InFlightBudget::new(16 << 20));
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let o = overrides(&hooks, 4 << 20, &json!({"stall": true, "resume": true}));
    let (parked_tx, parked_rx) = mpsc::channel();
    let (wait_hook, seam) = Hold::new(false);
    let config = HostConfig {
        binary_budget: Arc::clone(&budget),
        stderr_read_hook: Some(ReadHook::new(move |_| {
            let _ = parked_tx.send(());
        })),
        wait_hook: Some(wait_hook),
        timeouts: Timeouts {
            hook: LONG,
            cancel_grace: LONG,
            ..tight().timeouts
        },
        ..tight()
    };
    let decl = declaration(hooks, &[]);
    let run = Arc::new(start_with("binary-stall-resume", "ok", decl, &o, &config));
    seam.arm();
    let (tx, rx) = mpsc::channel();
    let caller = Arc::clone(&run);
    let held_by = Arc::clone(&budget);
    thread::spawn(move || {
        let reply = extract(&caller, &vec![7_u8; 2 << 20]);
        let _ = tx.send((reply, held_by.held(), caller.plugin.failure()));
    });
    let waiting = seam.reached();
    parked_rx
        .recv_timeout(NO_HANG)
        .expect("the plugin read the head and stopped reading");
    let file = fs::read_to_string(&run.pidfile).unwrap();
    let [pid, id] = file.lines().collect::<Vec<_>>().try_into().unwrap();
    let (pid, id): (i32, u64) = (pid.parse().unwrap(), id.parse().unwrap());
    assert_eq!(waiting, id, "the binary request's own");
    run.plugin.cancel_pending();
    resume(pid);
    wait_written(&budget);
    seam.release();
    let (reply, held, failure) = rx
        .recv_timeout(NO_HANG)
        .expect("the cancel ends the call at once, not after the cancel grace");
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
    assert!(wait_gone(&[pid]), "the cancel killed the plugin");
    drop(run);
}

/// The plugin's own pid, which the fixture writes at startup.
fn plugin_pid(pidfile: &Path) -> i32 {
    let mut file = pidfile.as_os_str().to_owned();
    file.push(".plugin");
    let [pid] = pids_n(Path::new(&file), 1).try_into().unwrap();
    pid
}

/// Section 6.2 when the cancel comes first: the write of a small request finished,
/// `cancel_pending` reached the request, and only then did the plugin answer, in time. The
/// caller's wait seam holds it until the writer has finished, the cancel is recorded, and the
/// plugin, released by SIGUSR1, has answered (the reply seam, by id). The host discards the
/// answer: the call ends as cancelled at once and the plugin keeps running. The plugin has
/// answered, so the host waits for no second answer; the hook timer and the grace are far
/// longer than the wait for the call.
#[test]
fn an_answer_after_the_cancel_is_discarded_without_waiting_out_the_grace() {
    let budget = Arc::new(InFlightBudget::new(16 << 20));
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let o = overrides(&hooks, 1 << 20, &json!({"resume": true}));
    let (replied_tx, replied_rx) = crossbeam_channel::unbounded();
    let (wait_hook, seam) = Hold::new(false);
    let config = HostConfig {
        binary_budget: Arc::clone(&budget),
        reply_hook: Some(ReadHook::new(move |id| {
            let _ = replied_tx.send(id);
        })),
        wait_hook: Some(wait_hook),
        timeouts: Timeouts {
            hook: LONG,
            cancel_grace: LONG,
            ..tight().timeouts
        },
        ..tight()
    };
    let decl = declaration(hooks, &[]);
    let run = Arc::new(start_with("binary-cancel-answer", "ok", decl, &o, &config));
    replied_rx
        .recv_timeout(NO_HANG)
        .expect("the initialize reply reached the seam");
    seam.arm();
    let (tx, rx) = mpsc::channel();
    let caller = Arc::clone(&run);
    let held_by = Arc::clone(&budget);
    thread::spawn(move || {
        let reply = extract(&caller, b"PK");
        let _ = tx.send((reply, held_by.held(), caller.plugin.failure()));
    });
    let id = seam.reached();
    wait_written(&budget);
    run.plugin.cancel_pending();
    resume(plugin_pid(&run.pidfile));
    let answered = replied_rx
        .recv_timeout(NO_HANG)
        .expect("the answer after the cancel is queued");
    assert_eq!(answered, id, "the binary request's own");
    seam.release();
    let (reply, held, failure) = rx
        .recv_timeout(NO_HANG)
        .expect("the call ends at once, not after the cancel grace");
    assert!(matches!(&reply, Err(PluginError::Cancelled)), "{reply:?}");
    assert_eq!(held, 0, "the reservation came back with the call");
    assert_eq!(failure, None, "the plugin keeps running");
}

/// The answer stands when it and the write both came before the cancel reached the request,
/// however the cancel was timed before that. The plugin answers early, in time, while the write
/// blocks, and the caller's in-time seam holds the caller. `cancel_pending` starts, and its
/// own seam holds it before it reaches the request. The plugin then reads the rest of the
/// request (SIGUSR1) and the writer finishes the write. Only then does the cancel reach the
/// request, and the caller resumes after it. The extraction succeeds and the plugin keeps
/// running. The hook timer and the grace are far longer than the wait for the call.
#[test]
fn a_cancel_that_reaches_the_call_after_its_answer_and_write_leaves_the_answer_standing() {
    let budget = Arc::new(InFlightBudget::new(16 << 20));
    let hooks = vec![binary_hook(HOOK, &["docx"])];
    let script = json!({"early_reply": {"outcome": "empty"}, "resume": true});
    let o = overrides(&hooks, 4 << 20, &script);
    let (in_time_hook, caller_seam) = Hold::new(true);
    let (cancel_hook, cancel_seam) = Hold::drain(true);
    let config = HostConfig {
        binary_budget: Arc::clone(&budget),
        in_time_hook: Some(in_time_hook),
        cancel_hook: Some(cancel_hook),
        timeouts: Timeouts {
            hook: LONG,
            cancel_grace: LONG,
            ..tight().timeouts
        },
        ..tight()
    };
    let decl = declaration(hooks, &[]);
    let run = Arc::new(start_with("binary-cancel-after", "ok", decl, &o, &config));
    let (tx, rx) = mpsc::channel();
    let caller = Arc::clone(&run);
    let held_by = Arc::clone(&budget);
    thread::spawn(move || {
        let reply = extract(&caller, &vec![7_u8; 2 << 20]);
        let _ = tx.send((reply, held_by.held(), caller.plugin.failure()));
    });
    let classified = caller_seam.reached();
    let file = fs::read_to_string(&run.pidfile).unwrap();
    let [pid, id] = file.lines().collect::<Vec<_>>().try_into().unwrap();
    let (pid, id): (i32, u64) = (pid.parse().unwrap(), id.parse().unwrap());
    assert_eq!(classified, id, "the binary request's own");
    let canceller = Arc::clone(&run);
    let cancel = thread::spawn(move || canceller.plugin.cancel_pending());
    cancel_seam.reached();
    resume(pid);
    wait_written(&budget);
    cancel_seam.release();
    cancel.join().unwrap();
    caller_seam.release();
    let (reply, held, failure) = rx.recv_timeout(NO_HANG).expect("the call ends, not hangs");
    assert!(reply.is_ok(), "{reply:?}");
    assert_eq!(held, 0, "the reservation came back with the call");
    assert_eq!(failure, None, "the plugin keeps running");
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
    thread::spawn(move || {
        let reply = extract(&run, &vec![7_u8; 2 << 20]);
        let _ = tx.send((reply, budget.held(), run.plugin.failure()));
    });
    let (reply, held, failure) = rx
        .recv_timeout(NO_HANG)
        .expect("the failed write ends the call, not the hook timer");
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
