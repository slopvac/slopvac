//! The language-server harness that `lsp_wire` and `lsp_session` share.
//!
//! [`run_case`] serves a list of client messages with [`slopvac_lsp::Server::serve`] over a
//! [`lsp_server::Connection::memory`], then checks what the server sent back against what the
//! protocol guarantees. The oracle reads the client messages, never the server's code, and it
//! asserts only what a client may rely on:
//!
//! - **no panic**, and `serve` returns once the client side is closed ([`SERVE_DEADLINE`]);
//! - **exit status**: `shutdown` then `exit` is [`Exit::AfterShutdown`], `exit` alone or a
//!   client that went away is [`Exit::WithoutShutdown`], and a `shutdown` that no `exit`
//!   follows is an error;
//! - **one response per request**: every request before the cut (the first `shutdown` or
//!   `exit`) gets exactly one response, a notification gets none, and nothing after the cut
//!   is answered;
//! - **the exact response**: the `initialize` result is `ok` and negotiates an encoding the
//!   client offered (else `utf-16`), `shutdown` answers `null`, an unknown method is
//!   `MethodNotFound` (-32601), `hover` and `codeAction` with parameters that parse answer
//!   with a result, and with parameters that do not parse answer `InvalidParams` (-32602);
//! - **diagnostics follow the documents**: a document that is open at the end has its last
//!   publication at its last version, a closed one has an empty last publication, and no
//!   other document is published;
//! - **no unasked requests**: the server asks the client to register a watcher only when the
//!   client said it can.
//!
//! The replies depend on the phase of the session, which the oracle works out from the client
//! messages. Before `initialize`, a request gets `ServerNotInitialized` (-32002) and the server
//! keeps waiting; an `exit`, a response or the end of input there is `lsp-protocol-error`.
//! `initialize` with parameters that do not parse is `lsp-initialize-invalid`, and anything but
//! `initialized` after its answer is `lsp-protocol-error` (`docs/contract/policies.md:498`).
//! Once initialized, a second `initialize` is an unknown method, `MethodNotFound`
//! (`crates/slopvac-lsp/src/server.rs:755-770`). After `shutdown` only `exit` is allowed, and
//! anything else, or the end of input, is `lsp-protocol-error` (policies.md:498). In every
//! session `lsp-worker-panicked` and `lsp-connection-closed` are crashes: the first is a
//! panic of the server, and the second cannot happen while the client side of the in-memory
//! connection is alive.
//!
//! # Where the server may reach
//!
//! Every `uri` and `path` value of a message is checked on its final form ([`localize`]). The
//! placeholder root [`PLACEHOLDER_ROOT`] becomes a per-case temporary directory; any other
//! value must name one of [`DOCUMENTS`] or [`CONFIG`] in that directory, or the input is
//! skipped before the server sees it. Document names never end in `.rst`, the one kind whose
//! lint can start an external converter. The harness builds the server from the embedded core
//! rules and explicit settings, so no path on the server side reads `HOME`, an XDG variable
//! or a cache variable, and the harness sets none (see [`harness`]).

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Once, OnceLock};
use std::time::Duration;

use lsp_server::{Connection, Message, RequestId, Response};
use lsp_types::{
    CodeActionParams, DidChangeTextDocumentParams, DidCloseTextDocumentParams,
    DidOpenTextDocumentParams, HoverParams, InitializeParams, InitializeResult,
    PublishDiagnosticsParams,
};
use serde_json::Value;
use slopvac_engine::{Engine, Settings};
use slopvac_lsp::{EngineLinter, Exit, Linter, Server, ServerError, exception_names};
use slopvac_model::{GenreRef, GenreResult, GenreSource, NonEmptyString};
use slopvac_plugin_loader::Plugins;

/// The document cap, 64 MiB. `docs/design/0003-release-validation.md` part 3 ("Boundaries" and
/// "Properties and differential checks", `document-too-large`) and
/// `docs/contract/policies.md` section 1.9 state it. It is pinned here, apart from
/// `slopvac_fs::MAX_DOCUMENT_BYTES`, so a changed constant fails every campaign run
/// ([`check_contract`]).
pub const MAX_DOCUMENT_BYTES: u64 = 64 * 1024 * 1024;

/// The frame cap: the document cap plus the 1 MiB envelope of `slopvac_lsp::frame`. Pinned here
/// like [`MAX_DOCUMENT_BYTES`] ([`check_contract`]).
pub const MAX_FRAME_BYTES: u64 = MAX_DOCUMENT_BYTES + 1024 * 1024;

/// The server's `WORKER_WAIT` (`crates/slopvac-lsp/src/server.rs`), mirrored because the
/// constant is private to the server. `serve_deadline_covers_the_servers_waits` fails when the
/// two differ.
const SERVER_WORKER_WAIT: Duration = Duration::from_secs(5);

/// The server's `FLUSH_WAIT` (`crates/slopvac-lsp/src/server.rs`), mirrored like
/// [`SERVER_WORKER_WAIT`].
const SERVER_FLUSH_WAIT: Duration = Duration::from_secs(5);

/// How often [`serve_within`] looks at whether `serve` has returned while it waits for a reply.
const SERVE_POLL: Duration = Duration::from_millis(20);

/// Slack for a loaded runner under a sanitizer.
const MARGIN: Duration = Duration::from_secs(2);

/// How long [`run_case`] waits for `serve` after the last answer, or after the client side
/// closed when no request needs an answer.
///
/// The clock starts at the last answer, so the main-loop lint work for the requests that were
/// queued (hover, `codeAction` and a config reload lint on the main loop) falls before it.
/// What remains is the server's `WORKER_WAIT` for a lint that does not end
/// ([`SERVER_WORKER_WAIT`]) and its `FLUSH_WAIT` for late diagnostics ([`SERVER_FLUSH_WAIT`]),
/// which run in turn when the worker still lints, plus a [`MARGIN`]. That is 12 seconds.
///
/// Two clocks run during a unit. The main-loop work is bounded by libFuzzer's `-timeout` for
/// the targets that call [`run_case`], `lsp_wire` and `lsp_session` (`fuzz/budgets.toml`), 30
/// seconds, which covers the whole callback: a hang in the main loop shows as a libFuzzer
/// timeout, and a hang after the last answer shows as the panic of this deadline, unless the
/// last answer came so late that the `-timeout` fires first. Before the
/// close a unit runs only `check_contract` (once), `private_dir`, `localize`, the plan, the
/// sends over the unbounded in-memory channels and, in `lsp_wire`, the decode: milliseconds.
/// That holds because `rust-fuzz.yml` passes no `-max_len`, so libFuzzer limits a unit to the
/// largest seed or corpus file, clamped to 4 KiB through 1 MiB (`libfuzzer-sys` 0.4.13,
/// `FuzzerLoop.cpp`, `ReadAndExecuteSeedCorpora`, `kMaxSaneLen`); the reader takes such a body
/// in at most 16 `BODY_CHUNK` steps. The linter is built by [`warm`] in the `init:` of both
/// targets, outside the unit. So the main-loop lints have the `-timeout` less this deadline, 18
/// seconds, as headroom: it is not a budget for the phase, since the clock starts at the last
/// answer and the answer may come at any point before the `-timeout`.
pub const SERVE_DEADLINE: Duration = SERVER_WORKER_WAIT
    .saturating_add(SERVER_FLUSH_WAIT)
    .saturating_add(MARGIN);

/// The root that a message names its documents under. [`localize`] swaps it for the
/// directory of the case, so the committed seeds work in any process.
pub const PLACEHOLDER_ROOT: &str = "file:///fuzz-root";

/// The file names a document uri may have. The extensions pick the kind the linter reads:
/// Markdown, MDX, HTML, text, Rust and Python comments, TOML and a binary container name.
/// None is `.rst`.
pub const DOCUMENTS: [&str; 8] = [
    "d0.md", "d1.mdx", "d2.html", "d3.txt", "d4.rs", "d5.py", "d6.toml", "d7.docx",
];

/// The file name of the project config. The server treats a document of this name as config.
pub const CONFIG: &str = "slopvac.toml";

/// The `MethodNotFound` code of JSON-RPC and LSP.
const METHOD_NOT_FOUND: i32 = -32601;

/// The `ServerNotInitialized` code of LSP 3.17.
const SERVER_NOT_INITIALIZED: i32 = -32002;

/// The `InvalidParams` code of JSON-RPC and LSP.
const INVALID_PARAMS: i32 = -32602;

/// Check once per process that the shipped document cap is the one pinned in this crate.
///
/// # Panics
/// When `slopvac_fs::MAX_DOCUMENT_BYTES` or `slopvac_lsp::frame::MAX_FRAME_BYTES` is not
/// [`MAX_DOCUMENT_BYTES`] or [`MAX_FRAME_BYTES`] respectively.
pub fn check_contract() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        assert_eq!(
            slopvac_fs::MAX_DOCUMENT_BYTES,
            MAX_DOCUMENT_BYTES,
            "the document cap changed: update docs/design/0003-release-validation.md and \
             MAX_DOCUMENT_BYTES in fuzz/src/lsp.rs together"
        );
        assert_eq!(
            slopvac_lsp::frame::MAX_FRAME_BYTES,
            MAX_FRAME_BYTES,
            "the frame cap changed: update MAX_FRAME_BYTES in fuzz/src/lsp.rs and \
             docs/design/0003-release-validation.md together"
        );
    });
}

/// Run [`check_contract`] and build the process-wide harness (the core linter), so that the
/// first unit of a process does not pay for it under libFuzzer's `-timeout`. Call it from the
/// `init:` of a target. The harness stays lazy otherwise, so the lib tests need no call.
///
/// # Panics
/// When [`check_contract`] panics or the harness does not build.
pub fn warm() {
    check_contract();
    let _ = harness();
}

/// What the process shares between cases.
struct Harness {
    /// The parent of the directory of each case. It lives for the whole process and stays
    /// empty: the server writes nothing.
    scratch: tempfile::TempDir,
    linter: Arc<EngineLinter>,
}

/// The process-wide harness.
///
/// It sets no environment variable. The server is built from [`core_linter`], which takes
/// the embedded core rules and explicit [`Settings`], and the server path reads no `HOME`,
/// XDG or cache variable:
///
/// - `slopvac-lsp` (`src/`) has no `env::var`, `home_dir` or `slopvac_fs` directory call;
/// - `slopvac-config` reads files only through `slopvac_fs` readers that take a path
///   (`src/read.rs:79`), and `slopvac-engine` reads `PATH`, `HOME`, `USERPROFILE` and
///   `TMPDIR` only to start the reStructuredText converter (`src/rst/mod.rs:105,295`,
///   `src/rst/run.rs:31-35,97`) and `diff_scope` reads the environment only for `git`
///   (`src/diff_scope/git.rs:343,397-407`), and no document here is `.rst`;
/// - the directory helpers that read `HOME` and `XDG_*` (`slopvac-fs/src/dirs.rs:33,110-113,166`)
///   are called only from the `slopvac` crate (`src/run.rs:503,937,1178`), never by the server.
fn harness() -> &'static Harness {
    static HARNESS: OnceLock<Harness> = OnceLock::new();
    HARNESS.get_or_init(|| {
        let scratch = private_dir("slopvac-lsp-fuzz-", None);
        assert_safe_path(scratch.path());
        Harness {
            scratch,
            linter: Arc::new(core_linter()),
        }
    })
}

/// The linter of the shipped core rules, as `slopvac lsp` builds it for a project without a
/// config file.
fn core_linter() -> EngineLinter {
    let plugins = Plugins::core().expect("the embedded core rules load");
    let sets = plugins.shared_rule_sets();
    let reasons = exception_names(sets.iter().map(Arc::as_ref));
    let settings = Settings::new(
        NonEmptyString::new("normal").expect("the profile name is not empty"),
        GenreResult {
            id: GenreRef::new("reference").expect("the genre id is valid"),
            source: GenreSource::Default,
            reasons: Vec::new(),
        },
    );
    let engine = Engine::new_shared(sets, settings).expect("the core engine builds");
    EngineLinter::from_engine(engine, reasons)
}

/// A temporary directory with mode 0700, under `parent` or else `$TMPDIR`. The guard removes it.
fn private_dir(prefix: &str, parent: Option<&Path>) -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let mut builder = tempfile::Builder::new();
    builder
        .prefix(prefix)
        .permissions(std::fs::Permissions::from_mode(0o700));
    match parent {
        Some(parent) => builder.tempdir_in(parent),
        None => builder.tempdir(),
    }
    .expect("a private temporary directory")
}

/// A uri is built from the path as it is, so the path must need no escaping.
fn assert_safe_path(path: &Path) {
    let text = path.to_str().expect("a UTF-8 temporary path");
    assert!(
        text.starts_with('/')
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'-' | b'_')),
        "set TMPDIR to a path of letters, digits and `/._-`: {text}"
    );
}

/// Whether [`run_case`] served the messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// A uri named a place outside the case directory, so the server never saw the input.
    Skipped,
    /// The server ran and every property held.
    Checked,
}

/// The key of a message field that holds a uri or a path.
fn is_location_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["uri", "uris", "path", "url", "href"]
        .iter()
        .any(|suffix| key.ends_with(suffix))
}

/// Whether `value` may reach the server: it names the case directory, or a document or the
/// config in it.
fn confined(value: &str, root: &str) -> bool {
    let Some(rest) = value.strip_prefix(root) else {
        return false;
    };
    rest.is_empty()
        || rest
            .strip_prefix('/')
            .is_some_and(|name| name.is_empty() || name == CONFIG || DOCUMENTS.contains(&name))
}

fn localize_value(value: &mut Value, root: &str, location: bool) -> bool {
    match value {
        Value::Object(map) => map
            .iter_mut()
            .all(|(key, inner)| localize_value(inner, root, is_location_key(key))),
        Value::Array(items) => items
            .iter_mut()
            .all(|inner| localize_value(inner, root, location)),
        Value::String(text) if location => {
            if let Some(rest) = text.strip_prefix(PLACEHOLDER_ROOT) {
                *text = format!("{root}{rest}");
            }
            confined(text, root)
        }
        _ => true,
    }
}

/// Point every placeholder uri of `message` into the case directory `root` (a `file://` uri
/// with no trailing slash), and say whether every `uri` and `path` value of the result stays
/// in it. A value of another kind than a string is left alone: the server only reads files
/// through strings.
#[must_use]
pub fn localize(message: &mut Message, root: &str) -> bool {
    match message {
        Message::Request(request) => localize_value(&mut request.params, root, false),
        Message::Notification(note) => localize_value(&mut note.params, root, false),
        Message::Response(response) => match &mut response.response_result {
            Ok(result) => localize_value(result, root, false),
            Err(error) => error
                .data
                .as_mut()
                .is_none_or(|data| localize_value(data, root, false)),
        },
    }
}

/// How long the server thread waits for `hold_return` before it records a gate failure.
#[cfg(test)]
const RETURN_GATE_WAIT: Duration = Duration::from_secs(5);

/// What the server did with a session.
struct Ran {
    exit: Result<Exit, ServerError>,
    received: Vec<Message>,
    /// When the wait for `serve` started its deadline clock; `None` when `serve` had already
    /// returned. Tests read it to see where the clock is armed.
    #[cfg(test)]
    armed: Option<std::time::Instant>,
    /// When the last awaited response was received; `None` when one never came.
    #[cfg(test)]
    last_reply: Option<std::time::Instant>,
    /// Names of the gates that timed out; a test asserts this is empty.
    #[cfg(test)]
    gate_timeouts: Vec<&'static str>,
}

/// Serve `messages`, then close the client side, and collect everything the server sent.
///
/// The messages are all sent before the client side closes, so `serve` ends through `exit`
/// or through the closed connection, which it reads as a client that went away.
///
/// # Panics
/// When `serve` panics or does not return within [`SERVE_DEADLINE`].
fn serve(linter: &Arc<EngineLinter>, messages: Vec<Message>, answers: &[RequestId]) -> Ran {
    serve_within(
        Arc::clone(linter) as Arc<dyn Linter>,
        messages,
        answers,
        SERVE_DEADLINE,
    )
}

/// Points where a test holds the session still, so that the order of the events it checks
/// does not depend on how the threads are scheduled.
#[cfg(test)]
#[derive(Default)]
struct Gates {
    /// Runs right after the client side closes.
    after_close: Option<Box<dyn FnOnce()>>,
    /// Runs right after the deadline clock is armed.
    after_arm: Option<Box<dyn FnOnce()>>,
    /// The server thread waits for this before it reports that `serve` returned.
    hold_return: Option<mpsc::Receiver<()>>,
    /// The server thread signals this once it reported that `serve` returned.
    returned: Option<mpsc::Sender<()>>,
}

/// [`serve`] with the linter and the deadline as arguments, so a test can use a linter that
/// is slow on the main loop and a short deadline.
///
/// After the close it reads until every id of `answers` has a response, `serve` has returned
/// or the server side disconnects, and only then starts the clock of `deadline` (none when
/// `serve` has returned): the main loop may lint for as long as it needs before the last
/// answer. A missing response is left to the plan check.
fn serve_within(
    linter: Arc<dyn Linter>,
    messages: Vec<Message>,
    answers: &[RequestId],
    deadline: Duration,
) -> Ran {
    serve_gated(
        linter,
        messages,
        answers,
        deadline,
        #[cfg(test)]
        Gates::default(),
    )
}

/// [`serve_within`] with the [`Gates`] of a test.
fn serve_gated(
    linter: Arc<dyn Linter>,
    messages: Vec<Message>,
    answers: &[RequestId],
    deadline: Duration,
    #[cfg(test)] gates: Gates,
) -> Ran {
    #[cfg(test)]
    let Gates {
        after_close,
        after_arm,
        hold_return,
        returned,
    } = gates;
    let (server_side, client) = Connection::memory();
    let Connection { sender, receiver } = client;
    let server = Server::new(linter);
    let (done_tx, done) = mpsc::sync_channel(1);
    #[cfg(test)]
    let gate_timeouts = Arc::new(std::sync::Mutex::new(Vec::<&'static str>::new()));
    #[cfg(test)]
    let server_timeouts = Arc::clone(&gate_timeouts);
    let handle = std::thread::Builder::new()
        .name("lsp-fuzz-serve".to_owned())
        .spawn(move || {
            let outcome = server.serve(&server_side);
            #[cfg(test)]
            if let Some(hold) = hold_return {
                // The bound only keeps a broken test from hanging; a miss fails the test. It
                // is shorter than every harness wait, so the gate failure is recorded and
                // reaches the test before the generic serve timeout can fire.
                if hold.recv_timeout(RETURN_GATE_WAIT).is_err() {
                    server_timeouts.lock().unwrap().push("return");
                }
            }
            // The receiver is gone only when the case already failed.
            let _ = done_tx.send(outcome);
            #[cfg(test)]
            if let Some(returned) = returned {
                let _ = returned.send(());
            }
            drop(server_side);
        })
        .expect("a thread for the server");
    for message in messages {
        if sender.send(message).is_err() {
            break;
        }
    }
    drop(sender);
    #[cfg(test)]
    if let Some(gate) = after_close {
        gate();
    }
    let mut received = Vec::new();
    let mut pending: Vec<&RequestId> = answers.iter().collect();
    let mut outcome = None;
    #[cfg(test)]
    let mut last_reply = None;
    // Wait for the replies or for `serve`, whichever comes first: a reply that never comes
    // must not keep the loop alive after `serve` returned (a writer that still holds the
    // sender keeps the channel open).
    while !pending.is_empty() && outcome.is_none() {
        match receiver.recv_timeout(SERVE_POLL) {
            Ok(message) => {
                if let Message::Response(response) = &message
                    && let Some(at) = pending.iter().position(|id| **id == response.id)
                {
                    pending.swap_remove(at);
                    #[cfg(test)]
                    if pending.is_empty() {
                        last_reply = Some(std::time::Instant::now());
                    }
                }
                received.push(message);
            }
            // `serve` ended, and what it sent is already queued.
            Err(error) if error.is_disconnected() => break,
            Err(_) => {}
        }
        match done.try_recv() {
            Ok(result) => outcome = Some(result),
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => break,
        }
    }
    // The one instant that starts the deadline: the wait below counts from it, and a test
    // reads the same value as `armed`.
    let start = std::time::Instant::now();
    #[cfg(test)]
    let armed = outcome.is_none().then_some(start);
    #[cfg(test)]
    if let Some(gate) = after_arm {
        gate();
    }
    let exit = match outcome {
        Some(result) => result,
        None => match done.recv_timeout(deadline.saturating_sub(start.elapsed())) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => {
                panic!("serve did not return within {deadline:?} of the last response")
            }
            Err(RecvTimeoutError::Disconnected) => panic!("the server thread panicked"),
        },
    };
    assert!(handle.join().is_ok(), "the server thread panicked");
    received.extend(receiver.try_iter());
    Ran {
        exit,
        received,
        #[cfg(test)]
        armed,
        #[cfg(test)]
        last_reply,
        #[cfg(test)]
        gate_timeouts: std::mem::take(&mut gate_timeouts.lock().unwrap()),
    }
}

/// How the session ends, and so what `serve` returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cut {
    /// No `shutdown` and no `exit`: the client closes.
    None,
    /// An `exit` notification.
    Exit,
    /// A `shutdown` request, then an `exit` notification.
    ShutdownThenExit,
    /// A `shutdown` request that no `exit` follows: `lsp-protocol-error`.
    ShutdownOnly,
    /// The handshake broke before `initialize` or after its answer: `lsp-protocol-error`.
    HandshakeBroken,
    /// `initialize` with parameters that do not parse: `lsp-initialize-invalid`.
    InitializeInvalid,
}

/// The phase of the session when a request arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Before the first `initialize`: the reply is `ServerNotInitialized`.
    BeforeInitialize,
    /// The first `initialize` itself.
    Handshake,
    /// After `initialized` and before the cut.
    Initialized,
}

/// What a document is, after the client's notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Doc {
    Open { version: i32 },
    Closed,
}

/// What the oracle expects of a session, worked out from the client messages alone.
struct Plan {
    offered: Option<Vec<String>>,
    can_watch: bool,
    /// The requests that must be answered, in order, with the phase each arrives in.
    requests: Vec<(RequestId, String, Value, Phase)>,
    cut: Cut,
    docs: HashMap<String, Doc>,
}

fn is_notification(message: &Message, method: &str) -> bool {
    matches!(message, Message::Notification(n) if n.method == method)
}

impl Plan {
    fn new(messages: &[Message]) -> Self {
        let mut plan = Self {
            offered: None,
            can_watch: false,
            requests: Vec::new(),
            cut: Cut::HandshakeBroken,
            docs: HashMap::new(),
        };
        // Before `initialize`: a request is refused and the server keeps waiting, a
        // notification is dropped; `exit`, a response or the end of input ends the session.
        let mut at = 0;
        let init = loop {
            match messages.get(at) {
                Some(Message::Request(request)) if request.method == "initialize" => break request,
                Some(Message::Request(request)) => plan.requests.push((
                    request.id.clone(),
                    request.method.clone(),
                    request.params.clone(),
                    Phase::BeforeInitialize,
                )),
                Some(Message::Notification(note)) if note.method != "exit" => {}
                _ => return plan,
            }
            at += 1;
        };
        let Ok(params) = serde_json::from_value::<InitializeParams>(init.params.clone()) else {
            plan.cut = Cut::InitializeInvalid;
            return plan;
        };
        // Valid parameters are answered, even when `initialized` does not follow, so what
        // the client offered holds either way.
        plan.requests.push((
            init.id.clone(),
            init.method.clone(),
            init.params.clone(),
            Phase::Handshake,
        ));
        plan.offered = params
            .capabilities
            .general
            .and_then(|general| general.position_encodings)
            .map(|kinds| kinds.iter().map(|k| k.as_str().to_owned()).collect());
        plan.can_watch = params
            .capabilities
            .workspace
            .and_then(|workspace| workspace.did_change_watched_files)
            .and_then(|watched| watched.dynamic_registration)
            .unwrap_or(false);
        if !messages
            .get(at + 1)
            .is_some_and(|m| is_notification(m, "initialized"))
        {
            return plan;
        }
        plan.cut = Cut::None;
        let body = &messages[at + 2..];
        for (at, message) in body.iter().enumerate() {
            match message {
                Message::Request(request) => {
                    plan.requests.push((
                        request.id.clone(),
                        request.method.clone(),
                        request.params.clone(),
                        Phase::Initialized,
                    ));
                    if request.method == "shutdown" {
                        plan.cut = if body.get(at + 1).is_some_and(|m| is_notification(m, "exit")) {
                            Cut::ShutdownThenExit
                        } else {
                            Cut::ShutdownOnly
                        };
                        break;
                    }
                }
                Message::Notification(note) if note.method == "exit" => {
                    plan.cut = Cut::Exit;
                    break;
                }
                Message::Notification(note) => plan.note(&note.method, &note.params),
                Message::Response(_) => {}
            }
        }
        plan
    }

    /// Update the documents the way the protocol says a notification changes them.
    fn note(&mut self, method: &str, params: &Value) {
        let config = format!("/{CONFIG}");
        match method {
            "textDocument/didOpen" => {
                if let Ok(p) = serde_json::from_value::<DidOpenTextDocumentParams>(params.clone())
                    && !p.text_document.uri.as_str().ends_with(&config)
                {
                    self.docs.insert(
                        p.text_document.uri.as_str().to_owned(),
                        Doc::Open {
                            version: p.text_document.version,
                        },
                    );
                }
            }
            "textDocument/didChange" => {
                if let Ok(p) = serde_json::from_value::<DidChangeTextDocumentParams>(params.clone())
                    && !p.content_changes.is_empty()
                    && !p.text_document.uri.as_str().ends_with(&config)
                {
                    self.docs.insert(
                        p.text_document.uri.as_str().to_owned(),
                        Doc::Open {
                            version: p.text_document.version,
                        },
                    );
                }
            }
            "textDocument/didClose" => {
                if let Ok(p) = serde_json::from_value::<DidCloseTextDocumentParams>(params.clone())
                {
                    self.docs
                        .insert(p.text_document.uri.as_str().to_owned(), Doc::Closed);
                }
            }
            _ => {}
        }
    }

    fn check(&self, ran: &Ran, root: &str) {
        self.check_exit(&ran.exit);
        let responses: Vec<&Response> = ran
            .received
            .iter()
            .filter_map(|m| match m {
                Message::Response(r) => Some(r),
                _ => None,
            })
            .collect();
        self.check_responses(&responses);
        self.check_server_messages(ran, root);
    }

    /// The server error, if any, is the exact one the cut calls for. A worker panic and a
    /// closed connection are crashes in every session, whatever the cut.
    fn check_exit(&self, exit: &Result<Exit, ServerError>) {
        assert!(
            !matches!(exit, Err(ServerError::WorkerPanicked | ServerError::Closed)),
            "the server crashed: {exit:?}"
        );
        let fine = matches!(
            (self.cut, exit),
            (Cut::None | Cut::Exit, Ok(Exit::WithoutShutdown))
                | (Cut::ShutdownThenExit, Ok(Exit::AfterShutdown))
                | (
                    Cut::ShutdownOnly | Cut::HandshakeBroken,
                    Err(ServerError::Protocol)
                )
                | (Cut::InitializeInvalid, Err(ServerError::Initialize { .. }))
        );
        assert!(fine, "cut {:?} ended with {exit:?}", self.cut);
    }

    fn check_responses(&self, responses: &[&Response]) {
        let mut wanted: HashMap<&RequestId, usize> = HashMap::new();
        for (id, _, _, _) in &self.requests {
            *wanted.entry(id).or_default() += 1;
        }
        let mut got: HashMap<&RequestId, usize> = HashMap::new();
        for response in responses {
            *got.entry(&response.id).or_default() += 1;
        }
        assert_eq!(
            got, wanted,
            "responses by id differ from the requests the server read"
        );
        for (id, method, params, phase) in &self.requests {
            if wanted[id] != 1 {
                // Two requests share an id, so the replies cannot be told apart.
                continue;
            }
            let Some(response) = responses.iter().find(|r| &r.id == id) else {
                continue;
            };
            self.check_response(*phase, method, params, response);
        }
    }

    fn check_response(&self, phase: Phase, method: &str, params: &Value, response: &Response) {
        let result = &response.response_result;
        if phase == Phase::BeforeInitialize {
            // `lsp_server::Connection::initialize_start` answers every request but
            // `initialize` this way and keeps waiting (policies.md:498).
            assert!(
                matches!(result, Err(e) if e.code == SERVER_NOT_INITIALIZED),
                "{method} before initialize answered {result:?}, not ServerNotInitialized"
            );
            return;
        }
        match method {
            "initialize" if phase == Phase::Handshake => {
                let Ok(value) = result else {
                    panic!("initialize failed: {result:?}")
                };
                let init: InitializeResult = serde_json::from_value(value.clone())
                    .unwrap_or_else(|e| panic!("an initialize result that does not parse: {e}"));
                let chosen = init
                    .capabilities
                    .position_encoding
                    .as_ref()
                    .map_or("utf-16", |kind| kind.as_str());
                // LSP 3.17: `utf-16` is the one encoding every server and client supports, so
                // it is the answer when the client offers nothing the server knows.
                let allowed = chosen == "utf-16"
                    || self
                        .offered
                        .as_ref()
                        .is_some_and(|kinds| kinds.iter().any(|k| k == chosen));
                assert!(
                    allowed,
                    "the encoding {chosen} is neither utf-16 nor one the client offered: {:?}",
                    self.offered
                );
            }
            "shutdown" => assert!(
                matches!(result, Ok(Value::Null)),
                "shutdown answered {result:?}"
            ),
            "textDocument/hover" => {
                Self::check_known(
                    result,
                    serde_json::from_value::<HoverParams>(params.clone()).is_ok(),
                );
            }
            "textDocument/codeAction" => {
                let parsed = serde_json::from_value::<CodeActionParams>(params.clone());
                Self::check_known(result, parsed.is_ok());
                if let (Ok(p), Ok(Value::Array(actions))) = (parsed, result) {
                    for action in actions {
                        let edits = &action["edit"]["changes"];
                        let Some(map) = edits.as_object() else {
                            panic!("a code action without edits: {action}")
                        };
                        assert!(
                            map.keys().all(|uri| uri == p.text_document.uri.as_str()),
                            "an edit for another document: {action}"
                        );
                    }
                }
            }
            // Includes a second `initialize`: `handle_request` has no arm for it
            // (`server.rs:755-770`).
            _ => assert!(
                matches!(result, Err(e) if e.code == METHOD_NOT_FOUND),
                "{method} answered {result:?}, not MethodNotFound"
            ),
        }
    }

    /// A request of a known method answers a result when its parameters parse, and
    /// `InvalidParams` when they do not.
    fn check_known(result: &Result<Value, lsp_server::ResponseError>, parses: bool) {
        match (parses, result) {
            (true, Ok(_)) => {}
            (false, Err(e)) if e.code == INVALID_PARAMS => {}
            _ => panic!("parameters that parse: {parses}, answered {result:?}"),
        }
    }

    fn check_server_messages(&self, ran: &Ran, root: &str) {
        let mut last: HashMap<String, (Option<i32>, usize)> = HashMap::new();
        for message in &ran.received {
            match message {
                Message::Request(request) => assert!(
                    self.can_watch
                        && matches!(
                            request.method.as_str(),
                            "client/registerCapability" | "client/unregisterCapability"
                        ),
                    "the server asked for {} of a client that cannot watch files",
                    request.method
                ),
                Message::Notification(note) => match note.method.as_str() {
                    "window/showMessage" => {}
                    "textDocument/publishDiagnostics" => {
                        let p: PublishDiagnosticsParams =
                            serde_json::from_value(note.params.clone())
                                .unwrap_or_else(|e| panic!("diagnostics that do not parse: {e}"));
                        let uri = p.uri.as_str();
                        assert!(uri.starts_with(root), "diagnostics for {uri}");
                        last.insert(uri.to_owned(), (p.version, p.diagnostics.len()));
                    }
                    other => panic!("an unexpected notification: {other}"),
                },
                Message::Response(_) => {}
            }
        }
        // An error end flushes nothing, so the diagnostics are checked after a clean one.
        if ran.exit.is_err() {
            return;
        }
        for uri in last.keys() {
            assert!(
                self.docs.contains_key(uri),
                "diagnostics for {uri}, which no notification named"
            );
        }
        for (uri, doc) in &self.docs {
            match (doc, last.get(uri)) {
                (Doc::Closed, Some((_, count))) => {
                    assert_eq!(
                        *count, 0,
                        "{uri} is closed but its last diagnostics are not empty"
                    );
                }
                (Doc::Open { version }, Some((shown, _))) => {
                    assert_eq!(*shown, Some(*version), "{uri} is open at version {version}")
                }
                (Doc::Open { .. }, None) => panic!("{uri} is open and was never published"),
                (Doc::Closed, None) => {}
            }
        }
    }
}

/// Serve `messages` and check the session.
///
/// # Panics
/// On a property failure, which is a finding.
pub fn run_case(mut messages: Vec<Message>) -> Verdict {
    check_contract();
    let harness = harness();
    let dir = private_dir("case-", Some(harness.scratch.path()));
    assert_safe_path(dir.path());
    let root = format!("file://{}", dir.path().display());
    if !messages.iter_mut().all(|m| localize(m, &root)) {
        return Verdict::Skipped;
    }
    let plan = Plan::new(&messages);
    let answers: Vec<RequestId> = plan.requests.iter().map(|(id, ..)| id.clone()).collect();
    let ran = serve(&harness.linter, messages, &answers);
    plan.check(&ran, &root);
    Verdict::Checked
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use lsp_server::{Notification, Request};
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    const ROOT: &str = "file:///tmp/case";

    const SERVER_SOURCE: &str = include_str!("../../crates/slopvac-lsp/src/server.rs");
    const BUDGETS: &str = include_str!("../budgets.toml");

    /// The seconds of `const NAME: Duration = Duration::from_secs(N);` in the server source.
    fn server_seconds(name: &str) -> u64 {
        let prefix = format!("const {name}: Duration = Duration::from_secs(");
        let mut found = SERVER_SOURCE
            .lines()
            .filter_map(|line| line.trim().strip_prefix(prefix.as_str()))
            .map(|rest| {
                rest.strip_suffix(");")
                    .and_then(|n| n.parse::<u64>().ok())
                    .unwrap_or_else(|| panic!("the server's {name} changed form: {rest}"))
            });
        let seconds = found
            .next()
            .unwrap_or_else(|| panic!("the server has no `{prefix}N);` line for {name}"));
        assert!(found.next().is_none(), "the server defines {name} twice");
        seconds
    }

    /// The `timeout` of `[targets.<target>]` in the budgets text `toml`. The header must be a
    /// whole line, not a comment, and occur once; the `timeout = N` line must come before the
    /// next line that starts with `[` after indentation. A `#` comment after the value is
    /// dropped.
    fn budget_timeout(toml: &str, target: &str) -> u64 {
        let header = format!("[targets.{target}]");
        let lines: Vec<&str> = toml.lines().collect();
        let at: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.trim() == header)
            .map(|(i, _)| i)
            .collect();
        let [start] = at.as_slice() else {
            panic!("budgets.toml has {} lines `{header}`, not one", at.len());
        };
        lines[start + 1..]
            .iter()
            .take_while(|line| !line.trim_start().starts_with('['))
            .find_map(|line| {
                let (key, value) = line.split_once('=')?;
                let value = value.split('#').next().unwrap_or_default();
                (key.trim() == "timeout").then_some(value.trim())
            })
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("{header} has no numeric timeout"))
    }

    #[test]
    fn budget_timeout_reads_its_own_header_line() {
        let toml = "# [targets.lsp_session] is below\n[targets.lsp_wire]\ntimeout = 99\n\n\
                    [targets.lsp_session]\ndir = \"fuzz\"\ntimeout = 17\n\n[targets.other]\ntimeout = 5\n";
        assert_eq!(budget_timeout(toml, "lsp_session"), 17);
        assert_eq!(budget_timeout(toml, "lsp_wire"), 99);
    }

    #[test]
    #[should_panic(expected = "no numeric timeout")]
    fn budget_timeout_stops_at_the_next_table() {
        budget_timeout("[targets.a]\ndir = 1\n[targets.b]\ntimeout = 3\n", "a");
    }

    #[test]
    fn budget_timeout_drops_an_inline_comment() {
        assert_eq!(
            budget_timeout("[targets.a]\ntimeout = 20 # serve deadline 17\n", "a"),
            20
        );
    }

    #[test]
    fn budget_timeout_reads_spacing_around_the_equals() {
        assert_eq!(budget_timeout("[targets.a]\ntimeout=20\n", "a"), 20);
        assert_eq!(budget_timeout("[targets.a]\ntimeout   =  20\n", "a"), 20);
    }

    #[test]
    #[should_panic(expected = "no numeric timeout")]
    fn budget_timeout_does_not_match_a_longer_key() {
        budget_timeout("[targets.a]\ntimeouts = 3\n", "a");
    }

    #[test]
    #[should_panic(expected = "no numeric timeout")]
    fn budget_timeout_stops_at_an_indented_header() {
        budget_timeout("[targets.a]\ndir = 1\n  [targets.b]\ntimeout = 3\n", "a");
    }

    #[test]
    #[should_panic(expected = "not one")]
    fn budget_timeout_refuses_a_duplicate_header() {
        budget_timeout("[targets.a]\ntimeout = 1\n[targets.a]\ntimeout = 2\n", "a");
    }

    #[test]
    fn serve_deadline_covers_the_servers_waits() {
        assert_eq!(
            SERVER_WORKER_WAIT,
            Duration::from_secs(server_seconds("WORKER_WAIT"))
        );
        assert_eq!(
            SERVER_FLUSH_WAIT,
            Duration::from_secs(server_seconds("FLUSH_WAIT"))
        );
        assert!(SERVE_DEADLINE >= SERVER_WORKER_WAIT + SERVER_FLUSH_WAIT + MARGIN);
        for target in ["lsp_session", "lsp_wire"] {
            let timeout = Duration::from_secs(budget_timeout(BUDGETS, target));
            assert!(
                SERVE_DEADLINE < timeout,
                "{SERVE_DEADLINE:?} is not below the {target} timeout {timeout:?}"
            );
        }
    }

    /// A linter that is slow on the serve thread, the main loop, and holds the worker until the
    /// main loop has linted, so that a hover always lints on the main loop: the worker cannot
    /// have produced an analysis before the hover lints.
    struct SlowOnMainLoop {
        /// The main-loop lint waits for this before it ends; the test sends it after the close.
        hold: std::sync::Mutex<mpsc::Receiver<()>>,
        /// Only the worker takes this lock, and only the main-loop lint sends on `release`.
        worker_gate: std::sync::Mutex<mpsc::Receiver<()>>,
        release: mpsc::Sender<()>,
        main_lints: AtomicUsize,
        /// When the last main-loop lint ended, just before it let the hover answer go.
        main_lint_end: std::sync::Mutex<Option<std::time::Instant>>,
        /// Names of the linter's gates that timed out.
        timeouts: std::sync::Mutex<Vec<&'static str>>,
    }

    impl Linter for SlowOnMainLoop {
        fn lint(
            &self,
            _path: &str,
            _text: &str,
        ) -> Result<slopvac_lsp::Linted, slopvac_lsp::LintError> {
            if std::thread::current().name() == Some("lsp-fuzz-serve") {
                // The bound only keeps a broken test from hanging; a miss fails the test.
                if self
                    .hold
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .is_err()
                {
                    self.timeouts.lock().unwrap().push("hover");
                }
                self.main_lints.fetch_add(1, Ordering::SeqCst);
                *self.main_lint_end.lock().unwrap() = Some(std::time::Instant::now());
                let _ = self.release.send(());
            } else {
                // The worker; the bound only keeps a broken test from hanging.
                let gate = self.worker_gate.lock().unwrap();
                if gate.recv_timeout(Duration::from_secs(10)).is_err() {
                    self.timeouts.lock().unwrap().push("worker");
                }
            }
            Ok(slopvac_lsp::Linted::default())
        }

        fn allow_reasons(
            &self,
            _: &str,
            _: &str,
            _: usize,
            _: &slopvac_model::RuleId,
        ) -> Vec<String> {
            Vec::new()
        }
    }

    /// A linter that finds nothing.
    struct NoLint;

    impl Linter for NoLint {
        fn lint(&self, _: &str, _: &str) -> Result<slopvac_lsp::Linted, slopvac_lsp::LintError> {
            Ok(slopvac_lsp::Linted::default())
        }

        fn allow_reasons(
            &self,
            _: &str,
            _: &str,
            _: usize,
            _: &slopvac_model::RuleId,
        ) -> Vec<String> {
            Vec::new()
        }
    }

    fn hover_session() -> Vec<Message> {
        let mut messages = handshake();
        messages.push(note(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": "file:///tmp/case/d0.md", "languageId": "markdown", "version": 1, "text": "x"}}),
        ));
        messages.push(request(
            2,
            "textDocument/hover",
            json!({"textDocument": {"uri": "file:///tmp/case/d0.md"}, "position": {"line": 0, "character": 0}}),
        ));
        messages
    }

    #[test]
    fn main_loop_time_before_the_last_answer_does_not_count_against_the_deadline() {
        // Two gates fix the order of events, so the result does not depend on scheduling.
        // The hover lints on the main loop and does not end until the client side has
        // closed. `serve` does not report its return until the deadline clock is armed. The
        // clock must then be armed, and no earlier than the end of that lint: armed at the
        // close, it would start before the lint ended. The test reads where the clock was
        // armed, not how long anything took; the deadline is only a hang guard.
        let (release, gate) = mpsc::channel();
        let (hold, hold_rx) = mpsc::channel();
        let slow = Arc::new(SlowOnMainLoop {
            hold: std::sync::Mutex::new(hold_rx),
            worker_gate: std::sync::Mutex::new(gate),
            release,
            main_lints: AtomicUsize::new(0),
            main_lint_end: std::sync::Mutex::new(None),
            timeouts: std::sync::Mutex::new(Vec::new()),
        });
        let linter: Arc<dyn Linter> = Arc::clone(&slow) as Arc<dyn Linter>;
        let (hold_return, hold_return_rx) = mpsc::channel();
        let gates = Gates {
            after_close: Some(Box::new(move || {
                let _ = hold.send(());
            })),
            after_arm: Some(Box::new(move || {
                let _ = hold_return.send(());
            })),
            hold_return: Some(hold_return_rx),
            returned: None,
        };
        let answers = [RequestId::from(1), RequestId::from(2)];
        let ran = serve_gated(
            linter,
            hover_session(),
            &answers,
            Duration::from_secs(20),
            gates,
        );
        assert_eq!(
            *slow.timeouts.lock().unwrap(),
            Vec::<&str>::new(),
            "a linter gate timed out"
        );
        assert_eq!(
            ran.gate_timeouts,
            Vec::<&str>::new(),
            "a gate timed out (the return gate)"
        );
        assert_eq!(
            slow.main_lints.load(Ordering::SeqCst),
            1,
            "the hover did not lint on the main loop"
        );
        assert!(
            matches!(ran.exit, Ok(Exit::WithoutShutdown)),
            "{:?}",
            ran.exit
        );
        let answered = ran
            .received
            .iter()
            .filter(|m| matches!(m, Message::Response(_)))
            .count();
        assert_eq!(answered, 2);
        let lint_end = slow
            .main_lint_end
            .lock()
            .unwrap()
            .expect("the main-loop lint recorded its end");
        let armed = ran.armed.expect("the clock was never armed");
        assert!(
            armed >= lint_end,
            "the clock was armed before the main-loop lint ended"
        );
        let last_reply = ran.last_reply.expect("the last reply was never received");
        assert!(
            armed >= last_reply,
            "the clock was armed before the last reply was received"
        );
    }

    #[test]
    fn a_serve_that_returned_before_the_wait_arms_no_clock() {
        // The close waits until `serve` has reported its return, and the initialize reply is
        // already queued, so the first read of the loop finds the outcome: no clock.
        let (returned, returned_rx) = mpsc::channel();
        let gates = Gates {
            after_close: Some(Box::new(move || {
                assert!(
                    returned_rx.recv_timeout(Duration::from_secs(10)).is_ok(),
                    "gate returned timed out"
                );
            })),
            returned: Some(returned),
            ..Gates::default()
        };
        // Id 99 is never answered, so only the outcome ends the loop.
        let answers = [RequestId::from(1), RequestId::from(99)];
        let ran = serve_gated(
            Arc::new(NoLint) as Arc<dyn Linter>,
            handshake(),
            &answers,
            Duration::from_secs(10),
            gates,
        );
        assert!(
            matches!(ran.exit, Ok(Exit::WithoutShutdown)),
            "{:?}",
            ran.exit
        );
        assert_eq!(
            ran.gate_timeouts,
            Vec::<&str>::new(),
            "a gate timed out (the return gate)"
        );
        assert!(
            ran.armed.is_none(),
            "a clock was armed after serve returned"
        );
    }

    /// A linter whose worker lint outlives `serve`: the writer thread holds the transport
    /// sender until the worker lets go of the queue, so the reply channel stays open.
    struct StuckWorker {
        release: std::sync::Mutex<mpsc::Receiver<()>>,
        ended: AtomicBool,
    }

    impl Linter for StuckWorker {
        fn lint(
            &self,
            _path: &str,
            _text: &str,
        ) -> Result<slopvac_lsp::Linted, slopvac_lsp::LintError> {
            // A pure hang guard, far past the 10 s that `serve` takes. The test sends the
            // release right after `serve_within` returns, so a pass does not wait for it.
            let gate = self.release.lock().unwrap();
            let _ = gate.recv_timeout(Duration::from_secs(30));
            self.ended.store(true, Ordering::SeqCst);
            Ok(slopvac_lsp::Linted::default())
        }

        fn allow_reasons(
            &self,
            _: &str,
            _: &str,
            _: usize,
            _: &slopvac_model::RuleId,
        ) -> Vec<String> {
            Vec::new()
        }
    }

    #[test]
    fn a_reply_that_never_comes_does_not_outlive_serve() {
        // Id 9 is never requested and the worker keeps the writer, so the reply channel stays
        // open after `serve` returns at about 10 s (its two 5 s waits). Waiting for the reply
        // alone would end only when the lint ends, at the 30 s guard.
        let (release, gate) = mpsc::channel::<()>();
        let stuck = Arc::new(StuckWorker {
            release: std::sync::Mutex::new(gate),
            ended: AtomicBool::new(false),
        });
        let mut messages = handshake();
        messages.push(note(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": "file:///tmp/case/d0.md", "languageId": "markdown", "version": 1, "text": "x"}}),
        ));
        let answers = [RequestId::from(1), RequestId::from(9)];
        let ran = serve_within(
            Arc::clone(&stuck) as Arc<dyn Linter>,
            messages,
            &answers,
            Duration::from_secs(1),
        );
        let ended = stuck.ended.load(Ordering::SeqCst);
        let _ = release.send(());
        assert!(!ended, "the wait for reply 9 lasted until the lint ended");
        assert!(
            matches!(ran.exit, Ok(Exit::WithoutShutdown)),
            "{:?}",
            ran.exit
        );
        let missing = !ran
            .received
            .iter()
            .any(|m| matches!(m, Message::Response(r) if r.id == RequestId::from(9)));
        assert!(missing, "reply 9 cannot exist");
    }

    fn request(id: i32, method: &str, params: Value) -> Message {
        Message::Request(Request {
            id: RequestId::from(id),
            method: method.to_owned(),
            params,
        })
    }

    fn note(method: &str, params: Value) -> Message {
        Message::Notification(Notification {
            method: method.to_owned(),
            params,
        })
    }

    fn handshake() -> Vec<Message> {
        vec![
            request(1, "initialize", json!({"capabilities": {}})),
            note("initialized", json!({})),
        ]
    }

    fn localized(mut message: Message) -> (Message, bool) {
        let ok = localize(&mut message, ROOT);
        (message, ok)
    }

    #[test]
    fn the_shipped_document_cap_is_the_pinned_one() {
        check_contract();
        assert_eq!(MAX_DOCUMENT_BYTES, 67_108_864);
    }

    #[test]
    fn the_placeholder_root_becomes_the_case_directory() {
        let open = note(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": "file:///fuzz-root/d0.md", "text": "file:///etc"}}),
        );
        let (Message::Notification(open), ok) = localized(open) else {
            panic!("a notification")
        };
        assert!(ok);
        assert_eq!(open.params["textDocument"]["uri"], "file:///tmp/case/d0.md");
        // Text is not a location.
        assert_eq!(open.params["textDocument"]["text"], "file:///etc");
    }

    #[test]
    fn a_location_outside_the_case_directory_is_refused() {
        for bad in [
            json!({"textDocument": {"uri": "file:///etc/passwd"}}),
            json!({"textDocument": {"uri": "file:///fuzz-root/d0.rst"}}),
            json!({"textDocument": {"uri": "file:///fuzz-root/../etc/passwd"}}),
            json!({"textDocument": {"uri": "file:///fuzz-root/sub/d0.md"}}),
            json!({"textDocument": {"uri": "file:///fuzz-root-evil/d0.md"}}),
            json!({"textDocument": {"uri": "untitled:a.rst"}}),
            json!({"rootPath": "/etc"}),
            json!({"workspaceFolders": [{"uri": "file:///elsewhere", "name": "w"}]}),
            json!({"changes": [{"scopeUri": "relative/path"}]}),
        ] {
            let (_, ok) = localized(note("x", bad.clone()));
            assert!(!ok, "{bad}");
        }
    }

    #[test]
    fn a_location_inside_the_case_directory_is_accepted() {
        for good in [
            json!({"rootUri": null}),
            json!({"rootUri": "file:///fuzz-root"}),
            json!({"rootUri": "file:///fuzz-root/"}),
            json!({"workspaceFolders": [{"uri": "file:///fuzz-root", "name": "w"}]}),
            json!({"changes": [{"uri": "file:///fuzz-root/slopvac.toml", "type": 2}]}),
            json!({"textDocument": {"uri": "file:///fuzz-root/d7.docx"}}),
        ] {
            let (_, ok) = localized(note("x", good.clone()));
            assert!(ok, "{good}");
        }
    }

    #[test]
    fn a_session_with_a_location_outside_is_skipped_before_the_server_runs() {
        let mut messages = handshake();
        messages.push(note(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": "file:///etc/hosts", "languageId": "markdown", "version": 1, "text": ""}}),
        ));
        assert_eq!(run_case(messages), Verdict::Skipped);
    }

    #[test]
    fn a_case_directory_is_private_and_removed_with_its_guard() {
        use std::os::unix::fs::PermissionsExt;
        let dir = private_dir("case-", Some(harness().scratch.path()));
        let mode = std::fs::metadata(dir.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        let path = dir.path().to_path_buf();
        drop(dir);
        assert!(!path.exists());
    }

    #[test]
    fn the_harness_changes_no_process_environment() {
        // Writing the environment after a thread starts is unsound, and libFuzzer and
        // libtest start threads first. The needles are split so the test cannot match itself.
        let source = include_str!("lsp.rs");
        for needle in [["set", "_var"].concat(), ["remove", "_var"].concat()] {
            assert!(!source.contains(&needle), "{needle} in fuzz/src/lsp.rs");
        }
        assert!(!source.contains(&["un", "safe {"].concat()));
    }

    #[test]
    fn the_scratch_directory_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = harness().scratch.path().to_path_buf();
        let mode = std::fs::metadata(&scratch).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn an_open_document_is_published_and_a_closed_one_is_cleared() {
        let mut messages = handshake();
        let open = |text: &str, version: i32| {
            note(
                "textDocument/didOpen",
                json!({"textDocument": {"uri": "file:///fuzz-root/d0.md", "languageId": "markdown", "version": version, "text": text}}),
            )
        };
        messages.extend([
            open("In order to utilize this.\n", 4),
            request(2, "textDocument/hover", json!({"textDocument": {"uri": "file:///fuzz-root/d0.md"}, "position": {"line": 0, "character": 0}})),
            request(3, "textDocument/hover", json!({"textDocument": 5})),
            request(4, "no/such", Value::Null),
            request(5, "shutdown", Value::Null),
            note("exit", Value::Null),
        ]);
        assert_eq!(run_case(messages), Verdict::Checked);
    }

    // The tests below feed the oracle a transcript it must refuse, so that each check fails
    // when it is removed.

    fn plan_for(body: Vec<Message>) -> Plan {
        let mut messages = handshake();
        messages.extend(body);
        Plan::new(&messages)
    }

    fn ok_response(id: i32, result: Value) -> Message {
        Message::Response(Response::new_ok(RequestId::from(id), result))
    }

    fn initialize_ok() -> Message {
        ok_response(1, json!({"capabilities": {}}))
    }

    fn ran(exit: Result<Exit, ServerError>, received: Vec<Message>) -> Ran {
        Ran {
            exit,
            received,
            armed: None,
            last_reply: None,
            gate_timeouts: Vec::new(),
        }
    }

    #[test]
    fn a_request_the_server_answers_passes() {
        let plan = plan_for(vec![
            request(2, "no/such", Value::Null),
            request(3, "shutdown", Value::Null),
            note("exit", Value::Null),
        ]);
        assert_eq!(plan.cut, Cut::ShutdownThenExit);
        plan.check(
            &ran(
                Ok(Exit::AfterShutdown),
                vec![
                    initialize_ok(),
                    Message::Response(Response::new_err(
                        RequestId::from(2),
                        METHOD_NOT_FOUND,
                        String::new(),
                    )),
                    ok_response(3, Value::Null),
                ],
            ),
            ROOT,
        );
    }

    #[test]
    #[should_panic(expected = "responses by id differ")]
    fn a_request_without_a_response_fails() {
        let plan = plan_for(vec![request(2, "no/such", Value::Null)]);
        plan.check(&ran(Ok(Exit::WithoutShutdown), vec![initialize_ok()]), ROOT);
    }

    #[test]
    #[should_panic(expected = "responses by id differ")]
    fn a_response_to_a_notification_fails() {
        let plan = plan_for(vec![note("textDocument/didSave", json!({}))]);
        plan.check(
            &ran(
                Ok(Exit::WithoutShutdown),
                vec![initialize_ok(), ok_response(9, Value::Null)],
            ),
            ROOT,
        );
    }

    #[test]
    #[should_panic(expected = "responses by id differ")]
    fn a_response_after_the_cut_fails() {
        let plan = plan_for(vec![
            note("exit", Value::Null),
            request(2, "no/such", Value::Null),
        ]);
        plan.check(
            &ran(
                Ok(Exit::WithoutShutdown),
                vec![initialize_ok(), ok_response(2, Value::Null)],
            ),
            ROOT,
        );
    }

    #[test]
    #[should_panic(expected = "not MethodNotFound")]
    fn an_unknown_method_must_answer_method_not_found() {
        let plan = plan_for(vec![request(2, "no/such", Value::Null)]);
        plan.check(
            &ran(
                Ok(Exit::WithoutShutdown),
                vec![initialize_ok(), ok_response(2, Value::Null)],
            ),
            ROOT,
        );
    }

    #[test]
    #[should_panic(expected = "answered")]
    fn bad_parameters_must_answer_invalid_params() {
        let plan = plan_for(vec![request(
            2,
            "textDocument/hover",
            json!({"textDocument": 1}),
        )]);
        plan.check(
            &ran(
                Ok(Exit::WithoutShutdown),
                vec![initialize_ok(), ok_response(2, Value::Null)],
            ),
            ROOT,
        );
    }

    #[test]
    #[should_panic(expected = "cut ShutdownOnly")]
    fn a_shutdown_without_exit_must_end_in_an_error() {
        let plan = plan_for(vec![request(2, "shutdown", Value::Null)]);
        plan.check(
            &ran(
                Ok(Exit::AfterShutdown),
                vec![initialize_ok(), ok_response(2, Value::Null)],
            ),
            ROOT,
        );
    }

    #[test]
    #[should_panic(expected = "cut Exit")]
    fn an_exit_without_shutdown_is_not_a_clean_end() {
        let plan = plan_for(vec![note("exit", Value::Null)]);
        plan.check(&ran(Ok(Exit::AfterShutdown), vec![initialize_ok()]), ROOT);
    }

    #[test]
    #[should_panic(expected = "neither utf-16 nor one")]
    fn the_encoding_must_be_one_the_client_offered() {
        let plan = plan_for(Vec::new());
        let init = ok_response(1, json!({"capabilities": {"positionEncoding": "utf-8"}}));
        plan.check(&ran(Ok(Exit::WithoutShutdown), vec![init]), ROOT);
    }

    #[test]
    #[should_panic(expected = "never published")]
    fn an_open_document_must_be_published() {
        let plan = plan_for(vec![note(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": "file:///tmp/case/d0.md", "languageId": "markdown", "version": 1, "text": ""}}),
        )]);
        plan.check(&ran(Ok(Exit::WithoutShutdown), vec![initialize_ok()]), ROOT);
    }

    #[test]
    #[should_panic(expected = "is closed but its last diagnostics are not empty")]
    fn a_closed_document_must_end_with_empty_diagnostics() {
        let uri = "file:///tmp/case/d0.md";
        let plan = plan_for(vec![note(
            "textDocument/didClose",
            json!({"textDocument": {"uri": uri}}),
        )]);
        let published = note(
            "textDocument/publishDiagnostics",
            json!({"uri": uri, "diagnostics": [{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "message": "m"}]}),
        );
        plan.check(
            &ran(Ok(Exit::WithoutShutdown), vec![initialize_ok(), published]),
            ROOT,
        );
    }

    #[test]
    #[should_panic(expected = "cannot watch")]
    fn the_server_may_not_ask_a_client_that_cannot_watch() {
        let plan = plan_for(Vec::new());
        plan.check(
            &ran(
                Ok(Exit::WithoutShutdown),
                vec![
                    initialize_ok(),
                    request(7, "client/registerCapability", Value::Null),
                ],
            ),
            ROOT,
        );
    }

    #[test]
    fn an_encoding_the_server_does_not_know_falls_back_to_utf_16() {
        let mut messages = handshake();
        if let Message::Request(init) = &mut messages[0] {
            init.params = json!({"capabilities": {"general": {"positionEncodings": ["utd-16"]}}});
        }
        let plan = Plan::new(&messages);
        let init = ok_response(1, json!({"capabilities": {"positionEncoding": "utf-16"}}));
        plan.check(&ran(Ok(Exit::WithoutShutdown), vec![init]), ROOT);
    }

    fn err_response(id: i32, code: i32) -> Message {
        Message::Response(Response::new_err(RequestId::from(id), code, String::new()))
    }

    fn protocol_error() -> Result<Exit, ServerError> {
        Err(ServerError::Protocol)
    }

    #[test]
    fn a_second_initialize_answers_method_not_found() {
        let plan = plan_for(vec![request(2, "initialize", json!({"capabilities": {}}))]);
        assert_eq!(plan.cut, Cut::None);
        plan.check(
            &ran(
                Ok(Exit::WithoutShutdown),
                vec![initialize_ok(), err_response(2, METHOD_NOT_FOUND)],
            ),
            ROOT,
        );
    }

    #[test]
    #[should_panic(expected = "not MethodNotFound")]
    fn a_second_initialize_that_succeeds_fails() {
        let plan = plan_for(vec![request(2, "initialize", json!({"capabilities": {}}))]);
        plan.check(
            &ran(
                Ok(Exit::WithoutShutdown),
                vec![initialize_ok(), ok_response(2, json!({"capabilities": {}}))],
            ),
            ROOT,
        );
    }

    #[test]
    fn a_request_before_initialize_answers_server_not_initialized() {
        let mut messages = vec![
            request(5, "textDocument/hover", json!({})),
            note("textDocument/didOpen", json!({})),
        ];
        messages.extend(handshake());
        let plan = Plan::new(&messages);
        assert_eq!(plan.cut, Cut::None);
        plan.check(
            &ran(
                Ok(Exit::WithoutShutdown),
                vec![err_response(5, SERVER_NOT_INITIALIZED), initialize_ok()],
            ),
            ROOT,
        );
    }

    #[test]
    #[should_panic(expected = "not ServerNotInitialized")]
    fn a_request_before_initialize_that_is_served_fails() {
        let mut messages = vec![request(5, "shutdown", Value::Null)];
        messages.extend(handshake());
        let plan = Plan::new(&messages);
        plan.check(
            &ran(
                Ok(Exit::WithoutShutdown),
                vec![ok_response(5, Value::Null), initialize_ok()],
            ),
            ROOT,
        );
    }

    #[test]
    fn an_exit_before_initialize_is_a_protocol_error() {
        let plan = Plan::new(&[note("exit", Value::Null), handshake().remove(0)]);
        assert_eq!(plan.cut, Cut::HandshakeBroken);
        plan.check(&ran(protocol_error(), Vec::new()), ROOT);
    }

    #[test]
    fn a_request_after_shutdown_is_not_answered_and_ends_in_a_protocol_error() {
        let plan = plan_for(vec![
            request(2, "shutdown", Value::Null),
            request(3, "textDocument/hover", json!({})),
        ]);
        assert_eq!(plan.cut, Cut::ShutdownOnly);
        plan.check(
            &ran(
                protocol_error(),
                vec![initialize_ok(), ok_response(2, Value::Null)],
            ),
            ROOT,
        );
    }

    #[test]
    #[should_panic(expected = "responses by id differ")]
    fn a_request_after_shutdown_that_is_answered_fails() {
        let plan = plan_for(vec![
            request(2, "shutdown", Value::Null),
            request(3, "no/such", Value::Null),
        ]);
        plan.check(
            &ran(
                protocol_error(),
                vec![
                    initialize_ok(),
                    ok_response(2, Value::Null),
                    err_response(3, METHOD_NOT_FOUND),
                ],
            ),
            ROOT,
        );
    }

    #[test]
    fn a_shutdown_without_exit_ends_in_a_protocol_error_at_the_end_of_input() {
        let plan = plan_for(vec![request(2, "shutdown", Value::Null)]);
        plan.check(
            &ran(
                protocol_error(),
                vec![initialize_ok(), ok_response(2, Value::Null)],
            ),
            ROOT,
        );
    }

    #[test]
    #[should_panic(expected = "cut ShutdownOnly")]
    fn a_shutdown_without_exit_accepts_no_other_error() {
        let plan = plan_for(vec![request(2, "shutdown", Value::Null)]);
        let other = Err(ServerError::Initialize {
            category: "data".to_owned(),
            line: 0,
            column: 0,
        });
        plan.check(
            &ran(other, vec![initialize_ok(), ok_response(2, Value::Null)]),
            ROOT,
        );
    }

    #[test]
    fn an_initialize_that_does_not_parse_is_an_initialize_error() {
        let plan = Plan::new(&[request(1, "initialize", json!({"capabilities": 5}))]);
        assert_eq!(plan.cut, Cut::InitializeInvalid);
        let invalid = Err(ServerError::Initialize {
            category: "data".to_owned(),
            line: 0,
            column: 0,
        });
        plan.check(&ran(invalid, Vec::new()), ROOT);
    }

    #[test]
    fn a_handshake_without_initialized_answers_with_an_encoding_the_client_offered() {
        let mut init = handshake().remove(0);
        if let Message::Request(request) = &mut init {
            request.params = json!({"capabilities": {"general": {"positionEncodings": ["utf-8"]}}});
        }
        let plan = Plan::new(&[init]);
        assert_eq!(plan.cut, Cut::HandshakeBroken);
        let answer = ok_response(1, json!({"capabilities": {"positionEncoding": "utf-8"}}));
        plan.check(&ran(protocol_error(), vec![answer]), ROOT);
    }

    #[test]
    fn a_handshake_without_initialized_still_answers_initialize() {
        let plan = Plan::new(&[
            request(1, "initialize", json!({"capabilities": {}})),
            request(2, "no/such", Value::Null),
        ]);
        assert_eq!(plan.cut, Cut::HandshakeBroken);
        plan.check(&ran(protocol_error(), vec![initialize_ok()]), ROOT);
    }

    // A worker panic is a crash whatever the session is: one that ends after `exit`, one
    // that ends in the error the cut expects, and one that never finished its handshake.

    #[test]
    #[should_panic(expected = "the server crashed")]
    fn a_worker_panic_fails_a_session_that_ends_after_exit() {
        let plan = plan_for(vec![note("exit", Value::Null)]);
        plan.check(
            &ran(Err(ServerError::WorkerPanicked), vec![initialize_ok()]),
            ROOT,
        );
    }

    #[test]
    #[should_panic(expected = "the server crashed")]
    fn a_worker_panic_fails_a_shutdown_without_exit() {
        let plan = plan_for(vec![request(2, "shutdown", Value::Null)]);
        plan.check(
            &ran(
                Err(ServerError::WorkerPanicked),
                vec![initialize_ok(), ok_response(2, Value::Null)],
            ),
            ROOT,
        );
    }

    #[test]
    #[should_panic(expected = "the server crashed")]
    fn a_worker_panic_fails_a_session_that_never_finished_its_handshake() {
        let plan = Plan::new(&[request(2, "no/such", Value::Null)]);
        plan.check(
            &ran(
                Err(ServerError::WorkerPanicked),
                vec![err_response(2, SERVER_NOT_INITIALIZED)],
            ),
            ROOT,
        );
    }

    #[test]
    #[should_panic(expected = "the server crashed")]
    fn a_closed_connection_is_a_crash() {
        let plan = plan_for(Vec::new());
        plan.check(&ran(Err(ServerError::Closed), vec![initialize_ok()]), ROOT);
    }

    #[test]
    fn an_input_that_never_reaches_initialize_ends_in_a_protocol_error() {
        let plan = Plan::new(&[request(2, "no/such", Value::Null)]);
        assert_eq!(plan.cut, Cut::HandshakeBroken);
        plan.check(
            &ran(
                protocol_error(),
                vec![err_response(2, SERVER_NOT_INITIALIZED)],
            ),
            ROOT,
        );
    }
}
